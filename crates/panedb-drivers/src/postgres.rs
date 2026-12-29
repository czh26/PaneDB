use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use panedb_core::{
    ColumnMeta, CompletionSchema, CompletionTable, ConnectionConfig, ConnectionSecrets,
    DatabaseDriver, DatabaseKind, DbValue, DriverCapabilities, ForeignKeyRef, IndexMeta,
    MutationApplyResult, PaneError, PaneResult, QueryResultSet, RelationalEngine, RowMutation,
    ServerInfo, SslMode, TablePageRequest, TablePageResponse, TableSchema, TreeNode, TreeNodeKind,
};
use panedb_sql::{build_mutation_preview, split_statements, ReadOnlyGuard, SqlDialectKind};
use panedb_tunnel::build_tls_config;
use tokio::sync::RwLock;
use tokio_postgres::types::{FromSql, Type};
use tokio_postgres::{Client, Config, NoTls};
use tokio_postgres_rustls::MakeRustlsConnect;
use tokio_util::sync::CancellationToken;

pub struct PostgresDriver {
    config: ConnectionConfig,
    secrets: ConnectionSecrets,
    default_db: String,
    db_clients: RwLock<HashMap<String, Arc<Client>>>,
    session_clients: RwLock<HashMap<String, (String, Arc<Client>)>>,
}

impl PostgresDriver {
    pub async fn connect(
        config: ConnectionConfig,
        secrets: ConnectionSecrets,
    ) -> PaneResult<Self> {
        let default_db = config
            .database
            .clone()
            .filter(|d| !d.trim().is_empty())
            .unwrap_or_else(|| "postgres".to_string());

        let client = Self::open_client(&config, &secrets, &default_db).await?;
        let mut map = HashMap::new();
        map.insert(default_db.clone(), client);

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
    ) -> PaneResult<Arc<Client>> {
        let mut pg_cfg = Config::new();
        pg_cfg
            .host(&config.host)
            .port(config.port)
            .user(&config.username)
            .dbname(database)
            .application_name("PaneDB")
            .connect_timeout(std::time::Duration::from_secs(10));

        if let Some(pwd) = secrets.password.as_deref() {
            pg_cfg.password(pwd);
        }

        match config.ssl_mode {
            SslMode::Disable => connect_no_tls(&pg_cfg).await,
            SslMode::Prefer => match connect_rustls(&pg_cfg, SslMode::Prefer).await {
                Ok(client) => Ok(client),
                Err(_) => connect_no_tls(&pg_cfg).await,
            },
            mode => connect_rustls(&pg_cfg, mode).await,
        }
    }

    async fn client_for_db(&self, database: Option<&str>) -> PaneResult<Arc<Client>> {
        let db = database
            .filter(|d| !d.trim().is_empty())
            .unwrap_or(&self.default_db);

        {
            let guard = self.db_clients.read().await;
            if let Some(client) = guard.get(db) {
                if !client.is_closed() {
                    return Ok(Arc::clone(client));
                }
            }
        }

        let client = Self::open_client(&self.config, &self.secrets, db).await?;
        let mut guard = self.db_clients.write().await;
        guard.insert(db.to_string(), Arc::clone(&client));
        Ok(client)
    }

    async fn client_for_session(
        &self,
        session_id: &str,
        database: Option<&str>,
    ) -> PaneResult<Arc<Client>> {
        let db = database
            .filter(|d| !d.trim().is_empty())
            .unwrap_or(&self.default_db)
            .to_string();

        {
            let guard = self.session_clients.read().await;
            if let Some((cached_db, client)) = guard.get(session_id) {
                if cached_db == &db && !client.is_closed() {
                    return Ok(Arc::clone(client));
                }
            }
        }

        let client = Self::open_client(&self.config, &self.secrets, &db).await?;
        let mut guard = self.session_clients.write().await;
        guard.insert(session_id.to_string(), (db, Arc::clone(&client)));
        Ok(client)
    }

    async fn send_cancel(&self, cancel_token: tokio_postgres::CancelToken) {
        if self.config.ssl_mode == SslMode::Disable {
            let _ = cancel_token.cancel_query(NoTls).await;
            return;
        }
        if let Ok(Some(tls_cfg)) = build_tls_config(self.config.ssl_mode) {
            let tls = MakeRustlsConnect::new(tls_cfg);
            if cancel_token.cancel_query(tls).await.is_ok() {
                return;
            }
        }
        let _ = cancel_token.cancel_query(NoTls).await;
    }
}

async fn connect_no_tls(pg_cfg: &Config) -> PaneResult<Arc<Client>> {
    let (client, connection) = pg_cfg
        .connect(NoTls)
        .await
        .map_err(|e| PaneError::ConnectionFailed(format_pg_err(&e)))?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::warn!("PostgreSQL connection closed: {e}");
        }
    });
    Ok(Arc::new(client))
}

async fn connect_rustls(pg_cfg: &Config, mode: SslMode) -> PaneResult<Arc<Client>> {
    let tls_cfg = build_tls_config(mode)?
        .ok_or_else(|| PaneError::TlsError("TLS disabled unexpectedly".into()))?;
    let tls = MakeRustlsConnect::new(tls_cfg);
    let (client, connection) = pg_cfg
        .connect(tls)
        .await
        .map_err(|e| PaneError::ConnectionFailed(format_pg_err(&e)))?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            tracing::warn!("PostgreSQL TLS connection closed: {e}");
        }
    });
    Ok(Arc::new(client))
}

#[async_trait]
impl DatabaseDriver for PostgresDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::PostgreSql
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
        let client = self.client_for_db(None).await?;
        client
            .simple_query("SELECT 1")
            .await
            .map_err(|e| PaneError::ConnectionFailed(format_pg_err(&e)))?;
        Ok(start.elapsed().as_millis() as u64)
    }

    async fn server_info(&self) -> PaneResult<ServerInfo> {
        let start = Instant::now();
        let client = self.client_for_db(None).await?;
        let row = client
            .query_one(
                "SELECT version(), current_setting('transaction_read_only') = 'on'",
                &[],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

        let version: String = row.get(0);
        let read_only_server: bool = row.get(1);

        Ok(ServerInfo {
            version,
            kind: DatabaseKind::PostgreSql,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only_server,
        })
    }

    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>> {
        match parent_path {
            [] => {
                let client = self.client_for_db(None).await?;
                let rows = client
                    .query(
                        "SELECT datname, pg_size_pretty(pg_database_size(datname))
                         FROM pg_database
                         WHERE datistemplate = false
                         ORDER BY (datname = current_database()) DESC, datname",
                        &[],
                    )
                    .await
                    .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

                Ok(rows
                    .into_iter()
                    .map(|r| {
                        let name: String = r.get(0);
                        let size: Option<String> = r.get(1);
                        TreeNode {
                            id: format!("db:{name}"),
                            label: name.clone(),
                            kind: TreeNodeKind::Database,
                            path: vec![name],
                            has_children: true,
                            meta: size,
                        }
                    })
                    .collect())
            }
            [db] => {
                let client = self.client_for_db(Some(db)).await?;
                let rows = client
                    .query(
                        "SELECT schema_name
                         FROM information_schema.schemata
                         WHERE schema_name NOT LIKE 'pg_toast%'
                           AND schema_name NOT LIKE 'pg_temp%'
                         ORDER BY (schema_name = 'public') DESC,
                                  (schema_name IN ('pg_catalog', 'information_schema')) ASC,
                                  schema_name",
                        &[],
                    )
                    .await
                    .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

                Ok(rows
                    .into_iter()
                    .map(|r| {
                        let schema: String = r.get(0);
                        TreeNode {
                            id: format!("schema:{db}:{schema}"),
                            label: schema.clone(),
                            kind: TreeNodeKind::Schema,
                            path: vec![db.clone(), schema],
                            has_children: true,
                            meta: None,
                        }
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
                    id: format!("folder:{db}:{schema}:functions"),
                    label: "Functions".into(),
                    kind: TreeNodeKind::Folder,
                    path: vec![db.clone(), schema.clone(), "functions".into()],
                    has_children: true,
                    meta: None,
                },
            ]),
            [db, schema, folder] => {
                let client = self.client_for_db(Some(db)).await?;
                match folder.as_str() {
                    "tables" => {
                        let rows = client
                            .query(
                                "SELECT c.relname, GREATEST(c.reltuples::bigint, 0)
                                 FROM pg_class c
                                 JOIN pg_namespace n ON n.oid = c.relnamespace
                                 WHERE n.nspname = $1 AND c.relkind IN ('r', 'p')
                                 ORDER BY c.relname",
                                &[schema],
                            )
                            .await
                            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

                        Ok(rows
                            .into_iter()
                            .map(|r| {
                                let name: String = r.get(0);
                                let est: i64 = r.get(1);
                                TreeNode {
                                    id: format!("table:{db}:{schema}:{name}"),
                                    label: name.clone(),
                                    kind: TreeNodeKind::Table,
                                    path: vec![db.clone(), schema.clone(), "tables".into(), name],
                                    has_children: false,
                                    meta: if est > 0 {
                                        Some(format!("~{est}"))
                                    } else {
                                        None
                                    },
                                }
                            })
                            .collect())
                    }
                    "views" => {
                        let rows = client
                            .query(
                                "SELECT c.relname, c.relkind::text
                                 FROM pg_class c
                                 JOIN pg_namespace n ON n.oid = c.relnamespace
                                 WHERE n.nspname = $1 AND c.relkind IN ('v', 'm')
                                 ORDER BY c.relname",
                                &[schema],
                            )
                            .await
                            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

                        Ok(rows
                            .into_iter()
                            .map(|r| {
                                let name: String = r.get(0);
                                let relkind: String = r.get(1);
                                let kind = if relkind == "m" {
                                    TreeNodeKind::MaterializedView
                                } else {
                                    TreeNodeKind::View
                                };
                                TreeNode {
                                    id: format!("view:{db}:{schema}:{name}"),
                                    label: name.clone(),
                                    kind,
                                    path: vec![db.clone(), schema.clone(), "views".into(), name],
                                    has_children: false,
                                    meta: None,
                                }
                            })
                            .collect())
                    }
                    "functions" => {
                        let rows = client
                            .query(
                                "SELECT p.proname, pg_get_function_identity_arguments(p.oid)
                                 FROM pg_proc p
                                 JOIN pg_namespace n ON n.oid = p.pronamespace
                                 WHERE n.nspname = $1
                                 ORDER BY p.proname
                                 LIMIT 300",
                                &[schema],
                            )
                            .await
                            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

                        Ok(rows
                            .into_iter()
                            .map(|r| {
                                let name: String = r.get(0);
                                let args: String = r.get(1);
                                TreeNode {
                                    id: format!("fn:{db}:{schema}:{name}({args})"),
                                    label: name.clone(),
                                    kind: TreeNodeKind::Function,
                                    path: vec![
                                        db.clone(),
                                        schema.clone(),
                                        "functions".into(),
                                        name,
                                    ],
                                    has_children: false,
                                    meta: if args.is_empty() {
                                        Some("()".into())
                                    } else {
                                        Some(format!("({args})"))
                                    },
                                }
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
impl RelationalEngine for PostgresDriver {
    async fn describe_table(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
    ) -> PaneResult<TableSchema> {
        let client = self.client_for_db(database).await?;
        let schema_name = schema.unwrap_or("public");

        let pk_rows = client
            .query(
                "SELECT a.attname
                 FROM pg_index i
                 JOIN pg_class c ON c.oid = i.indrelid
                 JOIN pg_namespace n ON n.oid = c.relnamespace
                 JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY(i.indkey)
                 WHERE n.nspname = $1 AND c.relname = $2 AND i.indisprimary",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;
        let pk_set: std::collections::HashSet<String> =
            pk_rows.into_iter().map(|r| r.get::<_, String>(0)).collect();

        let fk_rows = client
            .query(
                "SELECT tc.constraint_name, kcu.column_name, ccu.table_schema, ccu.table_name, ccu.column_name
                 FROM information_schema.table_constraints tc
                 JOIN information_schema.key_column_usage kcu
                   ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema
                 JOIN information_schema.constraint_column_usage ccu
                   ON ccu.constraint_name = tc.constraint_name AND ccu.table_schema = tc.table_schema
                 WHERE tc.constraint_type = 'FOREIGN KEY'
                   AND tc.table_schema = $1 AND tc.table_name = $2",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;
        let mut fk_map: HashMap<String, ForeignKeyRef> = HashMap::new();
        for r in fk_rows {
            let col_name: String = r.get(1);
            fk_map.insert(
                col_name,
                ForeignKeyRef {
                    constraint_name: r.get(0),
                    target_schema: Some(r.get(2)),
                    target_table: r.get(3),
                    target_column: r.get(4),
                },
            );
        }

        let col_rows = client
            .query(
                "SELECT c.column_name,
                        format_type(a.atttypid, a.atttypmod) AS full_type,
                        (c.is_nullable = 'YES') AS is_nullable,
                        c.column_default,
                        (c.is_identity = 'YES' OR COALESCE(c.column_default, '') LIKE 'nextval(%') AS is_auto,
                        col_description(cls.oid, a.attnum) AS col_comment
                 FROM information_schema.columns c
                 JOIN pg_namespace ns ON ns.nspname = c.table_schema
                 JOIN pg_class cls ON cls.relnamespace = ns.oid AND cls.relname = c.table_name
                 JOIN pg_attribute a ON a.attrelid = cls.oid AND a.attname = c.column_name
                 WHERE c.table_schema = $1 AND c.table_name = $2
                 ORDER BY c.ordinal_position",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

        let columns: Vec<ColumnMeta> = col_rows
            .into_iter()
            .map(|r| {
                let name: String = r.get(0);
                ColumnMeta {
                    is_primary_key: pk_set.contains(&name),
                    foreign_key: fk_map.get(&name).cloned(),
                    name,
                    data_type: r.get(1),
                    nullable: r.get(2),
                    default_value: r.get(3),
                    is_auto_increment: r.get(4),
                    comment: r.get(5),
                }
            })
            .collect();

        let idx_rows = client
            .query(
                "SELECT i.relname,
                        ix.indisunique,
                        ix.indisprimary,
                        am.amname,
                        ARRAY(
                            SELECT a.attname
                            FROM unnest(ix.indkey) WITH ORDINALITY AS k(attnum, ord)
                            JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum
                            ORDER BY k.ord
                        ) AS cols
                 FROM pg_class t
                 JOIN pg_namespace n ON n.oid = t.relnamespace
                 JOIN pg_index ix ON t.oid = ix.indrelid
                 JOIN pg_class i ON i.oid = ix.indexrelid
                 JOIN pg_am am ON am.oid = i.relam
                 WHERE n.nspname = $1 AND t.relname = $2
                 ORDER BY ix.indisprimary DESC, i.relname",
                &[&schema_name, &table],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

        let indexes: Vec<IndexMeta> = idx_rows
            .into_iter()
            .map(|r| IndexMeta {
                name: r.get(0),
                is_unique: r.get(1),
                is_primary: r.get(2),
                index_type: Some(r.get(3)),
                columns: r.get(4),
            })
            .collect();

        let est_row = client
            .query_opt(
                "SELECT GREATEST(c.reltuples::bigint, 0)
                 FROM pg_class c
                 JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE n.nspname = $1 AND c.relname = $2",
                &[&schema_name, &table],
            )
            .await
            .ok()
            .flatten()
            .map(|r| r.get::<_, i64>(0));

        let ddl = synthesize_pg_ddl(schema_name, table, &columns, &indexes);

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
            row_count_estimate: est_row,
        })
    }

    async fn fetch_table_page(&self, req: &TablePageRequest) -> PaneResult<TablePageResponse> {
        let start = Instant::now();
        let schema_info = self
            .describe_table(req.database.as_deref(), req.schema.as_deref(), &req.table)
            .await?;
        let client = self.client_for_db(req.database.as_deref()).await?;

        let select_sql = SqlDialectKind::Postgres.build_select_page_sql(
            req.schema.as_deref(),
            &req.table,
            &req.filters,
            req.sort.as_ref(),
            req.limit,
            req.offset,
        );
        let count_sql = SqlDialectKind::Postgres.build_count_sql(
            req.schema.as_deref(),
            &req.table,
            &req.filters,
        );

        let rows = client
            .query(&select_sql, &[])
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

        let decoded_rows: Vec<Vec<DbValue>> = rows.iter().map(decode_pg_row).collect();

        let total_rows = client
            .query_one(&count_sql, &[])
            .await
            .ok()
            .and_then(|r| r.try_get::<_, i64>(0).ok())
            .map(|v| v.max(0) as u64);

        Ok(TablePageResponse {
            schema: schema_info,
            rows: decoded_rows,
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

        let preview =
            build_mutation_preview(SqlDialectKind::Postgres, schema, table, mutations)?;
        if preview.statements.is_empty() {
            return Ok(MutationApplyResult {
                statements_executed: 0,
                total_affected_rows: 0,
                elapsed_ms: 0,
            });
        }

        let start = Instant::now();
        let client = self.client_for_db(database).await?;
        client
            .batch_execute("BEGIN")
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

        let mut total_affected = 0u64;
        for sql in &preview.statements {
            match client.execute(sql, &[]).await {
                Ok(n) => total_affected += n,
                Err(e) => {
                    let _ = client.batch_execute("ROLLBACK").await;
                    return Err(PaneError::QueryFailed(format_pg_err(&e)));
                }
            }
        }

        client
            .batch_execute("COMMIT")
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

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
            ReadOnlyGuard::check(sql, SqlDialectKind::Postgres)?;
        }

        let statements = split_statements(sql, SqlDialectKind::Postgres);
        if statements.is_empty() {
            return Ok(Vec::new());
        }

        let client = self.client_for_session(session_id, database).await?;
        let cancel_token = client.cancel_token();

        if effective_ro {
            let _ = client.batch_execute("SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY").await;
        }

        let mut results = Vec::with_capacity(statements.len());
        for stmt_sql in statements {
            if cancel.is_cancelled() {
                return Err(PaneError::QueryCancelled);
            }
            let stmt_start = Instant::now();
            let exec_fut = execute_pg_statement(&client, &stmt_sql, max_rows);

            let outcome = tokio::select! {
                res = exec_fut => res,
                _ = cancel.cancelled() => {
                    self.send_cancel(cancel_token.clone()).await;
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
        let client = self.client_for_db(database).await?;
        let rows = client
            .query(
                "SELECT table_schema, table_name, column_name
                 FROM information_schema.columns
                 WHERE table_schema NOT IN ('pg_catalog', 'information_schema')
                 ORDER BY table_schema, table_name, ordinal_position
                 LIMIT 5000",
                &[],
            )
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

        let mut grouped: Vec<CompletionTable> = Vec::new();
        for row in rows {
            let schema: String = row.get(0);
            let table: String = row.get(1);
            let col: String = row.get(2);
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

async fn execute_pg_statement(
    client: &Client,
    stmt_sql: &str,
    max_rows: usize,
) -> PaneResult<QueryResultSet> {
    let prepared = match client.prepare(stmt_sql).await {
        Ok(s) => s,
        Err(_) => {
            // Fallback to simple_query for statements like BEGIN / COMMIT / SET / SHOW
            let messages = client
                .simple_query(stmt_sql)
                .await
                .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;
            return Ok(decode_simple_messages(messages, max_rows));
        }
    };

    if prepared.columns().is_empty() {
        let affected = client
            .execute(&prepared, &[])
            .await
            .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;
        return Ok(QueryResultSet {
            columns: Vec::new(),
            rows: Vec::new(),
            total_rows: 0,
            truncated: false,
            affected_rows: Some(affected),
            elapsed_ms: 0,
            statement_sql: String::new(),
        });
    }

    let columns: Vec<ColumnMeta> = prepared
        .columns()
        .iter()
        .map(|col| ColumnMeta {
            name: col.name().to_string(),
            data_type: col.type_().name().to_string(),
            nullable: true,
            is_primary_key: false,
            is_auto_increment: false,
            default_value: None,
            comment: None,
            foreign_key: None,
        })
        .collect();

    let rows = client
        .query(&prepared, &[])
        .await
        .map_err(|e| PaneError::QueryFailed(format_pg_err(&e)))?;

    let truncated = rows.len() > max_rows;
    let take_n = rows.len().min(max_rows);
    let decoded: Vec<Vec<DbValue>> = rows.iter().take(take_n).map(decode_pg_row).collect();

    Ok(QueryResultSet {
        columns,
        total_rows: decoded.len(),
        rows: decoded,
        truncated,
        affected_rows: None,
        elapsed_ms: 0,
        statement_sql: String::new(),
    })
}

fn decode_simple_messages(
    messages: Vec<tokio_postgres::SimpleQueryMessage>,
    max_rows: usize,
) -> QueryResultSet {
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    let mut affected = None;
    let mut truncated = false;

    for msg in messages {
        match msg {
            tokio_postgres::SimpleQueryMessage::RowDescription(desc) => {
                columns = desc
                    .iter()
                    .map(|c| ColumnMeta {
                        name: c.name().to_string(),
                        data_type: "text".into(),
                        nullable: true,
                        is_primary_key: false,
                        is_auto_increment: false,
                        default_value: None,
                        comment: None,
                        foreign_key: None,
                    })
                    .collect();
            }
            tokio_postgres::SimpleQueryMessage::Row(row) => {
                if columns.is_empty() {
                    columns = row
                        .columns()
                        .iter()
                        .map(|c| ColumnMeta {
                            name: c.name().to_string(),
                            data_type: "text".into(),
                            nullable: true,
                            is_primary_key: false,
                            is_auto_increment: false,
                            default_value: None,
                            comment: None,
                            foreign_key: None,
                        })
                        .collect();
                }
                if rows.len() >= max_rows {
                    truncated = true;
                    continue;
                }
                let vals = (0..row.len())
                    .map(|i| match row.get(i) {
                        Some(s) => DbValue::Text(s.to_string()),
                        None => DbValue::Null,
                    })
                    .collect();
                rows.push(vals);
            }
            tokio_postgres::SimpleQueryMessage::CommandComplete(n) => {
                affected = Some(n);
            }
            _ => {}
        }
    }

    QueryResultSet {
        columns,
        total_rows: rows.len(),
        rows,
        truncated,
        affected_rows: affected,
        elapsed_ms: 0,
        statement_sql: String::new(),
    }
}

fn decode_pg_row(row: &tokio_postgres::Row) -> Vec<DbValue> {
    (0..row.len())
        .map(|idx| match row.try_get::<_, Option<PgDynamicValue>>(idx) {
            Ok(Some(v)) => v.0,
            Ok(None) => DbValue::Null,
            Err(_) => DbValue::TypedRaw {
                type_name: row.columns()[idx].type_().name().to_string(),
                display: "<unreadable>".into(),
            },
        })
        .collect()
}

struct PgDynamicValue(DbValue);

impl<'a> FromSql<'a> for PgDynamicValue {
    fn from_sql(
        ty: &Type,
        raw: &'a [u8],
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        let val = match *ty {
            Type::BOOL => DbValue::Bool(bool::from_sql(ty, raw)?),
            Type::INT2 => DbValue::Int(i16::from_sql(ty, raw)? as i64),
            Type::INT4 => DbValue::Int(i32::from_sql(ty, raw)? as i64),
            Type::INT8 => DbValue::Int(i64::from_sql(ty, raw)?),
            Type::OID => DbValue::UInt(u32::from_sql(ty, raw)? as u64),
            Type::FLOAT4 => DbValue::Float(f32::from_sql(ty, raw)? as f64),
            Type::FLOAT8 => DbValue::Float(f64::from_sql(ty, raw)?),
            Type::NUMERIC => DbValue::Decimal(decode_pg_numeric(raw)?),
            Type::UUID => DbValue::Uuid(uuid::Uuid::from_sql(ty, raw)?.to_string()),
            Type::BYTEA => DbValue::Bytes(raw.to_vec()),
            Type::JSON => DbValue::Json(String::from_utf8_lossy(raw).into_owned()),
            Type::JSONB => {
                let slice = if raw.first() == Some(&1) { &raw[1..] } else { raw };
                DbValue::Json(String::from_utf8_lossy(slice).into_owned())
            }
            Type::DATE => DbValue::Date(NaiveDate::from_sql(ty, raw)?.to_string()),
            Type::TIME => DbValue::Time(NaiveTime::from_sql(ty, raw)?.to_string()),
            Type::TIMESTAMP => {
                DbValue::DateTime(NaiveDateTime::from_sql(ty, raw)?.format("%Y-%m-%d %H:%M:%S%.f").to_string())
            }
            Type::TIMESTAMPTZ => DbValue::DateTime(DateTime::<Utc>::from_sql(ty, raw)?.to_rfc3339()),
            Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::XML | Type::UNKNOWN => {
                DbValue::Text(String::from_utf8_lossy(raw).into_owned())
            }
            _ => match std::str::from_utf8(raw) {
                Ok(text) => DbValue::TypedRaw {
                    type_name: ty.name().to_string(),
                    display: text.to_string(),
                },
                Err(_) => DbValue::Bytes(raw.to_vec()),
            },
        };
        Ok(PgDynamicValue(val))
    }

    fn from_sql_null(
        _ty: &Type,
    ) -> Result<Self, Box<dyn std::error::Error + Sync + Send>> {
        Ok(PgDynamicValue(DbValue::Null))
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

/// Exact lossless decoder for PostgreSQL binary NUMERIC format (base-10000 digits).
fn decode_pg_numeric(raw: &[u8]) -> Result<String, Box<dyn std::error::Error + Sync + Send>> {
    if raw.len() < 8 {
        return Err("Invalid PG NUMERIC payload".into());
    }
    let ndigits = u16::from_be_bytes([raw[0], raw[1]]) as usize;
    let weight = i16::from_be_bytes([raw[2], raw[3]]) as i32;
    let sign = u16::from_be_bytes([raw[4], raw[5]]);
    let dscale = u16::from_be_bytes([raw[6], raw[7]]) as usize;

    match sign {
        0xC000 => return Ok("NaN".into()),
        0xD000 => return Ok("Infinity".into()),
        0xF000 => return Ok("-Infinity".into()),
        _ => {}
    }

    if raw.len() < 8 + ndigits * 2 {
        return Err("Truncated PG NUMERIC payload".into());
    }
    let mut digits = Vec::with_capacity(ndigits);
    for i in 0..ndigits {
        let base = 8 + i * 2;
        digits.push(u16::from_be_bytes([raw[base], raw[base + 1]]));
    }

    let mut out = String::new();
    if sign == 0x4000 {
        out.push('-');
    }

    if weight < 0 || digits.is_empty() {
        out.push('0');
    } else {
        for i in 0..=(weight as usize) {
            let d = digits.get(i).copied().unwrap_or(0);
            if i == 0 {
                out.push_str(&d.to_string());
            } else {
                out.push_str(&format!("{d:04}"));
            }
        }
    }

    if dscale > 0 {
        out.push('.');
        let mut frac = String::new();
        if weight < -1 {
            for _ in 0..((-weight - 1) as usize) {
                frac.push_str("0000");
            }
        }
        let start_idx = if weight < 0 { 0 } else { (weight + 1) as usize };
        for d in digits.iter().skip(start_idx) {
            frac.push_str(&format!("{d:04}"));
        }
        while frac.len() < dscale {
            frac.push('0');
        }
        frac.truncate(dscale);
        out.push_str(&frac);
    }

    Ok(out)
}

fn synthesize_pg_ddl(
    schema: &str,
    table: &str,
    columns: &[ColumnMeta],
    indexes: &[IndexMeta],
) -> String {
    let mut lines = Vec::new();
    for col in columns {
        let mut line = format!("  \"{}\" {}", col.name, col.data_type);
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
        .map(|c| format!("\"{}\"", c.name))
        .collect();
    if !pks.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }
    for col in columns {
        if let Some(fk) = &col.foreign_key {
            let target = match &fk.target_schema {
                Some(s) => format!("\"{s}\".\"{}\"", fk.target_table),
                None => format!("\"{}\"", fk.target_table),
            };
            lines.push(format!(
                "  CONSTRAINT \"{}\" FOREIGN KEY (\"{}\") REFERENCES {target}(\"{}\")",
                fk.constraint_name, col.name, fk.target_column
            ));
        }
    }

    let mut ddl = format!("CREATE TABLE \"{schema}\".\"{table}\" (\n{}\n);", lines.join(",\n"));
    for idx in indexes.iter().filter(|i| !i.is_primary) {
        let uniq = if idx.is_unique { "UNIQUE " } else { "" };
        let cols: Vec<String> = idx.columns.iter().map(|c| format!("\"{c}\"")).collect();
        ddl.push_str(&format!(
            "\nCREATE {uniq}INDEX \"{}\" ON \"{schema}\".\"{table}\" ({});",
            idx.name,
            cols.join(", ")
        ));
    }
    ddl
}

fn format_pg_err(err: &tokio_postgres::Error) -> String {
    if let Some(db) = err.as_db_error() {
        let mut msg = format!("[{}] {}", db.code().code(), db.message());
        if let Some(detail) = db.detail() {
            msg.push_str(&format!(" — {detail}"));
        }
        if let Some(hint) = db.hint() {
            msg.push_str(&format!(" (Hint: {hint})"));
        }
        msg
    } else {
        err.to_string()
    }
}
