use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use panedb_core::{PaneError, PaneResult};
use panedb_storage::LocalStore;
use serde_json::json;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::protocol::{handle_rpc, JsonRpcRequest};
use crate::runtime::McpHostBridge;

#[derive(Clone)]
struct ServerState {
    token: String,
    storage: Arc<LocalStore>,
    host: Arc<dyn McpHostBridge>,
}

pub struct McpHttpServer {
    pub addr: SocketAddr,
    pub token: String,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl McpHttpServer {
    pub async fn start(
        port: u16,
        token: String,
        storage: Arc<LocalStore>,
        host: Arc<dyn McpHostBridge>,
    ) -> PaneResult<Self> {
        let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = match TcpListener::bind(bind_addr).await {
            Ok(l) => l,
            Err(_) => TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                .await
                .map_err(|e| PaneError::Internal(format!("Bind MCP HTTP listener failed: {e}")))?,
        };
        let actual_addr = listener
            .local_addr()
            .map_err(|e| PaneError::Internal(e.to_string()))?;

        let app = build_router(ServerState {
            token: token.clone(),
            storage,
            host,
        });

        let (tx, rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async {
                let _ = rx.await;
            });
            if let Err(e) = server.await {
                tracing::warn!("MCP HTTP server exited: {e}");
            }
        });

        Ok(Self {
            addr: actual_addr,
            token,
            shutdown_tx: Some(tx),
        })
    }

    pub fn endpoint_url(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for McpHttpServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_router(state: ServerState) -> Router {
    Router::new()
        .route("/health", get(health_handler))
        .route("/mcp", post(mcp_post_handler))
        .with_state(state)
}

async fn health_handler() -> impl IntoResponse {
    Json(json!({ "ok": true, "service": "PaneDB MCP" }))
}

async fn mcp_post_handler(
    State(state): State<ServerState>,
    headers: HeaderMap,
    Json(req): Json<JsonRpcRequest>,
) -> Response {
    if let Err((status, msg)) = verify_request_security(&headers, &state.token) {
        return (status, Json(json!({ "error": msg }))).into_response();
    }

    match handle_rpc(req, state.storage, state.host).await {
        Some(resp) => (StatusCode::OK, Json(resp)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

pub fn verify_request_security(
    headers: &HeaderMap,
    expected_token: &str,
) -> Result<(), (StatusCode, &'static str)> {
    // 1. DNS Rebinding protection via Host header check
    if let Some(host) = headers.get("host").and_then(|h| h.to_str().ok()) {
        let host_only = host.split(':').next().unwrap_or("");
        if host_only != "127.0.0.1" && !host_only.eq_ignore_ascii_case("localhost") {
            return Err((StatusCode::FORBIDDEN, "Forbidden Host header"));
        }
    }

    // 2. Origin check if browser-originated
    if let Some(origin) = headers.get("origin").and_then(|h| h.to_str().ok()) {
        let allowed = origin.starts_with("http://127.0.0.1")
            || origin.starts_with("http://localhost")
            || origin.starts_with("https://127.0.0.1")
            || origin.starts_with("https://localhost")
            || origin.starts_with("tauri://localhost");
        if !allowed {
            return Err((StatusCode::FORBIDDEN, "Forbidden Origin header"));
        }
    }

    // 3. Bearer token verification (constant-time byte comparison)
    let auth = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");

    if !constant_time_eq(auth.as_bytes(), expected_token.as_bytes()) {
        return Err((StatusCode::UNAUTHORIZED, "Invalid or missing Bearer token"));
    }

    Ok(())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
