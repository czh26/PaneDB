use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use chrono::Utc;
use panedb_core::{
    AiChangeProposal, ApproveProposalRequest, AuditLogEntry, ConnectionConfig, DatabaseDriver,
    DatabaseKind, EnvironmentTag, MongoMutation, PaneError, PaneResult, PrivacyMasker,
    ProposalRiskLevel, ProposalStatus, ProposalStep, ProposalStepExecutionOutcome,
    ProposalStepKind, StepPreflightResult, SubmitProposalRequest, TimeCapsuleSnapshot,
    WorkspaceContextSnapshot,
};
use panedb_sql::{
    assess_step_risk, build_preflight_queries, build_time_capsule_reverse_sql, SqlDialectKind,
};
use panedb_storage::LocalStore;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const TIME_CAPSULE_MAX_ROWS: usize = 2_000;

/// Host abstraction decoupling `panedb-mcp` from Tauri so the entire MCP server
/// and proposal execution engine can be unit-tested cleanly without a GUI window.
#[async_trait]
pub trait McpHostBridge: Send + Sync {
    async fn list_authorized_connections(&self) -> PaneResult<Vec<ConnectionConfig>>;
    async fn get_authorized_connection(
        &self,
        connection_id: &str,
    ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)>;
    async fn get_any_connection(
        &self,
        connection_id: &str,
    ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)>;
    async fn current_masker(&self) -> PrivacyMasker;
    async fn get_workspace_context(&self) -> WorkspaceContextSnapshot;
    fn notify_proposal_created(&self, proposal: &AiChangeProposal);
    fn request_open_table(
        &self,
        connection_id: &str,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
    );
    fn request_open_query(&self, connection_id: &str, database: Option<&str>, sql: &str);
}

pub fn compute_proposal_hash(req: &SubmitProposalRequest) -> String {
    let mut hasher = Sha256::new();
    hasher.update(req.connection_id.as_bytes());
    hasher.update(b"|");
    hasher.update(req.title.trim().as_bytes());
    hasher.update(b"|");
    hasher.update(req.reason.trim().as_bytes());
    for step in &req.steps {
        hasher.update(b"|STEP|");
        hasher.update(step.statement.trim().as_bytes());
    }
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn submit_change_proposal(
    storage: &LocalStore,
    host: &dyn McpHostBridge,
    req: SubmitProposalRequest,
) -> PaneResult<AiChangeProposal> {
    if req.title.trim().is_empty() {
        return Err(PaneError::InvalidInput("Proposal title is required".into()));
    }
    if req.reason.trim().is_empty() {
        return Err(PaneError::InvalidInput(
            "Proposal reason explaining why these changes are needed is required".into(),
        ));
    }
    if req.steps.is_empty() {
        return Err(PaneError::InvalidInput(
            "Proposal must contain at least one change step".into(),
        ));
    }

    let authorized = host.list_authorized_connections().await?;
    let conn_cfg = authorized
        .into_iter()
        .find(|c| c.id == req.connection_id)
        .ok_or_else(|| {
            PaneError::ReadOnlyViolation(format!(
                "Connection '{}' is not authorized for MCP access",
                req.connection_id
            ))
        })?;

    let default_kind = match conn_cfg.kind {
        DatabaseKind::Redis => ProposalStepKind::RedisCommand,
        DatabaseKind::MongoDb => ProposalStepKind::MongoOperation,
        _ => ProposalStepKind::Sql,
    };
    let dialect = SqlDialectKind::from_db_kind(conn_cfg.kind);

    let mut steps = Vec::with_capacity(req.steps.len());
    for (index, input) in req.steps.iter().enumerate() {
        if input.statement.trim().is_empty() {
            return Err(PaneError::InvalidInput(format!(
                "Step #{} statement cannot be empty",
                index + 1
            )));
        }
        let kind = input.kind.unwrap_or(default_kind);
        let (risk_level, risk_reasons) = assess_step_risk(kind, dialect, &input.statement);
        steps.push(ProposalStep {
            index,
            description: if input.description.trim().is_empty() {
                format!("Step {}", index + 1)
            } else {
                input.description.trim().to_string()
            },
            kind,
            database: input.database.clone().or_else(|| conn_cfg.database.clone()),
            schema: input.schema.clone(),
            statement: input.statement.trim().to_string(),
            enabled: true,
            edited_statement: None,
            risk_level,
            risk_reasons,
        });
    }

    let overall_risk = steps
        .iter()
        .map(|s| s.risk_level)
        .max()
        .unwrap_or(ProposalRiskLevel::Medium);
    let now = Utc::now();
    let payload_hash = compute_proposal_hash(&req);

    let proposal = AiChangeProposal {
        id: format!("chg_{}", &Uuid::new_v4().simple().to_string()[..10]),
        connection_id: conn_cfg.id.clone(),
        connection_name: conn_cfg.name.clone(),
        database_kind: conn_cfg.kind,
        environment: conn_cfg.environment.clone(),
        client_name: if req.client_name.trim().is_empty() {
            "MCP Client".into()
        } else {
            req.client_name.trim().to_string()
        },
        title: req.title.trim().to_string(),
        reason: req.reason.trim().to_string(),
        rollback_plan: req.rollback_plan.trim().to_string(),
        steps,
        overall_risk,
        payload_hash,
        status: ProposalStatus::Pending,
        reviewer_note: None,
        execution_report: None,
        created_at: now,
        updated_at: now,
    };

    storage.insert_proposal(&proposal)?;
    let _ = storage.record_audit_log(&AuditLogEntry {
        id: Uuid::new_v4().to_string(),
        source: "mcp_proposal".into(),
        connection_id: proposal.connection_id.clone(),
        action: "submit_change_proposal".into(),
        summary: format!(
            "[{}] Submitted {} ({} steps, risk: {:?})",
            proposal.client_name,
            proposal.title,
            proposal.steps.len(),
            proposal.overall_risk
        ),
        payload_json: serde_json::to_string(&proposal.steps).ok(),
        succeeded: true,
        affected_rows: None,
        elapsed_ms: Some(0),
        created_at: now,
    });

    host.notify_proposal_created(&proposal);
    Ok(proposal)
}

/// Runs live read-only Pre-flight checks (`SELECT COUNT(*)` + top-5 affected sample rows)
/// right when the user opens a proposal in PaneDB so the impact assessment is always fresh.
pub async fn run_proposal_preflight(
    host: &dyn McpHostBridge,
    proposal: &AiChangeProposal,
) -> PaneResult<Vec<StepPreflightResult>> {
    let Ok((cfg, driver)) = host.get_any_connection(&proposal.connection_id).await else {
        return Ok(Vec::new());
    };
    let Some(rel) = driver.as_relational() else {
        return Ok(Vec::new());
    };
    let Some(dialect) = SqlDialectKind::from_db_kind(cfg.kind) else {
        return Ok(Vec::new());
    };

    let mut reports = Vec::new();
    for step in &proposal.steps {
        if !step.enabled || step.kind != ProposalStepKind::Sql {
            continue;
        }
        let plans = build_preflight_queries(step.effective_statement(), dialect);
        for plan in plans {
            let cancel = CancellationToken::new();
            let count_res = rel
                .execute_sql(
                    "preflight_readonly",
                    step.database.as_deref(),
                    &plan.count_sql,
                    true,
                    1,
                    cancel.clone(),
                )
                .await;

            let estimated = count_res.ok().and_then(|sets| {
                sets.first()
                    .and_then(|s| s.rows.first())
                    .and_then(|r| r.first())
                    .and_then(|v| v.to_display_string().parse::<u64>().ok())
            });

            let sample_res = rel
                .execute_sql(
                    "preflight_readonly",
                    step.database.as_deref(),
                    &plan.sample_sql,
                    true,
                    5,
                    cancel,
                )
                .await;

            let (sample_columns, sample_rows, note) = match sample_res {
                Ok(sets) => {
                    if let Some(first) = sets.into_iter().next() {
                        let cols = first.columns.into_iter().map(|c| c.name).collect();
                        (cols, first.rows, None)
                    } else {
                        (Vec::new(), Vec::new(), None)
                    }
                }
                Err(e) => (Vec::new(), Vec::new(), Some(e.to_string())),
            };

            reports.push(StepPreflightResult {
                step_index: step.index,
                target_object: plan.target_table,
                estimated_affected_rows: estimated,
                sample_columns,
                sample_rows,
                note,
            });
        }
    }

    Ok(reports)
}

/// Approves and autonomously executes all enabled steps locally inside PaneDB
/// (no AI participation required after proposal submission).
pub async fn approve_and_execute_proposal(
    storage: &LocalStore,
    host: &dyn McpHostBridge,
    req: ApproveProposalRequest,
) -> PaneResult<AiChangeProposal> {
    let mut proposal = storage.get_proposal(&req.proposal_id)?;
    if proposal.status != ProposalStatus::Pending {
        return Err(PaneError::InvalidInput(format!(
            "Proposal '{}' is already {:?} and cannot be re-executed",
            proposal.id, proposal.status
        )));
    }

    let dialect = SqlDialectKind::from_db_kind(proposal.database_kind);

    // Apply reviewer's per-step checkbox & inline SQL tweaks
    for ov in &req.step_overrides {
        if let Some(step) = proposal.steps.get_mut(ov.index) {
            step.enabled = ov.enabled;
            step.edited_statement = ov
                .edited_statement
                .clone()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && *s != step.statement);
            let (risk, reasons) =
                assess_step_risk(step.kind, dialect, step.effective_statement());
            step.risk_level = risk;
            step.risk_reasons = reasons;
        }
    }

    let enabled_steps: Vec<ProposalStep> = proposal
        .steps
        .iter()
        .filter(|s| s.enabled)
        .cloned()
        .collect();
    if enabled_steps.is_empty() {
        return Err(PaneError::InvalidInput(
            "Select at least one step to execute".into(),
        ));
    }

    let max_risk = enabled_steps
        .iter()
        .map(|s| s.risk_level)
        .max()
        .unwrap_or(ProposalRiskLevel::Low);
    let requires_double_confirm =
        proposal.environment == EnvironmentTag::Production || max_risk == ProposalRiskLevel::Critical;
    if requires_double_confirm {
        let phrase = req.confirmation_phrase.as_deref().unwrap_or("").trim();
        let matches_conn = phrase.eq_ignore_ascii_case(&proposal.connection_name);
        let matches_kw = phrase.eq_ignore_ascii_case("CONFIRM");
        if !matches_conn && !matches_kw {
            return Err(PaneError::InvalidInput(format!(
                "High-risk or Production approval requires typing '{}' or 'CONFIRM'",
                proposal.connection_name
            )));
        }
    }

    let (conn_cfg, driver) = host.get_any_connection(&proposal.connection_id).await?;
    if conn_cfg.read_only {
        return Err(PaneError::ReadOnlyViolation(
            "Target connection has Read-Only Guard enabled; disable Read-Only on the connection first if you intend to commit writes".into(),
        ));
    }

    let start_all = Instant::now();
    let mut outcomes = Vec::with_capacity(enabled_steps.len());
    let mut any_failed = false;
    let mut succeeded_count = 0usize;
    let mut total_affected = 0u64;

    let exec_session = format!("proposal_exec_{}", proposal.id);

    for step in &enabled_steps {
        let stmt = step.effective_statement().to_string();
        let step_start = Instant::now();

        // Capture Time Capsule snapshot before SQL UPDATE/DELETE if requested
        if req.capture_time_capsule && step.kind == ProposalStepKind::Sql {
            if let (Some(rel), Some(d)) = (driver.as_relational(), dialect) {
                capture_sql_step_time_capsule(
                    storage,
                    &proposal.connection_id,
                    &proposal.id,
                    step.database.as_deref(),
                    step.schema.as_deref(),
                    &stmt,
                    d,
                    rel,
                )
                .await;
            }
        }

        let outcome = match step.kind {
            ProposalStepKind::Sql => {
                if let Some(rel) = driver.as_relational() {
                    match rel
                        .execute_sql(
                            &exec_session,
                            step.database.as_deref(),
                            &stmt,
                            false,
                            500,
                            CancellationToken::new(),
                        )
                        .await
                    {
                        Ok(sets) => {
                            let aff: u64 = sets
                                .iter()
                                .map(|s| s.affected_rows.unwrap_or(s.total_rows as u64))
                                .sum();
                            total_affected += aff;
                            succeeded_count += 1;
                            ProposalStepExecutionOutcome {
                                step_index: step.index,
                                executed_statement: stmt,
                                succeeded: true,
                                affected_rows: Some(aff),
                                elapsed_ms: step_start.elapsed().as_millis() as u64,
                                error: None,
                                output_preview: Some(format!("{aff} row(s) affected")),
                            }
                        }
                        Err(err) => {
                            any_failed = true;
                            ProposalStepExecutionOutcome {
                                step_index: step.index,
                                executed_statement: stmt,
                                succeeded: false,
                                affected_rows: None,
                                elapsed_ms: step_start.elapsed().as_millis() as u64,
                                error: Some(err.to_string()),
                                output_preview: None,
                            }
                        }
                    }
                } else {
                    any_failed = true;
                    ProposalStepExecutionOutcome {
                        step_index: step.index,
                        executed_statement: stmt,
                        succeeded: false,
                        affected_rows: None,
                        elapsed_ms: 0,
                        error: Some("Driver does not support SQL execution".into()),
                        output_preview: None,
                    }
                }
            }
            ProposalStepKind::RedisCommand => {
                if let Some(kv) = driver.as_key_value() {
                    let db_idx = step
                        .database
                        .as_deref()
                        .and_then(|d| d.parse::<u32>().ok())
                        .unwrap_or(0);
                    match kv.execute_command(db_idx, &stmt, false).await {
                        Ok(res) if !res.is_error => {
                            succeeded_count += 1;
                            ProposalStepExecutionOutcome {
                                step_index: step.index,
                                executed_statement: stmt,
                                succeeded: true,
                                affected_rows: Some(1),
                                elapsed_ms: res.elapsed_ms,
                                error: None,
                                output_preview: Some(res.output),
                            }
                        }
                        Ok(res) => {
                            any_failed = true;
                            ProposalStepExecutionOutcome {
                                step_index: step.index,
                                executed_statement: stmt,
                                succeeded: false,
                                affected_rows: None,
                                elapsed_ms: res.elapsed_ms,
                                error: Some(res.output),
                                output_preview: None,
                            }
                        }
                        Err(err) => {
                            any_failed = true;
                            ProposalStepExecutionOutcome {
                                step_index: step.index,
                                executed_statement: stmt,
                                succeeded: false,
                                affected_rows: None,
                                elapsed_ms: step_start.elapsed().as_millis() as u64,
                                error: Some(err.to_string()),
                                output_preview: None,
                            }
                        }
                    }
                } else {
                    any_failed = true;
                    ProposalStepExecutionOutcome {
                        step_index: step.index,
                        executed_statement: stmt,
                        succeeded: false,
                        affected_rows: None,
                        elapsed_ms: 0,
                        error: Some("Driver does not support Redis commands".into()),
                        output_preview: None,
                    }
                }
            }
            ProposalStepKind::MongoOperation => {
                if let Some(doc_eng) = driver.as_document() {
                    let db = step
                        .database
                        .as_deref()
                        .or(conn_cfg.database.as_deref())
                        .unwrap_or("test");
                    match parse_mongo_step(&stmt, step.schema.as_deref()) {
                        Ok((coll, mutation)) => {
                            match doc_eng
                                .apply_document_mutation(db, &coll, &mutation, false)
                                .await
                            {
                                Ok(msg) => {
                                    succeeded_count += 1;
                                    ProposalStepExecutionOutcome {
                                        step_index: step.index,
                                        executed_statement: stmt,
                                        succeeded: true,
                                        affected_rows: Some(1),
                                        elapsed_ms: step_start.elapsed().as_millis() as u64,
                                        error: None,
                                        output_preview: Some(msg),
                                    }
                                }
                                Err(err) => {
                                    any_failed = true;
                                    ProposalStepExecutionOutcome {
                                        step_index: step.index,
                                        executed_statement: stmt,
                                        succeeded: false,
                                        affected_rows: None,
                                        elapsed_ms: step_start.elapsed().as_millis() as u64,
                                        error: Some(err.to_string()),
                                        output_preview: None,
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            any_failed = true;
                            ProposalStepExecutionOutcome {
                                step_index: step.index,
                                executed_statement: stmt,
                                succeeded: false,
                                affected_rows: None,
                                elapsed_ms: 0,
                                error: Some(err.to_string()),
                                output_preview: None,
                            }
                        }
                    }
                } else {
                    any_failed = true;
                    ProposalStepExecutionOutcome {
                        step_index: step.index,
                        executed_statement: stmt,
                        succeeded: false,
                        affected_rows: None,
                        elapsed_ms: 0,
                        error: Some("Driver does not support MongoDB operations".into()),
                        output_preview: None,
                    }
                }
            }
        };

        let failed = !outcome.succeeded;
        outcomes.push(outcome);
        if failed {
            break; // Fail-fast on first step failure
        }
    }

    let final_status = if !any_failed {
        ProposalStatus::ApprovedExecuted
    } else if succeeded_count > 0 {
        ProposalStatus::PartiallyExecuted
    } else {
        ProposalStatus::Failed
    };

    let updated = storage.update_proposal_resolution(
        &proposal.id,
        final_status,
        &proposal.steps,
        None,
        Some(&outcomes),
    )?;

    let _ = storage.record_audit_log(&AuditLogEntry {
        id: Uuid::new_v4().to_string(),
        source: "mcp_proposal".into(),
        connection_id: proposal.connection_id.clone(),
        action: "approve_and_execute".into(),
        summary: format!(
            "Proposal {} ({}) -> {:?} ({}/{} steps)",
            proposal.id,
            proposal.title,
            final_status,
            succeeded_count,
            enabled_steps.len()
        ),
        payload_json: serde_json::to_string(&outcomes).ok(),
        succeeded: !any_failed,
        affected_rows: Some(total_affected),
        elapsed_ms: Some(start_all.elapsed().as_millis() as u64),
        created_at: Utc::now(),
    });

    Ok(updated)
}

pub fn reject_proposal(
    storage: &LocalStore,
    proposal_id: &str,
    reviewer_note: &str,
) -> PaneResult<AiChangeProposal> {
    let proposal = storage.get_proposal(proposal_id)?;
    if proposal.status != ProposalStatus::Pending {
        return Err(PaneError::InvalidInput(format!(
            "Proposal '{}' is already {:?}",
            proposal.id, proposal.status
        )));
    }
    let note = reviewer_note.trim();
    let updated = storage.update_proposal_resolution(
        proposal_id,
        ProposalStatus::Rejected,
        &proposal.steps,
        if note.is_empty() { None } else { Some(note) },
        None,
    )?;

    let _ = storage.record_audit_log(&AuditLogEntry {
        id: Uuid::new_v4().to_string(),
        source: "mcp_proposal".into(),
        connection_id: proposal.connection_id,
        action: "reject".into(),
        summary: format!(
            "Rejected proposal {} ({}): {}",
            proposal.id,
            proposal.title,
            if note.is_empty() { "No note" } else { note }
        ),
        payload_json: None,
        succeeded: true,
        affected_rows: None,
        elapsed_ms: Some(0),
        created_at: Utc::now(),
    });

    Ok(updated)
}

#[allow(clippy::too_many_arguments)]
async fn capture_sql_step_time_capsule(
    storage: &LocalStore,
    connection_id: &str,
    proposal_id: &str,
    database: Option<&str>,
    schema: Option<&str>,
    stmt: &str,
    dialect: SqlDialectKind,
    rel: &dyn panedb_core::RelationalEngine,
) {
    let plans = build_preflight_queries(stmt, dialect);
    let op_hint = if stmt.trim().to_ascii_uppercase().starts_with("DELETE") {
        "delete"
    } else {
        "update"
    };

    for plan in plans {
        let cap_sql = plan
            .sample_sql
            .replace("LIMIT 5", &format!("LIMIT {TIME_CAPSULE_MAX_ROWS}"))
            .replace("TOP 5", &format!("TOP {TIME_CAPSULE_MAX_ROWS}"));
        let Ok(sets) = rel
            .execute_sql(
                "time_capsule_snap",
                database,
                &cap_sql,
                true,
                TIME_CAPSULE_MAX_ROWS,
                CancellationToken::new(),
            )
            .await
        else {
            continue;
        };
        let Some(first) = sets.into_iter().next() else {
            continue;
        };
        if first.rows.is_empty() {
            continue;
        }
        let clean_table = plan
            .target_table
            .trim()
            .trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'));
        let (tbl_schema, tbl_name) = match clean_table.split_once('.') {
            Some((s, t)) => (
                Some(s.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))),
                t.trim_matches(|c| matches!(c, '"' | '`' | '[' | ']')),
            ),
            None => (schema, clean_table),
        };
        let cols = rel
            .describe_table(database, tbl_schema, tbl_name)
            .await
            .map(|s| s.columns)
            .unwrap_or(first.columns);

        let reverse_sql = build_time_capsule_reverse_sql(
            dialect,
            tbl_schema,
            tbl_name,
            &cols,
            &first.rows,
            op_hint,
        );
        let rows_json = serde_json::to_string(&first.rows).unwrap_or_else(|_| "[]".into());
        let _ = storage.save_time_capsule(&TimeCapsuleSnapshot {
            id: format!("tc_{}", &Uuid::new_v4().simple().to_string()[..10]),
            connection_id: connection_id.to_string(),
            database: database.map(str::to_string),
            schema_name: tbl_schema.map(str::to_string),
            table_name: tbl_name.to_string(),
            source: format!("ai_proposal:{proposal_id}"),
            row_count: first.rows.len(),
            rows_json,
            reverse_sql,
            created_at: Utc::now(),
        });
    }
}

fn parse_mongo_step(stmt: &str, fallback_collection: Option<&str>) -> PaneResult<(String, MongoMutation)> {
    let val: serde_json::Value = serde_json::from_str(stmt)
        .map_err(|e| PaneError::InvalidInput(format!("MongoDB step must be JSON: {e}")))?;
    let coll = val
        .get("collection")
        .and_then(|v| v.as_str())
        .or(fallback_collection)
        .ok_or_else(|| PaneError::InvalidInput("MongoDB step missing 'collection'".into()))?
        .to_string();
    let mutation: MongoMutation = serde_json::from_value(val)
        .map_err(|e| PaneError::InvalidInput(format!("Invalid MongoDB mutation payload: {e}")))?;
    Ok((coll, mutation))
}
