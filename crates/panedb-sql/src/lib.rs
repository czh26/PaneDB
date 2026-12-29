pub mod codegen;
pub mod ddl;
pub mod dialect;
pub mod diff;
pub mod explain;
pub mod guard;
pub mod linter;
pub mod mutation;
pub mod time_capsule;

pub use codegen::{generate_entity_code, EntityLanguage};
pub use ddl::{build_alter_table_ddl, build_create_table_ddl};
pub use dialect::SqlDialectKind;
pub use diff::{compare_table_rows, compare_table_schemas};
pub use explain::{build_explain_sql, parse_explain_output};
pub use guard::{parse_statements, split_statements, ReadOnlyGuard};
pub use linter::{build_preflight_queries, lint_sql, DiagnosticSeverity, PreflightPlan, SqlDiagnostic};
pub use mutation::build_mutation_preview;
pub use time_capsule::{
    assess_step_risk, build_safe_edit_snapshot_query, build_time_capsule_reverse_sql,
};

#[cfg(test)]
mod tests {
    use super::*;
    use panedb_core::{ColumnMeta, DbValue, RowMutation, TableSchema};
    use std::collections::BTreeMap;

    #[test]
    fn read_only_guard_allows_reads_and_blocks_all_write_bypasses() {
        assert!(ReadOnlyGuard::check("SELECT * FROM users WHERE id = 1", SqlDialectKind::Postgres).is_ok());
        assert!(ReadOnlyGuard::check("EXPLAIN SELECT 1", SqlDialectKind::MySql).is_ok());
        assert!(ReadOnlyGuard::check("SHOW TABLES", SqlDialectKind::MySql).is_ok());

        // Direct writes
        assert!(ReadOnlyGuard::check("DELETE FROM users WHERE id = 1", SqlDialectKind::Postgres).is_err());
        assert!(ReadOnlyGuard::check("UPDATE users SET name = 'x'", SqlDialectKind::MySql).is_err());
        // Multi-statement injection
        assert!(ReadOnlyGuard::check("SELECT 1; DROP TABLE users;", SqlDialectKind::Postgres).is_err());
        // PG CTE write bypass
        assert!(ReadOnlyGuard::check(
            "WITH doomed AS (DELETE FROM users WHERE id = 1 RETURNING *) SELECT * FROM doomed",
            SqlDialectKind::Postgres
        )
        .is_err());
    }

    #[test]
    fn danger_linter_catches_unfiltered_delete_and_update() {
        let diags = lint_sql("DELETE FROM orders; UPDATE users SET active = false;", SqlDialectKind::Postgres);
        assert_eq!(diags.len(), 2);
        assert_eq!(diags[0].code, "DELETE_NO_WHERE");
        assert_eq!(diags[1].code, "UPDATE_NO_WHERE");

        let safe = lint_sql("DELETE FROM orders WHERE id = 10;", SqlDialectKind::Postgres);
        assert!(safe.is_empty());
    }

    #[test]
    fn preflight_rewrites_update_and_delete_to_count_and_sample() {
        let plans = build_preflight_queries(
            "DELETE FROM orders WHERE status = 'cancelled'",
            SqlDialectKind::Postgres,
        );
        assert_eq!(plans.len(), 1);
        assert!(plans[0].count_sql.starts_with("SELECT COUNT(*) FROM orders WHERE"));
        assert!(plans[0].sample_sql.ends_with("LIMIT 5"));
    }

    #[test]
    fn mutation_preview_quotes_identifiers_per_dialect() {
        let mut keys = BTreeMap::new();
        keys.insert("id".into(), DbValue::Int(42));
        let mut changes = BTreeMap::new();
        changes.insert("name".into(), DbValue::Text("O'Reilly".into()));

        let pg = build_mutation_preview(
            SqlDialectKind::Postgres,
            Some("public"),
            "users",
            &[RowMutation::Update {
                key_values: keys.clone(),
                changes: changes.clone(),
            }],
        )
        .unwrap();
        assert_eq!(
            pg.statements[0],
            "UPDATE \"public\".\"users\" SET \"name\" = 'O''Reilly' WHERE \"id\" = 42"
        );

        let my = build_mutation_preview(
            SqlDialectKind::MySql,
            Some("shop"),
            "users",
            &[RowMutation::Delete { key_values: keys }],
        )
        .unwrap();
        assert_eq!(my.statements[0], "DELETE FROM `shop`.`users` WHERE `id` = 42");
    }

    #[test]
    fn codegen_produces_entities() {
        let schema = TableSchema {
            database: Some("app".into()),
            schema: Some("public".into()),
            name: "user_orders".into(),
            columns: vec![
                ColumnMeta {
                    name: "id".into(),
                    data_type: "bigint".into(),
                    nullable: false,
                    is_primary_key: true,
                    is_auto_increment: true,
                    default_value: None,
                    comment: None,
                    foreign_key: None,
                },
                ColumnMeta {
                    name: "note".into(),
                    data_type: "varchar".into(),
                    nullable: true,
                    is_primary_key: false,
                    is_auto_increment: false,
                    default_value: None,
                    comment: None,
                    foreign_key: None,
                },
            ],
            indexes: vec![],
            ddl: None,
            row_count_estimate: None,
        };
        let ts = generate_entity_code(&schema, EntityLanguage::TypeScript);
        assert!(ts.contains("export interface UserOrders"));
        assert!(ts.contains("note: string | null;"));

        let rs = generate_entity_code(&schema, EntityLanguage::Rust);
        assert!(rs.contains("pub struct UserOrders"));
        assert!(rs.contains("pub id: i64,"));
        assert!(rs.contains("pub note: Option<String>,"));
    }

    #[test]
    fn risk_assessment_and_time_capsule_reverse_sql_work() {
        let (risk, reasons) = assess_step_risk(
            panedb_core::ProposalStepKind::Sql,
            Some(SqlDialectKind::Postgres),
            "DELETE FROM orders",
        );
        assert_eq!(risk, panedb_core::ProposalRiskLevel::Critical);
        assert!(!reasons.is_empty());

        let (redis_risk, _) = assess_step_risk(
            panedb_core::ProposalStepKind::RedisCommand,
            None,
            "FLUSHDB",
        );
        assert_eq!(redis_risk, panedb_core::ProposalRiskLevel::Critical);

        let cols = vec![
            ColumnMeta {
                name: "id".into(),
                data_type: "bigint".into(),
                nullable: false,
                is_primary_key: true,
                is_auto_increment: true,
                default_value: None,
                comment: None,
                foreign_key: None,
            },
            ColumnMeta {
                name: "status".into(),
                data_type: "varchar".into(),
                nullable: false,
                is_primary_key: false,
                is_auto_increment: false,
                default_value: None,
                comment: None,
                foreign_key: None,
            },
        ];
        let rows = vec![vec![DbValue::Int(7), DbValue::Text("paid".into())]];
        let rev_update = build_time_capsule_reverse_sql(
            SqlDialectKind::Postgres,
            Some("public"),
            "orders",
            &cols,
            &rows,
            "update",
        );
        assert_eq!(
            rev_update[0],
            "UPDATE \"public\".\"orders\" SET \"status\" = 'paid' WHERE \"id\" = 7;"
        );

        let rev_del = build_time_capsule_reverse_sql(
            SqlDialectKind::MySql,
            Some("shop"),
            "orders",
            &cols,
            &rows,
            "delete",
        );
        assert_eq!(
            rev_del[0],
            "INSERT INTO `shop`.`orders` (`id`, `status`) VALUES (7, 'paid');"
        );
    }

    #[test]
    fn ddl_designer_and_explain_parser_work_across_dialects() {
        let create = build_create_table_ddl(
            SqlDialectKind::Postgres,
            &panedb_core::CreateTableDesign {
                database: Some("app".into()),
                schema: Some("public".into()),
                table_name: "invoices".into(),
                columns: vec![
                    panedb_core::ColumnDesignSpec {
                        name: "id".into(),
                        data_type: "bigint".into(),
                        nullable: false,
                        is_primary_key: true,
                        is_auto_increment: true,
                        default_value: None,
                        comment: None,
                    },
                    panedb_core::ColumnDesignSpec {
                        name: "total".into(),
                        data_type: "numeric(12,2)".into(),
                        nullable: false,
                        is_primary_key: false,
                        is_auto_increment: false,
                        default_value: Some("0".into()),
                        comment: Some("Invoice total".into()),
                    },
                ],
            },
        )
        .unwrap();
        assert!(create[0].contains("GENERATED BY DEFAULT AS IDENTITY"));
        assert!(create[1].contains("COMMENT ON COLUMN"));

        let alters = build_alter_table_ddl(
            SqlDialectKind::MySql,
            Some("shop"),
            "invoices",
            &[
                panedb_core::AlterTableOp::AddIndex {
                    name: "idx_invoices_total".into(),
                    columns: vec!["total".into()],
                    unique: false,
                },
                panedb_core::AlterTableOp::DropColumn {
                    name: "legacy".into(),
                },
            ],
        )
        .unwrap();
        assert_eq!(alters.len(), 2);
        assert!(alters[0].contains("CREATE INDEX `idx_invoices_total`"));

        let pg_explain = r#"[{"Plan":{"Node Type":"Seq Scan","Relation Name":"orders","Startup Cost":0.0,"Total Cost":1420.5,"Plan Rows":50000,"Filter":"(status = 'open')"}}]"#;
        let report = parse_explain_output(SqlDialectKind::Postgres, pg_explain, 12);
        assert_eq!(report.roots.len(), 1);
        assert!(report.roots[0].is_warning);
        assert!(!report.warnings.is_empty());
    }

    #[test]
    fn schema_and_data_diff_detect_changes_and_build_sync_sql() {
        let mk_col = |name: &str, ty: &str, nullable: bool, pk: bool| ColumnMeta {
            name: name.into(),
            data_type: ty.into(),
            nullable,
            is_primary_key: pk,
            is_auto_increment: pk,
            default_value: None,
            comment: None,
            foreign_key: None,
        };
        let left_schema = TableSchema {
            database: Some("dev".into()),
            schema: Some("public".into()),
            name: "users".into(),
            columns: vec![
                mk_col("id", "bigint", false, true),
                mk_col("email", "varchar(255)", false, false),
                mk_col("tier", "varchar(32)", true, false),
            ],
            indexes: vec![],
            ddl: None,
            row_count_estimate: None,
        };
        let right_schema = TableSchema {
            database: Some("prod".into()),
            schema: Some("public".into()),
            name: "users".into(),
            columns: vec![
                mk_col("id", "bigint", false, true),
                mk_col("email", "varchar(120)", true, false),
                mk_col("legacy_flag", "boolean", true, false),
            ],
            indexes: vec![],
            ddl: None,
            row_count_estimate: None,
        };

        let sdiff = compare_table_schemas(
            &left_schema,
            &right_schema,
            SqlDialectKind::Postgres,
            SqlDialectKind::Postgres,
            "dev.users".into(),
            "prod.users".into(),
        );
        assert_eq!(sdiff.identical_columns, 1);
        assert_eq!(sdiff.modified_columns, 1);
        assert_eq!(sdiff.only_left_columns, 1);
        assert_eq!(sdiff.only_right_columns, 1);
        assert!(sdiff
            .sync_left_to_right_sql
            .iter()
            .any(|s| s.contains("ADD COLUMN \"tier\"")));
        assert!(sdiff
            .sync_left_to_right_sql
            .iter()
            .any(|s| s.contains("DROP COLUMN \"legacy_flag\"")));

        let left_rows = vec![
            vec![DbValue::Int(1), DbValue::Text("a@x.com".into()), DbValue::Text("pro".into())],
            vec![DbValue::Int(2), DbValue::Text("b@x.com".into()), DbValue::Text("free".into())],
            vec![DbValue::Int(3), DbValue::Text("c@x.com".into()), DbValue::Text("pro".into())],
        ];
        let right_rows = vec![
            vec![DbValue::Int(1), DbValue::Text("a@x.com".into()), DbValue::Bool(false)],
            vec![DbValue::Int(2), DbValue::Text("old@x.com".into()), DbValue::Bool(true)],
            vec![DbValue::Int(4), DbValue::Text("d@x.com".into()), DbValue::Bool(false)],
        ];

        let ddiff = compare_table_rows(
            &left_schema,
            &left_rows,
            &right_schema,
            &right_rows,
            SqlDialectKind::Postgres,
            &[],
            "dev.users".into(),
            "prod.users".into(),
            false,
            9,
        );
        assert_eq!(ddiff.key_columns, vec!["id"]);
        assert_eq!(ddiff.identical_count, 1);
        assert_eq!(ddiff.modified_count, 1);
        assert_eq!(ddiff.only_left_count, 1);
        assert_eq!(ddiff.only_right_count, 1);
        assert!(ddiff
            .sync_left_to_right_sql
            .iter()
            .any(|s| s.starts_with("UPDATE \"public\".\"users\" SET \"email\" = 'b@x.com' WHERE \"id\" = 2;")));
        assert!(ddiff
            .sync_left_to_right_sql
            .iter()
            .any(|s| s.starts_with("INSERT INTO \"public\".\"users\"")));
        assert!(ddiff
            .sync_left_to_right_sql
            .iter()
            .any(|s| s.starts_with("DELETE FROM \"public\".\"users\" WHERE \"id\" = 4;")));
    }
}
