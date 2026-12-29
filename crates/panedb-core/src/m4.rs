use serde::{Deserialize, Serialize};

use crate::types::{ColumnMeta, DatabaseKind, DbValue, EnvironmentTag, IndexMeta, SslMode};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedConnectionUri {
    pub suggested_name: String,
    pub kind: DatabaseKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub database: Option<String>,
    pub ssl_mode: SslMode,
    pub read_only: bool,
    pub environment: EnvironmentTag,
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffTargetSpec {
    pub connection_id: String,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub table: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffStatus {
    Identical,
    OnlyInLeft,
    OnlyInRight,
    Modified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDiffItem {
    pub column_name: String,
    pub status: DiffStatus,
    pub left: Option<ColumnMeta>,
    pub right: Option<ColumnMeta>,
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexDiffItem {
    pub index_name: String,
    pub status: DiffStatus,
    pub left: Option<IndexMeta>,
    pub right: Option<IndexMeta>,
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiffReport {
    pub left_label: String,
    pub right_label: String,
    pub target_dialect: String,
    pub columns: Vec<ColumnDiffItem>,
    pub indexes: Vec<IndexDiffItem>,
    pub identical_columns: usize,
    pub only_left_columns: usize,
    pub only_right_columns: usize,
    pub modified_columns: usize,
    pub sync_left_to_right_sql: Vec<String>,
    pub sync_right_to_left_sql: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CellDiffDetail {
    pub column_index: usize,
    pub column_name: String,
    pub left_value: DbValue,
    pub right_value: DbValue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffRow {
    pub key_display: String,
    pub status: DiffStatus,
    pub left_values: Option<Vec<DbValue>>,
    pub right_values: Option<Vec<DbValue>>,
    pub changed_cells: Vec<CellDiffDetail>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataDiffReport {
    pub left_label: String,
    pub right_label: String,
    pub key_columns: Vec<String>,
    pub columns: Vec<String>,
    pub rows: Vec<DataDiffRow>,
    pub identical_count: usize,
    pub modified_count: usize,
    pub only_left_count: usize,
    pub only_right_count: usize,
    pub left_scanned: usize,
    pub right_scanned: usize,
    pub truncated: bool,
    pub sync_left_to_right_sql: Vec<String>,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}
