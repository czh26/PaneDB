use panedb_core::{
    ColumnMeta, DbValue, ProposalRiskLevel, ProposalStepKind, RowMutation,
};
use std::collections::BTreeMap;

use crate::dialect::SqlDialectKind;
use crate::linter::{lint_sql, DiagnosticSeverity};

/// Classifies the objective risk level and human-readable reasons for any proposed mutation step.
pub fn assess_step_risk(
    kind: ProposalStepKind,
    dialect: Option<SqlDialectKind>,
    statement: &str,
) -> (ProposalRiskLevel, Vec<String>) {
    match kind {
        ProposalStepKind::Sql => {
            let d = dialect.unwrap_or(SqlDialectKind::Postgres);
            let diags = lint_sql(statement, d);
            let mut risk = ProposalRiskLevel::Medium;
            let mut reasons = Vec::new();

            for diag in diags {
                reasons.push(format!("[{}] {}", diag.code, diag.message));
                match diag.severity {
                    DiagnosticSeverity::Danger => risk = ProposalRiskLevel::Critical,
                    DiagnosticSeverity::Warning => {
                        if risk < ProposalRiskLevel::High {
                            risk = ProposalRiskLevel::High;
                        }
                    }
                    DiagnosticSeverity::Info => {}
                }
            }

            let upper = statement.trim().to_ascii_uppercase();
            if reasons.is_empty() {
                if upper.starts_with("DELETE") {
                    risk = ProposalRiskLevel::High;
                    reasons.push("DELETE removes rows (scoped by WHERE)".into());
                } else if upper.starts_with("INSERT") {
                    risk = ProposalRiskLevel::Low;
                } else if upper.starts_with("UPDATE") {
                    risk = ProposalRiskLevel::Medium;
                }
            }

            (risk, reasons)
        }
        ProposalStepKind::RedisCommand => {
            if panedb_core::is_redis_command_critical(statement) {
                (
                    ProposalRiskLevel::Critical,
                    vec!["Destructive Redis database wipe or admin command".into()],
                )
            } else {
                let first = panedb_core::tokenize_redis_command(statement)
                    .first()
                    .map(|s| s.to_ascii_uppercase())
                    .unwrap_or_default();
                if matches!(first.as_str(), "DEL" | "UNLINK" | "HDEL" | "SREM" | "ZREM" | "LREM") {
                    (
                        ProposalRiskLevel::High,
                        vec![format!("Redis '{first}' deletes key or fields")],
                    )
                } else {
                    (ProposalRiskLevel::Medium, Vec::new())
                }
            }
        }
        ProposalStepKind::MongoOperation => {
            let lower = statement.to_ascii_lowercase();
            if lower.contains("dropdatabase") || lower.contains("dropcollection") || lower.contains("\"op\":\"delete\"") && lower.contains("\"{}\"") {
                (
                    ProposalRiskLevel::Critical,
                    vec!["Destructive MongoDB drop or unfiltered delete".into()],
                )
            } else if lower.contains("delete") {
                (
                    ProposalRiskLevel::High,
                    vec!["MongoDB document deletion".into()],
                )
            } else {
                (ProposalRiskLevel::Medium, Vec::new())
            }
        }
    }
}

/// Generates reverse rollback SQL statements for Time Capsule snapshots given original rows
/// captured before executing UPDATE / DELETE mutations.
pub fn build_time_capsule_reverse_sql(
    dialect: SqlDialectKind,
    schema: Option<&str>,
    table: &str,
    columns: &[ColumnMeta],
    original_rows: &[Vec<DbValue>],
    operation_hint: &str,
) -> Vec<String> {
    let target = dialect.qualify_table(schema, table);
    let pk_indices: Vec<usize> = columns
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| if c.is_primary_key { Some(idx) } else { None })
        .collect();

    let is_delete = operation_hint.eq_ignore_ascii_case("delete");
    let mut reverse = Vec::with_capacity(original_rows.len());

    for row in original_rows {
        if is_delete || pk_indices.is_empty() {
            let cols: Vec<String> = columns.iter().map(|c| dialect.quote_ident(&c.name)).collect();
            let vals: Vec<String> = columns
                .iter()
                .enumerate()
                .map(|(i, _)| dialect.format_literal(row.get(i).unwrap_or(&DbValue::Null)))
                .collect();
            reverse.push(format!(
                "INSERT INTO {target} ({}) VALUES ({});",
                cols.join(", "),
                vals.join(", ")
            ));
        } else {
            let sets: Vec<String> = columns
                .iter()
                .enumerate()
                .filter(|(i, _)| !pk_indices.contains(i))
                .map(|(i, c)| {
                    format!(
                        "{} = {}",
                        dialect.quote_ident(&c.name),
                        dialect.format_literal(row.get(i).unwrap_or(&DbValue::Null))
                    )
                })
                .collect();
            let wheres: Vec<String> = pk_indices
                .iter()
                .map(|&i| {
                    let col = dialect.quote_ident(&columns[i].name);
                    let val = row.get(i).unwrap_or(&DbValue::Null);
                    if val.is_null() {
                        format!("{col} IS NULL")
                    } else {
                        format!("{col} = {}", dialect.format_literal(val))
                    }
                })
                .collect();
            if !sets.is_empty() && !wheres.is_empty() {
                reverse.push(format!(
                    "UPDATE {target} SET {} WHERE {};",
                    sets.join(", "),
                    wheres.join(" AND ")
                ));
            }
        }
    }

    reverse
}

/// Builds a read-only SELECT query to snapshot rows affected by Safe Edit UPDATE/DELETE mutations.
pub fn build_safe_edit_snapshot_query(
    dialect: SqlDialectKind,
    schema: Option<&str>,
    table: &str,
    mutations: &[RowMutation],
    max_rows: usize,
) -> Option<(String, &'static str)> {
    let mut predicates = Vec::new();
    let mut has_delete = false;

    for m in mutations {
        let key_map: Option<&BTreeMap<String, DbValue>> = match m {
            RowMutation::Update { key_values, .. } => Some(key_values),
            RowMutation::Delete { key_values } => {
                has_delete = true;
                Some(key_values)
            }
            RowMutation::Insert { .. } => None,
        };
        if let Some(keys) = key_map {
            if keys.is_empty() {
                continue;
            }
            let cond = keys
                .iter()
                .map(|(col, val)| {
                    let q = dialect.quote_ident(col);
                    if val.is_null() {
                        format!("{q} IS NULL")
                    } else {
                        format!("{q} = {}", dialect.format_literal(val))
                    }
                })
                .collect::<Vec<_>>()
                .join(" AND ");
            predicates.push(format!("({cond})"));
        }
    }

    if predicates.is_empty() {
        return None;
    }

    let target = dialect.qualify_table(schema, table);
    let where_part = predicates.join(" OR ");
    let sql = match dialect {
        SqlDialectKind::MsSql => format!("SELECT TOP {max_rows} * FROM {target} WHERE {where_part}"),
        _ => format!("SELECT * FROM {target} WHERE {where_part} LIMIT {max_rows}"),
    };
    Some((sql, if has_delete { "delete" } else { "update" }))
}
