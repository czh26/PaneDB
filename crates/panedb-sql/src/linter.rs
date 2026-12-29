use serde::{Deserialize, Serialize};
use sqlparser::ast::{FromTable, Statement};

use crate::dialect::SqlDialectKind;
use crate::guard::parse_statements;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Danger,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SqlDiagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    pub statement_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreflightPlan {
    pub count_sql: String,
    pub sample_sql: String,
    pub target_table: String,
}

/// Real-time SQL danger linter for the CodeMirror editor and pre-execution safety banners.
pub fn lint_sql(sql: &str, kind: SqlDialectKind) -> Vec<SqlDiagnostic> {
    let mut diagnostics = Vec::new();
    let Ok(stmts) = parse_statements(sql, kind) else {
        return diagnostics;
    };

    for (idx, stmt) in stmts.iter().enumerate() {
        match stmt {
            Statement::Delete(del) => {
                if del.selection.is_none() {
                    diagnostics.push(SqlDiagnostic {
                        severity: DiagnosticSeverity::Danger,
                        code: "DELETE_NO_WHERE".into(),
                        message: "DELETE without WHERE clause will remove every row in the table"
                            .into(),
                        statement_index: idx,
                    });
                }
            }
            Statement::Update { selection, .. } => {
                if selection.is_none() {
                    diagnostics.push(SqlDiagnostic {
                        severity: DiagnosticSeverity::Danger,
                        code: "UPDATE_NO_WHERE".into(),
                        message: "UPDATE without WHERE clause will overwrite every row in the table"
                            .into(),
                        statement_index: idx,
                    });
                }
            }
            Statement::Drop { object_type, .. } => {
                diagnostics.push(SqlDiagnostic {
                    severity: DiagnosticSeverity::Danger,
                    code: "DROP_OBJECT".into(),
                    message: format!("DROP {object_type} permanently deletes schema objects"),
                    statement_index: idx,
                });
            }
            Statement::Truncate { .. } => {
                diagnostics.push(SqlDiagnostic {
                    severity: DiagnosticSeverity::Danger,
                    code: "TRUNCATE_TABLE".into(),
                    message: "TRUNCATE removes all rows and cannot always be rolled back".into(),
                    statement_index: idx,
                });
            }
            Statement::AlterTable { .. } => {
                let msg = if kind == SqlDialectKind::MySql {
                    "ALTER TABLE in MySQL causes an implicit commit and cannot be rolled back"
                } else {
                    "ALTER TABLE modifies table schema and may acquire heavy locks"
                };
                diagnostics.push(SqlDiagnostic {
                    severity: DiagnosticSeverity::Warning,
                    code: "ALTER_TABLE".into(),
                    message: msg.into(),
                    statement_index: idx,
                });
            }
            _ => {}
        }
    }

    diagnostics
}

/// Converts UPDATE / DELETE statements into read-only Pre-flight COUNT + 5-row sample queries
/// (used by Safe Edit and M2 AI Change Proposal pre-flight inspection).
pub fn build_preflight_queries(sql: &str, kind: SqlDialectKind) -> Vec<PreflightPlan> {
    let mut plans = Vec::new();
    let Ok(stmts) = parse_statements(sql, kind) else {
        return plans;
    };

    for stmt in stmts {
        match stmt {
            Statement::Update {
                table, selection, ..
            } => {
                let target = table.to_string();
                let where_part = selection
                    .map(|s| format!(" WHERE {s}"))
                    .unwrap_or_default();
                plans.push(make_preflight_plan(kind, &target, &where_part));
            }
            Statement::Delete(del) => {
                let tables = match del.from {
                    FromTable::WithFromKeyword(t) | FromTable::WithoutKeyword(t) => t,
                };
                if let Some(first) = tables.first() {
                    let target = first.to_string();
                    let where_part = del
                        .selection
                        .map(|s| format!(" WHERE {s}"))
                        .unwrap_or_default();
                    plans.push(make_preflight_plan(kind, &target, &where_part));
                }
            }
            _ => {}
        }
    }

    plans
}

fn make_preflight_plan(kind: SqlDialectKind, target: &str, where_part: &str) -> PreflightPlan {
    let count_sql = format!("SELECT COUNT(*) FROM {target}{where_part}");
    let sample_sql = match kind {
        SqlDialectKind::MsSql => format!("SELECT TOP 5 * FROM {target}{where_part}"),
        _ => format!("SELECT * FROM {target}{where_part} LIMIT 5"),
    };
    PreflightPlan {
        count_sql,
        sample_sql,
        target_table: target.to_string(),
    }
}
