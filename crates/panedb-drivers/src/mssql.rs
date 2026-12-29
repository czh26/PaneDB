use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime};
use futures_util::TryStreamExt;
use panedb_core::{
    ColumnMeta, CompletionSchema, CompletionTable, ConnectionConfig, ConnectionSecrets,
    DatabaseDriver, DatabaseKind, DbValue, DriverCapabilities, ForeignKeyRef, IndexMeta,
    MutationApplyResult, PaneError, PaneResult, QueryResultSet, RelationalEngine, RowMutation,
    ServerInfo, SslMode, TablePageRequest, TablePageResponse, TableSchema, TreeNode, TreeNodeKind,
};
use panedb_sql::{build_mutation_preview, split_statements, ReadOnlyGuard, SqlDialectKind};
use tiberius::{AuthMethod, Client, ColumnData, Config, EncryptionLevel, QueryItem, Row};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, RwLock};
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};
use tokio_util::sync::CancellationToken;

type MssqlClient = Client<Compat<TcpStream>>;
type SharedMssqlClient = Arc<Mutex<MssqlClient>>;

pub struct SqlServerDriver {
    config: ConnectionConfig,
    secrets: ConnectionSecrets,
    default_db: String,
    db_clients: RwLock<HashMap<String, SharedMssqlClient>>,
    session_clients: RwLock<HashMap<String, (String, SharedMssqlClient)>>,
}

impl SqlServerDriver {
    pub async fn connect(
        config: ConnectionConfig,
        secrets: ConnectionSecrets,
    ) -> PaneResult<Self> {
        let default_db = config
            .database
            .clone()
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| "master".to_string());

        let client = Self::open_client(&config, &secrets, &default_db).await?;
        let mut map = HashMap::new();
        map.insert(default_db.clone(), Arc::new(Mutex::new(client)));

        Ok(Self {
            config,
            secrets,
            default_db,
            db_clients: RwLock::new(map),
            session_clients: RwLock::new(HashMap::new()),
        })
    }

    async fn open_client(
        config: &ConnectionConfig,
        secrets: &ConnectionSecrets,
        database: &str,
    ) -> PaneResult<MssqlClient> {
        let mut tds = Config::new();
        tds.host(&config.host);
        tds.port(config.port);
        tds.database(database);
        tds.application_name("PaneDB");
        tds.authentication(AuthMethod::sql_server(
            &config.username,
            secrets.password.as_deref().unwrap_or(""),
        ));

        match config.ssl_mode {
            SslMode::Disable => {
                tds.encryption(EncryptionLevel::NotSupported);
            }
            SslMode::Prefer => {
                tds.encryption(EncryptionLevel::On);
                tds.trust_cert();
            }
            SslMode::Require => {
                tds.encryption(EncryptionLevel::Required);
                tds.trust_cert();
            }
            SslMode::VerifyCa | SslMode::VerifyFull => {
                tds.encryption(EncryptionLevel::Required);
            }
        }

        let tcp = tokio::time::timeout(
            Duration::from_secs(10),
            TcpStream::connect(tds.get_addr()),
        )
        .await
        .map_err(|_| PaneError::ConnectionFailed("SQL Server TCP connect timed out".into()))?
        .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        let _ = tcp.set_nodelay(true);

        tokio::time::timeout(
            Duration::from_secs(10),
            Client::connect(tds, tcp.compat_write()),
        )
        .await
        .map_err(|_| PaneError::ConnectionFailed("SQL Server TDS handshake timed out".into()))?
        .map_err(|e| PaneError::ConnectionFailed(e.to_string()))
    }

    async fn client_for_db(&self, database: Option<&str>) -> PaneResult<Arc<Mutex<MssqlClient>>> {
        let db = database
            .filter(|d| !d.trim().is_empty())
            .unwrap_or(&self.default_db);

        {
            let guard = self.db_clients.read().await;
            if let Some(c) = guard.get(db) {
                return Ok(Arc::clone(c));
            }
        }

        let client = Arc::new(Mutex::new(
            Self::open_client(&self.config, &self.secrets, db).await?,
        ));
        self.db_clients
            .write()
            .await
            .insert(db.to_string(), Arc::clone(&client));
        Ok(client)
    }

    async fn client_for_session(
        &self,
        session_id: &str,
        database: Option<&str>,
    ) -> PaneResult<Arc<Mutex<MssqlClient>>> {
        let db = database
            .filter(|d| !d.trim().is_empty())
            .unwrap_or(&self.default_db)
            .to_string();

        {
            let guard = self.session_clients.read().await;
            if let Some((cached_db, c)) = guard.get(session_id) {
                if cached_db == &db {
                    return Ok(Arc::clone(c));
                }
            }
        }

        let client = Arc::new(Mutex::new(
            Self::open_client(&self.config, &self.secrets, &db).await?,
        ));
        self.session_clients
            .write()
            .await
            .insert(session_id.to_string(), (db, Arc::clone(&client)));
        Ok(client)
    }
}

#[async_trait]
impl DatabaseDriver for SqlServerDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::SqlServer
    }

    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities {
            relational: true,
            document: false,
            key_value: false,
            transactions: true,
            cancel_query: true,
            schemas: true,
        }
    }

    async fn ping(&self) -> PaneResult<u64> {
        let start = Instant::now();
        let client_arc = self.client_for_db(None).await?;
        let mut client = client_arc.lock().await;
        client
            .simple_query("SELECT 1")
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?
            .into_results()
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        Ok(start.elapsed().as_millis() as u64)
    }

    async fn server_info(&self) -> PaneResult<ServerInfo> {
        let start = Instant::now();
        let client_arc = self.client_for_db(None).await?;
        let mut client = client_arc.lock().await;
        let row = client
            .simple_query("SELECT CAST(@@VERSION AS NVARCHAR(400)), CAST(DATABASEPROPERTYEX(DB_NAME(), 'Updateability') AS NVARCHAR(64))")
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .into_row()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let version = row
            .as_ref()
            .and_then(|r| r.get::<&str, _>(0))
            .unwrap_or("SQL Server")
            .lines()
            .next()
            .unwrap_or("SQL Server")
            .to_string();
        let read_only_server = row
            .as_ref()
            .and_then(|r| r.get::<&str, _>(1))
            .map(|u| u.eq_ignore_ascii_case("READ_ONLY"))
            .unwrap_or(false);

        Ok(ServerInfo {
            version,
            kind: DatabaseKind::SqlServer,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only_server,
        })
    }

    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>> {
        match parent_path {
            [] => {
                let client_arc = self.client_for_db(None).await?;
                let mut client = client_arc.lock().await;
                let rows = client
                    .simple_query("SELECT name FROM sys.databases WHERE state = 0 ORDER BY name")
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?
                    .into_first_result()
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

                Ok(rows
                    .into_iter()
                    .filter_map(|r| r.get::<&str, _>(0).map(str::to_string))
                    .map(|name| TreeNode {
                        id: format!("db:{name}"),
                        label: name.clone(),
                        kind: TreeNodeKind::Database,
                        path: vec![name],
                        has_children: true,
                        meta: None,
                    })
                    .collect())
            }
            [db] => {
                let client_arc = self.client_for_db(Some(db)).await?;
                let mut client = client_arc.lock().await;
                let rows = client
                    .simple_query(
                        "SELECT SCHEMA_NAME FROM INFORMATION_SCHEMA.SCHEMATA
                         ORDER BY CASE WHEN SCHEMA_NAME = 'dbo' THEN 0 ELSE 1 END, SCHEMA_NAME",
                    )
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?
                    .into_first_result()
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

                Ok(rows
                    .into_iter()
                    .filter_map(|r| r.get::<&str, _>(0).map(str::to_string))
                    .map(|schema| TreeNode {
                        id: format!("schema:{db}:{schema}"),
                        label: schema.clone(),
                        kind: TreeNodeKind::Schema,
                        path: vec![db.clone(), schema],
                        has_children: true,
                        meta: None,
                    })
                    .collect())
            }
            [db, schema] => Ok(vec![
                TreeNode {
                    id: format!("folder:{db}:{schema}:tables"),
                    label: "Tables".into(),
                    kind: TreeNodeKind::Folder,
                    path: vec![db.clone(), schema.clone(), "tables".into()],
                    has_children: true,
                    meta: None,
                },
                TreeNode {
                    id: format!("folder:{db}:{schema}:views"),
                    label: "Views".into(),
                    kind: TreeNodeKind::Folder,
                    path: vec![db.clone(), schema.clone(), "views".into()],
                    has_children: true,
                    meta: None,
                },
                TreeNode {
                    id: format!("folder:{db}:{schema}:procedures"),
                    label: "Routines".into(),
                    kind: TreeNodeKind::Folder,
                    path: vec![db.clone(), schema.clone(), "procedures".into()],
                    has_children: true,
                    meta: None,
                },
            ]),
            [db, schema, folder] => {
                let client_arc = self.client_for_db(Some(db)).await?;
                let mut client = client_arc.lock().await;
                match folder.as_str() {
                    "tables" => {
                        let rows = client
                            .query(
                                "SELECT TABLE_NAME FROM INFORMATION_SCHEMA.TABLES
                                 WHERE TABLE_SCHEMA = @P1 AND TABLE_TYPE = 'BASE TABLE'
                                 ORDER BY TABLE_NAME",
                                &[schema],
                            )
                            .await
                            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
                            .into_first_result()
                            .await
                            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

                        Ok(rows
                            .into_iter()
                            .filter_map(|r| r.get::<&str, _>(0).map(str::to_string))
                            .map(|name| TreeNode {
                                id: format!("table:{db}:{schema}:{name}"),
                                label: name.clone(),
                                kind: TreeNodeKind::Table,
                                path: vec![db.clone(), schema.clone(), "tables".into(), name],
                                has_children: false,
                                meta: None,
                            })
                            .collect())
                    }
                    "views" => {
                        let rows = client
                            .query(
                                "SELECT TABLE_NAME FROM INFORMATION_SCHEMA.TABLES
                                 WHERE TABLE_SCHEMA = @P1 AND TABLE_TYPE = 'VIEW'
                                 ORDER BY TABLE_NAME",
                                &[schema],
                            )
                            .await
                            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
                            .into_first_result()
                            .await
                            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

                        Ok(rows
                            .into_iter()
                            .filter_map(|r| r.get::<&str, _>(0).map(str::to_string))
                            .map(|name| TreeNode {
                                id: format!("view:{db}:{schema}:{name}"),
                                label: name.clone(),
                                kind: TreeNodeKind::View,
                                path: vec![db.clone(), schema.clone(), "views".into(), name],
                                has_children: false,
                                meta: None,
                            })
                            .collect())
                    }
                    "procedures" => {
                        let rows = client
                            .query(
                                "SELECT ROUTINE_NAME, ROUTINE_TYPE FROM INFORMATION_SCHEMA.ROUTINES
                                 WHERE ROUTINE_SCHEMA = @P1
                                 ORDER BY ROUTINE_NAME",
                                &[schema],
                            )
                            .await
                            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
                            .into_first_result()
                            .await
                            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

                        Ok(rows
                            .into_iter()
                            .filter_map(|r| {
                                let name = r.get::<&str, _>(0)?.to_string();
                                let rtype = r.get::<&str, _>(1).unwrap_or("PROCEDURE").to_string();
                                Some((name, rtype))
                            })
                            .map(|(name, rtype)| TreeNode {
                                id: format!("routine:{db}:{schema}:{name}"),
                                label: name.clone(),
                                kind: if rtype.eq_ignore_ascii_case("FUNCTION") {
                                    TreeNodeKind::Function
                                } else {
                                    TreeNodeKind::Procedure
                                },
                                path: vec![db.clone(), schema.clone(), "procedures".into(), name],
                                has_children: false,
                                meta: Some(rtype),
                            })
                            .collect())
                    }
                    _ => Ok(Vec::new()),
                }
            }
            _ => Ok(Vec::new()),
        }
    }

    fn as_relational(&self) -> Option<&dyn RelationalEngine> {
        Some(self)
    }

    async fn close(&self) -> PaneResult<()> {
        self.db_clients.write().await.clear();
        self.session_clients.write().await.clear();
        Ok(())
    }
}

#[async_trait]
impl RelationalEngine for SqlServerDriver {
    async fn describe_table(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
    ) -> PaneResult<TableSchema> {
        let schema_name = schema.unwrap_or("dbo");
        let client_arc = self.client_for_db(database).await?;
        let mut client = client_arc.lock().await;

        let pk_rows = client
            .query(
                "SELECT kcu.COLUMN_NAME
                 FROM INFORMATION_SCHEMA.TABLE_CONSTRAINTS tc
                 JOIN INFORMATION_SCHEMA.KEY_COLUMN_USAGE kcu
                   ON tc.CONSTRAINT_NAME = kcu.CONSTRAINT_NAME
                  AND tc.TABLE_SCHEMA = kcu.TABLE_SCHEMA
                 WHERE tc.CONSTRAINT_TYPE = 'PRIMARY KEY'
                   AND tc.TABLE_SCHEMA = @P1 AND tc.TABLE_NAME = @P2",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .into_first_result()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let pk_set: HashSet<String> = pk_rows
            .into_iter()
            .filter_map(|r| r.get::<&str, _>(0).map(str::to_string))
            .collect();

        let fk_rows = client
            .query(
                "SELECT fk.name,
                        pc.name AS col_name,
                        rs.name AS ref_schema,
                        rt.name AS ref_table,
                        rc.name AS ref_col
                 FROM sys.foreign_keys fk
                 JOIN sys.foreign_key_columns fkc ON fk.object_id = fkc.constraint_object_id
                 JOIN sys.tables pt ON fkc.parent_object_id = pt.object_id
                 JOIN sys.schemas ps ON pt.schema_id = ps.schema_id
                 JOIN sys.columns pc ON pt.object_id = pc.object_id AND fkc.parent_column_id = pc.column_id
                 JOIN sys.tables rt ON fkc.referenced_object_id = rt.object_id
                 JOIN sys.schemas rs ON rt.schema_id = rs.schema_id
                 JOIN sys.columns rc ON rt.object_id = rc.object_id AND fkc.referenced_column_id = rc.column_id
                 WHERE ps.name = @P1 AND pt.name = @P2",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .into_first_result()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut fk_map: HashMap<String, ForeignKeyRef> = HashMap::new();
        for r in fk_rows {
            if let (Some(cname), Some(col), Some(rschema), Some(rtable), Some(rcol)) = (
                r.get::<&str, _>(0),
                r.get::<&str, _>(1),
                r.get::<&str, _>(2),
                r.get::<&str, _>(3),
                r.get::<&str, _>(4),
            ) {
                fk_map.insert(
                    col.to_string(),
                    ForeignKeyRef {
                        constraint_name: cname.to_string(),
                        target_schema: Some(rschema.to_string()),
                        target_table: rtable.to_string(),
                        target_column: rcol.to_string(),
                    },
                );
            }
        }

        let col_rows = client
            .query(
                "SELECT c.COLUMN_NAME,
                        c.DATA_TYPE,
                        c.IS_NULLABLE,
                        c.COLUMN_DEFAULT,
                        COLUMNPROPERTY(OBJECT_ID(QUOTENAME(c.TABLE_SCHEMA) + '.' + QUOTENAME(c.TABLE_NAME)), c.COLUMN_NAME, 'IsIdentity')
                 FROM INFORMATION_SCHEMA.COLUMNS c
                 WHERE c.TABLE_SCHEMA = @P1 AND c.TABLE_NAME = @P2
                 ORDER BY c.ORDINAL_POSITION",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .into_first_result()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let columns: Vec<ColumnMeta> = col_rows
            .into_iter()
            .filter_map(|r| {
                let name = r.get::<&str, _>(0)?.to_string();
                let data_type = r.get::<&str, _>(1).unwrap_or("nvarchar").to_string();
                let nullable = r
                    .get::<&str, _>(2)
                    .map(|s| s.eq_ignore_ascii_case("YES"))
                    .unwrap_or(true);
                let default_value = r.get::<&str, _>(3).map(str::to_string);
                let is_auto = r.get::<i32, _>(4).unwrap_or(0) == 1;
                Some(ColumnMeta {
                    is_primary_key: pk_set.contains(&name),
                    foreign_key: fk_map.get(&name).cloned(),
                    name,
                    data_type,
                    nullable,
                    is_auto_increment: is_auto,
                    default_value,
                    comment: None,
                })
            })
            .collect();

        let idx_rows = client
            .query(
                "SELECT i.name, i.is_unique, i.is_primary_key, i.type_desc, c.name
                 FROM sys.indexes i
                 JOIN sys.index_columns ic ON i.object_id = ic.object_id AND i.index_id = ic.index_id
                 JOIN sys.columns c ON ic.object_id = c.object_id AND ic.column_id = c.column_id
                 JOIN sys.tables t ON i.object_id = t.object_id
                 JOIN sys.schemas s ON t.schema_id = s.schema_id
                 WHERE s.name = @P1 AND t.name = @P2 AND i.name IS NOT NULL
                 ORDER BY i.is_primary_key DESC, i.name, ic.key_ordinal",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .into_first_result()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut idx_order = Vec::new();
        let mut idx_map: HashMap<String, IndexMeta> = HashMap::new();
        for r in idx_rows {
            if let (Some(iname), Some(col)) = (r.get::<&str, _>(0), r.get::<&str, _>(4)) {
                let entry = idx_map.entry(iname.to_string()).or_insert_with(|| {
                    idx_order.push(iname.to_string());
                    IndexMeta {
                        name: iname.to_string(),
                        columns: Vec::new(),
                        is_unique: r.get::<bool, _>(1).unwrap_or(false),
                        is_primary: r.get::<bool, _>(2).unwrap_or(false),
                        index_type: r.get::<&str, _>(3).map(str::to_string),
                    }
                });
                entry.columns.push(col.to_string());
            }
        }
        let indexes: Vec<IndexMeta> = idx_order
            .into_iter()
            .filter_map(|k| idx_map.remove(&k))
            .collect();

        let ddl = synthesize_mssql_ddl(schema_name, table, &columns);

        Ok(TableSchema {
            database: Some(
                database
                    .filter(|d| !d.is_empty())
                    .unwrap_or(&self.default_db)
                    .to_string(),
            ),
            schema: Some(schema_name.to_string()),
            name: table.to_string(),
            columns,
            indexes,
            ddl: Some(ddl),
            row_count_estimate: None,
        })
    }

    async fn fetch_table_page(&self, req: &TablePageRequest) -> PaneResult<TablePageResponse> {
        let start = Instant::now();
        let schema_info = self
            .describe_table(req.database.as_deref(), req.schema.as_deref(), &req.table)
            .await?;

        let select_sql = SqlDialectKind::MsSql.build_select_page_sql(
            req.schema.as_deref(),
            &req.table,
            &req.filters,
            req.sort.as_ref(),
            req.limit,
            req.offset,
        );
        let count_sql = SqlDialectKind::MsSql.build_count_sql(
            req.schema.as_deref(),
            &req.table,
            &req.filters,
        );

        let client_arc = self.client_for_db(req.database.as_deref()).await?;
        let mut client = client_arc.lock().await;

        let rows = client
            .simple_query(&select_sql)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .into_first_result()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let decoded: Vec<Vec<DbValue>> = rows.iter().map(decode_mssql_row).collect();

        let total_rows = match client.simple_query(&count_sql).await.ok() {
            Some(stream) => stream
                .into_row()
                .await
                .ok()
                .flatten()
                .and_then(|r| {
                    r.try_get::<i32, _>(0)
                        .ok()
                        .flatten()
                        .map(|v| v.max(0) as u64)
                        .or_else(|| r.try_get::<i64, _>(0).ok().flatten().map(|v| v.max(0) as u64))
                }),
            None => None,
        };

        Ok(TablePageResponse {
            schema: schema_info,
            rows: decoded,
            total_rows,
            elapsed_ms: start.elapsed().as_millis() as u64,
            generated_sql: select_sql,
        })
    }

    async fn apply_mutations(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
        mutations: &[RowMutation],
        read_only: bool,
    ) -> PaneResult<MutationApplyResult> {
        if read_only || self.config.read_only {
            return Err(PaneError::ReadOnlyViolation(
                "Connection is in read-only mode".into(),
            ));
        }
        let preview = build_mutation_preview(SqlDialectKind::MsSql, schema, table, mutations)?;
        if preview.statements.is_empty() {
            return Ok(MutationApplyResult {
                statements_executed: 0,
                total_affected_rows: 0,
                elapsed_ms: 0,
            });
        }

        let start = Instant::now();
        let client_arc = self.client_for_db(database).await?;
        let mut client = client_arc.lock().await;

        client
            .execute("BEGIN TRANSACTION", &[])
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut total_affected = 0u64;
        for sql in &preview.statements {
            match client.execute(sql, &[]).await {
                Ok(res) => total_affected += res.total(),
                Err(e) => {
                    let _ = client.execute("ROLLBACK TRANSACTION", &[]).await;
                    return Err(PaneError::QueryFailed(e.to_string()));
                }
            }
        }

        client
            .execute("COMMIT TRANSACTION", &[])
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        Ok(MutationApplyResult {
            statements_executed: preview.statements.len(),
            total_affected_rows: total_affected,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }

    async fn execute_sql(
        &self,
        session_id: &str,
        database: Option<&str>,
        sql: &str,
        read_only: bool,
        max_rows: usize,
        cancel: CancellationToken,
    ) -> PaneResult<Vec<QueryResultSet>> {
        let effective_ro = read_only || self.config.read_only;
        if effective_ro {
            ReadOnlyGuard::check(sql, SqlDialectKind::MsSql)?;
        }

        let statements = split_statements(sql, SqlDialectKind::MsSql);
        if statements.is_empty() {
            return Ok(Vec::new());
        }

        let client_arc = self.client_for_session(session_id, database).await?;
        let mut client = client_arc.lock().await;

        let mut results = Vec::with_capacity(statements.len());
        for stmt_sql in statements {
            if cancel.is_cancelled() {
                return Err(PaneError::QueryCancelled);
            }
            let stmt_start = Instant::now();
            let exec_fut = execute_mssql_statement(&mut client, &stmt_sql, max_rows);

            let outcome = tokio::select! {
                res = exec_fut => res,
                _ = cancel.cancelled() => {
                    // Drop the cancelled session so next run gets a clean socket
                    drop(client);
                    self.session_clients.write().await.remove(session_id);
                    return Err(PaneError::QueryCancelled);
                }
            }?;

            results.push(QueryResultSet {
                elapsed_ms: stmt_start.elapsed().as_millis() as u64,
                statement_sql: stmt_sql,
                ..outcome
            });
        }

        Ok(results)
    }

    async fn list_completion_schema(&self, database: Option<&str>) -> PaneResult<CompletionSchema> {
        let client_arc = self.client_for_db(database).await?;
        let mut client = client_arc.lock().await;

        let rows = client
            .simple_query(
                "SELECT TOP 5000 TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME
                 FROM INFORMATION_SCHEMA.COLUMNS
                 ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION",
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .into_first_result()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut grouped: Vec<CompletionTable> = Vec::new();
        for row in rows {
            let Some(schema) = row.get::<&str, _>(0).map(str::to_string) else {
                continue;
            };
            let Some(table) = row.get::<&str, _>(1).map(str::to_string) else {
                continue;
            };
            let Some(col) = row.get::<&str, _>(2).map(str::to_string) else {
                continue;
            };
            if let Some(last) = grouped.last_mut() {
                if last.schema.as_deref() == Some(schema.as_str()) && last.name == table {
                    last.columns.push(col);
                    continue;
                }
            }
            grouped.push(CompletionTable {
                schema: Some(schema),
                name: table,
                columns: vec![col],
            });
        }

        Ok(CompletionSchema { tables: grouped })
    }
}

async fn execute_mssql_statement(
    client: &mut MssqlClient,
    stmt_sql: &str,
    max_rows: usize,
) -> PaneResult<QueryResultSet> {
    let mut stream = client
        .simple_query(stmt_sql)
        .await
        .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

    let mut columns = Vec::new();
    let mut rows = Vec::new();
    let mut truncated = false;

    while let Some(item) = stream
        .try_next()
        .await
        .map_err(|e| PaneError::QueryFailed(e.to_string()))?
    {
        match item {
            QueryItem::Metadata(meta) if columns.is_empty() => {
                columns = meta
                    .columns()
                    .iter()
                    .map(|c| ColumnMeta {
                        name: c.name().to_string(),
                        data_type: format!("{:?}", c.column_type()).to_ascii_lowercase(),
                        nullable: true,
                        is_primary_key: false,
                        is_auto_increment: false,
                        default_value: None,
                        comment: None,
                        foreign_key: None,
                    })
                    .collect();
            }
            QueryItem::Row(row) => {
                if rows.len() >= max_rows {
                    truncated = true;
                    continue;
                }
                rows.push(decode_mssql_row(&row));
            }
            _ => {}
        }
    }

    Ok(QueryResultSet {
        columns,
        total_rows: rows.len(),
        rows,
        truncated,
        affected_rows: None,
        elapsed_ms: 0,
        statement_sql: String::new(),
    })
}

fn decode_mssql_row(row: &Row) -> Vec<DbValue> {
    (0..row.len())
        .map(|idx| {
            // Try chrono temporal decoding first for date/time columns
            if let Ok(Some(dt)) = row.try_get::<DateTime<FixedOffset>, _>(idx) {
                return DbValue::DateTime(dt.to_rfc3339());
            }
            if let Ok(Some(dt)) = row.try_get::<NaiveDateTime, _>(idx) {
                return DbValue::DateTime(dt.format("%Y-%m-%d %H:%M:%S%.f").to_string());
            }
            if let Ok(Some(d)) = row.try_get::<NaiveDate, _>(idx) {
                return DbValue::Date(d.to_string());
            }
            if let Ok(Some(t)) = row.try_get::<NaiveTime, _>(idx) {
                return DbValue::Time(t.to_string());
            }

            match row.cells().nth(idx) {
                Some((_, ColumnData::U8(Some(v)))) => DbValue::Int(*v as i64),
                Some((_, ColumnData::I16(Some(v)))) => DbValue::Int(*v as i64),
                Some((_, ColumnData::I32(Some(v)))) => DbValue::Int(*v as i64),
                Some((_, ColumnData::I64(Some(v)))) => DbValue::Int(*v),
                Some((_, ColumnData::F32(Some(v)))) => DbValue::Float(*v as f64),
                Some((_, ColumnData::F64(Some(v)))) => DbValue::Float(*v),
                Some((_, ColumnData::Bit(Some(v)))) => DbValue::Bool(*v),
                Some((_, ColumnData::String(Some(s)))) => DbValue::Text(s.to_string()),
                Some((_, ColumnData::Guid(Some(u)))) => DbValue::Uuid(u.to_string()),
                Some((_, ColumnData::Binary(Some(b)))) => DbValue::Bytes(b.to_vec()),
                Some((_, ColumnData::Numeric(Some(n)))) => DbValue::Decimal(n.to_string()),
                Some((_, ColumnData::Xml(Some(x)))) => DbValue::Text(x.to_string()),
                Some((_, _)) => DbValue::Null,
                None => DbValue::Null,
            }
        })
        .collect()
}

fn synthesize_mssql_ddl(schema: &str, table: &str, columns: &[ColumnMeta]) -> String {
    let mut lines = Vec::new();
    for col in columns {
        let mut line = format!("  [{}] {}", col.name, col.data_type);
        if col.is_auto_increment {
            line.push_str(" IDENTITY(1,1)");
        }
        if !col.nullable {
            line.push_str(" NOT NULL");
        }
        if let Some(def) = &col.default_value {
            line.push_str(&format!(" DEFAULT {def}"));
        }
        lines.push(line);
    }
    let pks: Vec<String> = columns
        .iter()
        .filter(|c| c.is_primary_key)
        .map(|c| format!("[{}]", c.name))
        .collect();
    if !pks.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    format!("CREATE TABLE [{schema}].[{table}] (\n{}\n);", lines.join(",\n"))
}
