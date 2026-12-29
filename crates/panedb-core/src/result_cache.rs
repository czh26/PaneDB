use std::collections::{HashMap, VecDeque};
use std::sync::RwLock;

use crate::error::{PaneError, PaneResult};
use crate::privacy::PrivacyMasker;
use crate::types::{
    DbValue, QueryExecutionSummary, QueryResultPage, QueryResultSet, StatementExecutionMeta,
};

const DEFAULT_MAX_CACHED_RESULTS: usize = 32;
const DEFAULT_MAX_CACHED_BYTES: usize = 128 * 1024 * 1024; // 128 MiB soft cap

struct CachedExecution {
    statements: Vec<QueryResultSet>,
    estimated_bytes: usize,
}

/// Holds query result sets on the Rust side so large results never saturate the Tauri IPC bridge,
/// bounded by both entry count and an estimated heap-byte budget.
pub struct ResultSetStore {
    max_entries: usize,
    max_bytes: usize,
    inner: RwLock<StoreInner>,
}

struct StoreInner {
    order: VecDeque<String>,
    entries: HashMap<String, CachedExecution>,
    total_bytes: usize,
}

impl Default for ResultSetStore {
    fn default() -> Self {
        Self::with_limits(DEFAULT_MAX_CACHED_RESULTS, DEFAULT_MAX_CACHED_BYTES)
    }
}

impl ResultSetStore {
    pub fn new(max_entries: usize) -> Self {
        Self::with_limits(max_entries, DEFAULT_MAX_CACHED_BYTES)
    }

    pub fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1024),
            inner: RwLock::new(StoreInner {
                order: VecDeque::new(),
                entries: HashMap::new(),
                total_bytes: 0,
            }),
        }
    }

    pub fn total_cached_bytes(&self) -> usize {
        self.inner
            .read()
            .expect("result store lock poisoned")
            .total_bytes
    }

    pub fn entry_count(&self) -> usize {
        self.inner
            .read()
            .expect("result store lock poisoned")
            .entries
            .len()
    }

    pub fn insert(
        &self,
        result_id: String,
        statements: Vec<QueryResultSet>,
        total_elapsed_ms: u64,
    ) -> QueryExecutionSummary {
        let metas: Vec<StatementExecutionMeta> = statements
            .iter()
            .enumerate()
            .map(|(index, rs)| StatementExecutionMeta {
                index,
                statement_sql: rs.statement_sql.clone(),
                column_count: rs.columns.len(),
                total_rows: rs.total_rows,
                truncated: rs.truncated,
                affected_rows: rs.affected_rows,
                elapsed_ms: rs.elapsed_ms,
            })
            .collect();

        let summary = QueryExecutionSummary {
            result_id: result_id.clone(),
            statement_count: metas.len(),
            total_elapsed_ms,
            statements: metas,
        };

        let estimated_bytes = estimate_statements_bytes(&statements);

        let mut guard = self.inner.write().expect("result store lock poisoned");
        // Replace existing entry if same ID is re-inserted
        if let Some(prev) = guard.entries.remove(&result_id) {
            guard.total_bytes = guard.total_bytes.saturating_sub(prev.estimated_bytes);
            guard.order.retain(|id| id != &result_id);
        }

        // Evict oldest entries until entry count and memory budget are both satisfied
        while !guard.order.is_empty()
            && (guard.order.len() >= self.max_entries
                || guard.total_bytes.saturating_add(estimated_bytes) > self.max_bytes)
        {
            if let Some(oldest) = guard.order.pop_front() {
                if let Some(removed) = guard.entries.remove(&oldest) {
                    guard.total_bytes = guard.total_bytes.saturating_sub(removed.estimated_bytes);
                }
            }
        }

        guard.total_bytes = guard.total_bytes.saturating_add(estimated_bytes);
        guard.order.push_back(result_id.clone());
        guard.entries.insert(
            result_id,
            CachedExecution {
                statements,
                estimated_bytes,
            },
        );

        summary
    }

    pub fn fetch_page(
        &self,
        result_id: &str,
        statement_index: usize,
        offset: usize,
        limit: usize,
        masker: Option<&PrivacyMasker>,
    ) -> PaneResult<QueryResultPage> {
        let guard = self.inner.read().expect("result store lock poisoned");
        let exec = guard
            .entries
            .get(result_id)
            .ok_or_else(|| PaneError::NotFound(format!("Result set '{result_id}' expired")))?;
        let rs = exec.statements.get(statement_index).ok_or_else(|| {
            PaneError::NotFound(format!("Statement index {statement_index} out of bounds"))
        })?;

        let start = offset.min(rs.rows.len());
        let end = start.saturating_add(limit).min(rs.rows.len());
        let slice = &rs.rows[start..end];
        let rows = match masker {
            Some(m) => m.mask_rows(&rs.columns, slice),
            None => slice.to_vec(),
        };

        Ok(QueryResultPage {
            result_id: result_id.to_string(),
            statement_index,
            columns: rs.columns.clone(),
            rows,
            total_rows: rs.total_rows,
            offset: start,
            limit,
            truncated: rs.truncated,
            affected_rows: rs.affected_rows,
            elapsed_ms: rs.elapsed_ms,
            statement_sql: rs.statement_sql.clone(),
        })
    }

    pub fn release(&self, result_id: &str) {
        let mut guard = self.inner.write().expect("result store lock poisoned");
        if let Some(removed) = guard.entries.remove(result_id) {
            guard.total_bytes = guard.total_bytes.saturating_sub(removed.estimated_bytes);
        }
        guard.order.retain(|id| id != result_id);
    }
}

fn estimate_statements_bytes(statements: &[QueryResultSet]) -> usize {
    statements
        .iter()
        .map(|rs| {
            let meta_bytes = rs.statement_sql.len()
                + rs.columns
                    .iter()
                    .map(|c| c.name.len() + c.data_type.len() + 64)
                    .sum::<usize>();
            let row_bytes: usize = rs
                .rows
                .iter()
                .map(|row| {
                    24 + row.iter().map(estimate_db_value_bytes).sum::<usize>()
                })
                .sum();
            meta_bytes + row_bytes
        })
        .sum()
}

fn estimate_db_value_bytes(val: &DbValue) -> usize {
    const BASE: usize = std::mem::size_of::<DbValue>();
    match val {
        DbValue::Null
        | DbValue::Bool(_)
        | DbValue::Int(_)
        | DbValue::UInt(_)
        | DbValue::Float(_) => BASE,
        DbValue::Decimal(s)
        | DbValue::Text(s)
        | DbValue::Date(s)
        | DbValue::Time(s)
        | DbValue::DateTime(s)
        | DbValue::Json(s)
        | DbValue::Uuid(s) => BASE + s.len(),
        DbValue::Bytes(b) => BASE + b.len(),
        DbValue::Array(items) => BASE + items.iter().map(estimate_db_value_bytes).sum::<usize>(),
        DbValue::TypedRaw { type_name, display } => BASE + type_name.len() + display.len(),
    }
}
