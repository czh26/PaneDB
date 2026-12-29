use panedb_core::{PaneError, PaneResult};
use sqlparser::ast::{Query, SetExpr, Statement};
use sqlparser::dialect::{Dialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect};
use sqlparser::parser::Parser;

use crate::dialect::SqlDialectKind;

pub fn dialect_box(kind: SqlDialectKind) -> Box<dyn Dialect> {
    match kind {
        SqlDialectKind::Postgres => Box::new(PostgreSqlDialect {}),
        SqlDialectKind::MySql => Box::new(MySqlDialect {}),
        SqlDialectKind::MsSql => Box::new(MsSqlDialect {}),
    }
}

pub fn parse_statements(sql: &str, kind: SqlDialectKind) -> Result<Vec<Statement>, String> {
    let dialect = dialect_box(kind);
    Parser::parse_sql(dialect.as_ref(), sql).map_err(|e| e.to_string())
}

/// Splits a multi-statement SQL script into individual non-empty statements
/// while respecting string literals, quoted identifiers, dollar-quoted strings, and comments.
pub fn split_statements(sql: &str, kind: SqlDialectKind) -> Vec<String> {
    if let Ok(stmts) = parse_statements(sql, kind) {
        if !stmts.is_empty() {
            return stmts.into_iter().map(|s| s.to_string()).collect();
        }
    }
    fallback_split_statements(sql)
}

fn fallback_split_statements(sql: &str) -> Vec<String> {
    let mut results = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_backtick = false;
    let mut in_line_comment = false;
    let mut in_block_comment = false;

    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();

        if in_line_comment {
            current.push(c);
            if c == '\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if in_block_comment {
            current.push(c);
            if c == '*' && next == Some('/') {
                current.push('/');
                in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }

        if !in_single && !in_double && !in_backtick {
            if c == '-' && next == Some('-') {
                in_line_comment = true;
                current.push(c);
                current.push('-');
                i += 2;
                continue;
            }
            if c == '/' && next == Some('*') {
                in_block_comment = true;
                current.push(c);
                current.push('*');
                i += 2;
                continue;
            }
        }

        if c == '\'' && !in_double && !in_backtick {
            current.push(c);
            if in_single && next == Some('\'') {
                current.push('\'');
                i += 2;
                continue;
            }
            in_single = !in_single;
            i += 1;
            continue;
        }
        if c == '"' && !in_single && !in_backtick {
            in_double = !in_double;
            current.push(c);
            i += 1;
            continue;
        }
        if c == '`' && !in_single && !in_double {
            in_backtick = !in_backtick;
            current.push(c);
            i += 1;
            continue;
        }

        if c == ';' && !in_single && !in_double && !in_backtick {
            let trimmed = current.trim();
            if !trimmed.is_empty() {
                results.push(trimmed.to_string());
            }
            current.clear();
            i += 1;
            continue;
        }

        current.push(c);
        i += 1;
    }

    let trimmed = current.trim();
    if !trimmed.is_empty() {
        results.push(trimmed.to_string());
    }
    results
}

/// Strict fail-closed AST read-only guard.
/// Blocks DML/DDL, multi-statement injection, and write-inside-CTE bypasses.
pub struct ReadOnlyGuard;

impl ReadOnlyGuard {
    pub fn check(sql: &str, kind: SqlDialectKind) -> PaneResult<()> {
        let trimmed = sql.trim();
        if trimmed.is_empty() {
            return Ok(());
        }

        let stmts = parse_statements(trimmed, kind).map_err(|parse_err| {
            PaneError::ReadOnlyViolation(format!(
                "Could not verify SQL as read-only (parser rejected): {parse_err}"
            ))
        })?;

        if stmts.is_empty() {
            return Ok(());
        }

        for stmt in &stmts {
            if !is_statement_read_only(stmt) {
                return Err(PaneError::ReadOnlyViolation(format!(
                    "Statement is not permitted in read-only mode: {}",
                    truncate_preview(&stmt.to_string(), 120)
                )));
            }
        }
        Ok(())
    }
}

fn is_statement_read_only(stmt: &Statement) -> bool {
    match stmt {
        Statement::Query(query) => is_query_read_only(query),
        Statement::Explain { statement, .. } => is_statement_read_only(statement),
        Statement::ExplainTable { .. }
        | Statement::ShowTables { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowVariable { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowFunctions { .. }
        | Statement::ShowCollation { .. } => true,
        _ => false,
    }
}

fn is_query_read_only(query: &Query) -> bool {
    if let Some(with) = &query.with {
        for cte in &with.cte_tables {
            if !is_query_read_only(&cte.query) {
                return false;
            }
        }
    }
    is_set_expr_read_only(&query.body)
}

fn is_set_expr_read_only(expr: &SetExpr) -> bool {
    match expr {
        SetExpr::Select(select) => select.into.is_none(),
        SetExpr::Query(q) => is_query_read_only(q),
        SetExpr::SetOperation { left, right, .. } => {
            is_set_expr_read_only(left) && is_set_expr_read_only(right)
        }
        SetExpr::Values(_) | SetExpr::Table(_) => true,
        _ => false,
    }
}

fn truncate_preview(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}
