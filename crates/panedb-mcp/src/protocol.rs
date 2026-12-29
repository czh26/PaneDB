use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use panedb_core::{
    AuditLogEntry, DatabaseKind, MongoFindRequest, PaneError, PaneResult, SubmitProposalRequest,
    SubmitProposalStepInput,
};
use panedb_storage::LocalStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::runtime::{submit_change_proposal, McpHostBridge};

const PROTOCOL_VERSION: &str = "2025-03-26";
const MCP_MAX_READ_ROWS: usize = 500;

#[derive(Debug, Deserialize)]
pub struct JsonRpcRequest {
    #[allow(dead_code)]
    pub jsonrpc: Option<String>,
    pub id: Option<Value>,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
}

impl JsonRpcResponse {
    pub fn ok(id: Option<Value>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Option<Value>, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(JsonRpcError {
                code,
                message: message.into(),
            }),
        }
    }
}

pub async fn handle_rpc(
    req: JsonRpcRequest,
    storage: Arc<LocalStore>,
    host: Arc<dyn McpHostBridge>,
) -> Option<JsonRpcResponse> {
    let id = req.id.clone();

    match req.method.as_str() {
        "initialize" => Some(JsonRpcResponse::ok(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false }
                },
                "serverInfo": {
                    "name": "PaneDB",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": "PaneDB MCP enforces strict read-only access for direct database execution. Sensitive columns are masked in Rust. To perform ANY write, update, DDL, or delete operation, aggregate all steps into a single call to `submit_change_proposal`. PaneDB immediately returns a proposal_id and the user reviews and executes the proposal autonomously inside PaneDB without you needing to wait."
            }),
        )),
        "notifications/initialized" | "notifications/cancelled" => None,
        "ping" => Some(JsonRpcResponse::ok(id, json!({}))),
        "tools/list" => Some(JsonRpcResponse::ok(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => {
            let name = req
                .params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = req
                .params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let started = Instant::now();
            match dispatch_tool(name, args, &storage, host.as_ref()).await {
                Ok(text) => Some(JsonRpcResponse::ok(
                    id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "isError": false
                    }),
                )),
                Err(err) => {
                    let _ = storage.record_audit_log(&AuditLogEntry {
                        id: Uuid::new_v4().to_string(),
                        source: "mcp_read".into(),
                        connection_id: "mcp".into(),
                        action: name.to_string(),
                        summary: format!("MCP tool '{name}' failed: {err}"),
                        payload_json: None,
                        succeeded: false,
                        affected_rows: None,
                        elapsed_ms: Some(started.elapsed().as_millis() as u64),
                        created_at: Utc::now(),
                    });
                    Some(JsonRpcResponse::ok(
                        id,
                        json!({
                            "content": [{ "type": "text", "text": format!("Error: {err}") }],
                            "isError": true
                        }),
                    ))
                }
            }
        }
        "resources/list" => Some(JsonRpcResponse::ok(
            id,
            json!({
                "resources": [
                    {
                        "uri": "panedb://connections",
                        "name": "Authorized PaneDB Connections",
                        "description": "Metadata of database connections explicitly authorized for MCP access (credentials are never exposed).",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "panedb://workspace/active",
                        "name": "Active PaneDB Workspace Context",
                        "description": "Currently open tabs, active table/SQL editor content, and last error in PaneDB.",
                        "mimeType": "application/json"
                    }
                ]
            }),
        )),
        "resources/read" => {
            let uri = req
                .params
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or("");
            match read_resource(uri, host.as_ref()).await {
                Ok(text) => Some(JsonRpcResponse::ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": text
                        }]
                    }),
                )),
                Err(err) => Some(JsonRpcResponse::err(id, -32602, err.to_string())),
            }
        }
        other => Some(JsonRpcResponse::err(
            id,
            -32601,
            format!("Method not found: {other}"),
        )),
    }
}

async fn read_resource(uri: &str, host: &dyn McpHostBridge) -> PaneResult<String> {
    match uri {
        "panedb://connections" => {
            let conns = host.list_authorized_connections().await?;
            let sanitized: Vec<Value> = conns
                .into_iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "kind": c.kind,
                        "environment": c.environment,
                        "database": c.database,
                        "readOnly": c.read_only,
                        "maskSensitive": c.mcp_mask_sensitive
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&sanitized).unwrap_or_else(|_| "[]".into()))
        }
        "panedb://workspace/active" => {
            let ctx = host.get_workspace_context().await;
            Ok(serde_json::to_string_pretty(&ctx).unwrap_or_else(|_| "{}".into()))
        }
        _ => Err(PaneError::NotFound(format!("Unknown resource URI: {uri}"))),
    }
}

async fn dispatch_tool(
    name: &str,
    args: Value,
    storage: &LocalStore,
    host: &dyn McpHostBridge,
) -> PaneResult<String> {
    let start = Instant::now();
    match name {
        "list_connections" => {
            let conns = host.list_authorized_connections().await?;
            let items: Vec<Value> = conns
                .into_iter()
                .map(|c| {
                    json!({
                        "id": c.id,
                        "name": c.name,
                        "kind": c.kind,
                        "environment": c.environment,
                        "host": c.host,
                        "port": c.port,
                        "database": c.database,
                        "readOnly": c.read_only,
                        "mcpMaskSensitive": c.mcp_mask_sensitive
                    })
                })
                .collect();
            Ok(serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into()))
        }

        "list_objects" => {
            let conn_id = require_str(&args, "connection_id")?;
            let path: Vec<String> = args
                .get("path")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let (_, driver) = host.get_authorized_connection(conn_id).await?;
            let nodes = driver.list_nodes(&path).await?;
            Ok(serde_json::to_string_pretty(&nodes).unwrap_or_else(|_| "[]".into()))
        }

        "describe_schema" => {
            let conn_id = require_str(&args, "connection_id")?;
            let database = args.get("database").and_then(Value::as_str);
            let schema = args.get("schema").and_then(Value::as_str);
            let object = require_str(&args, "object")?;

            let (_, driver) = host.get_authorized_connection(conn_id).await?;
            if let Some(rel) = driver.as_relational() {
                let info = rel.describe_table(database, schema, object).await?;
                Ok(serde_json::to_string_pretty(&info).unwrap_or_else(|_| "{}".into()))
            } else if let Some(doc_eng) = driver.as_document() {
                let db = database.unwrap_or("test");
                let indexes = doc_eng.list_indexes(db, object).await?;
                let sample = doc_eng
                    .find_documents(&MongoFindRequest {
                        database: db.to_string(),
                        collection: object.to_string(),
                        filter_json: None,
                        sort_json: None,
                        projection_json: None,
                        skip: 0,
                        limit: 5,
                    })
                    .await?;
                Ok(serde_json::to_string_pretty(&json!({
                    "database": db,
                    "collection": object,
                    "inferredFields": sample.inferred_columns,
                    "totalDocuments": sample.total_count,
                    "indexes": indexes
                }))
                .unwrap_or_else(|_| "{}".into()))
            } else if let Some(kv) = driver.as_key_value() {
                let db = database.and_then(|d| d.parse::<u32>().ok()).unwrap_or(0);
                let detail = kv.get_key_detail(db, object).await?;
                Ok(serde_json::to_string_pretty(&detail).unwrap_or_else(|_| "{}".into()))
            } else {
                Err(PaneError::UnsupportedOperation(
                    "Schema inspection unsupported for this driver".into(),
                ))
            }
        }

        "execute_read_query" => {
            let conn_id = require_str(&args, "connection_id")?;
            let database = args.get("database").and_then(Value::as_str);
            let query = require_str(&args, "query")?;
            let max_rows = args
                .get("max_rows")
                .and_then(Value::as_u64)
                .map(|v| (v as usize).clamp(1, MCP_MAX_READ_ROWS))
                .unwrap_or(100);

            let (cfg, driver) = host.get_authorized_connection(conn_id).await?;
            let masker = if cfg.mcp_mask_sensitive {
                Some(host.current_masker().await)
            } else {
                None
            };

            let out = if let Some(rel) = driver.as_relational() {
                let mut sets = rel
                    .execute_sql(
                        "mcp_readonly",
                        database,
                        query,
                        true, // ALWAYS read-only
                        max_rows,
                        CancellationToken::new(),
                    )
                    .await?;
                if let Some(m) = masker.as_ref() {
                    for s in &mut sets {
                        s.rows = m.mask_rows(&s.columns, &s.rows);
                    }
                }
                serde_json::to_string_pretty(&sets).unwrap_or_else(|_| "[]".into())
            } else if let Some(kv) = driver.as_key_value() {
                let db = database.and_then(|d| d.parse::<u32>().ok()).unwrap_or(0);
                let res = kv.execute_command(db, query, true).await?;
                serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into())
            } else if let Some(doc_eng) = driver.as_document() {
                let db = database
                    .or(cfg.database.as_deref())
                    .unwrap_or("test");
                let collection = args
                    .get("collection")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        PaneError::InvalidInput(
                            "MongoDB execute_read_query requires 'collection'".into(),
                        )
                    })?;
                let trimmed = query.trim();
                let res = if trimmed.starts_with('[') {
                    doc_eng.aggregate_documents(db, collection, trimmed, true).await?
                } else {
                    doc_eng
                        .find_documents(&MongoFindRequest {
                            database: db.to_string(),
                            collection: collection.to_string(),
                            filter_json: Some(trimmed.to_string()),
                            sort_json: None,
                            projection_json: None,
                            skip: 0,
                            limit: max_rows as i64,
                        })
                        .await?
                };
                serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".into())
            } else {
                return Err(PaneError::UnsupportedOperation(
                    "Unsupported engine for read query".into(),
                ));
            };

            let _ = storage.record_audit_log(&AuditLogEntry {
                id: Uuid::new_v4().to_string(),
                source: "mcp_read".into(),
                connection_id: conn_id.to_string(),
                action: "execute_read_query".into(),
                summary: truncate_line(query, 140),
                payload_json: None,
                succeeded: true,
                affected_rows: None,
                elapsed_ms: Some(start.elapsed().as_millis() as u64),
                created_at: Utc::now(),
            });

            Ok(out)
        }

        "explain_query" => {
            let conn_id = require_str(&args, "connection_id")?;
            let database = args.get("database").and_then(Value::as_str);
            let sql = require_str(&args, "sql")?;
            let (cfg, driver) = host.get_authorized_connection(conn_id).await?;
            let rel = driver.as_relational().ok_or_else(|| {
                PaneError::UnsupportedOperation("EXPLAIN only applies to SQL databases".into())
            })?;
            let explain_sql = match cfg.kind {
                DatabaseKind::SqlServer => format!("SET SHOWPLAN_TEXT ON;\n{sql}"),
                _ => format!("EXPLAIN {sql}"),
            };
            let sets = rel
                .execute_sql(
                    "mcp_readonly",
                    database,
                    &explain_sql,
                    true,
                    200,
                    CancellationToken::new(),
                )
                .await?;
            Ok(serde_json::to_string_pretty(&sets).unwrap_or_else(|_| "[]".into()))
        }

        "get_workspace_context" => {
            let ctx = host.get_workspace_context().await;
            Ok(serde_json::to_string_pretty(&ctx).unwrap_or_else(|_| "{}".into()))
        }

        "open_in_panedb" => {
            let conn_id = require_str(&args, "connection_id")?;
            // Verify connection is authorized before sending UI open command
            let _ = host.get_authorized_connection(conn_id).await?;
            let mode = require_str(&args, "mode")?;
            let database = args.get("database").and_then(Value::as_str);
            match mode {
                "table" => {
                    let table = require_str(&args, "table")?;
                    let schema = args.get("schema").and_then(Value::as_str);
                    host.request_open_table(conn_id, database, schema, table);
                    Ok(json!({ "opened": "table", "table": table }).to_string())
                }
                "query" => {
                    let sql = require_str(&args, "sql")?;
                    host.request_open_query(conn_id, database, sql);
                    Ok(json!({ "opened": "query" }).to_string())
                }
                _ => Err(PaneError::InvalidInput(
                    "mode must be 'table' or 'query'".into(),
                )),
            }
        }

        "submit_change_proposal" => {
            let conn_id = require_str(&args, "connection_id")?.to_string();
            let client_name = args
                .get("client_name")
                .and_then(Value::as_str)
                .unwrap_or("MCP Client")
                .to_string();
            let title = require_str(&args, "title")?.to_string();
            let reason = require_str(&args, "reason")?.to_string();
            let rollback_plan = args
                .get("rollback_plan")
                .and_then(Value::as_str)
                .unwrap_or("Time Capsule snapshot / manual rollback")
                .to_string();
            let steps: Vec<SubmitProposalStepInput> = args
                .get("steps")
                .cloned()
                .ok_or_else(|| PaneError::InvalidInput("Missing 'steps' array".into()))
                .and_then(|v| {
                    serde_json::from_value(v)
                        .map_err(|e| PaneError::InvalidInput(format!("Invalid 'steps': {e}")))
                })?;

            let proposal = submit_change_proposal(
                storage,
                host,
                SubmitProposalRequest {
                    connection_id: conn_id,
                    client_name,
                    title,
                    reason,
                    rollback_plan,
                    steps,
                },
            )
            .await?;

            Ok(serde_json::to_string_pretty(&json!({
                "status": "submitted",
                "proposalId": proposal.id,
                "connectionName": proposal.connection_name,
                "stepCount": proposal.steps.len(),
                "overallRisk": proposal.overall_risk,
                "payloadHash": proposal.payload_hash,
                "message": "Change proposal submitted to PaneDB Approval Inbox. No further AI action is required; the user will review and execute it locally inside PaneDB."
            }))
            .unwrap_or_else(|_| "{}".into()))
        }

        "get_proposal_status" => {
            let proposal_id = require_str(&args, "proposal_id")?;
            let p = storage.get_proposal(proposal_id)?;
            Ok(serde_json::to_string_pretty(&json!({
                "proposalId": p.id,
                "title": p.title,
                "status": p.status,
                "overallRisk": p.overall_risk,
                "reviewerNote": p.reviewer_note,
                "executionReport": p.execution_report,
                "updatedAt": p.updated_at
            }))
            .unwrap_or_else(|_| "{}".into()))
        }

        unknown => Err(PaneError::NotFound(format!("Unknown MCP tool: {unknown}"))),
    }
}

fn require_str<'a>(val: &'a Value, key: &str) -> PaneResult<&'a str> {
    val.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| PaneError::InvalidInput(format!("Missing required string field '{key}'")))
}

fn truncate_line(s: &str, max: usize) -> String {
    let single = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max {
        single
    } else {
        let cut: String = single.chars().take(max).collect();
        format!("{cut}…")
    }
}

pub fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "list_connections",
            "description": "List PaneDB database connections explicitly authorized for MCP access. Never returns credentials.",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "list_objects",
            "description": "Browse databases, schemas, tables, views, collections, or Redis DBs in a tree path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "path": { "type": "array", "items": { "type": "string" }, "description": "Tree path segments; omit or [] for root." }
                },
                "required": ["connection_id"]
            }
        }),
        json!({
            "name": "describe_schema",
            "description": "Inspect table columns, PK/FK, indexes, DDL, MongoDB collection fields/indexes, or Redis key details.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "schema": { "type": "string" },
                    "object": { "type": "string", "description": "Table name, MongoDB collection name, or Redis key." }
                },
                "required": ["connection_id", "object"]
            }
        }),
        json!({
            "name": "execute_read_query",
            "description": "Execute a STRICTLY READ-ONLY query (SQL SELECT/SHOW/EXPLAIN, Redis read-only command, or MongoDB find/read-only aggregate). Writes are hard-blocked; sensitive fields are auto-masked.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "collection": { "type": "string", "description": "Required for MongoDB connections." },
                    "query": { "type": "string", "description": "Read-only SQL, Redis command line, or MongoDB filter JSON / aggregation pipeline JSON." },
                    "max_rows": { "type": "integer", "minimum": 1, "maximum": 500 }
                },
                "required": ["connection_id", "query"]
            }
        }),
        json!({
            "name": "explain_query",
            "description": "Return the execution plan (EXPLAIN) for a SQL query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "database": { "type": "string" },
                    "sql": { "type": "string" }
                },
                "required": ["connection_id", "sql"]
            }
        }),
        json!({
            "name": "get_workspace_context",
            "description": "Read what the user currently has open in PaneDB (active connection, table, SQL editor text, and last error).",
            "inputSchema": { "type": "object", "properties": {} }
        }),
        json!({
            "name": "open_in_panedb",
            "description": "Open a table view or push a draft SQL tab directly into the PaneDB workbench UI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "mode": { "type": "string", "enum": ["table", "query"] },
                    "database": { "type": "string" },
                    "schema": { "type": "string" },
                    "table": { "type": "string" },
                    "sql": { "type": "string" }
                },
                "required": ["connection_id", "mode"]
            }
        }),
        json!({
            "name": "submit_change_proposal",
            "description": "Submit ALL proposed write/update/delete/DDL operations as one bundled change proposal to PaneDB's Approval Inbox. Returns immediately with a proposalId; PaneDB autonomously executes approved steps locally without waiting for AI.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection_id": { "type": "string" },
                    "client_name": { "type": "string", "description": "Name of your AI client (e.g. Claude, Cursor, Antigravity)." },
                    "title": { "type": "string", "description": "Concise summary of the change proposal." },
                    "reason": { "type": "string", "description": "Detailed explanation of why these operations are required." },
                    "rollback_plan": { "type": "string", "description": "How to revert if needed." },
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "description": { "type": "string" },
                                "kind": { "type": "string", "enum": ["sql", "redis_command", "mongo_operation"] },
                                "database": { "type": "string" },
                                "schema": { "type": "string" },
                                "statement": { "type": "string" }
                            },
                            "required": ["description", "statement"]
                        }
                    }
                },
                "required": ["connection_id", "title", "reason", "steps"]
            }
        }),
        json!({
            "name": "get_proposal_status",
            "description": "Read-only status lookup for a previously submitted change proposal (status, reviewer rejection note, and local execution report).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "proposal_id": { "type": "string" }
                },
                "required": ["proposal_id"]
            }
        }),
    ]
}
