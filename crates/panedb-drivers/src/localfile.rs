use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use async_trait::async_trait;
use datafusion::arrow::array::{
    Array, BinaryArray, BooleanArray, Float32Array, Float64Array, Int16Array, Int32Array,
    Int64Array, Int8Array, LargeBinaryArray, UInt16Array, UInt32Array, UInt64Array, UInt8Array,
};
use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::display::array_value_to_string;
use datafusion::prelude::{CsvReadOptions, JsonReadOptions, ParquetReadOptions, SessionContext};
use panedb_core::{
    ColumnMeta, CompletionSchema, CompletionTable, DatabaseDriver, DatabaseKind, DbValue,
    DriverCapabilities, MountedFileInfo, MutationApplyResult, PaneError, PaneResult,
    QueryResultSet, RelationalEngine, RowMutation, ServerInfo, TablePageRequest, TablePageResponse,
    TableSchema, TreeNode, TreeNodeKind,
};
use panedb_sql::{split_statements, ReadOnlyGuard, SqlDialectKind};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

/// Zero-dependency pure-Rust SQL engine over local CSV, TSV, JSON/NDJSON, and Parquet files
/// powered by Apache Arrow DataFusion.
pub struct LocalFileDriver {
    ctx: SessionContext,
    mounted: RwLock<HashMap<String, MountedFileRecord>>,
}

struct MountedFileRecord {
    info: MountedFileInfo,
    temp_ndjson: Option<PathBuf>,
}

impl Default for LocalFileDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalFileDriver {
    pub fn new() -> Self {
        Self {
            ctx: SessionContext::new(),
            mounted: RwLock::new(HashMap::new()),
        }
    }

    pub async fn mount_file(&self, file_path: &str) -> PaneResult<MountedFileInfo> {
        let path = Path::new(file_path);
        if !path.exists() {
            return Err(PaneError::NotFound(format!("File not found: {file_path}")));
        }
        let metadata = std::fs::metadata(path)
            .map_err(|e| PaneError::InvalidInput(format!("Read file metadata failed: {e}")))?;

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let base_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("local_table");
        let table_name = sanitize_table_name(base_name);

        let mut temp_ndjson: Option<PathBuf> = None;
        let format_label = match ext.as_str() {
            "csv" => {
                let opts = CsvReadOptions::new().has_header(true);
                self.ctx
                    .register_csv(&table_name, file_path, opts)
                    .await
                    .map_err(|e| PaneError::QueryFailed(format!("Register CSV failed: {e}")))?;
                "csv"
            }
            "tsv" => {
                let opts = CsvReadOptions::new()
                    .has_header(true)
                    .delimiter(b'\t')
                    .file_extension(".tsv");
                self.ctx
                    .register_csv(&table_name, file_path, opts)
                    .await
                    .map_err(|e| PaneError::QueryFailed(format!("Register TSV failed: {e}")))?;
                "tsv"
            }
            "parquet" | "pq" => {
                let ext_dot = format!(".{ext}");
                let opts = ParquetReadOptions::default().file_extension(&ext_dot);
                self.ctx
                    .register_parquet(&table_name, file_path, opts)
                    .await
                    .map_err(|e| PaneError::QueryFailed(format!("Register Parquet failed: {e}")))?;
                "parquet"
            }
            "json" | "ndjson" | "jsonl" => {
                let (target_path, effective_ext) = if ext == "json" && is_json_array_file(path)? {
                    let converted = convert_json_array_to_temp_ndjson(path)?;
                    temp_ndjson = Some(converted.clone());
                    (converted.to_string_lossy().into_owned(), ".json".to_string())
                } else {
                    (file_path.to_string(), format!(".{ext}"))
                };
                let opts = JsonReadOptions::default().file_extension(&effective_ext);
                self.ctx
                    .register_json(&table_name, &target_path, opts)
                    .await
                    .map_err(|e| PaneError::QueryFailed(format!("Register JSON failed: {e}")))?;
                if ext == "json" { "json" } else { "ndjson" }
            }
            other => {
                return Err(PaneError::UnsupportedOperation(format!(
                    "Unsupported local file extension '.{other}' (supported: csv, tsv, json, ndjson, jsonl, parquet)"
                )));
            }
        };

        let df = self
            .ctx
            .table(&table_name)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
        let columns: Vec<ColumnMeta> = df
            .schema()
            .fields()
            .iter()
            .map(|f| ColumnMeta {
                name: f.name().clone(),
                data_type: format!("{:?}", f.data_type()),
                nullable: f.is_nullable(),
                is_primary_key: false,
                is_auto_increment: false,
                default_value: None,
                comment: None,
                foreign_key: None,
            })
            .collect();

        let info = MountedFileInfo {
            table_name: table_name.clone(),
            file_path: file_path.to_string(),
            format: format_label.to_string(),
            file_size_bytes: metadata.len(),
            columns,
        };

        self.mounted.write().await.insert(
            table_name,
            MountedFileRecord {
                info: info.clone(),
                temp_ndjson,
            },
        );
        Ok(info)
    }

    pub async fn unmount_file(&self, table_name: &str) -> PaneResult<()> {
        let _ = self.ctx.deregister_table(table_name);
        if let Some(rec) = self.mounted.write().await.remove(table_name) {
            if let Some(tmp) = rec.temp_ndjson {
                let _ = std::fs::remove_file(tmp);
            }
        }
        Ok(())
    }

    pub async fn list_mounted(&self) -> Vec<MountedFileInfo> {
        let guard = self.mounted.read().await;
        let mut items: Vec<MountedFileInfo> = guard.values().map(|r| r.info.clone()).collect();
        items.sort_by(|a, b| a.table_name.cmp(&b.table_name));
        items
    }
}

impl Drop for LocalFileDriver {
    fn drop(&mut self) {
        if let Ok(guard) = self.mounted.try_read() {
            for rec in guard.values() {
                if let Some(tmp) = &rec.temp_ndjson {
                    let _ = std::fs::remove_file(tmp);
                }
            }
        }
    }
}

#[async_trait]
impl DatabaseDriver for LocalFileDriver {
    fn kind(&self) -> DatabaseKind {
        DatabaseKind::LocalFile
    }

    fn capabilities(&self) -> DriverCapabilities {
        DriverCapabilities {
            relational: true,
            document: false,
            key_value: false,
            transactions: false,
            cancel_query: true,
            schemas: false,
        }
    }

    async fn ping(&self) -> PaneResult<u64> {
        Ok(0)
    }

    async fn server_info(&self) -> PaneResult<ServerInfo> {
        Ok(ServerInfo {
            version: "Apache DataFusion (Local Files)".into(),
            kind: DatabaseKind::LocalFile,
            latency_ms: 0,
            read_only_server: true,
        })
    }

    async fn list_nodes(&self, parent_path: &[String]) -> PaneResult<Vec<TreeNode>> {
        if !parent_path.is_empty() {
            return Ok(Vec::new());
        }
        let items = self.list_mounted().await;
        Ok(items
            .into_iter()
            .map(|f| TreeNode {
                id: format!("localfile:{}", f.table_name),
                label: f.table_name.clone(),
                kind: TreeNodeKind::Table,
                path: vec!["local".into(), f.table_name],
                has_children: false,
                meta: Some(format!("{} · {} KB", f.format, (f.file_size_bytes / 1024).max(1))),
            })
            .collect())
    }

    fn as_relational(&self) -> Option<&dyn RelationalEngine> {
        Some(self)
    }

    async fn close(&self) -> PaneResult<()> {
        let keys: Vec<String> = self.mounted.read().await.keys().cloned().collect();
        for k in keys {
            let _ = self.unmount_file(&k).await;
        }
        Ok(())
    }
}

#[async_trait]
impl RelationalEngine for LocalFileDriver {
    async fn describe_table(
        &self,
        _database: Option<&str>,
        _schema: Option<&str>,
        table: &str,
    ) -> PaneResult<TableSchema> {
        let guard = self.mounted.read().await;
        let rec = guard
            .get(table)
            .ok_or_else(|| PaneError::NotFound(format!("Mounted file table '{table}' not found")))?;

        let cols = rec.info.columns.clone();
        let ddl = format!(
            "-- Mounted {} file: {}\nCREATE EXTERNAL TABLE \"{}\" (\n{}\n);",
            rec.info.format.to_uppercase(),
            rec.info.file_path,
            table,
            cols.iter()
                .map(|c| format!("  \"{}\" {}", c.name, c.data_type))
                .collect::<Vec<_>>()
                .join(",\n")
        );

        Ok(TableSchema {
            database: Some("local".into()),
            schema: None,
            name: table.to_string(),
            columns: cols,
            indexes: Vec::new(),
            ddl: Some(ddl),
            row_count_estimate: None,
        })
    }

    async fn fetch_table_page(&self, req: &TablePageRequest) -> PaneResult<TablePageResponse> {
        let start = Instant::now();
        let schema_info = self.describe_table(None, None, &req.table).await?;
        let select_sql = SqlDialectKind::Postgres.build_select_page_sql(
            None,
            &req.table,
            &req.filters,
            req.sort.as_ref(),
            req.limit,
            req.offset,
        );
        let count_sql = SqlDialectKind::Postgres.build_count_sql(None, &req.table, &req.filters);

        let batches = self
            .ctx
            .sql(&select_sql)
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?
            .collect()
            .await
            .map_err(|e| PaneError::QueryFailed(e.to_string()))?;

        let (_, rows, _) = decode_batches(&batches, req.limit as usize);

        let total_rows = match self.ctx.sql(&count_sql).await {
            Ok(df) => df
                .collect()
                .await
                .ok()
                .and_then(|b| decode_batches(&b, 1).1.into_iter().next())
                .and_then(|r| r.into_iter().next())
                .and_then(|v| v.to_display_string().parse::<u64>().ok()),
            Err(_) => None,
        };

        Ok(TablePageResponse {
            schema: schema_info,
            rows,
            total_rows,
            elapsed_ms: start.elapsed().as_millis() as u64,
            generated_sql: select_sql,
        })
    }

    async fn apply_mutations(
        &self,
        _database: Option<&str>,
        _schema: Option<&str>,
        _table: &str,
        _mutations: &[RowMutation],
        _read_only: bool,
    ) -> PaneResult<MutationApplyResult> {
        Err(PaneError::ReadOnlyViolation(
            "Mounted local files are strictly read-only".into(),
        ))
    }

    async fn execute_sql(
        &self,
        _session_id: &str,
        _database: Option<&str>,
        sql: &str,
        _read_only: bool,
        max_rows: usize,
        cancel: CancellationToken,
    ) -> PaneResult<Vec<QueryResultSet>> {
        ReadOnlyGuard::check(sql, SqlDialectKind::Postgres)?;
        let stmts = split_statements(sql, SqlDialectKind::Postgres);
        let mut out = Vec::with_capacity(stmts.len());

        for stmt in stmts {
            if cancel.is_cancelled() {
                return Err(PaneError::QueryCancelled);
            }
            let start = Instant::now();
            let exec_fut = async {
                let df = self
                    .ctx
                    .sql(&stmt)
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))?;
                df.collect()
                    .await
                    .map_err(|e| PaneError::QueryFailed(e.to_string()))
            };

            let batches = tokio::select! {
                res = exec_fut => res?,
                _ = cancel.cancelled() => return Err(PaneError::QueryCancelled),
            };

            let (columns, rows, truncated) = decode_batches(&batches, max_rows);
            out.push(QueryResultSet {
                columns,
                total_rows: rows.len(),
                rows,
                truncated,
                affected_rows: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
                statement_sql: stmt,
            });
        }
        Ok(out)
    }

    async fn list_completion_schema(&self, _database: Option<&str>) -> PaneResult<CompletionSchema> {
        let mounted = self.list_mounted().await;
        Ok(CompletionSchema {
            tables: mounted
                .into_iter()
                .map(|m| CompletionTable {
                    schema: None,
                    name: m.table_name,
                    columns: m.columns.into_iter().map(|c| c.name).collect(),
                })
                .collect(),
        })
    }
}

fn decode_batches(batches: &[RecordBatch], max_rows: usize) -> (Vec<ColumnMeta>, Vec<Vec<DbValue>>, bool) {
    let Some(first) = batches.first() else {
        return (Vec::new(), Vec::new(), false);
    };
    let schema = first.schema();
    let columns: Vec<ColumnMeta> = schema
        .fields()
        .iter()
        .map(|f| ColumnMeta {
            name: f.name().clone(),
            data_type: format!("{:?}", f.data_type()),
            nullable: f.is_nullable(),
            is_primary_key: false,
            is_auto_increment: false,
            default_value: None,
            comment: None,
            foreign_key: None,
        })
        .collect();

    let mut rows = Vec::new();
    let mut truncated = false;

    for batch in batches {
        for r in 0..batch.num_rows() {
            if rows.len() >= max_rows {
                truncated = true;
                break;
            }
            let mut row = Vec::with_capacity(batch.num_columns());
            for c in 0..batch.num_columns() {
                row.push(arrow_cell_to_db_value(batch.column(c).as_ref(), r));
            }
            rows.push(row);
        }
        if truncated {
            break;
        }
    }

    (columns, rows, truncated)
}

fn arrow_cell_to_db_value(array: &dyn Array, row: usize) -> DbValue {
    if array.is_null(row) {
        return DbValue::Null;
    }
    match array.data_type() {
        DataType::Boolean => array
            .as_any()
            .downcast_ref::<BooleanArray>()
            .map(|a| DbValue::Bool(a.value(row)))
            .unwrap_or(DbValue::Null),
        DataType::Int8 => array
            .as_any()
            .downcast_ref::<Int8Array>()
            .map(|a| DbValue::Int(a.value(row) as i64))
            .unwrap_or(DbValue::Null),
        DataType::Int16 => array
            .as_any()
            .downcast_ref::<Int16Array>()
            .map(|a| DbValue::Int(a.value(row) as i64))
            .unwrap_or(DbValue::Null),
        DataType::Int32 => array
            .as_any()
            .downcast_ref::<Int32Array>()
            .map(|a| DbValue::Int(a.value(row) as i64))
            .unwrap_or(DbValue::Null),
        DataType::Int64 => array
            .as_any()
            .downcast_ref::<Int64Array>()
            .map(|a| DbValue::Int(a.value(row)))
            .unwrap_or(DbValue::Null),
        DataType::UInt8 => array
            .as_any()
            .downcast_ref::<UInt8Array>()
            .map(|a| DbValue::UInt(a.value(row) as u64))
            .unwrap_or(DbValue::Null),
        DataType::UInt16 => array
            .as_any()
            .downcast_ref::<UInt16Array>()
            .map(|a| DbValue::UInt(a.value(row) as u64))
            .unwrap_or(DbValue::Null),
        DataType::UInt32 => array
            .as_any()
            .downcast_ref::<UInt32Array>()
            .map(|a| DbValue::UInt(a.value(row) as u64))
            .unwrap_or(DbValue::Null),
        DataType::UInt64 => array
            .as_any()
            .downcast_ref::<UInt64Array>()
            .map(|a| DbValue::UInt(a.value(row)))
            .unwrap_or(DbValue::Null),
        DataType::Float32 => array
            .as_any()
            .downcast_ref::<Float32Array>()
            .map(|a| DbValue::Float(a.value(row) as f64))
            .unwrap_or(DbValue::Null),
        DataType::Float64 => array
            .as_any()
            .downcast_ref::<Float64Array>()
            .map(|a| DbValue::Float(a.value(row)))
            .unwrap_or(DbValue::Null),
        DataType::Binary => array
            .as_any()
            .downcast_ref::<BinaryArray>()
            .map(|a| DbValue::Bytes(a.value(row).to_vec()))
            .unwrap_or(DbValue::Null),
        DataType::LargeBinary => array
            .as_any()
            .downcast_ref::<LargeBinaryArray>()
            .map(|a| DbValue::Bytes(a.value(row).to_vec()))
            .unwrap_or(DbValue::Null),
        DataType::Decimal128(_, _) | DataType::Decimal256(_, _) => {
            DbValue::Decimal(array_value_to_string(array, row).unwrap_or_default())
        }
        _ => DbValue::Text(array_value_to_string(array, row).unwrap_or_default()),
    }
}

fn sanitize_table_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() || out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        format!("t_{out}")
    } else {
        out
    }
}

fn is_json_array_file(path: &Path) -> PaneResult<bool> {
    let file = File::open(path).map_err(|e| PaneError::InvalidInput(e.to_string()))?;
    let mut reader = BufReader::new(file);
    let mut line = String::new();
    while reader
        .read_line(&mut line)
        .map_err(|e| PaneError::InvalidInput(e.to_string()))?
        > 0
    {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.starts_with('['));
        }
        line.clear();
    }
    Ok(false)
}

fn convert_json_array_to_temp_ndjson(path: &Path) -> PaneResult<PathBuf> {
    let file = File::open(path).map_err(|e| PaneError::InvalidInput(e.to_string()))?;
    let val: serde_json::Value = serde_json::from_reader(BufReader::new(file))
        .map_err(|e| PaneError::InvalidInput(format!("Invalid JSON array file: {e}")))?;
    let arr = val
        .as_array()
        .ok_or_else(|| PaneError::InvalidInput("Expected top-level JSON array".into()))?;

    let tmp_path = std::env::temp_dir().join(format!(
        "panedb_local_{}.json",
        uuid::Uuid::new_v4().simple()
    ));
    let out_file = File::create(&tmp_path).map_err(|e| PaneError::StorageError(e.to_string()))?;
    let mut writer = BufWriter::new(out_file);
    for item in arr {
        serde_json::to_writer(&mut writer, item)
            .map_err(|e| PaneError::StorageError(e.to_string()))?;
        writeln!(writer).map_err(|e| PaneError::StorageError(e.to_string()))?;
    }
    writer
        .flush()
        .map_err(|e| PaneError::StorageError(e.to_string()))?;
    Ok(tmp_path)
}
