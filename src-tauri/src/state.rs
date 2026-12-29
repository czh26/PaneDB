use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use panedb_core::{
    AiChangeProposal, ConnectionConfig, DatabaseDriver, MaskRuleConfig, McpServerStatus,
    PaneError, PaneResult, PrivacyMasker, ResultSetStore, WorkspaceContextSnapshot,
};
use panedb_drivers::connect_driver;
use panedb_drivers::localfile::LocalFileDriver;
use panedb_mcp::{McpHostBridge, McpHttpServer};
use panedb_storage::LocalStore;
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, RwLock};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const DEFAULT_MCP_PORT: u16 = 38471;
pub const LOCAL_FILES_CONN_ID: &str = "__local_files__";

pub struct ActiveConnection {
    pub config: ConnectionConfig,
    pub driver: Arc<dyn DatabaseDriver>,
}

pub struct AppState {
    pub storage: Arc<LocalStore>,
    pub connections: Arc<RwLock<HashMap<String, ActiveConnection>>>,
    pub local_files: Arc<LocalFileDriver>,
    pub result_store: Arc<ResultSetStore>,
    pub running_queries: RwLock<HashMap<String, CancellationToken>>,
    pub privacy_mask_enabled: AtomicBool,
    pub masker: Arc<RwLock<PrivacyMasker>>,
    pub workspace_context: Arc<RwLock<WorkspaceContextSnapshot>>,
    pub mcp_token: RwLock<String>,
    pub mcp_server: Mutex<Option<McpHttpServer>>,
}

impl AppState {
    pub fn new(storage: LocalStore) -> PaneResult<Self> {
        let rules = storage.load_mask_rules()?;
        let masker = PrivacyMasker::from_configs(&rules);

        let token = match storage.get_workspace_value("mcp_bearer_token")? {
            Some(existing) if !existing.trim().is_empty() => existing,
            _ => {
                let generated = generate_bearer_token();
                let _ = storage.set_workspace_value("mcp_bearer_token", &generated);
                generated
            }
        };

        Ok(Self {
            storage: Arc::new(storage),
            connections: Arc::new(RwLock::new(HashMap::new())),
            local_files: Arc::new(LocalFileDriver::new()),
            result_store: Arc::new(ResultSetStore::default()),
            running_queries: RwLock::new(HashMap::new()),
            privacy_mask_enabled: AtomicBool::new(false),
            masker: Arc::new(RwLock::new(masker)),
            workspace_context: Arc::new(RwLock::new(WorkspaceContextSnapshot::default())),
            mcp_token: RwLock::new(token),
            mcp_server: Mutex::new(None),
        })
    }

    pub async fn get_active_connection(
        &self,
        connection_id: &str,
    ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)> {
        if connection_id == LOCAL_FILES_CONN_ID {
            let now = chrono::Utc::now();
            return Ok((
                local_files_connection_config(now),
                Arc::clone(&self.local_files) as Arc<dyn DatabaseDriver>,
            ));
        }
        let guard = self.connections.read().await;
        let active = guard.get(connection_id).ok_or_else(|| {
            PaneError::ConnectionFailed(format!("Connection '{connection_id}' is not connected"))
        })?;
        Ok((active.config.clone(), Arc::clone(&active.driver)))
    }

    pub fn is_privacy_mask_enabled(&self) -> bool {
        self.privacy_mask_enabled.load(Ordering::Relaxed)
    }

    pub fn set_privacy_mask_enabled(&self, enabled: bool) {
        self.privacy_mask_enabled.store(enabled, Ordering::Relaxed);
    }

    pub async fn current_masker(&self) -> Option<PrivacyMasker> {
        if self.is_privacy_mask_enabled() {
            Some(self.masker.read().await.clone())
        } else {
            None
        }
    }

    pub async fn reload_masker(&self, rules: &[MaskRuleConfig]) {
        *self.masker.write().await = PrivacyMasker::from_configs(rules);
    }

    pub fn create_mcp_bridge(&self, app_handle: AppHandle) -> Arc<dyn McpHostBridge> {
        Arc::new(TauriMcpBridge {
            app_handle,
            storage: Arc::clone(&self.storage),
            connections: Arc::clone(&self.connections),
            local_files: Arc::clone(&self.local_files),
            masker: Arc::clone(&self.masker),
            workspace_context: Arc::clone(&self.workspace_context),
        })
    }

    pub async fn mcp_status(&self) -> PaneResult<McpServerStatus> {
        let pending = self.storage.count_pending_proposals().unwrap_or(0);
        let authorized = self
            .storage
            .list_connections()
            .map(|list| list.into_iter().filter(|(c, _)| c.mcp_enabled).count())
            .unwrap_or(0);
        let token = self.mcp_token.read().await.clone();
        let guard = self.mcp_server.lock().await;
        if let Some(srv) = guard.as_ref() {
            Ok(McpServerStatus {
                running: true,
                bind_addr: srv.addr.to_string(),
                endpoint_url: srv.endpoint_url(),
                token,
                pending_proposal_count: pending,
                authorized_connection_count: authorized,
            })
        } else {
            Ok(McpServerStatus {
                running: false,
                bind_addr: format!("127.0.0.1:{DEFAULT_MCP_PORT}"),
                endpoint_url: format!("http://127.0.0.1:{DEFAULT_MCP_PORT}/mcp"),
                token,
                pending_proposal_count: pending,
                authorized_connection_count: authorized,
            })
        }
    }
}

pub fn generate_bearer_token() -> String {
    format!(
        "pdb_{}{}",
        Uuid::new_v4().simple(),
        &Uuid::new_v4().simple().to_string()[..12]
    )
}

pub struct TauriMcpBridge {
    app_handle: AppHandle,
    storage: Arc<LocalStore>,
    connections: Arc<RwLock<HashMap<String, ActiveConnection>>>,
    local_files: Arc<LocalFileDriver>,
    masker: Arc<RwLock<PrivacyMasker>>,
    workspace_context: Arc<RwLock<WorkspaceContextSnapshot>>,
}

pub fn local_files_connection_config(now: chrono::DateTime<chrono::Utc>) -> ConnectionConfig {
    ConnectionConfig {
        id: LOCAL_FILES_CONN_ID.to_string(),
        name: "Local Files (DataFusion)".to_string(),
        kind: panedb_core::DatabaseKind::LocalFile,
        group_name: Some("Local".to_string()),
        host: "local".to_string(),
        port: 0,
        username: String::new(),
        database: Some("local".to_string()),
        ssl_mode: panedb_core::SslMode::Disable,
        read_only: true,
        environment: panedb_core::EnvironmentTag::Local,
        color_hex: Some("#0EA5E9".to_string()),
        mcp_enabled: true,
        mcp_mask_sensitive: true,
        ssh_enabled: false,
        ssh_host: None,
        ssh_port: None,
        ssh_username: None,
        ssh_key_path: None,
        notes: Some("Mounted local CSV / JSON / Parquet files".to_string()),
        created_at: now,
        updated_at: now,
    }
}

impl TauriMcpBridge {
    async fn ensure_connected(
        &self,
        connection_id: &str,
        require_mcp_authorized: bool,
    ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)> {
        if connection_id == LOCAL_FILES_CONN_ID {
            return Ok((
                local_files_connection_config(chrono::Utc::now()),
                Arc::clone(&self.local_files) as Arc<dyn DatabaseDriver>,
            ));
        }
        {
            let guard = self.connections.read().await;
            if let Some(active) = guard.get(connection_id) {
                if require_mcp_authorized && !active.config.mcp_enabled {
                    return Err(PaneError::ReadOnlyViolation(format!(
                        "Connection '{}' is not authorized for MCP access",
                        active.config.name
                    )));
                }
                return Ok((active.config.clone(), Arc::clone(&active.driver)));
            }
        }

        let (config, secrets) = self.storage.get_connection(connection_id)?;
        if require_mcp_authorized && !config.mcp_enabled {
            return Err(PaneError::ReadOnlyViolation(format!(
                "Connection '{}' is not authorized for MCP access",
                config.name
            )));
        }

        let driver = connect_driver(config.clone(), secrets).await?;
        self.connections.write().await.insert(
            connection_id.to_string(),
            ActiveConnection {
                config: config.clone(),
                driver: Arc::clone(&driver),
            },
        );
        Ok((config, driver))
    }
}

#[async_trait]
impl McpHostBridge for TauriMcpBridge {
    async fn list_authorized_connections(&self) -> PaneResult<Vec<ConnectionConfig>> {
        let all = self.storage.list_connections()?;
        let mut list: Vec<ConnectionConfig> = all
            .into_iter()
            .map(|(cfg, _)| cfg)
            .filter(|c| c.mcp_enabled)
            .collect();
        if !self.local_files.list_mounted().await.is_empty() {
            list.push(local_files_connection_config(chrono::Utc::now()));
        }
        Ok(list)
    }

    async fn get_authorized_connection(
        &self,
        connection_id: &str,
    ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)> {
        self.ensure_connected(connection_id, true).await
    }

    async fn get_any_connection(
        &self,
        connection_id: &str,
    ) -> PaneResult<(ConnectionConfig, Arc<dyn DatabaseDriver>)> {
        self.ensure_connected(connection_id, false).await
    }

    async fn current_masker(&self) -> PrivacyMasker {
        self.masker.read().await.clone()
    }

    async fn get_workspace_context(&self) -> WorkspaceContextSnapshot {
        self.workspace_context.read().await.clone()
    }

    fn notify_proposal_created(&self, proposal: &AiChangeProposal) {
        let _ = self.app_handle.emit("panedb://proposal-created", proposal);
    }

    fn request_open_table(
        &self,
        connection_id: &str,
        database: Option<&str>,
        schema: Option<&str>,
        table: &str,
    ) {
        let _ = self.app_handle.emit(
            "panedb://ui-action",
            serde_json::json!({
                "action": "open_table",
                "connectionId": connection_id,
                "database": database,
                "schema": schema,
                "table": table
            }),
        );
    }

    fn request_open_query(&self, connection_id: &str, database: Option<&str>, sql: &str) {
        let _ = self.app_handle.emit(
            "panedb://ui-action",
            serde_json::json!({
                "action": "open_query",
                "connectionId": connection_id,
                "database": database,
                "sql": sql
            }),
        );
    }
}
