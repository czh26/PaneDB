use panedb_core::{ExplainNode, ExplainReport};
use serde_json::Value;

use crate::dialect::SqlDialectKind;

/// Returns the dialect-appropriate EXPLAIN query wrapper for JSON plan visualization.
pub fn build_explain_sql(dialect: SqlDialectKind, sql: &str) -> String {
    let trimmed = sql.trim().trim_end_matches(';');
    match dialect {
        SqlDialectKind::Postgres => format!("EXPLAIN (FORMAT JSON) {trimmed}"),
        SqlDialectKind::MySql => format!("EXPLAIN FORMAT=JSON {trimmed}"),
        SqlDialectKind::MsSql => format!("EXPLAIN {trimmed}"),
    }
}

/// Parses PostgreSQL or MySQL JSON EXPLAIN output into a visual tree with full-scan warnings.
pub fn parse_explain_output(
    dialect: SqlDialectKind,
    raw_output: &str,
    elapsed_ms: u64,
) -> ExplainReport {
    let mut warnings = Vec::new();
    let dialect_name = match dialect {
        SqlDialectKind::Postgres => "PostgreSQL",
        SqlDialectKind::MySql => "MySQL",
        SqlDialectKind::MsSql => "SQL Server",
    }
    .to_string();

    if let Ok(json) = serde_json::from_str::<Value>(raw_output.trim()) {
        let roots = match dialect {
            SqlDialectKind::Postgres => parse_pg_json(&json, &mut warnings),
            SqlDialectKind::MySql => parse_mysql_json(&json, &mut warnings),
            SqlDialectKind::MsSql => Vec::new(),
        };
        if !roots.is_empty() {
            return ExplainReport {
                dialect: dialect_name,
                roots,
                raw_output: raw_output.to_string(),
                warnings,
                elapsed_ms,
            };
        }
    }

    // Fallback: line-based tree for plain text EXPLAIN output
    let roots: Vec<ExplainNode> = raw_output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let warn = line.contains("Seq Scan") || line.contains("Table Scan");
            if warn {
                warnings.push(format!("Full scan detected: {}", line.trim()));
            }
            ExplainNode {
                label: line.trim().to_string(),
                relation: None,
                startup_cost: None,
                total_cost: None,
                plan_rows: None,
                filter: None,
                index_name: None,
                is_warning: warn,
                children: Vec::new(),
            }
        })
        .collect();

    ExplainReport {
        dialect: dialect_name,
        roots,
        raw_output: raw_output.to_string(),
        warnings,
        elapsed_ms,
    }
}

fn parse_pg_json(val: &Value, warnings: &mut Vec<String>) -> Vec<ExplainNode> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| item.get("Plan").map(|p| parse_pg_node(p, warnings)))
        .collect()
}

fn parse_pg_node(node: &Value, warnings: &mut Vec<String>) -> ExplainNode {
    let label = node
        .get("Node Type")
        .and_then(Value::as_str)
        .unwrap_or("Plan Node")
        .to_string();
    let relation = node
        .get("Relation Name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let startup_cost = node.get("Startup Cost").and_then(Value::as_f64);
    let total_cost = node.get("Total Cost").and_then(Value::as_f64);
    let plan_rows = node.get("Plan Rows").and_then(Value::as_u64);
    let filter = node
        .get("Filter")
        .or_else(|| node.get("Index Cond"))
        .or_else(|| node.get("Hash Cond"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let index_name = node
        .get("Index Name")
        .and_then(Value::as_str)
        .map(str::to_string);

    let is_warning = label == "Seq Scan" && plan_rows.unwrap_or(0) >= 500;
    if is_warning {
        warnings.push(format!(
            "Sequential full-table scan on '{}' (~{} rows)",
            relation.as_deref().unwrap_or("table"),
            plan_rows.unwrap_or(0)
        ));
    }

    let children = node
        .get("Plans")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(|c| parse_pg_node(c, warnings)).collect())
        .unwrap_or_default();

    ExplainNode {
        label,
        relation,
        startup_cost,
        total_cost,
        plan_rows,
        filter,
        index_name,
        is_warning,
        children,
    }
}

fn parse_mysql_json(val: &Value, warnings: &mut Vec<String>) -> Vec<ExplainNode> {
    let Some(qb) = val.get("query_block") else {
        return Vec::new();
    };
    let mut children = Vec::new();
    collect_mysql_tables(qb, &mut children, warnings);
    let total_cost = qb
        .get("cost_info")
        .and_then(|c| c.get("query_cost"))
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<f64>().ok());

    vec![ExplainNode {
        label: "Query Block".into(),
        relation: None,
        startup_cost: None,
        total_cost,
        plan_rows: None,
        filter: None,
        index_name: None,
        is_warning: false,
        children,
    }]
}

fn collect_mysql_tables(val: &Value, out: &mut Vec<ExplainNode>, warnings: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            if let Some(tbl) = map.get("table") {
                let relation = tbl
                    .get("table_name")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let access = tbl
                    .get("access_type")
                    .and_then(Value::as_str)
                    .unwrap_or("scan");
                let plan_rows = tbl.get("rows_examined_per_scan").and_then(Value::as_u64);
                let index_name = tbl.get("key").and_then(Value::as_str).map(str::to_string);
                let filter = tbl
                    .get("attached_condition")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let total_cost = tbl
                    .get("cost_info")
                    .and_then(|c| c.get("eval_cost").or_else(|| c.get("read_cost")))
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok());

                let is_warning = access.eq_ignore_ascii_case("ALL");
                if is_warning {
                    warnings.push(format!(
                        "Full table scan (ALL) on '{}' (~{} rows)",
                        relation.as_deref().unwrap_or("table"),
                        plan_rows.unwrap_or(0)
                    ));
                }

                out.push(ExplainNode {
                    label: format!("Table Access ({access})"),
                    relation,
                    startup_cost: None,
                    total_cost,
                    plan_rows,
                    filter,
                    index_name,
                    is_warning,
                    children: Vec::new(),
                });
            }
            for (k, v) in map {
                if k != "table" {
                    collect_mysql_tables(v, out, warnings);
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_mysql_tables(item, out, warnings);
            }
        }
        _ => {}
    }
}
