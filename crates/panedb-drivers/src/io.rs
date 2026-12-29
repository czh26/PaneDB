use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::time::Instant;

use panedb_core::{
    ColumnMeta, DatabaseKind, DbValue, ExportFormat, ExportResult, ExportTableRequest,
    ImportFormat, ImportResult, ImportTableRequest, PaneError, PaneResult, RelationalEngine,
    RowMutation, TablePageRequest,
};
use panedb_sql::SqlDialectKind;

const EXPORT_CHUNK_SIZE: u64 = 1_000;

/// Streams rows page-by-page from any relational database to disk in CSV, JSON, NDJSON, or SQL INSERT format
/// without holding the entire table in memory.
pub async fn export_table_streaming(
    kind: DatabaseKind,
    rel: &dyn RelationalEngine,
    req: &ExportTableRequest,
) -> PaneResult<ExportResult> {
    let start = Instant::now();
    let dialect = SqlDialectKind::from_db_kind(kind).unwrap_or(SqlDialectKind::Postgres);
    let max_rows = req.max_rows.unwrap_or(u64::MAX);

    let file = File::create(&req.output_path)
        .map_err(|e| PaneError::StorageError(format!("Cannot create export file: {e}")))?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);

    let mut offset: u64 = 0;
    let mut rows_exported: u64 = 0;
    let mut wrote_header = false;
    let mut columns: Vec<ColumnMeta> = Vec::new();
    let mut csv_writer: Option<csv::Writer<Vec<u8>>> = None;

    if req.format == ExportFormat::Json {
        writer.write_all(b"[\n").map_err(map_io)?;
    }

    while rows_exported < max_rows {
        let remaining = max_rows - rows_exported;
        let limit = remaining.min(EXPORT_CHUNK_SIZE);
        let page = rel
            .fetch_table_page(&TablePageRequest {
                database: req.database.clone(),
                schema: req.schema.clone(),
                table: req.table.clone(),
                limit,
                offset,
                filters: req.filters.clone(),
                sort: req.sort.clone(),
            })
            .await?;

        if !wrote_header {
            columns = page.schema.columns.clone();
            if req.format == ExportFormat::Csv {
                let mut w = csv::Writer::from_writer(Vec::new());
                let headers: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
                w.write_record(&headers).map_err(map_csv)?;
                let buf = w.into_inner().map_err(|e| PaneError::StorageError(e.to_string()))?;
                writer.write_all(&buf).map_err(map_io)?;
                csv_writer = Some(csv::Writer::from_writer(Vec::new()));
            }
            wrote_header = true;
        }

        if page.rows.is_empty() {
            break;
        }

        for row in &page.rows {
            match req.format {
                ExportFormat::Csv => {
                    if let Some(w) = csv_writer.as_mut() {
                        let fields: Vec<String> = row
                            .iter()
                            .map(|v| {
                                if v.is_null() {
                                    String::new()
                                } else {
                                    v.to_display_string()
                                }
                            })
                            .collect();
                        w.write_record(&fields).map_err(map_csv)?;
                    }
                }
                ExportFormat::Json => {
                    if rows_exported > 0 {
                        writer.write_all(b",\n").map_err(map_io)?;
                    }
                    let obj = row_to_json_obj(&columns, row);
                    let line = serde_json::to_string(&obj).map_err(map_json)?;
                    writer.write_all(b"  ").map_err(map_io)?;
                    writer.write_all(line.as_bytes()).map_err(map_io)?;
                }
                ExportFormat::Ndjson => {
                    let obj = row_to_json_obj(&columns, row);
                    let line = serde_json::to_string(&obj).map_err(map_json)?;
                    writer.write_all(line.as_bytes()).map_err(map_io)?;
                    writer.write_all(b"\n").map_err(map_io)?;
                }
                ExportFormat::SqlInsert => {
                    let target = dialect.qualify_table(req.schema.as_deref(), &req.table);
                    let cols: Vec<String> =
                        columns.iter().map(|c| dialect.quote_ident(&c.name)).collect();
                    let vals: Vec<String> =
                        row.iter().map(|v| dialect.format_literal(v)).collect();
                    let stmt = format!(
                        "INSERT INTO {target} ({}) VALUES ({});\n",
                        cols.join(", "),
                        vals.join(", ")
                    );
                    writer.write_all(stmt.as_bytes()).map_err(map_io)?;
                }
            }
            rows_exported += 1;
        }

        if let Some(w) = csv_writer.take() {
            let chunk = w
                .into_inner()
                .map_err(|e| PaneError::StorageError(e.to_string()))?;
            writer.write_all(&chunk).map_err(map_io)?;
            csv_writer = Some(csv::Writer::from_writer(Vec::new()));
        }

        let fetched = page.rows.len() as u64;
        offset += fetched;
        if fetched < limit {
            break;
        }
    }

    if req.format == ExportFormat::Json {
        writer.write_all(b"\n]\n").map_err(map_io)?;
    }

    writer.flush().map_err(map_io)?;
    drop(writer);

    let bytes_written = std::fs::metadata(&req.output_path)
        .map(|m| m.len())
        .unwrap_or(0);

    Ok(ExportResult {
        output_path: req.output_path.clone(),
        rows_exported,
        bytes_written,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

/// Streams CSV, JSON array, or NDJSON records from disk and inserts them in batches
/// via `RelationalEngine::apply_mutations` (respecting Read-Only Guard).
pub async fn import_file_streaming(
    rel: &dyn RelationalEngine,
    req: &ImportTableRequest,
    read_only: bool,
) -> PaneResult<ImportResult> {
    if read_only {
        return Err(PaneError::ReadOnlyViolation(
            "Connection is in read-only mode; import blocked".into(),
        ));
    }

    let start = Instant::now();
    let batch_size = req.batch_size.unwrap_or(200).clamp(1, 2_000);
    let file = File::open(&req.input_path)
        .map_err(|e| PaneError::InvalidInput(format!("Cannot open import file: {e}")))?;

    let mut pending_batch: Vec<RowMutation> = Vec::with_capacity(batch_size);
    let mut rows_imported: u64 = 0;
    let mut batches_executed: usize = 0;

    let flush_batch = |batch: Vec<RowMutation>| async move {
        let count = batch.len() as u64;
        rel.apply_mutations(
            req.database.as_deref(),
            req.schema.as_deref(),
            &req.table,
            &batch,
            read_only,
        )
        .await?;
        Ok::<u64, PaneError>(count)
    };

    match req.format {
        ImportFormat::Csv => {
            let mut rdr = csv::Reader::from_reader(BufReader::new(file));
            let headers: Vec<String> = rdr
                .headers()
                .map_err(map_csv)?
                .iter()
                .map(str::to_string)
                .collect();

            for record in rdr.records() {
                let rec = record.map_err(map_csv)?;
                let mut map = BTreeMap::new();
                for (i, col) in headers.iter().enumerate() {
                    let raw = rec.get(i).unwrap_or("");
                    let val = if raw.is_empty() || raw.eq_ignore_ascii_case("NULL") {
                        DbValue::Null
                    } else {
                        DbValue::Text(raw.to_string())
                    };
                    map.insert(col.clone(), val);
                }
                pending_batch.push(RowMutation::Insert { values: map });
                if pending_batch.len() >= batch_size {
                    let to_send = std::mem::take(&mut pending_batch);
                    rows_imported += flush_batch(to_send).await?;
                    batches_executed += 1;
                }
            }
        }
        ImportFormat::Json => {
            let val: serde_json::Value = serde_json::from_reader(BufReader::new(file))
                .map_err(|e| PaneError::InvalidInput(format!("Invalid JSON array: {e}")))?;
            let arr = val
                .as_array()
                .ok_or_else(|| PaneError::InvalidInput("JSON import expects a top-level array".into()))?;
            for item in arr {
                let map = json_obj_to_row_map(item)?;
                pending_batch.push(RowMutation::Insert { values: map });
                if pending_batch.len() >= batch_size {
                    let to_send = std::mem::take(&mut pending_batch);
                    rows_imported += flush_batch(to_send).await?;
                    batches_executed += 1;
                }
            }
        }
        ImportFormat::Ndjson => {
            let reader = BufReader::new(file);
            for line in reader.lines() {
                let text = line.map_err(map_io)?;
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let item: serde_json::Value = serde_json::from_str(trimmed)
                    .map_err(|e| PaneError::InvalidInput(format!("Invalid NDJSON line: {e}")))?;
                let map = json_obj_to_row_map(&item)?;
                pending_batch.push(RowMutation::Insert { values: map });
                if pending_batch.len() >= batch_size {
                    let to_send = std::mem::take(&mut pending_batch);
                    rows_imported += flush_batch(to_send).await?;
                    batches_executed += 1;
                }
            }
        }
    }

    if !pending_batch.is_empty() {
        rows_imported += flush_batch(pending_batch).await?;
        batches_executed += 1;
    }

    Ok(ImportResult {
        rows_imported,
        batches_executed,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

fn row_to_json_obj(columns: &[ColumnMeta], row: &[DbValue]) -> serde_json::Value {
    let mut map = serde_json::Map::with_capacity(columns.len());
    for (i, col) in columns.iter().enumerate() {
        let val = row.get(i).unwrap_or(&DbValue::Null);
        let jv = match val {
            DbValue::Null => serde_json::Value::Null,
            DbValue::Bool(b) => serde_json::Value::Bool(*b),
            DbValue::Float(f) => serde_json::Number::from_f64(*f)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
            DbValue::Json(j) => {
                serde_json::from_str(j).unwrap_or_else(|_| serde_json::Value::String(j.clone()))
            }
            other => serde_json::Value::String(other.to_display_string()),
        };
        map.insert(col.name.clone(), jv);
    }
    serde_json::Value::Object(map)
}

fn json_obj_to_row_map(item: &serde_json::Value) -> PaneResult<BTreeMap<String, DbValue>> {
    let obj = item
        .as_object()
        .ok_or_else(|| PaneError::InvalidInput("Expected JSON object per row".into()))?;
    let mut map = BTreeMap::new();
    for (k, v) in obj {
        let dbv = match v {
            serde_json::Value::Null => DbValue::Null,
            serde_json::Value::Bool(b) => DbValue::Bool(*b),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    DbValue::Int(i)
                } else if let Some(u) = n.as_u64() {
                    DbValue::UInt(u)
                } else if let Some(f) = n.as_f64() {
                    DbValue::Float(f)
                } else {
                    DbValue::Decimal(n.to_string())
                }
            }
            serde_json::Value::String(s) => DbValue::Text(s.clone()),
            other => DbValue::Json(other.to_string()),
        };
        map.insert(k.clone(), dbv);
    }
    Ok(map)
}

fn map_io(e: std::io::Error) -> PaneError {
    PaneError::StorageError(e.to_string())
}

fn map_csv(e: csv::Error) -> PaneError {
    PaneError::InvalidInput(format!("CSV error: {e}"))
}

fn map_json(e: serde_json::Error) -> PaneError {
    PaneError::StorageError(e.to_string())
}
