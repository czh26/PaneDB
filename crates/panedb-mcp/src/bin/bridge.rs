//! Lightweight stdio-to-HTTP JSON-RPC bridge for legacy stdio-only MCP clients.
//!
//! Usage:
//!   PANEDB_MCP_URL=http://127.0.0.1:38471/mcp PANEDB_MCP_TOKEN=<token> panedb-mcp-bridge

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

#[tokio::main]
async fn main() {
    let url = std::env::var("PANEDB_MCP_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:38471/mcp".to_string());
    let token = std::env::var("PANEDB_MCP_TOKEN").unwrap_or_default();

    let (host_port, path) = parse_local_url(&url);
    let stdin = BufReader::new(tokio::io::stdin());
    let mut lines = stdin.lines();
    let mut stdout = tokio::io::stdout();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match post_json(&host_port, &path, &token, trimmed).await {
            Ok(Some(resp_body)) => {
                let _ = stdout.write_all(resp_body.as_bytes()).await;
                let _ = stdout.write_all(b"\n").await;
                let _ = stdout.flush().await;
            }
            Ok(None) => {}
            Err(err) => {
                let fallback = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32000, "message": format!("PaneDB MCP bridge error: {err}") }
                });
                let _ = stdout
                    .write_all(format!("{fallback}\n").as_bytes())
                    .await;
                let _ = stdout.flush().await;
            }
        }
    }
}

fn parse_local_url(url: &str) -> (String, String) {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .unwrap_or(url);
    match rest.split_once('/') {
        Some((hp, p)) => (hp.to_string(), format!("/{p}")),
        None => (rest.to_string(), "/mcp".to_string()),
    }
}

async fn post_json(
    host_port: &str,
    path: &str,
    token: &str,
    body: &str,
) -> Result<Option<String>, String> {
    let mut stream = TcpStream::connect(host_port)
        .await
        .map_err(|e| format!("Connect {host_port} failed: {e}"))?;

    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host_port}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .await
        .map_err(|e| e.to_string())?;

    let text = String::from_utf8_lossy(&raw);
    let Some((_head, resp_body)) = text.split_once("\r\n\r\n") else {
        return Ok(None);
    };
    let trimmed = resp_body.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}
