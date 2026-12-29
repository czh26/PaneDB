use panedb_core::{MutationPreview, PaneError, PaneResult, RowMutation};

use crate::dialect::SqlDialectKind;

/// Generates dialect-safe SQL statements for Safe Edit preview and transactional commit.
pub fn build_mutation_preview(
    dialect: SqlDialectKind,
    schema: Option<&str>,
    table: &str,
    mutations: &[RowMutation],
) -> PaneResult<MutationPreview> {
    if mutations.is_empty() {
        return Ok(MutationPreview {
            statements: Vec::new(),
            warnings: Vec::new(),
            total_operations: 0,
        });
    }

    let target = dialect.qualify_table(schema, table);
    let mut statements = Vec::with_capacity(mutations.len());
    let mut warnings = Vec::new();

    for (idx, mutation) in mutations.iter().enumerate() {
        match mutation {
            RowMutation::Insert { values } => {
                if values.is_empty() {
                    statements.push(format!("INSERT INTO {target} DEFAULT VALUES"));
                } else {
                    let cols: Vec<String> =
                        values.keys().map(|c| dialect.quote_ident(c)).collect();
                    let vals: Vec<String> = values
                        .values()
                        .map(|v| dialect.format_literal(v))
                        .collect();
                    statements.push(format!(
                        "INSERT INTO {target} ({}) VALUES ({})",
                        cols.join(", "),
                        vals.join(", ")
                    ));
                }
            }
            RowMutation::Update {
                key_values,
                changes,
            } => {
                if key_values.is_empty() {
                    return Err(PaneError::InvalidInput(format!(
                        "Mutation #{}: UPDATE refused because no primary/identifying key was provided",
                        idx + 1
                    )));
                }
                if changes.is_empty() {
                    warnings.push(format!("Mutation #{}: skipped empty UPDATE", idx + 1));
                    continue;
                }
                let set_clause: Vec<String> = changes
                    .iter()
                    .map(|(col, val)| {
                        format!(
                            "{} = {}",
                            dialect.quote_ident(col),
                            dialect.format_literal(val)
                        )
                    })
                    .collect();
                let where_clause = build_key_where(dialect, key_values);
                statements.push(format!(
                    "UPDATE {target} SET {} WHERE {where_clause}",
                    set_clause.join(", ")
                ));
            }
            RowMutation::Delete { key_values } => {
                if key_values.is_empty() {
                    return Err(PaneError::InvalidInput(format!(
                        "Mutation #{}: DELETE refused because no primary/identifying key was provided",
                        idx + 1
                    )));
                }
                let where_clause = build_key_where(dialect, key_values);
                statements.push(format!("DELETE FROM {target} WHERE {where_clause}"));
            }
        }
    }

    Ok(MutationPreview {
        total_operations: statements.len(),
        statements,
        warnings,
    })
}

fn build_key_where(
    dialect: SqlDialectKind,
    key_values: &std::collections::BTreeMap<String, panedb_core::DbValue>,
) -> String {
    key_values
        .iter()
        .map(|(col, val)| {
            let quoted = dialect.quote_ident(col);
            if val.is_null() {
                format!("{quoted} IS NULL")
            } else {
                format!("{quoted} = {}", dialect.format_literal(val))
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}
