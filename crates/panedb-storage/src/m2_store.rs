use chrono::{DateTime, Utc};
use panedb_core::{
    AiChangeProposal, AuditLogEntry, DatabaseKind, EnvironmentTag, PaneError, PaneResult,
    ProposalRiskLevel, ProposalStatus, ProposalStep, ProposalStepExecutionOutcome,
    TimeCapsuleSnapshot,
};
use rusqlite::{params, OptionalExtension};

use crate::db::{map_ser_err, map_sql_err, LocalStore};

impl LocalStore {
    pub fn insert_proposal(&self, p: &AiChangeProposal) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        let meta_envelope = serde_json::json!({
            "connectionName": p.connection_name,
            "databaseKind": p.database_kind,
            "environment": p.environment,
            "overallRisk": p.overall_risk,
            "steps": p.steps,
        });
        let steps_json = serde_json::to_string(&meta_envelope).map_err(map_ser_err)?;
        let status_str = serde_json::to_string(&p.status).map_err(map_ser_err)?;
        let report_json = p
            .execution_report
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(map_ser_err)?;

        conn.execute(
            "INSERT INTO ai_proposals (
                id, connection_id, client_name, title, reason, rollback_plan,
                steps_json, payload_hash, status, reviewer_note, execution_report_json,
                created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                &p.id,
                &p.connection_id,
                &p.client_name,
                &p.title,
                &p.reason,
                &p.rollback_plan,
                steps_json,
                &p.payload_hash,
                status_str,
                &p.reviewer_note,
                report_json,
                p.created_at.to_rfc3339(),
                p.updated_at.to_rfc3339(),
            ],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn list_proposals(
        &self,
        status_filter: Option<ProposalStatus>,
        limit: usize,
    ) -> PaneResult<Vec<AiChangeProposal>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut results = Vec::new();

        if let Some(status) = status_filter {
            let status_str = serde_json::to_string(&status).map_err(map_ser_err)?;
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, client_name, title, reason, rollback_plan,
                            steps_json, payload_hash, status, reviewer_note, execution_report_json,
                            created_at, updated_at
                     FROM ai_proposals WHERE status = ?1
                     ORDER BY created_at DESC LIMIT ?2",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![status_str, limit as i64], row_to_proposal)
                .map_err(map_sql_err)?;
            for row in rows {
                results.push(row.map_err(map_sql_err)?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, client_name, title, reason, rollback_plan,
                            steps_json, payload_hash, status, reviewer_note, execution_report_json,
                            created_at, updated_at
                     FROM ai_proposals
                     ORDER BY created_at DESC LIMIT ?1",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![limit as i64], row_to_proposal)
                .map_err(map_sql_err)?;
            for row in rows {
                results.push(row.map_err(map_sql_err)?);
            }
        }

        Ok(results)
    }

    pub fn get_proposal(&self, id: &str) -> PaneResult<AiChangeProposal> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.query_row(
            "SELECT id, connection_id, client_name, title, reason, rollback_plan,
                    steps_json, payload_hash, status, reviewer_note, execution_report_json,
                    created_at, updated_at
             FROM ai_proposals WHERE id = ?1",
            params![id],
            row_to_proposal,
        )
        .optional()
        .map_err(map_sql_err)?
        .ok_or_else(|| PaneError::NotFound(format!("AI proposal '{id}' not found")))
    }

    pub fn update_proposal_resolution(
        &self,
        id: &str,
        status: ProposalStatus,
        steps: &[ProposalStep],
        reviewer_note: Option<&str>,
        report: Option<&[ProposalStepExecutionOutcome]>,
    ) -> PaneResult<AiChangeProposal> {
        let existing = self.get_proposal(id)?;
        let overall_risk = steps
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.risk_level)
            .max()
            .unwrap_or(existing.overall_risk);

        let meta_envelope = serde_json::json!({
            "connectionName": existing.connection_name,
            "databaseKind": existing.database_kind,
            "environment": existing.environment,
            "overallRisk": overall_risk,
            "steps": steps,
        });
        let steps_json = serde_json::to_string(&meta_envelope).map_err(map_ser_err)?;
        let status_str = serde_json::to_string(&status).map_err(map_ser_err)?;
        let report_json = report
            .map(serde_json::to_string)
            .transpose()
            .map_err(map_ser_err)?;
        let now = Utc::now();

        {
            let conn = self.conn.lock().expect("sqlite lock");
            conn.execute(
                "UPDATE ai_proposals
                 SET steps_json = ?1, status = ?2, reviewer_note = ?3,
                     execution_report_json = ?4, updated_at = ?5
                 WHERE id = ?6",
                params![
                    steps_json,
                    status_str,
                    reviewer_note,
                    report_json,
                    now.to_rfc3339(),
                    id
                ],
            )
            .map_err(map_sql_err)?;
        }

        self.get_proposal(id)
    }

    pub fn count_pending_proposals(&self) -> PaneResult<usize> {
        let conn = self.conn.lock().expect("sqlite lock");
        let pending_str = serde_json::to_string(&ProposalStatus::Pending).map_err(map_ser_err)?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM ai_proposals WHERE status = ?1",
                params![pending_str],
                |r| r.get(0),
            )
            .map_err(map_sql_err)?;
        Ok(count.max(0) as usize)
    }

    // -----------------------------------------------------------------------
    // Audit Logs
    // -----------------------------------------------------------------------

    pub fn record_audit_log(&self, entry: &AuditLogEntry) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "INSERT INTO audit_logs (
                id, source, connection_id, action, summary, payload_json,
                succeeded, affected_rows, elapsed_ms, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                &entry.id,
                &entry.source,
                &entry.connection_id,
                &entry.action,
                &entry.summary,
                &entry.payload_json,
                entry.succeeded as i64,
                entry.affected_rows.map(|v| v as i64),
                entry.elapsed_ms.map(|v| v as i64),
                entry.created_at.to_rfc3339(),
            ],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn list_audit_logs(&self, limit: usize) -> PaneResult<Vec<AuditLogEntry>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut stmt = conn
            .prepare(
                "SELECT id, source, connection_id, action, summary, payload_json,
                        succeeded, affected_rows, elapsed_ms, created_at
                 FROM audit_logs ORDER BY created_at DESC LIMIT ?1",
            )
            .map_err(map_sql_err)?;

        let rows = stmt
            .query_map(params![limit as i64], |r| {
                let created_raw: String = r.get(9)?;
                let created_at = DateTime::parse_from_rfc3339(&created_raw)
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or_else(|_| Utc::now());
                Ok(AuditLogEntry {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    connection_id: r.get(2)?,
                    action: r.get(3)?,
                    summary: r.get(4)?,
                    payload_json: r.get(5)?,
                    succeeded: r.get::<_, i64>(6)? != 0,
                    affected_rows: r.get::<_, Option<i64>>(7)?.map(|v| v as u64),
                    elapsed_ms: r.get::<_, Option<i64>>(8)?.map(|v| v as u64),
                    created_at,
                })
            })
            .map_err(map_sql_err)?;

        let mut out = Vec::new();
        for r in rows {
            out.push(r.map_err(map_sql_err)?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Time Capsule Snapshots
    // -----------------------------------------------------------------------

    pub fn save_time_capsule(&self, snap: &TimeCapsuleSnapshot) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        let reverse_envelope = serde_json::json!({
            "database": snap.database,
            "rowCount": snap.row_count,
            "reverseSql": snap.reverse_sql,
        });
        let reverse_json = serde_json::to_string(&reverse_envelope).map_err(map_ser_err)?;
        conn.execute(
            "INSERT INTO time_capsule_snapshots (
                id, connection_id, schema_name, table_name, source,
                rows_json, reverse_sql_json, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                &snap.id,
                &snap.connection_id,
                &snap.schema_name,
                &snap.table_name,
                &snap.source,
                &snap.rows_json,
                reverse_json,
                snap.created_at.to_rfc3339(),
            ],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn list_time_capsules(
        &self,
        connection_id: Option<&str>,
        limit: usize,
    ) -> PaneResult<Vec<TimeCapsuleSnapshot>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut out = Vec::new();
        if let Some(cid) = connection_id {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, schema_name, table_name, source,
                            rows_json, reverse_sql_json, created_at
                     FROM time_capsule_snapshots
                     WHERE connection_id = ?1
                     ORDER BY created_at DESC LIMIT ?2",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![cid, limit as i64], row_to_snapshot)
                .map_err(map_sql_err)?;
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, connection_id, schema_name, table_name, source,
                            rows_json, reverse_sql_json, created_at
                     FROM time_capsule_snapshots
                     ORDER BY created_at DESC LIMIT ?1",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![limit as i64], row_to_snapshot)
                .map_err(map_sql_err)?;
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
        }
        Ok(out)
    }

    pub fn delete_time_capsule(&self, id: &str) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute("DELETE FROM time_capsule_snapshots WHERE id = ?1", params![id])
            .map_err(map_sql_err)?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // SQL Snippets / Favorites (M3)
    // -----------------------------------------------------------------------

    pub fn list_snippets(
        &self,
        connection_id: Option<&str>,
    ) -> PaneResult<Vec<panedb_core::SqlSnippet>> {
        let conn = self.conn.lock().expect("sqlite lock");
        let mut out = Vec::new();
        if let Some(cid) = connection_id {
            let mut stmt = conn
                .prepare(
                    "SELECT id, title, connection_id, tags_json, sql_text, created_at, updated_at
                     FROM sql_snippets
                     WHERE connection_id IS NULL OR connection_id = ?1
                     ORDER BY updated_at DESC",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map(params![cid], row_to_snippet)
                .map_err(map_sql_err)?;
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT id, title, connection_id, tags_json, sql_text, created_at, updated_at
                     FROM sql_snippets
                     ORDER BY updated_at DESC",
                )
                .map_err(map_sql_err)?;
            let rows = stmt
                .query_map([], row_to_snippet)
                .map_err(map_sql_err)?;
            for r in rows {
                out.push(r.map_err(map_sql_err)?);
            }
        }
        Ok(out)
    }

    pub fn save_snippet(
        &self,
        req: panedb_core::SaveSnippetRequest,
    ) -> PaneResult<panedb_core::SqlSnippet> {
        if req.title.trim().is_empty() {
            return Err(PaneError::InvalidInput("Snippet title cannot be empty".into()));
        }
        let now = Utc::now();
        let id = req
            .id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("snp_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]));
        let tags: Vec<String> = req
            .tags
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let tags_json = serde_json::to_string(&tags).map_err(map_ser_err)?;

        let snippet = panedb_core::SqlSnippet {
            id: id.clone(),
            title: req.title.trim().to_string(),
            connection_id: req.connection_id.filter(|c| !c.trim().is_empty()),
            tags,
            sql: req.sql,
            created_at: now,
            updated_at: now,
        };

        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute(
            "INSERT INTO sql_snippets (id, title, connection_id, tags_json, sql_text, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                connection_id = excluded.connection_id,
                tags_json = excluded.tags_json,
                sql_text = excluded.sql_text,
                updated_at = excluded.updated_at",
            params![
                &snippet.id,
                &snippet.title,
                &snippet.connection_id,
                tags_json,
                &snippet.sql,
                snippet.created_at.to_rfc3339(),
                snippet.updated_at.to_rfc3339(),
            ],
        )
        .map_err(map_sql_err)?;
        Ok(snippet)
    }

    pub fn delete_snippet(&self, id: &str) -> PaneResult<()> {
        let conn = self.conn.lock().expect("sqlite lock");
        conn.execute("DELETE FROM sql_snippets WHERE id = ?1", params![id])
            .map_err(map_sql_err)?;
        Ok(())
    }
}

fn row_to_snippet(row: &rusqlite::Row<'_>) -> rusqlite::Result<panedb_core::SqlSnippet> {
    let tags_raw: String = row.get(3)?;
    let created_raw: String = row.get(5)?;
    let updated_raw: String = row.get(6)?;
    let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
    let created_at = DateTime::parse_from_rfc3339(&created_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    let updated_at = DateTime::parse_from_rfc3339(&updated_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    Ok(panedb_core::SqlSnippet {
        id: row.get(0)?,
        title: row.get(1)?,
        connection_id: row.get(2)?,
        tags,
        sql: row.get(4)?,
        created_at,
        updated_at,
    })
}

fn row_to_proposal(row: &rusqlite::Row<'_>) -> rusqlite::Result<AiChangeProposal> {
    let steps_raw: String = row.get(6)?;
    let status_raw: String = row.get(8)?;
    let report_raw: Option<String> = row.get(10)?;
    let created_raw: String = row.get(11)?;
    let updated_raw: String = row.get(12)?;

    let env_val: serde_json::Value = serde_json::from_str(&steps_raw).unwrap_or_default();
    let connection_name = env_val
        .get("connectionName")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let database_kind: DatabaseKind = env_val
        .get("databaseKind")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or(DatabaseKind::PostgreSql);
    let environment: EnvironmentTag = env_val
        .get("environment")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or(EnvironmentTag::Local);
    let overall_risk: ProposalRiskLevel = env_val
        .get("overallRisk")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or(ProposalRiskLevel::Medium);
    let steps: Vec<ProposalStep> = env_val
        .get("steps")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();

    let status: ProposalStatus =
        serde_json::from_str(&status_raw).unwrap_or(ProposalStatus::Pending);
    let execution_report: Option<Vec<ProposalStepExecutionOutcome>> =
        report_raw.and_then(|s| serde_json::from_str(&s).ok());
    let created_at = DateTime::parse_from_rfc3339(&created_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    let updated_at = DateTime::parse_from_rfc3339(&updated_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());

    Ok(AiChangeProposal {
        id: row.get(0)?,
        connection_id: row.get(1)?,
        connection_name,
        database_kind,
        environment,
        client_name: row.get(2)?,
        title: row.get(3)?,
        reason: row.get(4)?,
        rollback_plan: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        steps,
        overall_risk,
        payload_hash: row.get(7)?,
        status,
        reviewer_note: row.get(9)?,
        execution_report,
        created_at,
        updated_at,
    })
}

fn row_to_snapshot(row: &rusqlite::Row<'_>) -> rusqlite::Result<TimeCapsuleSnapshot> {
    let reverse_raw: String = row.get(6)?;
    let created_raw: String = row.get(7)?;
    let env_val: serde_json::Value = serde_json::from_str(&reverse_raw).unwrap_or_default();

    let database = env_val
        .get("database")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let row_count = env_val
        .get("rowCount")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let reverse_sql: Vec<String> = env_val
        .get("reverseSql")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let created_at = DateTime::parse_from_rfc3339(&created_raw)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());

    Ok(TimeCapsuleSnapshot {
        id: row.get(0)?,
        connection_id: row.get(1)?,
        database,
        schema_name: row.get(2)?,
        table_name: row.get(3)?,
        source: row.get(4)?,
        row_count,
        rows_json: row.get(5)?,
        reverse_sql,
        created_at,
    })
}
