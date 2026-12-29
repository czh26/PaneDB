use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use mysql_async::consts::ColumnType;
use mysql_async::prelude::*;
use mysql_async::{Conn, OptsBuilder, Pool, Row, SslOpts, TxOpts, Value};
use panedb_core::{
    ColumnMeta, CompletionSchema, CompletionTable, ConnectionConfig, ConnectionSecrets,
    DatabaseDriver, DatabaseKind, DbValue, DriverCapabilities, ForeignKeyRef, IndexMeta,
    MutationApplyResult, PaneError, PaneResult, QueryResultSet, RelationalEngine, RowMutation,
    ServerInfo, SslMode, TablePageRequest, TablePageResponse, TableSchema, TreeNode, TreeNodeKind,
};
use panedb_sql::{build_mutation_preview, split_statements, ReadOnlyGuard, SqlDialectKind};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;

pub struct MySqlDriver {
    config: ConnectionConfig,
    pool: Pool,
    sessions: RwLock<HashMap<String, Arc<Mutex<MySqlSession>>>>,
}

struct MySqlSession {
    conn: Conn,
    connection_id: u64,
    active_db: Option<String>,
}

impl MySqlDriver {
    pub async fn connect(
        config: ConnectionConfig,
        secrets: ConnectionSecrets,
    ) -> PaneResult<Self> {
        let mut builder = OptsBuilder::default()
            .ip_or_hostname(config.host.clone())
            .tcp_port(config.port)
            .user(Some(config.username.clone()))
            .pass(secrets.password.clone())
            .db_name(config.database.clone().filter(|d| !d.trim().is_empty()));

        match config.ssl_mode {
            SslMode::Disable => {}
            SslMode::Prefer | SslMode::Require => {
                let ssl = SslOpts::default()
                    .with_danger_accept_invalid_certs(true)
                    .with_danger_skip_domain_validation(true);
                builder = builder.ssl_opts(ssl);
            }
            SslMode::VerifyCa => {
                let ssl = SslOpts::default().with_danger_skip_domain_validation(true);
                builder = builder.ssl_opts(ssl);
            }
            SslMode::VerifyFull => {
                builder = builder.ssl_opts(SslOpts::default());
            }
        }

        let pool = Pool::new(builder);
        // Verify connectivity eagerly with a 10s connect timeout
        let mut conn = tokio::time::timeout(std::time::Duration::from_secs(10), pool.get_conn())
            .await
            .map_err(|_| PaneError::ConnectionFailed("MySQL connection timed out after 10s".into()))?
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        conn.ping()
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        drop(conn);

        Ok(Self {
            config,
            pool,
            sessions: RwLock::new(HashMap::new()),
        })
    }

    async fn get_conn(&self, database: Option<&str>) -> PaneResult<Conn> {
        let mut conn = self
            .pool
            .get_conn()
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        if let Some(db) = database.filter(|d| !d.trim().is_empty()) {
            let quoted = SqlDialectKind::MySql.quote_ident(db);
            conn.query_drop(format!("USE {quoted}"))
                .await
                .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        }
        Ok(conn)
    }

    async fn get_or_create_session(
        &self,
        session_id: &str,
        database: Option<&str>,
    ) -> PaneResult<Arc<Mutex<MySqlSession>>> {
        {
            let guard = self.sessions.read().await;
            if let Some(sess) = guard.get(session_id) {
                return Ok(Arc::clone(sess));
            }
        }

        let mut conn = self.get_conn(database).await?;
        let conn_id: u64 = conn
            .query_first("SELECT CONNECTION_ID()")
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .unwrap_or(0);

        let session = Arc::new(Mutex::new(MySqlSession {
            conn,
            connection_id: conn_id,
            active_db: database.map(str::to_string),
        }));

        let mut guard = self.sessions.write().await;
        guard.insert(session_id.to_string(), Arc::clone(&session));
        Ok(session)
    }

    async fn kill_query(&self, connection_id: u64) {
        if connection_id == 0 {
            return;
        }
        if let Ok(mut admin) = self.pool.get_conn().await {
            let _ = admin
                .query_drop(format!("KILL QUERY {connection_id}"))
                .await;
        }
    }
}

#[async_trait]
impl DatabaseDriver for MySqlDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::MySql
    }

    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities {
            relational: true,
            document: false,
            key_value: false,
            transactions: true,
            cancel_query: true,
            schemas: false,
        }
    }

    async fn ping(&self) -> PaneResult<u64> {
        let start = Instant::now();
        let mut conn = self.get_conn(None).await?;
        conn.ping()
            .await
            .map_err(|e| PaneError::ConnectionFailed(e.to_string()))?;
        Ok(start.elapsed().as_millis() as u64)
    }

    async fn server_info(&self) -> PaneResult<ServerInfo> {
        let start = Instant::now();
        let mut conn = self.get_conn(None).await?;
        let row: Option<(String, i64)> = conn
            .query_first("SELECT VERSION(), @@read_only")
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        let (version, ro) = row.unwrap_or_else(|| ("MySQL".into(), 0));
        Ok(ServerInfo {
            version,
            kind: DatabaseKind::MySql,
            latency_ms: start.elapsed().as_millis() as u64,
            read_only_server: ro != 0,
        })
    }

    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>> {
        let mut conn = self.get_conn(None).await?;
        match parent_path {
            [] => {
                let dbs: Vec<String> = conn
                    .query("SHOW DATABASES")
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                Ok(dbs
                    .into_iter()
                    .map(|db| TreeNode {
                        id: format!("db:{db}"),
                        label: db.clone(),
                        kind: TreeNodeKind::Database,
                        path: vec![db],
                        has_children: true,
                        meta: None,
                    })
                    .collect())
            }
            [db] => Ok(vec![
                TreeNode {
                    id: format!("folder:{db}:tables"),
                    label: "Tables".into(),
                    kind: TreeNodeKind::Folder,
                    path: vec![db.clone(), "tables".into()],
                    has_children: true,
                    meta: None,
                },
                TreeNode {
                    id: format!("folder:{db}:views"),
                    label: "Views".into(),
                    kind: TreeNodeKind::Folder,
                    path: vec![db.clone(), "views".into()],
                    has_children: true,
                    meta: None,
                },
                TreeNode {
                    id: format!("folder:{db}:procedures"),
                    label: "Routines".into(),
                    kind: TreeNodeKind::Folder,
                    path: vec![db.clone(), "procedures".into()],
                    has_children: true,
                    meta: None,
                },
            ]),
            [db, folder] => match folder.as_str() {
                "tables" => {
                    let rows: Vec<(String, Option<u64>)> = conn
                        .exec(
                            "SELECT TABLE_NAME, TABLE_ROWS
                             FROM information_schema.TABLES
                             WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'BASE TABLE'
                             ORDER BY TABLE_NAME",
                            (db,),
                        )
                        .await
                        .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                    Ok(rows
                        .into_iter()
                        .map(|(name, est)| TreeNode {
                            id: format!("table:{db}:{name}"),
                            label: name.clone(),
                            kind: TreeNodeKind::Table,
                            path: vec![db.clone(), "tables".into(), name],
                            has_children: false,
                            meta: est.filter(|n| *n > 0).map(|n| format!("~{n}")),
                        })
                        .collect())
                }
                "views" => {
                    let rows: Vec<String> = conn
                        .exec(
                            "SELECT TABLE_NAME
                             FROM information_schema.TABLES
                             WHERE TABLE_SCHEMA = ? AND TABLE_TYPE = 'VIEW'
                             ORDER BY TABLE_NAME",
                            (db,),
                        )
                        .await
                        .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                    Ok(rows
                        .into_iter()
                        .map(|name| TreeNode {
                            id: format!("view:{db}:{name}"),
                            label: name.clone(),
                            kind: TreeNodeKind::View,
                            path: vec![db.clone(), "views".into(), name],
                            has_children: false,
                            meta: None,
                        })
                        .collect())
                }
                "procedures" => {
                    let rows: Vec<(String, String)> = conn
                        .exec(
                            "SELECT ROUTINE_NAME, ROUTINE_TYPE
                             FROM information_schema.ROUTINES
                             WHERE ROUTINE_SCHEMA = ?
                             ORDER BY ROUTINE_NAME",
                            (db,),
                        )
                        .await
                        .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                    Ok(rows
                        .into_iter()
                        .map(|(name, rtype)| TreeNode {
                            id: format!("routine:{db}:{name}"),
                            label: name.clone(),
                            kind: if rtype.eq_ignore_ascii_case("FUNCTION") {
                                TreeNodeKind::Function
                            } else {
                                TreeNodeKind::Procedure
                            },
                            path: vec![db.clone(), "procedures".into(), name],
                            has_children: false,
                            meta: Some(rtype),
                        })
                        .collect())
                }
                _ => Ok(Vec::new()),
            },
            _ => Ok(Vec::new()),
        }
    }

    fn as_relational(&self) -> Option<&dyn RelationalEngine> {
        Some(self)
    }

    async fn close(&self) -> PaneResult<()> {
        self.sessions.write().await.clear();
        let _ = self.pool.clone().disconnect().await;
        Ok(())
    }
}

#[async_trait]
impl RelationalEngine for MySqlDriver {
    async fn describe_table(
        &self,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
    ) -> PaneResult<TableSchema> {
        let db_name = database
            .or(schema)
            .or(self.config.database.as_deref())
            .filter(|d| !d.trim().is_empty())
            .ok_or_else(|| PaneError::InvalidInput("Database name is required for MySQL".into()))?;

        let mut conn = self.get_conn(Some(db_name)).await?;

        let fk_rows: Vec<(String, String, Option<String>, String, String)> = conn
            .exec(
                "SELECT CONSTRAINT_NAME, COLUMN_NAME, REFERENCED_TABLE_SCHEMA,
                        REFERENCED_TABLE_NAME, REFERENCED_COLUMN_NAME
                 FROM information_schema.KEY_COLUMN_USAGE
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND REFERENCED_TABLE_NAME IS NOT NULL",
                (db_name, table),
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut fk_map: HashMap<String, ForeignKeyRef> = HashMap::new();
        for (cname, col, ref_schema, ref_table, ref_col) in fk_rows {
            fk_map.insert(
                col,
                ForeignKeyRef {
                    constraint_name: cname,
                    target_schema: ref_schema,
                    target_table: ref_table,
                    target_column: ref_col,
                },
            );
        }

        let col_rows: Vec<(String, String, String, Option<String>, String, String, String)> = conn
            .exec(
                "SELECT COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT,
                        COLUMN_KEY, EXTRA, COLUMN_COMMENT
                 FROM information_schema.COLUMNS
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
                 ORDER BY ORDINAL_POSITION",
                (db_name, table),
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let columns: Vec<ColumnMeta> = col_rows
            .into_iter()
            .map(|(name, ctype, nullable, def, ckey, extra, comment)| ColumnMeta {
                foreign_key: fk_map.get(&name).cloned(),
                is_primary_key: ckey.eq_ignore_ascii_case("PRI"),
                is_auto_increment: extra.to_ascii_lowercase().contains("auto_increment"),
                nullable: nullable.eq_ignore_ascii_case("YES"),
                default_value: def,
                comment: if comment.is_empty() { None } else { Some(comment) },
                name,
                data_type: ctype,
            })
            .collect();

        let stat_rows: Vec<(String, i64, String, String)> = conn
            .exec(
                "SELECT INDEX_NAME, NON_UNIQUE, COLUMN_NAME, INDEX_TYPE
                 FROM information_schema.STATISTICS
                 WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?
                 ORDER BY INDEX_NAME, SEQ_IN_INDEX",
                (db_name, table),
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut idx_order: Vec<String> = Vec::new();
        let mut idx_seen: HashSet<String> = HashSet::new();
        let mut idx_map: HashMap<String, IndexMeta> = HashMap::new();
        for (iname, non_unique, col, itype) in stat_rows {
            if idx_seen.insert(iname.clone()) {
                idx_order.push(iname.clone());
            }
            let entry = idx_map.entry(iname.clone()).or_insert_with(|| IndexMeta {
                is_primary: iname.eq_ignore_ascii_case("PRIMARY"),
                is_unique: non_unique == 0,
                index_type: Some(itype),
                name: iname,
                columns: Vec::new(),
            });
            entry.columns.push(col);
        }
        let indexes: Vec<IndexMeta> = idx_order
            .into_iter()
            .filter_map(|name| idx_map.remove(&name))
            .collect();

        let qualified = SqlDialectKind::MySql.qualify_table(Some(db_name), table);
        let ddl: Option<String> = conn
            .query_first::<Row, _>(format!("SHOW CREATE TABLE {qualified}"))
            .await
            .ok()
            .flatten()
            .and_then(|r| r.get_opt::<String, usize>(1))
            .and_then(Result::ok);

        let est_rows: Option<i64> = conn
            .exec_first(
                "SELECT TABLE_ROWS FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?",
                (db_name, table),
            )
            .await
            .ok()
            .flatten();

        Ok(TableSchema {
            database: Some(db_name.to_string()),
            schema: Some(db_name.to_string()),
            name: table.to_string(),
            columns,
            indexes,
            ddl,
            row_count_estimate: est_rows,
        })
    }

    async fn fetch_table_page(&self, req: &TablePageRequest) -> PaneResult<TablePageResponse> {
        let start = Instant::now();
        let db = req.database.as_deref().or(req.schema.as_deref());
        let schema_info = self.describe_table(db, db, &req.table).await?;
        let mut conn = self.get_conn(db).await?;

        let select_sql = SqlDialectKind::MySql.build_select_page_sql(
            db,
            &req.table,
            &req.filters,
            req.sort.as_ref(),
            req.limit,
            req.offset,
        );
        let count_sql = SqlDialectKind::MySql.build_count_sql(db, &req.table, &req.filters);

        let rows: Vec<Row> = conn
            .query(&select_sql)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let decoded: Vec<Vec<DbValue>> = rows.iter().map(decode_mysql_row).collect();
        let total_rows: Option<u64> = conn.query_first(&count_sql).await.ok().flatten();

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
        let db = database.or(schema);
        let preview = build_mutation_preview(SqlDialectKind::MySql, db, table, mutations)?;
        if preview.statements.is_empty() {
            return Ok(MutationApplyResult {
                statements_executed: 0,
                total_affected_rows: 0,
                elapsed_ms: 0,
            });
        }

        let start = Instant::now();
        let mut conn = self.get_conn(db).await?;
        let mut tx = conn
            .start_transaction(TxOpts::default())
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let mut total_affected = 0u64;
        for sql in &preview.statements {
            if let Err(e) = tx.query_drop(sql).await {
                let _ = tx.rollback().await;
                return Err(PaneError::QueryFailed(e.to_string()));
            }
            total_affected += tx.affected_rows();
        }

        tx.commit()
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
            ReadOnlyGuard::check(sql, SqlDialectKind::MySql)?;
        }

        let statements = split_statements(sql, SqlDialectKind::MySql);
        if statements.is_empty() {
            return Ok(Vec::new());
        }

        let session_arc = self.get_or_create_session(session_id, database).await?;
        let mut session = session_arc.lock().await;

        if let Some(db) = database.filter(|d| !d.trim().is_empty()) {
            if session.active_db.as_deref() != Some(db) {
                let quoted = SqlDialectKind::MySql.quote_ident(db);
                session
                    .conn
                    .query_drop(format!("USE {quoted}"))
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                session.active_db = Some(db.to_string());
            }
        }

        if effective_ro {
            let _ = session.conn.query_drop("SET SESSION TRANSACTION READ ONLY").await;
        }

        let conn_id = session.connection_id;
        let mut results = Vec::with_capacity(statements.len());

        for stmt_sql in statements {
            if cancel.is_cancelled() {
                return Err(PaneError::QueryCancelled);
            }
            let stmt_start = Instant::now();
            let exec_fut = execute_mysql_statement(&mut session.conn, &stmt_sql, max_rows);

            let outcome = tokio::select! {
                res = exec_fut => res,
                _ = cancel.cancelled() => {
                    self.kill_query(conn_id).await;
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
        let mut conn = self.get_conn(database).await?;
        let rows: Vec<(String, String, String)> = if let Some(db) =
            database.or(self.config.database.as_deref()).filter(|d| !d.is_empty())
        {
            conn.exec(
                "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME
                 FROM information_schema.COLUMNS
                 WHERE TABLE_SCHEMA = ?
                 ORDER BY TABLE_NAME, ORDINAL_POSITION
                 LIMIT 5000",
                (db,),
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
        } else {
            conn.query(
                "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME
                 FROM information_schema.COLUMNS
                 WHERE TABLE_SCHEMA NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys')
                 ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION
                 LIMIT 5000",
            )
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
        };

        let mut grouped: Vec<CompletionTable> = Vec::new();
        for (schema, table, col) in rows {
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

async fn execute_mysql_statement(
    conn: &mut Conn,
    stmt_sql: &str,
    max_rows: usize,
) -> PaneResult<QueryResultSet> {
    let mut query_result = conn
        .query_iter(stmt_sql)
        .await
        .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

    let cols_ref = query_result.columns_ref();
    if cols_ref.is_empty() {
        let affected = query_result.affected_rows();
        let _ = query_result.drop_result().await;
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

    let columns: Vec<ColumnMeta> = cols_ref
        .iter()
        .map(|c| ColumnMeta {
            name: c.name_str().into_owned(),
            data_type: format!("{:?}", c.column_type())
                .trim_start_matches("MYSQL_TYPE_")
                .to_ascii_lowercase(),
            nullable: true,
            is_primary_key: false,
            is_auto_increment: false,
            default_value: None,
            comment: None,
            foreign_key: None,
        })
        .collect();

    let mut rows = Vec::new();
    let mut truncated = false;
    while let Some(row) = query_result
        .next()
        .await
        .map_err(|e| PaneError::QueryFailed(e.to_string()))?
    {
        if rows.len() >= max_rows {
            truncated = true;
            continue;
        }
        rows.push(decode_mysql_row(&row));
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

fn decode_mysql_row(row: &Row) -> Vec<DbValue> {
    let cols = row.columns_ref();
    (0..row.len())
        .map(|idx| {
            let val = row.as_ref(idx).unwrap_or(&Value::NULL);
            let col_type = cols.get(idx).map(|c| c.column_type());
            let is_binary_charset = cols.get(idx).map(|c| c.character_set() == 63).unwrap_or(false);
            decode_mysql_value(val, col_type, is_binary_charset)
        })
        .collect()
}

fn decode_mysql_value(
    val: &Value,
    col_type: Option<ColumnType>,
    is_binary_charset: bool,
) -> DbValue {
    match val {
        Value::NULL => DbValue::Null,
        Value::Int(i) => DbValue::Int(*i),
        Value::UInt(u) => DbValue::UInt(*u),
        Value::Float(f) => DbValue::Float(*f as f64),
        Value::Double(d) => DbValue::Float(*d),
        Value::Date(y, m, d, h, min, s, us) => {
            if matches!(col_type, Some(ColumnType::MYSQL_TYPE_DATE)) {
                DbValue::Date(format!("{y:04}-{m:02}-{d:02}"))
            } else if *us > 0 {
                DbValue::DateTime(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}.{us:06}"))
            } else {
                DbValue::DateTime(format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}:{s:02}"))
            }
        }
        Value::Time(neg, days, h, m, s, us) => {
            let total_hours = (*days as u64) * 24 + (*h as u64);
            let sign = if *neg { "-" } else { "" };
            if *us > 0 {
                DbValue::Time(format!("{sign}{total_hours:02}:{m:02}:{s:02}.{us:06}"))
            } else {
                DbValue::Time(format!("{sign}{total_hours:02}:{m:02}:{s:02}"))
            }
        }
        Value::Bytes(bytes) => match col_type {
            Some(ColumnType::MYSQL_TYPE_DECIMAL | ColumnType::MYSQL_TYPE_NEWDECIMAL) => {
                DbValue::Decimal(String::from_utf8_lossy(bytes).into_owned())
            }
            Some(ColumnType::MYSQL_TYPE_JSON) => {
                DbValue::Json(String::from_utf8_lossy(bytes).into_owned())
            }
            Some(
                ColumnType::MYSQL_TYPE_TINY_BLOB
                | ColumnType::MYSQL_TYPE_MEDIUM_BLOB
                | ColumnType::MYSQL_TYPE_LONG_BLOB
                | ColumnType::MYSQL_TYPE_BLOB,
            ) if is_binary_charset => DbValue::Bytes(bytes.clone()),
            Some(ColumnType::MYSQL_TYPE_BIT) => {
                if bytes.len() == 1 && (bytes[0] == 0 || bytes[0] == 1) {
                    DbValue::Bool(bytes[0] == 1)
                } else {
                    DbValue::Bytes(bytes.clone())
                }
            }
            _ => match std::str::from_utf8(bytes) {
                Ok(s) => DbValue::Text(s.to_string()),
                Err(_) => DbValue::Bytes(bytes.clone()),
            },
        },
    }
}
