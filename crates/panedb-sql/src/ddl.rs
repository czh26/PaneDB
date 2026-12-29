use panedb_core::{AlterTableOp, ColumnDesignSpec, CreateTableDesign, PaneError, PaneResult};

use crate::dialect::{quote_string, SqlDialectKind};

/// Generates dialect-accurate `CREATE TABLE` DDL from visual Table Designer specs.
pub fn build_create_table_ddl(
    dialect: SqlDialectKind,
    design: &CreateTableDesign,
) -> PaneResult<Vec<String>> {
    if design.table_name.trim().is_empty() {
        return Err(PaneError::InvalidInput("Table name cannot be empty".into()));
    }
    if design.columns.is_empty() {
        return Err(PaneError::InvalidInput(
            "Table must have at least one column".into(),
        ));
    }

    let target = dialect.qualify_table(design.schema.as_deref(), design.table_name.trim());
    let mut defs = Vec::with_capacity(design.columns.len() + 1);
    let mut pks = Vec::new();
    let mut extra_statements = Vec::new();

    for col in &design.columns {
        if col.name.trim().is_empty() {
            return Err(PaneError::InvalidInput("Column name cannot be empty".into()));
        }
        defs.push(format!("  {}", format_column_def(dialect, col)));
        if col.is_primary_key {
            pks.push(dialect.quote_ident(col.name.trim()));
        }
        if dialect == SqlDialectKind::Postgres {
            if let Some(comment) = col.comment.as_deref().filter(|c| !c.trim().is_empty()) {
                extra_statements.push(format!(
                    "COMMENT ON COLUMN {target}.{} IS {};",
                    dialect.quote_ident(col.name.trim()),
                    quote_string(comment.trim())
                ));
            }
        }
    }

    if !pks.is_empty() {
        defs.push(format!("  PRIMARY KEY ({})", pks.join(", ")));
    }

    let mut stmts = vec![format!("CREATE TABLE {target} (\n{}\n);", defs.join(",\n"))];
    stmts.extend(extra_statements);
    Ok(stmts)
}

/// Generates dialect-accurate `ALTER TABLE` / `CREATE INDEX` statements for visual table editing.
pub fn build_alter_table_ddl(
    dialect: SqlDialectKind,
    schema: Option<&str>,
    table: &str,
    ops: &[AlterTableOp],
) -> PaneResult<Vec<String>> {
    if ops.is_empty() {
        return Ok(Vec::new());
    }
    let target = dialect.qualify_table(schema, table);
    let mut stmts = Vec::with_capacity(ops.len());

    for op in ops {
        match op {
            AlterTableOp::AddColumn { column } => {
                let col_def = format_column_def(dialect, column);
                match dialect {
                    SqlDialectKind::MsSql => {
                        stmts.push(format!("ALTER TABLE {target} ADD {col_def};"));
                    }
                    _ => {
                        stmts.push(format!("ALTER TABLE {target} ADD COLUMN {col_def};"));
                    }
                }
            }
            AlterTableOp::DropColumn { name } => {
                let q = dialect.quote_ident(name.trim());
                stmts.push(format!("ALTER TABLE {target} DROP COLUMN {q};"));
            }
            AlterTableOp::RenameColumn { old_name, new_name } => {
                let o = dialect.quote_ident(old_name.trim());
                let n = dialect.quote_ident(new_name.trim());
                match dialect {
                    SqlDialectKind::MsSql => {
                        let qualified = match schema.filter(|s| !s.is_empty()) {
                            Some(s) => format!("{s}.{table}.{}", old_name.trim()),
                            None => format!("{table}.{}", old_name.trim()),
                        };
                        stmts.push(format!(
                            "EXEC sp_rename {}, {}, 'COLUMN';",
                            quote_string(&qualified),
                            quote_string(new_name.trim())
                        ));
                    }
                    _ => {
                        stmts.push(format!("ALTER TABLE {target} RENAME COLUMN {o} TO {n};"));
                    }
                }
            }
            AlterTableOp::AlterColumnType {
                name,
                new_type,
                nullable,
            } => {
                let q = dialect.quote_ident(name.trim());
                let null_sql = if *nullable { "NULL" } else { "NOT NULL" };
                match dialect {
                    SqlDialectKind::Postgres => {
                        stmts.push(format!(
                            "ALTER TABLE {target} ALTER COLUMN {q} TYPE {new_type};"
                        ));
                        let null_action = if *nullable { "DROP NOT NULL" } else { "SET NOT NULL" };
                        stmts.push(format!(
                            "ALTER TABLE {target} ALTER COLUMN {q} {null_action};"
                        ));
                    }
                    SqlDialectKind::MySql => {
                        stmts.push(format!(
                            "ALTER TABLE {target} MODIFY COLUMN {q} {new_type} {null_sql};"
                        ));
                    }
                    SqlDialectKind::MsSql => {
                        stmts.push(format!(
                            "ALTER TABLE {target} ALTER COLUMN {q} {new_type} {null_sql};"
                        ));
                    }
                }
            }
            AlterTableOp::AddIndex {
                name,
                columns,
                unique,
            } => {
                if columns.is_empty() {
                    return Err(PaneError::InvalidInput(
                        "Index must specify at least one column".into(),
                    ));
                }
                let idx_name = dialect.quote_ident(name.trim());
                let cols: Vec<String> = columns.iter().map(|c| dialect.quote_ident(c)).collect();
                let uniq = if *unique { "UNIQUE " } else { "" };
                stmts.push(format!(
                    "CREATE {uniq}INDEX {idx_name} ON {target} ({});",
                    cols.join(", ")
                ));
            }
            AlterTableOp::DropIndex { name } => {
                let idx_name = dialect.quote_ident(name.trim());
                match dialect {
                    SqlDialectKind::MySql => {
                        stmts.push(format!("DROP INDEX {idx_name} ON {target};"));
                    }
                    SqlDialectKind::MsSql => {
                        stmts.push(format!("DROP INDEX {idx_name} ON {target};"));
                    }
                    SqlDialectKind::Postgres => {
                        let qualified_idx = dialect.qualify_table(schema, name.trim());
                        stmts.push(format!("DROP INDEX {qualified_idx};"));
                    }
                }
            }
        }
    }

    Ok(stmts)
}

fn format_column_def(dialect: SqlDialectKind, col: &ColumnDesignSpec) -> String {
    let q = dialect.quote_ident(col.name.trim());
    let mut ty = col.data_type.trim().to_string();
    let mut parts = vec![q];

    if col.is_auto_increment {
        match dialect {
            SqlDialectKind::Postgres => {
                if !ty.to_ascii_lowercase().contains("serial") {
                    parts.push(ty);
                    parts.push("GENERATED BY DEFAULT AS IDENTITY".into());
                } else {
                    parts.push(ty);
                }
            }
            SqlDialectKind::MySql => {
                parts.push(ty);
                parts.push("AUTO_INCREMENT".into());
            }
            SqlDialectKind::MsSql => {
                if ty.is_empty() {
                    ty = "BIGINT".into();
                }
                parts.push(ty);
                parts.push("IDENTITY(1,1)".into());
            }
        }
    } else {
        parts.push(ty);
    }

    if !col.nullable {
        parts.push("NOT NULL".into());
    }
    if let Some(def) = col.default_value.as_deref().filter(|d| !d.trim().is_empty()) {
        parts.push(format!("DEFAULT {}", def.trim()));
    }
    if dialect == SqlDialectKind::MySql {
        if let Some(comment) = col.comment.as_deref().filter(|c| !c.trim().is_empty()) {
            parts.push(format!("COMMENT {}", quote_string(comment.trim())));
        }
    }

    parts.join(" ")
}
