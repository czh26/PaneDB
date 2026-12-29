pub mod protocol;
pub mod runtime;
pub mod server;

pub use protocol::{handle_rpc, tool_definitions, JsonRpcRequest, JsonRpcResponse};
pub use runtime::{
    approve_and_execute_proposal, compute_proposal_hash, reject_proposal, run_proposal_preflight,
    submit_change_proposal, McpHostBridge,
};
pub use server::{verify_request_security, McpHttpServer};

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use axum::http::{HeaderMap, HeaderValue, StatusCode};
    use chrono::Utc;
    use panedb_core::{
        AiChangeProposal, ConnectionConfig, DatabaseDriver, DatabaseKind, EnvironmentTag,
        PaneError, PaneResult, PrivacyMasker, ProposalStatus, SslMode, WorkspaceContextSnapshot,
    };
    use panedb_storage::{InMemorySecretStore, LocalStore};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    struct MockHost {
        authorized: Vec<ConnectionConfig>,
        notified: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl McpHostBridge for MockHost {
        async fn list_authorized_connections(&self) -> PaneResult<Vec<ConnectionConfig>> {
            Ok(self.authorized.clone())
        }
        async fn get_authorized_connection(
            &self,
            connection_id: &str,
        ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)> {
            Err(PaneError::ReadOnlyViolation(format!(
                "No live driver in mock for '{connection_id}'"
            )))
        }
        async fn get_any_connection(
            &self,
            connection_id: &str,
        ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)> {
            Err(PaneError::NotFound(connection_id.to_string()))
        }
        async fn current_masker(&self) -> PrivacyMasker {
            PrivacyMasker::default()
        }
        async fn get_workspace_context(&self) -> WorkspaceContextSnapshot {
            WorkspaceContextSnapshot {
                active_connection_id: Some("conn_dev".into()),
                active_table: Some("orders".into()),
                ..Default::default()
            }
        }
        fn notify_proposal_created(&self, proposal: &AiChangeProposal) {
            self.notified.lock().unwrap().push(proposal.id.clone());
        }
        fn request_open_table(&self, _: &str, _: Option<&str>, _: Option<&str>, _: &str) {}
        fn request_open_query(&self, _: &str, _: Option<&str>, _: &str) {}
    }

    fn sample_conn(id: &str, mcp_enabled: bool) -> ConnectionConfig {
        let now = Utc::now();
        ConnectionConfig {
            id: id.into(),
            name: "Dev Postgres".into(),
            kind: DatabaseKind::PostgreSql,
            group_name: None,
            host: "127.0.0.1".into(),
            port: 5432,
            username: "postgres".into(),
            database: Some("app".into()),
            ssl_mode: SslMode::Prefer,
            read_only: false,
            environment: EnvironmentTag::Dev,
            color_hex: None,
            mcp_enabled,
            mcp_mask_sensitive: true,
            ssh_enabled: false,
            ssh_host: None,
            ssh_port: None,
            ssh_username: None,
            ssh_key_path: None,
            notes: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn http_security_enforces_token_host_and_origin() {
        let mut ok_headers = HeaderMap::new();
        ok_headers.insert("host", HeaderValue::from_static("127.0.0.1:38471"));
        ok_headers.insert("authorization", HeaderValue::from_static("Bearer secret_tok"));
        assert!(verify_request_security(&ok_headers, "secret_tok").is_ok());

        // Wrong token -> 401
        let mut bad_tok = ok_headers.clone();
        bad_tok.insert("authorization", HeaderValue::from_static("Bearer wrong"));
        assert_eq!(
            verify_request_security(&bad_tok, "secret_tok").unwrap_err().0,
            StatusCode::UNAUTHORIZED
        );

        // DNS rebinding Host -> 403
        let mut bad_host = ok_headers.clone();
        bad_host.insert("host", HeaderValue::from_static("evil.attacker.com:38471"));
        assert_eq!(
            verify_request_security(&bad_host, "secret_tok").unwrap_err().0,
            StatusCode::FORBIDDEN
        );

        // Cross-site Origin -> 403
        let mut bad_origin = ok_headers.clone();
        bad_origin.insert("origin", HeaderValue::from_static("https://evil.example"));
        assert_eq!(
            verify_request_security(&bad_origin, "secret_tok")
                .unwrap_err()
                .0,
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn mcp_exposes_no_direct_write_tool_and_handles_async_proposal_lifecycle() {
        let tools = tool_definitions();
        assert!(!tools
            .iter()
            .any(|t| t["name"].as_str().unwrap_or("").contains("execute_write")));
        assert!(tools
            .iter()
            .any(|t| t["name"].as_str() == Some("submit_change_proposal")));

        let storage = Arc::new(
            LocalStore::open_in_memory(Arc::new(InMemorySecretStore::default())).unwrap(),
        );
        let host = Arc::new(MockHost {
            authorized: vec![sample_conn("conn_dev", true)],
            notified: Mutex::new(Vec::new()),
        });

        // Submit proposal via MCP JSON-RPC -> returns immediately & notifies UI
        let resp = handle_rpc(
            JsonRpcRequest {
                jsonrpc: Some("2.0".into()),
                id: Some(json!(1)),
                method: "tools/call".into(),
                params: json!({
                    "name": "submit_change_proposal",
                    "arguments": {
                        "connection_id": "conn_dev",
                        "client_name": "Claude",
                        "title": "Clean up cancelled orders",
                        "reason": "Remove stale test orders created during QA",
                        "rollback_plan": "Restore from Time Capsule snapshot",
                        "steps": [
                            {
                                "description": "Delete cancelled test order",
                                "statement": "DELETE FROM orders WHERE id = 999"
                            }
                        ]
                    }
                }),
            },
            Arc::clone(&storage),
            Arc::clone(&host) as Arc<dyn McpHostBridge>,
        )
        .await
        .unwrap();

        let text = resp.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        let body: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["status"], "submitted");
        let proposal_id = body["proposalId"].as_str().unwrap().to_string();
        assert_eq!(host.notified.lock().unwrap().len(), 1);

        // Reject locally in PaneDB with reason -> AI can read via get_proposal_status
        let rejected = reject_proposal(&storage, &proposal_id, "Use soft delete instead").unwrap();
        assert_eq!(rejected.status, ProposalStatus::Rejected);

        let status_resp = handle_rpc(
            JsonRpcRequest {
                jsonrpc: Some("2.0".into()),
                id: Some(json!(2)),
                method: "tools/call".into(),
                params: json!({
                    "name": "get_proposal_status",
                    "arguments": { "proposal_id": proposal_id }
                }),
            },
            Arc::clone(&storage),
            Arc::clone(&host) as Arc<dyn McpHostBridge>,
        )
        .await
        .unwrap();

        let status_text = status_resp.result.unwrap()["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(status_text.contains("Use soft delete instead"));
        assert!(status_text.contains("rejected"));
    }
}
