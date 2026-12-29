pub mod error;
pub mod m3;
pub mod m4;
pub mod mcp;
pub mod nosql;
pub mod privacy;
pub mod result_cache;
pub mod time_capsule;
pub mod traits;
pub mod types;
pub mod uri;

pub use error::{PaneError, PaneResult};
pub use m3::*;
pub use m4::*;
pub use mcp::*;
pub use nosql::*;
pub use privacy::{default_mask_rules, MaskRuleConfig, MaskStrategy, PrivacyMasker};
pub use result_cache::ResultSetStore;
pub use time_capsule::TimeCapsuleSnapshot;
pub use traits::{
    DatabaseDriver, DocumentEngine, DriverCapabilities, KeyValueEngine, RelationalEngine,
};
pub use types::*;
pub use uri::parse_connection_uri;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db_value_preserves_64bit_int_and_decimal_losslessly() {
        let snowflake = 9_007_199_254_740_993_i64;
        let val = DbValue::Int(snowflake);
        let json = serde_json::to_string(&val).unwrap();
        assert!(json.contains("\"9007199254740993\""));
        let decoded: DbValue = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, DbValue::Int(snowflake));

        let dec = DbValue::Decimal("12345678901234567890.123456789".into());
        let dec_json = serde_json::to_string(&dec).unwrap();
        let dec_decoded: DbValue = serde_json::from_str(&dec_json).unwrap();
        assert_eq!(dec_decoded, dec);

        let raw = DbValue::Bytes(vec![0xde, 0xad, 0xbe, 0xef]);
        let raw_json = serde_json::to_string(&raw).unwrap();
        let raw_decoded: DbValue = serde_json::from_str(&raw_json).unwrap();
        assert_eq!(raw_decoded, raw);
        assert_eq!(raw_decoded.to_display_string(), "0xdeadbeef");
    }

    #[test]
    fn privacy_masker_masks_sensitive_columns_only() {
        let masker = PrivacyMasker::default();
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
                name: "user_phone".into(),
                data_type: "varchar".into(),
                nullable: true,
                is_primary_key: false,
                is_auto_increment: false,
                default_value: None,
                comment: None,
                foreign_key: None,
            },
            ColumnMeta {
                name: "email".into(),
                data_type: "varchar".into(),
                nullable: true,
                is_primary_key: false,
                is_auto_increment: false,
                default_value: None,
                comment: None,
                foreign_key: None,
            },
            ColumnMeta {
                name: "password_hash".into(),
                data_type: "varchar".into(),
                nullable: false,
                is_primary_key: false,
                is_auto_increment: false,
                default_value: None,
                comment: None,
                foreign_key: None,
            },
        ];
        let rows = vec![vec![
            DbValue::Int(42),
            DbValue::Text("13812345678".into()),
            DbValue::Text("alice@panedb.dev".into()),
            DbValue::Text("$2b$12$secret".into()),
        ]];
        let masked = masker.mask_rows(&cols, &rows);
        assert_eq!(masked[0][0], DbValue::Int(42));
        assert_eq!(masked[0][1], DbValue::Text("138****5678".into()));
        assert_eq!(masked[0][2], DbValue::Text("a***@panedb.dev".into()));
        assert_eq!(masked[0][3], DbValue::Text("••••••••".into()));
    }

    #[test]
    fn result_cache_pages_and_evicts_oldest() {
        let store = ResultSetStore::new(2);
        let mk = |n: usize| {
            vec![QueryResultSet {
                columns: vec![ColumnMeta {
                    name: "phone".into(),
                    data_type: "text".into(),
                    nullable: false,
                    is_primary_key: false,
                    is_auto_increment: false,
                    default_value: None,
                    comment: None,
                    foreign_key: None,
                }],
                rows: (0..n)
                    .map(|i| vec![DbValue::Text(format!("1380000{:04}", i))])
                    .collect(),
                total_rows: n,
                truncated: false,
                affected_rows: None,
                elapsed_ms: 5,
                statement_sql: "SELECT phone FROM users".into(),
            }]
        };
        store.insert("r1".into(), mk(10), 5);
        store.insert("r2".into(), mk(10), 5);
        store.insert("r3".into(), mk(10), 5);

        assert!(store.fetch_page("r1", 0, 0, 5, None).is_err());
        let masker = PrivacyMasker::default();
        let page = store.fetch_page("r3", 0, 2, 3, Some(&masker)).unwrap();
        assert_eq!(page.rows.len(), 3);
        assert_eq!(page.rows[0][0], DbValue::Text("138****0002".into()));

        // Byte-budget eviction under large payloads
        let tight_store = ResultSetStore::with_limits(16, 4_096);
        let mk_big = |tag: &str| {
            vec![QueryResultSet {
                columns: vec![ColumnMeta {
                    name: "payload".into(),
                    data_type: "text".into(),
                    nullable: false,
                    is_primary_key: false,
                    is_auto_increment: false,
                    default_value: None,
                    comment: None,
                    foreign_key: None,
                }],
                rows: vec![vec![DbValue::Text(tag.repeat(1_500))]],
                total_rows: 1,
                truncated: false,
                affected_rows: None,
                elapsed_ms: 2,
                statement_sql: "SELECT payload".into(),
            }]
        };
        tight_store.insert("b1".into(), mk_big("a"), 2);
        tight_store.insert("b2".into(), mk_big("b"), 2);
        tight_store.insert("b3".into(), mk_big("c"), 2);
        assert!(tight_store.fetch_page("b1", 0, 0, 1, None).is_err());
        assert!(tight_store.fetch_page("b3", 0, 0, 1, None).is_ok());
        assert!(tight_store.total_cached_bytes() <= 4_096);
    }

    #[test]
    fn redis_read_only_allowlist_and_prefix_tree_work() {
        assert!(is_redis_command_read_only("GET user:1001"));
        assert!(is_redis_command_read_only("HGETALL session:abc"));
        assert!(is_redis_command_read_only("MEMORY USAGE user:1001"));
        assert!(!is_redis_command_read_only("KEYS *"));
        assert!(!is_redis_command_read_only("SET user:1001 hack"));
        assert!(!is_redis_command_read_only("DEL user:1001"));
        assert!(!is_redis_command_read_only("FLUSHDB"));
        assert!(is_redis_command_critical("FLUSHALL"));

        let tree = build_redis_prefix_tree(
            &[
                "user:profile:1".into(),
                "user:profile:2".into(),
                "order:99".into(),
                "standalone".into(),
            ],
            ":",
        );
        assert_eq!(tree.len(), 3);
        assert!(tree.iter().any(|n| n.label == "user" && n.key_count == 2));
        assert!(tree.iter().any(|n| n.label == "standalone" && !n.is_folder));
    }

    #[test]
    fn mongo_read_only_pipeline_blocks_nested_writes() {
        assert!(check_mongo_pipeline_read_only(r#"[{"$match":{"status":"ok"}},{"$limit":10}]"#).is_ok());
        assert!(check_mongo_pipeline_read_only(r#"[{"$match":{}},{"$out":"hacked"}]"#).is_err());
        assert!(
            check_mongo_pipeline_read_only(r#"[{"$facet":{"a":[{"$merge":{"into":"x"}}]}}]"#)
                .is_err()
        );
    }

    #[test]
    fn connection_uri_parser_handles_all_five_engines_and_encoding() {
        let pg = parse_connection_uri(
            "postgresql://admin:p%40ss%3A123@db.prod.example.com:5433/orders?sslmode=verify-full&readonly=true",
        )
        .unwrap();
        assert_eq!(pg.kind, DatabaseKind::PostgreSql);
        assert_eq!(pg.host, "db.prod.example.com");
        assert_eq!(pg.port, 5433);
        assert_eq!(pg.username, "admin");
        assert_eq!(pg.password.as_deref(), Some("p@ss:123"));
        assert_eq!(pg.database.as_deref(), Some("orders"));
        assert_eq!(pg.ssl_mode, SslMode::VerifyFull);
        assert!(pg.read_only);
        assert_eq!(pg.environment, EnvironmentTag::Production);

        let my = parse_connection_uri("mysql://root:raw@pass@127.0.0.1/shop").unwrap();
        assert_eq!(my.kind, DatabaseKind::MySql);
        assert_eq!(my.port, 3306);
        assert_eq!(my.password.as_deref(), Some("raw@pass"));
        assert_eq!(my.database.as_deref(), Some("shop"));
        assert_eq!(my.environment, EnvironmentTag::Local);

        let rd = parse_connection_uri("rediss://:s3cr3t@cache.stage.local:6380/2").unwrap();
        assert_eq!(rd.kind, DatabaseKind::Redis);
        assert_eq!(rd.port, 6380);
        assert_eq!(rd.username, "");
        assert_eq!(rd.password.as_deref(), Some("s3cr3t"));
        assert_eq!(rd.database.as_deref(), Some("2"));
        assert_eq!(rd.ssl_mode, SslMode::Require);

        let mg = parse_connection_uri(
            "mongodb+srv://app:pw@cluster0.mongodb.net/analytics?authSource=admin",
        )
        .unwrap();
        assert_eq!(mg.kind, DatabaseKind::MongoDb);
        assert_eq!(mg.port, 27017);
        assert_eq!(mg.database.as_deref(), Some("analytics"));
        assert_eq!(mg.ssl_mode, SslMode::Require);

        let ms = parse_connection_uri(
            "Server=10.0.0.8,14330;Database=erp;User Id=sa;Password=Abc!99;Encrypt=True;",
        )
        .unwrap();
        assert_eq!(ms.kind, DatabaseKind::SqlServer);
        assert_eq!(ms.host, "10.0.0.8");
        assert_eq!(ms.port, 14330);
        assert_eq!(ms.username, "sa");
        assert_eq!(ms.password.as_deref(), Some("Abc!99"));
        assert_eq!(ms.database.as_deref(), Some("erp"));
        assert_eq!(ms.ssl_mode, SslMode::Require);

        assert!(parse_connection_uri("ftp://example.com").is_err());
        assert!(parse_connection_uri("   ").is_err());
    }
}
