pub mod db;
pub mod keyring_store;
pub mod m2_store;

pub use db::LocalStore;
pub use keyring_store::{InMemorySecretStore, OsKeyringStore, SecretStore};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use panedb_core::{
        DatabaseKind, EnvironmentTag, QueryHistoryEntry, SaveConnectionRequest, SslMode,
    };
    use std::sync::Arc;

    #[test]
    fn saves_reads_and_deletes_connections_with_secret_separation() {
        let secrets = Arc::new(InMemorySecretStore::default());
        let store = LocalStore::open_in_memory(secrets).unwrap();

        let saved = store
            .save_connection(SaveConnectionRequest {
                id: None,
                name: "Local PG".into(),
                kind: DatabaseKind::PostgreSql,
                group_name: Some("Dev".into()),
                host: "127.0.0.1".into(),
                port: 5432,
                username: "postgres".into(),
                password: Some("top-secret".into()),
                clear_password: false,
                database: Some("app".into()),
                ssl_mode: SslMode::Prefer,
                read_only: false,
                environment: EnvironmentTag::Local,
                color_hex: Some("#10B981".into()),
                mcp_enabled: false,
                mcp_mask_sensitive: true,
                ssh_enabled: false,
                ssh_host: None,
                ssh_port: None,
                ssh_username: None,
                ssh_key_path: None,
                ssh_password: None,
                ssh_passphrase: None,
                notes: Some("Primary dev DB".into()),
            })
            .unwrap();

        let list = store.list_connections().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].1); // has_saved_password

        let (cfg, sec) = store.get_connection(&saved.id).unwrap();
        assert_eq!(cfg.name, "Local PG");
        assert_eq!(sec.password.as_deref(), Some("top-secret"));

        store
            .record_query_history(&QueryHistoryEntry {
                id: "h1".into(),
                connection_id: saved.id.clone(),
                sql: "SELECT 1".into(),
                elapsed_ms: 4,
                row_count: Some(1),
                succeeded: true,
                error_message: None,
                executed_at: Utc::now(),
            })
            .unwrap();
        let history = store.list_query_history(Some(&saved.id), 10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].sql, "SELECT 1");

        store.delete_connection(&saved.id).unwrap();
        assert!(store.list_connections().unwrap().is_empty());
    }

    #[test]
    fn persists_proposals_audit_logs_and_time_capsule_snapshots() {
        let secrets = Arc::new(InMemorySecretStore::default());
        let store = LocalStore::open_in_memory(secrets).unwrap();
        let now = Utc::now();

        let proposal = panedb_core::AiChangeProposal {
            id: "chg_001".into(),
            connection_id: "conn_1".into(),
            connection_name: "Dev PG".into(),
            database_kind: DatabaseKind::PostgreSql,
            environment: EnvironmentTag::Dev,
            client_name: "Claude".into(),
            title: "Fix stale order status".into(),
            reason: "Order 42 stuck in pending".into(),
            rollback_plan: "Revert status back to pending".into(),
            steps: vec![panedb_core::ProposalStep {
                index: 0,
                description: "Mark order 42 paid".into(),
                kind: panedb_core::ProposalStepKind::Sql,
                database: Some("app".into()),
                schema: Some("public".into()),
                statement: "UPDATE orders SET status = 'paid' WHERE id = 42".into(),
                enabled: true,
                edited_statement: None,
                risk_level: panedb_core::ProposalRiskLevel::Medium,
                risk_reasons: vec![],
            }],
            overall_risk: panedb_core::ProposalRiskLevel::Medium,
            payload_hash: "abc123".into(),
            status: panedb_core::ProposalStatus::Pending,
            reviewer_note: None,
            execution_report: None,
            created_at: now,
            updated_at: now,
        };

        store.insert_proposal(&proposal).unwrap();
        assert_eq!(store.count_pending_proposals().unwrap(), 1);
        let fetched = store.get_proposal("chg_001").unwrap();
        assert_eq!(fetched.title, "Fix stale order status");

        let updated = store
            .update_proposal_resolution(
                "chg_001",
                panedb_core::ProposalStatus::Rejected,
                &proposal.steps,
                Some("Please use soft delete instead"),
                None,
            )
            .unwrap();
        assert_eq!(updated.status, panedb_core::ProposalStatus::Rejected);
        assert_eq!(
            updated.reviewer_note.as_deref(),
            Some("Please use soft delete instead")
        );
        assert_eq!(store.count_pending_proposals().unwrap(), 0);

        store
            .record_audit_log(&panedb_core::AuditLogEntry {
                id: "aud_1".into(),
                source: "mcp_proposal".into(),
                connection_id: "conn_1".into(),
                action: "reject".into(),
                summary: "Rejected chg_001".into(),
                payload_json: None,
                succeeded: true,
                affected_rows: None,
                elapsed_ms: Some(1),
                created_at: now,
            })
            .unwrap();
        assert_eq!(store.list_audit_logs(10).unwrap().len(), 1);

        store
            .save_time_capsule(&panedb_core::TimeCapsuleSnapshot {
                id: "tc_1".into(),
                connection_id: "conn_1".into(),
                database: Some("app".into()),
                schema_name: Some("public".into()),
                table_name: "orders".into(),
                source: "safe_edit".into(),
                row_count: 1,
                rows_json: "[[]]".into(),
                reverse_sql: vec!["UPDATE orders SET status='pending' WHERE id=42;".into()],
                created_at: now,
            })
            .unwrap();
        let snaps = store.list_time_capsules(Some("conn_1"), 10).unwrap();
        assert_eq!(snaps.len(), 1);
        assert_eq!(snaps[0].reverse_sql.len(), 1);

        let snp = store
            .save_snippet(panedb_core::SaveSnippetRequest {
                id: None,
                title: "Top slow orders".into(),
                connection_id: Some("conn_1".into()),
                tags: vec!["perf".into(), "orders".into()],
                sql: "SELECT * FROM orders ORDER BY created_at DESC LIMIT 20".into(),
            })
            .unwrap();
        let all_snps = store.list_snippets(Some("conn_1")).unwrap();
        assert_eq!(all_snps.len(), 1);
        assert_eq!(all_snps[0].title, "Top slow orders");
        store.delete_snippet(&snp.id).unwrap();
        assert!(store.list_snippets(Some("conn_1")).unwrap().is_empty());
    }
}
