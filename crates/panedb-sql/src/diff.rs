use std::collections::{BTreeMap, HashMap, HashSet};

use panedb_core::{
    AlterTableOp, CellDiffDetail, ColumnDesignSpec, ColumnDiffItem, ColumnMeta, DataDiffReport,
    DataDiffRow, DbValue, DiffStatus, IndexDiffItem, IndexMeta, SchemaDiffReport, TableSchema,
};

use crate::ddl::build_alter_table_ddl;
use crate::dialect::SqlDialectKind;

const MAX_SYNC_DATA_STATEMENTS: usize = 500;

/// Compares two relational table schemas and builds directional migration DDL previews.
pub fn compare_table_schemas(
    left: &TableSchema,
    right: &TableSchema,
    left_dialect: SqlDialectKind,
    right_dialect: SqlDialectKind,
    left_label: String,
    right_label: String,
) -> SchemaDiffReport {
    let left_cols: HashMap<String, &ColumnMeta> = left
        .columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();
    let right_cols: HashMap<String, &ColumnMeta> = right
        .columns
        .iter()
        .map(|c| (c.name.to_ascii_lowercase(), c))
        .collect();

    let mut ordered_col_keys: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for c in &left.columns {
        let k = c.name.to_ascii_lowercase();
        if seen.insert(k.clone()) {
            ordered_col_keys.push(k);
        }
    }
    for c in &right.columns {
        let k = c.name.to_ascii_lowercase();
        if seen.insert(k.clone()) {
            ordered_col_keys.push(k);
        }
    }

    let mut column_diffs = Vec::with_capacity(ordered_col_keys.len());
    let mut identical_columns = 0usize;
    let mut only_left_columns = 0usize;
    let mut only_right_columns = 0usize;
    let mut modified_columns = 0usize;

    let mut ops_left_to_right: Vec<AlterTableOp> = Vec::new();
    let mut ops_right_to_left: Vec<AlterTableOp> = Vec::new();
    let mut warnings = Vec::new();

    for key in ordered_col_keys {
        let l = left_cols.get(&key).copied();
        let r = right_cols.get(&key).copied();
        match (l, r) {
            (Some(lc), Some(rc)) => {
                let changes = diff_column_meta(lc, rc);
                if changes.is_empty() {
                    identical_columns += 1;
                    column_diffs.push(ColumnDiffItem {
                        column_name: lc.name.clone(),
                        status: DiffStatus::Identical,
                        left: Some(lc.clone()),
                        right: Some(rc.clone()),
                        changes,
                    });
                } else {
                    modified_columns += 1;
                    if normalize_type(&lc.data_type) != normalize_type(&rc.data_type)
                        || lc.nullable != rc.nullable
                    {
                        ops_left_to_right.push(AlterTableOp::AlterColumnType {
                            name: rc.name.clone(),
                            new_type: lc.data_type.clone(),
                            nullable: lc.nullable,
                        });
                        ops_right_to_left.push(AlterTableOp::AlterColumnType {
                            name: lc.name.clone(),
                            new_type: rc.data_type.clone(),
                            nullable: rc.nullable,
                        });
                    }
                    if lc.is_primary_key != rc.is_primary_key {
                        warnings.push(format!(
                            "Column '{}' primary key flag differs (left={}, right={}); adjust PK constraint manually.",
                            lc.name, lc.is_primary_key, rc.is_primary_key
                        ));
                    }
                    column_diffs.push(ColumnDiffItem {
                        column_name: lc.name.clone(),
                        status: DiffStatus::Modified,
                        left: Some(lc.clone()),
                        right: Some(rc.clone()),
                        changes,
                    });
                }
            }
            (Some(lc), None) => {
                only_left_columns += 1;
                ops_left_to_right.push(AlterTableOp::AddColumn {
                    column: col_meta_to_design(lc),
                });
                ops_right_to_left.push(AlterTableOp::DropColumn {
                    name: lc.name.clone(),
                });
                column_diffs.push(ColumnDiffItem {
                    column_name: lc.name.clone(),
                    status: DiffStatus::OnlyInLeft,
                    left: Some(lc.clone()),
                    right: None,
                    changes: vec!["Present only in Left table".into()],
                });
            }
            (None, Some(rc)) => {
                only_right_columns += 1;
                ops_left_to_right.push(AlterTableOp::DropColumn {
                    name: rc.name.clone(),
                });
                ops_right_to_left.push(AlterTableOp::AddColumn {
                    column: col_meta_to_design(rc),
                });
                warnings.push(format!(
                    "Sync Left → Right drops column '{}' on Right table; verify no data loss before running.",
                    rc.name
                ));
                column_diffs.push(ColumnDiffItem {
                    column_name: rc.name.clone(),
                    status: DiffStatus::OnlyInRight,
                    left: None,
                    right: Some(rc.clone()),
                    changes: vec!["Present only in Right table".into()],
                });
            }
            (None, None) => {}
        }
    }

    // Index comparison
    let left_idx: HashMap<String, &IndexMeta> = left
        .indexes
        .iter()
        .map(|i| (i.name.to_ascii_lowercase(), i))
        .collect();
    let right_idx: HashMap<String, &IndexMeta> = right
        .indexes
        .iter()
        .map(|i| (i.name.to_ascii_lowercase(), i))
        .collect();

    let mut ordered_idx_keys = Vec::new();
    let mut seen_idx = HashSet::new();
    for idx in &left.indexes {
        let k = idx.name.to_ascii_lowercase();
        if seen_idx.insert(k.clone()) {
            ordered_idx_keys.push(k);
        }
    }
    for idx in &right.indexes {
        let k = idx.name.to_ascii_lowercase();
        if seen_idx.insert(k.clone()) {
            ordered_idx_keys.push(k);
        }
    }

    let mut index_diffs = Vec::with_capacity(ordered_idx_keys.len());
    for key in ordered_idx_keys {
        let l = left_idx.get(&key).copied();
        let r = right_idx.get(&key).copied();
        match (l, r) {
            (Some(li), Some(ri)) => {
                let mut changes = Vec::new();
                let l_cols: Vec<String> = li.columns.iter().map(|s| s.to_ascii_lowercase()).collect();
                let r_cols: Vec<String> = ri.columns.iter().map(|s| s.to_ascii_lowercase()).collect();
                if l_cols != r_cols {
                    changes.push(format!(
                        "columns: ({}) -> ({})",
                        li.columns.join(", "),
                        ri.columns.join(", ")
                    ));
                }
                if li.is_unique != ri.is_unique {
                    changes.push(format!("unique: {} -> {}", li.is_unique, ri.is_unique));
                }
                if li.is_primary != ri.is_primary {
                    changes.push(format!("primary: {} -> {}", li.is_primary, ri.is_primary));
                }
                let status = if changes.is_empty() {
                    DiffStatus::Identical
                } else {
                    if !li.is_primary && !ri.is_primary {
                        ops_left_to_right.push(AlterTableOp::DropIndex {
                            name: ri.name.clone(),
                        });
                        ops_left_to_right.push(AlterTableOp::AddIndex {
                            name: li.name.clone(),
                            columns: li.columns.clone(),
                            unique: li.is_unique,
                        });
                    }
                    DiffStatus::Modified
                };
                index_diffs.push(IndexDiffItem {
                    index_name: li.name.clone(),
                    status,
                    left: Some(li.clone()),
                    right: Some(ri.clone()),
                    changes,
                });
            }
            (Some(li), None) => {
                if !li.is_primary {
                    ops_left_to_right.push(AlterTableOp::AddIndex {
                        name: li.name.clone(),
                        columns: li.columns.clone(),
                        unique: li.is_unique,
                    });
                    ops_right_to_left.push(AlterTableOp::DropIndex {
                        name: li.name.clone(),
                    });
                }
                index_diffs.push(IndexDiffItem {
                    index_name: li.name.clone(),
                    status: DiffStatus::OnlyInLeft,
                    left: Some(li.clone()),
                    right: None,
                    changes: vec!["Present only in Left table".into()],
                });
            }
            (None, Some(ri)) => {
                if !ri.is_primary {
                    ops_left_to_right.push(AlterTableOp::DropIndex {
                        name: ri.name.clone(),
                    });
                    ops_right_to_left.push(AlterTableOp::AddIndex {
                        name: ri.name.clone(),
                        columns: ri.columns.clone(),
                        unique: ri.is_unique,
                    });
                }
                index_diffs.push(IndexDiffItem {
                    index_name: ri.name.clone(),
                    status: DiffStatus::OnlyInRight,
                    left: None,
                    right: Some(ri.clone()),
                    changes: vec!["Present only in Right table".into()],
                });
            }
            (None, None) => {}
        }
    }

    let sync_left_to_right_sql = if ops_left_to_right.is_empty() {
        Vec::new()
    } else {
        build_alter_table_ddl(
            right_dialect,
            right.schema.as_deref(),
            &right.name,
            &ops_left_to_right,
        )
        .unwrap_or_default()
    };

    let sync_right_to_left_sql = if ops_right_to_left.is_empty() {
        Vec::new()
    } else {
        build_alter_table_ddl(
            left_dialect,
            left.schema.as_deref(),
            &left.name,
            &ops_right_to_left,
        )
        .unwrap_or_default()
    };

    SchemaDiffReport {
        left_label,
        right_label,
        target_dialect: format!("{right_dialect:?}"),
        columns: column_diffs,
        indexes: index_diffs,
        identical_columns,
        only_left_columns,
        only_right_columns,
        modified_columns,
        sync_left_to_right_sql,
        sync_right_to_left_sql,
        warnings,
    }
}

/// Aligns and compares row data from two tables by primary key (or explicit key columns),
/// producing cell-level diffs and preview sync SQL (Left -> Right).
#[allow(clippy::too_many_arguments)]
pub fn compare_table_rows(
    left_schema: &TableSchema,
    left_rows: &[Vec<DbValue>],
    right_schema: &TableSchema,
    right_rows: &[Vec<DbValue>],
    right_dialect: SqlDialectKind,
    explicit_keys: &[String],
    left_label: String,
    right_label: String,
    truncated: bool,
    elapsed_ms: u64,
) -> DataDiffReport {
    let mut warnings = Vec::new();

    let left_col_map: HashMap<String, usize> = left_schema
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.to_ascii_lowercase(), i))
        .collect();
    let right_col_map: HashMap<String, usize> = right_schema
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.to_ascii_lowercase(), i))
        .collect();

    // Common columns in Left's column order
    let mut common_cols: Vec<(String, usize, usize)> = Vec::new();
    for (li, col) in left_schema.columns.iter().enumerate() {
        let key = col.name.to_ascii_lowercase();
        if let Some(&ri) = right_col_map.get(&key) {
            common_cols.push((col.name.clone(), li, ri));
        }
    }

    if common_cols.len() < left_schema.columns.len()
        || common_cols.len() < right_schema.columns.len()
    {
        warnings.push(format!(
            "Tables have different column sets; comparing {} shared column(s).",
            common_cols.len()
        ));
    }

    // Choose key columns: explicit -> common PKs -> first common column
    let mut key_columns: Vec<String> = Vec::new();
    if !explicit_keys.is_empty() {
        for k in explicit_keys {
            let kl = k.to_ascii_lowercase();
            if left_col_map.contains_key(&kl) && right_col_map.contains_key(&kl) {
                if let Some((name, _, _)) =
                    common_cols.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(k))
                {
                    key_columns.push(name.clone());
                }
            }
        }
    }
    if key_columns.is_empty() {
        for col in &left_schema.columns {
            if col.is_primary_key && right_col_map.contains_key(&col.name.to_ascii_lowercase()) {
                key_columns.push(col.name.clone());
            }
        }
    }
    if key_columns.is_empty() {
        if let Some((first, _, _)) = common_cols.first() {
            key_columns.push(first.clone());
            warnings.push(format!(
                "No shared primary key found; aligning rows by first shared column '{}'.",
                first
            ));
        }
    }

    let key_common_indices: Vec<usize> = key_columns
        .iter()
        .filter_map(|k| {
            common_cols
                .iter()
                .position(|(name, _, _)| name.eq_ignore_ascii_case(k))
        })
        .collect();

    let project_left = |row: &[DbValue]| -> Vec<DbValue> {
        common_cols
            .iter()
            .map(|(_, li, _)| row.get(*li).cloned().unwrap_or(DbValue::Null))
            .collect()
    };
    let project_right = |row: &[DbValue]| -> Vec<DbValue> {
        common_cols
            .iter()
            .map(|(_, _, ri)| row.get(*ri).cloned().unwrap_or(DbValue::Null))
            .collect()
    };

    let mut left_dup = false;
    let mut right_dup = false;
    let left_map = index_projected_rows(left_rows, &project_left, &key_common_indices, &mut left_dup);
    let right_map =
        index_projected_rows(right_rows, &project_right, &key_common_indices, &mut right_dup);
    if left_dup || right_dup {
        warnings.push(
            "Duplicate alignment keys detected; duplicate rows were disambiguated with #N suffix."
                .into(),
        );
    }

    let mut all_keys: Vec<String> = Vec::new();
    let mut seen_keys = HashSet::new();
    for k in left_map.keys() {
        if seen_keys.insert(k.clone()) {
            all_keys.push(k.clone());
        }
    }
    for k in right_map.keys() {
        if seen_keys.insert(k.clone()) {
            all_keys.push(k.clone());
        }
    }

    let col_names: Vec<String> = common_cols.iter().map(|(n, _, _)| n.clone()).collect();
    let right_target = right_dialect.qualify_table(right_schema.schema.as_deref(), &right_schema.name);

    let mut diff_rows = Vec::with_capacity(all_keys.len());
    let mut identical_count = 0usize;
    let mut modified_count = 0usize;
    let mut only_left_count = 0usize;
    let mut only_right_count = 0usize;
    let mut sync_sql: Vec<String> = Vec::new();
    let mut sync_capped = false;

    for key in all_keys {
        let l = left_map.get(&key);
        let r = right_map.get(&key);
        match (l, r) {
            (Some((l_disp, l_vals)), Some((_, r_vals))) => {
                let mut changed_cells = Vec::new();
                for (ci, col_name) in col_names.iter().enumerate() {
                    let lv = l_vals.get(ci).unwrap_or(&DbValue::Null);
                    let rv = r_vals.get(ci).unwrap_or(&DbValue::Null);
                    if !db_values_equal(lv, rv) {
                        changed_cells.push(CellDiffDetail {
                            column_index: ci,
                            column_name: col_name.clone(),
                            left_value: lv.clone(),
                            right_value: rv.clone(),
                        });
                    }
                }
                if changed_cells.is_empty() {
                    identical_count += 1;
                    diff_rows.push(DataDiffRow {
                        key_display: l_disp.clone(),
                        status: DiffStatus::Identical,
                        left_values: Some(l_vals.clone()),
                        right_values: Some(r_vals.clone()),
                        changed_cells,
                    });
                } else {
                    modified_count += 1;
                    if sync_sql.len() < MAX_SYNC_DATA_STATEMENTS {
                        if let Some(stmt) = build_sync_update_sql(
                            right_dialect,
                            &right_target,
                            &col_names,
                            &key_common_indices,
                            r_vals,
                            &changed_cells,
                        ) {
                            sync_sql.push(stmt);
                        }
                    } else {
                        sync_capped = true;
                    }
                    diff_rows.push(DataDiffRow {
                        key_display: l_disp.clone(),
                        status: DiffStatus::Modified,
                        left_values: Some(l_vals.clone()),
                        right_values: Some(r_vals.clone()),
                        changed_cells,
                    });
                }
            }
            (Some((l_disp, l_vals)), None) => {
                only_left_count += 1;
                if sync_sql.len() < MAX_SYNC_DATA_STATEMENTS {
                    sync_sql.push(build_sync_insert_sql(
                        right_dialect,
                        &right_target,
                        &col_names,
                        l_vals,
                    ));
                } else {
                    sync_capped = true;
                }
                diff_rows.push(DataDiffRow {
                    key_display: l_disp.clone(),
                    status: DiffStatus::OnlyInLeft,
                    left_values: Some(l_vals.clone()),
                    right_values: None,
                    changed_cells: Vec::new(),
                });
            }
            (None, Some((r_disp, r_vals))) => {
                only_right_count += 1;
                if sync_sql.len() < MAX_SYNC_DATA_STATEMENTS {
                    if let Some(stmt) = build_sync_delete_sql(
                        right_dialect,
                        &right_target,
                        &col_names,
                        &key_common_indices,
                        r_vals,
                    ) {
                        sync_sql.push(stmt);
                    }
                } else {
                    sync_capped = true;
                }
                diff_rows.push(DataDiffRow {
                    key_display: r_disp.clone(),
                    status: DiffStatus::OnlyInRight,
                    left_values: None,
                    right_values: Some(r_vals.clone()),
                    changed_cells: Vec::new(),
                });
            }
            (None, None) => {}
        }
    }

    if sync_capped {
        warnings.push(format!(
            "Sync SQL preview capped at {MAX_SYNC_DATA_STATEMENTS} statements."
        ));
    }

    DataDiffReport {
        left_label,
        right_label,
        key_columns,
        columns: col_names,
        rows: diff_rows,
        identical_count,
        modified_count,
        only_left_count,
        only_right_count,
        left_scanned: left_rows.len(),
        right_scanned: right_rows.len(),
        truncated,
        sync_left_to_right_sql: sync_sql,
        elapsed_ms,
        warnings,
    }
}

fn index_projected_rows<F>(
    rows: &[Vec<DbValue>],
    projector: &F,
    key_indices: &[usize],
    saw_duplicate: &mut bool,
) -> BTreeMap<String, (String, Vec<DbValue>)>
where
    F: Fn(&[DbValue]) -> Vec<DbValue>,
{
    let mut map: BTreeMap<String, (String, Vec<DbValue>)> = BTreeMap::new();
    let mut counts: HashMap<String, usize> = HashMap::new();

    for (idx, row) in rows.iter().enumerate() {
        let projected = projector(row);
        let (base_key, base_disp) = if key_indices.is_empty() {
            (format!("row:{idx}"), format!("#{}", idx + 1))
        } else {
            let parts: Vec<String> = key_indices
                .iter()
                .map(|&ki| {
                    projected
                        .get(ki)
                        .map(DbValue::to_display_string)
                        .unwrap_or_else(|| "NULL".into())
                })
                .collect();
            (parts.join("\x1f"), parts.join(" | "))
        };

        let entry_count = counts.entry(base_key.clone()).or_insert(0);
        *entry_count += 1;
        let (final_key, final_disp) = if *entry_count == 1 {
            (base_key, base_disp)
        } else {
            *saw_duplicate = true;
            (
                format!("{base_key}#{}", *entry_count),
                format!("{base_disp} (#{})", *entry_count),
            )
        };
        map.insert(final_key, (final_disp, projected));
    }
    map
}

fn build_sync_insert_sql(
    dialect: SqlDialectKind,
    target: &str,
    columns: &[String],
    values: &[DbValue],
) -> String {
    let cols_sql = columns
        .iter()
        .map(|c| dialect.quote_ident(c))
        .collect::<Vec<_>>()
        .join(", ");
    let vals_sql = values
        .iter()
        .map(|v| dialect.format_literal(v))
        .collect::<Vec<_>>()
        .join(", ");
    format!("INSERT INTO {target} ({cols_sql}) VALUES ({vals_sql});")
}

fn build_sync_update_sql(
    dialect: SqlDialectKind,
    target: &str,
    columns: &[String],
    key_indices: &[usize],
    right_vals: &[DbValue],
    changed_cells: &[CellDiffDetail],
) -> Option<String> {
    if key_indices.is_empty() || changed_cells.is_empty() {
        return None;
    }
    let sets = changed_cells
        .iter()
        .map(|c| {
            format!(
                "{} = {}",
                dialect.quote_ident(&c.column_name),
                dialect.format_literal(&c.left_value)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    let wheres = build_pk_where(dialect, columns, key_indices, right_vals)?;
    Some(format!("UPDATE {target} SET {sets} WHERE {wheres};"))
}

fn build_sync_delete_sql(
    dialect: SqlDialectKind,
    target: &str,
    columns: &[String],
    key_indices: &[usize],
    right_vals: &[DbValue],
) -> Option<String> {
    let wheres = build_pk_where(dialect, columns, key_indices, right_vals)?;
    Some(format!("DELETE FROM {target} WHERE {wheres};"))
}

fn build_pk_where(
    dialect: SqlDialectKind,
    columns: &[String],
    key_indices: &[usize],
    vals: &[DbValue],
) -> Option<String> {
    if key_indices.is_empty() {
        return None;
    }
    let clauses: Vec<String> = key_indices
        .iter()
        .filter_map(|&ki| {
            let col = columns.get(ki)?;
            let val = vals.get(ki).unwrap_or(&DbValue::Null);
            let qcol = dialect.quote_ident(col);
            if val.is_null() {
                Some(format!("{qcol} IS NULL"))
            } else {
                Some(format!("{qcol} = {}", dialect.format_literal(val)))
            }
        })
        .collect();
    if clauses.is_empty() {
        None
    } else {
        Some(clauses.join(" AND "))
    }
}

fn diff_column_meta(l: &ColumnMeta, r: &ColumnMeta) -> Vec<String> {
    let mut changes = Vec::new();
    if normalize_type(&l.data_type) != normalize_type(&r.data_type) {
        changes.push(format!("type: {} ≠ {}", l.data_type, r.data_type));
    }
    if l.nullable != r.nullable {
        changes.push(format!(
            "nullable: {} ≠ {}",
            if l.nullable { "NULL" } else { "NOT NULL" },
            if r.nullable { "NULL" } else { "NOT NULL" }
        ));
    }
    if l.is_primary_key != r.is_primary_key {
        changes.push(format!("PK: {} ≠ {}", l.is_primary_key, r.is_primary_key));
    }
    let ld = l.default_value.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let rd = r.default_value.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if ld != rd {
        changes.push(format!(
            "default: {} ≠ {}",
            ld.unwrap_or("none"),
            rd.unwrap_or("none")
        ));
    }
    changes
}

fn normalize_type(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn col_meta_to_design(c: &ColumnMeta) -> ColumnDesignSpec {
    ColumnDesignSpec {
        name: c.name.clone(),
        data_type: c.data_type.clone(),
        nullable: c.nullable,
        is_primary_key: c.is_primary_key,
        is_auto_increment: c.is_auto_increment,
        default_value: c.default_value.clone(),
        comment: c.comment.clone(),
    }
}

fn db_values_equal(a: &DbValue, b: &DbValue) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        (DbValue::Int(x), DbValue::UInt(y)) => *x >= 0 && (*x as u64) == *y,
        (DbValue::UInt(x), DbValue::Int(y)) => *y >= 0 && *x == (*y as u64),
        (DbValue::Float(x), DbValue::Float(y)) => (x - y).abs() < 1e-12,
        _ => false,
    }
}
