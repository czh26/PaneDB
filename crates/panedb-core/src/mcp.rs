use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::types::{DatabaseKind, DbValue, EnvironmentTag};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalRiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Pending,
    ApprovedExecuted,
    PartiallyExecuted,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStepKind {
    Sql,
    RedisCommand,
    MongoOperation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalStep {
    pub index: usize,
    pub description: String,
    pub kind: ProposalStepKind,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub statement: String,
    pub enabled: bool,
    pub edited_statement: Option<String>,
    pub risk_level: ProposalRiskLevel,
    pub risk_reasons: Vec<String>,
}

impl ProposalStep {
    pub fn effective_statement(&self) -> &str {
        self.edited_statement
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.statement)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepPreflightResult {
    pub step_index: usize,
    pub target_object: String,
    pub estimated_affected_rows: Option<u64>,
    pub sample_columns: Vec<String>,
    pub sample_rows: Vec<Vec<DbValue>>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposalStepExecutionOutcome {
    pub step_index: usize,
    pub executed_statement: String,
    pub succeeded: bool,
    pub affected_rows: Option<u64>,
    pub elapsed_ms: u64,
    pub error: Option<String>,
    pub output_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiChangeProposal {
    pub id: String,
    pub connection_id: String,
    pub connection_name: String,
    pub database_kind: DatabaseKind,
    pub environment: EnvironmentTag,
    pub client_name: String,
    pub title: String,
    pub reason: String,
    pub rollback_plan: String,
    pub steps: Vec<ProposalStep>,
    pub overall_risk: ProposalRiskLevel,
    pub payload_hash: String,
    pub status: ProposalStatus,
    pub reviewer_note: Option<String>,
    pub execution_report: Option<Vec<ProposalStepExecutionOutcome>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitProposalStepInput {
    pub description: String,
    pub kind: Option<ProposalStepKind>,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub statement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitProposalRequest {
    pub connection_id: String,
    pub client_name: String,
    pub title: String,
    pub reason: String,
    pub rollback_plan: String,
    pub steps: Vec<SubmitProposalStepInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepApprovalOverride {
    pub index: usize,
    pub enabled: bool,
    pub edited_statement: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApproveProposalRequest {
    pub proposal_id: String,
    pub step_overrides: Vec<StepApprovalOverride>,
    pub capture_time_capsule: bool,
    pub confirmation_phrase: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: String,
    pub source: String,
    pub connection_id: String,
    pub action: String,
    pub summary: String,
    pub payload_json: Option<String>,
    pub succeeded: bool,
    pub affected_rows: Option<u64>,
    pub elapsed_ms: Option<u64>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContextSnapshot {
    pub active_connection_id: Option<String>,
    pub active_pane_kind: Option<String>,
    pub active_database: Option<String>,
    pub active_schema: Option<String>,
    pub active_table: Option<String>,
    pub active_sql: Option<String>,
    pub last_error: Option<String>,
    pub open_tabs: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatus {
    pub running: bool,
    pub bind_addr: String,
    pub endpoint_url: String,
    pub token: String,
    pub pending_proposal_count: usize,
    pub authorized_connection_count: usize,
}
