use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeCapsuleSnapshot {
    pub id: String,
    pub connection_id: String,
    pub database: Option<String>,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub source: String,
    pub row_count: usize,
    pub rows_json: String,
    pub reverse_sql: Vec<String>,
    pub created_at: DateTime<Utc>,
}
