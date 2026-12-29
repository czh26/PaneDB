use std::sync::Arc;
use std::time::Instant;

use chrono::Utc;
use panedb_core::{
    build_redis_prefix_tree, parse_connection_uri, AiChangeProposal, AlterTableOp,
    ApproveProposalRequest, AuditLogEntry, CompletionSchema, ConnectionConfig, ConnectionSecrets,
    ConnectionSummary, CreateTableDesign, DataDiffReport, DatabaseKind, DiffTargetSpec,
    ExplainReport, ExportResult, ExportTableRequest, ImportResult, ImportTableRequest,
    MaskRuleConfig, McpServerStatus, MongoFindRequest, MongoFindResponse, MongoIndexMeta,
    MongoMutation, MountedFileInfo, MutationApplyResult, MutationPreview, PaneError,
    ParsedConnectionUri, ProposalStatus, QueryExecutionSummary, QueryHistoryEntry, QueryResultPage,
    RedisCommandResult, RedisKeyDetail, RedisMutation, RedisPrefixNode, RedisScanPage,
    RowMutation, SaveConnectionRequest, SaveSnippetRequest, SchemaDiffReport, ServerInfo,
    SortDirection, SortSpec, SqlSnippet, StepPreflightResult, SubmitProposalRequest,
    TablePageRequest, TablePageResponse, TableSchema, TimeCapsuleSnapshot, TreeNode,
    WorkspaceContextSnapshot,
};
use panedb_drivers::connect_driver;
use panedb_drivers::io::{export_table_streaming, import_file_streaming};
use panedb_mcp::{
    approve_and_execute_proposal, reject_proposal, run_proposal_preflight, submit_change_proposal,
    McpHttpServer,
};
use panedb_sql::{
    build_alter_table_ddl, build_create_table_ddl, build_explain_sql, build_mutation_preview,
    build_safe_edit_snapshot_query, build_time_capsule_reverse_sql, compare_table_rows,
    compare_table_schemas, generate_entity_code, lint_sql, parse_explain_output, EntityLanguage,
    SqlDiagnostic, SqlDialectKind,
};
use serde::Serialize;
use tauri::{AppHandle, State};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::state::{generate_bearer_token, ActiveConnection, AppState, DEFAULT_MCP_PORT};

type CmdResult<T> = Result<T, PaneError>;

const DEFAULT_MAX_QUERY_ROWS: usize = 10_000;
const SAFE_EDIT_CAPSULE_MAX_ROWS: usize = 2_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyMaskState {
    pub enabled: bool,
    pub rules: Vec<MaskRuleConfig>,
}

// ---------------------------------------------------------------------------
// Connection Management
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_connections(state: State<'_, AppState>) -> CmdResult<Vec<ConnectionSummary>> {
    let saved = state.storage.list_connections()?;
    let active = state.connections.read().await;
    Ok(saved
        .into_iter()
        .map(|(config, has_saved_password)| {
            let connected = active.contains_key(&config.id);
            ConnectionSummary {
                config,
                has_saved_password,
                connected,
            }
        })
        .collect())
}

#[tauri::command]
pub async fn save_connection(
    state: State<'_, AppState>,
    req: SaveConnectionRequest,
) -> CmdResult<ConnectionConfig> {
    if req.name.trim().is_empty() {
        return Err(PaneError::InvalidInput("Connection name cannot be empty".into()));
    }
    if req.host.trim().is_empty() {
        return Err(PaneError::InvalidInput("Host cannot be empty".into()));
    }
    let saved = state.storage.save_connection(req)?;
    let mut active = state.connections.write().await;
    if let Some(conn) = active.get_mut(&saved.id) {
        conn.config = saved.clone();
    }
    Ok(saved)
}

#[tauri::command]
pub async fn delete_connection(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    if let Some(active) = state.connections.write().await.remove(&id) {
        let _ = active.driver.close().await;
    }
    state.storage.delete_connection(&id)
}

#[tauri::command]
pub async fn test_connection(
    state: State<'_, AppState>,
    req: SaveConnectionRequest,
) -> CmdResult<ServerInfo> {
    let saved_secrets = req
        .id
        .as_deref()
        .and_then(|existing_id| state.storage.get_connection(existing_id).ok())
        .map(|(_, sec)| sec);

    let password = if req.clear_password {
        None
    } else if let Some(pwd) = req.password.clone().filter(|p| !p.is_empty()) {
        Some(pwd)
    } else {
        saved_secrets.as_ref().and_then(|s| s.password.clone())
    };
    let ssh_password = req
        .ssh_password
        .clone()
        .filter(|p| !p.is_empty())
        .or_else(|| saved_secrets.as_ref().and_then(|s| s.ssh_password.clone()));
    let ssh_passphrase = req
        .ssh_passphrase
        .clone()
        .filter(|p| !p.is_empty())
        .or_else(|| saved_secrets.as_ref().and_then(|s| s.ssh_passphrase.clone()));

    let now = Utc::now();
    let cfg = ConnectionConfig {
        id: req.id.unwrap_or_else(|| "test".into()),
        name: req.name,
        kind: req.kind,
        group_name: req.group_name,
        host: req.host,
        port: req.port,
        username: req.username,
        database: req.database,
        ssl_mode: req.ssl_mode,
        read_only: req.read_only,
        environment: req.environment,
        color_hex: req.color_hex,
        mcp_enabled: req.mcp_enabled,
        mcp_mask_sensitive: req.mcp_mask_sensitive,
        ssh_enabled: req.ssh_enabled,
        ssh_host: req.ssh_host,
        ssh_port: req.ssh_port,
        ssh_username: req.ssh_username,
        ssh_key_path: req.ssh_key_path,
        notes: req.notes,
        created_at: now,
        updated_at: now,
    };

    let driver = connect_driver(
        cfg,
        ConnectionSecrets {
            password,
            ssh_password,
            ssh_passphrase,
        },
    )
    .await?;
    let info = driver.server_info().await?;
    let _ = driver.close().await;
    Ok(info)
}

#[tauri::command]
pub async fn connect_database(state: State<'_, AppState>, id: String) -> CmdResult<ServerInfo> {
    {
        let active = state.connections.read().await;
        if let Some(existing) = active.get(&id) {
            return existing.driver.server_info().await;
        }
    }

    let (config, secrets) = state.storage.get_connection(&id)?;
    let driver = connect_driver(config.clone(), secrets).await?;
    let info = driver.server_info().await?;

    state
        .connections
        .write()
        .await
        .insert(id, ActiveConnection { config, driver });

    Ok(info)
}

#[tauri::command]
pub async fn disconnect_database(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    if let Some(active) = state.connections.write().await.remove(&id) {
        active.driver.close().await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Explorer & Relational Engine
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_tree_nodes(
    state: State<'_, AppState>,
    connection_id: String,
    parent_path: Vec<String>,
) -> CmdResult<Vec<TreeNode>> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    driver.list_nodes(&parent_path).await
}

#[tauri::command]
pub async fn describe_table(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    schema: Option<String>,
    table: String,
) -> CmdResult<TableSchema> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not relational".into()))?;
    rel.describe_table(database.as_deref(), schema.as_deref(), &table)
        .await
}

#[tauri::command]
pub async fn list_completion_schema(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
) -> CmdResult<CompletionSchema> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not relational".into()))?;
    rel.list_completion_schema(database.as_deref()).await
}

#[tauri::command]
pub async fn fetch_table_page(
    state: State<'_, AppState>,
    connection_id: String,
    request: TablePageRequest,
) -> CmdResult<TablePageResponse> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not relational".into()))?;
    let mut page = rel.fetch_table_page(&request).await?;
    if let Some(masker) = state.current_masker().await {
        page.rows = masker.mask_rows(&page.schema.columns, &page.rows);
    }
    Ok(page)
}

#[tauri::command]
pub async fn preview_table_mutations(
    state: State<'_, AppState>,
    connection_id: String,
    schema: Option<String>,
    table: String,
    mutations: Vec<RowMutation>,
) -> CmdResult<MutationPreview> {
    let (config, _) = state.get_active_connection(&connection_id).await?;
    let dialect = SqlDialectKind::from_db_kind(config.kind)
        .ok_or_else(|| PaneError::UnsupportedOperation("Dialect is not SQL".into()))?;
    build_mutation_preview(dialect, schema.as_deref(), &table, &mutations)
}

#[tauri::command]
pub async fn apply_table_mutations(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    schema: Option<String>,
    table: String,
    mutations: Vec<RowMutation>,
) -> CmdResult<MutationApplyResult> {
    let (config, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not relational".into()))?;

    // Automatically capture a Time Capsule snapshot before executing Safe Edit UPDATE/DELETE
    if let Some(dialect) = SqlDialectKind::from_db_kind(config.kind) {
        if let Some((snap_sql, op_hint)) = build_safe_edit_snapshot_query(
            dialect,
            schema.as_deref(),
            &table,
            &mutations,
            SAFE_EDIT_CAPSULE_MAX_ROWS,
        ) {
            if let Ok(sets) = rel
                .execute_sql(
                    "time_capsule_safe_edit",
                    database.as_deref(),
                    &snap_sql,
                    true,
                    SAFE_EDIT_CAPSULE_MAX_ROWS,
                    CancellationToken::new(),
                )
                .await
            {
                if let Some(first) = sets.into_iter().next().filter(|s| !s.rows.is_empty()) {
                    let cols = rel
                        .describe_table(database.as_deref(), schema.as_deref(), &table)
                        .await
                        .map(|s| s.columns)
                        .unwrap_or(first.columns);
                    let reverse_sql = build_time_capsule_reverse_sql(
                        dialect,
                        schema.as_deref(),
                        &table,
                        &cols,
                        &first.rows,
                        op_hint,
                    );
                    let rows_json =
                        serde_json::to_string(&first.rows).unwrap_or_else(|_| "[]".into());
                    let _ = state.storage.save_time_capsule(&TimeCapsuleSnapshot {
                        id: format!("tc_{}", &Uuid::new_v4().simple().to_string()[..10]),
                        connection_id: connection_id.clone(),
                        database: database.clone(),
                        schema_name: schema.clone(),
                        table_name: table.clone(),
                        source: "safe_edit".into(),
                        row_count: first.rows.len(),
                        rows_json,
                        reverse_sql,
                        created_at: Utc::now(),
                    });
                }
            }
        }
    }

    let result = rel
        .apply_mutations(
            database.as_deref(),
            schema.as_deref(),
            &table,
            &mutations,
            config.read_only,
        )
        .await?;

    let _ = state.storage.record_audit_log(&AuditLogEntry {
        id: Uuid::new_v4().to_string(),
        source: "manual_safe_edit".into(),
        connection_id,
        action: "apply_table_mutations".into(),
        summary: format!(
            "Committed {} statement(s) on {}",
            result.statements_executed, table
        ),
        payload_json: None,
        succeeded: true,
        affected_rows: Some(result.total_affected_rows),
        elapsed_ms: Some(result.elapsed_ms),
        created_at: Utc::now(),
    });

    Ok(result)
}

#[tauri::command]
pub async fn execute_sql(
    state: State<'_, AppState>,
    connection_id: String,
    session_id: String,
    database: Option<String>,
    sql: String,
    max_rows: Option<usize>,
) -> CmdResult<QueryExecutionSummary> {
    let (config, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not relational".into()))?;

    let token = CancellationToken::new();
    {
        let mut running = state.running_queries.write().await;
        if let Some(prev) = running.insert(session_id.clone(), token.clone()) {
            prev.cancel();
        }
    }

    let start = Instant::now();
    let exec_result = rel
        .execute_sql(
            &session_id,
            database.as_deref(),
            &sql,
            config.read_only,
            max_rows.unwrap_or(DEFAULT_MAX_QUERY_ROWS),
            token,
        )
        .await;

    state.running_queries.write().await.remove(&session_id);
    let total_elapsed_ms = start.elapsed().as_millis() as u64;

    match exec_result {
        Ok(result_sets) => {
            let total_row_count: u64 = result_sets
                .iter()
                .map(|r| r.affected_rows.unwrap_or(r.total_rows as u64))
                .sum();
            let _ = state.storage.record_query_history(&QueryHistoryEntry {
                id: Uuid::new_v4().to_string(),
                connection_id,
                sql,
                elapsed_ms: total_elapsed_ms,
                row_count: Some(total_row_count),
                succeeded: true,
                error_message: None,
                executed_at: Utc::now(),
            });

            let result_id = Uuid::new_v4().to_string();
            Ok(state
                .result_store
                .insert(result_id, result_sets, total_elapsed_ms))
        }
        Err(err) => {
            let _ = state.storage.record_query_history(&QueryHistoryEntry {
                id: Uuid::new_v4().to_string(),
                connection_id,
                sql,
                elapsed_ms: total_elapsed_ms,
                row_count: None,
                succeeded: false,
                error_message: Some(err.to_string()),
                executed_at: Utc::now(),
            });
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn fetch_query_result_page(
    state: State<'_, AppState>,
    result_id: String,
    statement_index: usize,
    offset: usize,
    limit: usize,
) -> CmdResult<QueryResultPage> {
    let masker = state.current_masker().await;
    state
        .result_store
        .fetch_page(&result_id, statement_index, offset, limit, masker.as_ref())
}

#[tauri::command]
pub async fn release_query_result(state: State<'_, AppState>, result_id: String) -> CmdResult<()> {
    state.result_store.release(&result_id);
    Ok(())
}

#[tauri::command]
pub async fn cancel_running_query(
    state: State<'_, AppState>,
    session_id: String,
) -> CmdResult<bool> {
    if let Some(token) = state.running_queries.read().await.get(&session_id) {
        token.cancel();
        Ok(true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
pub fn lint_sql_query(kind: DatabaseKind, sql: String) -> Vec<SqlDiagnostic> {
    let Some(dialect) = SqlDialectKind::from_db_kind(kind) else {
        return Vec::new();
    };
    lint_sql(&sql, dialect)
}

#[tauri::command]
pub fn generate_entity_code_cmd(table: TableSchema, language: EntityLanguage) -> String {
    generate_entity_code(&table, language)
}

#[tauri::command]
pub fn list_query_history(
    state: State<'_, AppState>,
    connection_id: Option<String>,
    limit: Option<usize>,
) -> CmdResult<Vec<QueryHistoryEntry>> {
    state
        .storage
        .list_query_history(connection_id.as_deref(), limit.unwrap_or(100))
}

// ---------------------------------------------------------------------------
// Redis Engine Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn redis_scan_keys(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    cursor: u64,
    pattern: String,
    count: Option<u64>,
) -> CmdResult<RedisScanPage> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    let kv = driver
        .as_key_value()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not Redis".into()))?;
    kv.scan_keys(db, cursor, &pattern, count.unwrap_or(200))
        .await
}

#[tauri::command]
pub fn redis_build_prefix_tree(
    keys: Vec<String>,
    delimiter: Option<String>,
) -> Vec<RedisPrefixNode> {
    build_redis_prefix_tree(&keys, delimiter.as_deref().unwrap_or(":"))
}

#[tauri::command]
pub async fn redis_get_key_detail(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    key: String,
) -> CmdResult<RedisKeyDetail> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    let kv = driver
        .as_key_value()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not Redis".into()))?;
    kv.get_key_detail(db, &key).await
}

#[tauri::command]
pub async fn redis_mutate_key(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    key: String,
    mutation: RedisMutation,
) -> CmdResult<String> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    let kv = driver
        .as_key_value()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not Redis".into()))?;
    kv.mutate_key(db, &key, &mutation, cfg.read_only).await
}

#[tauri::command]
pub async fn redis_execute_command(
    state: State<'_, AppState>,
    connection_id: String,
    db: u32,
    command_line: String,
) -> CmdResult<RedisCommandResult> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    let kv = driver
        .as_key_value()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not Redis".into()))?;
    kv.execute_command(db, &command_line, cfg.read_only).await
}

// ---------------------------------------------------------------------------
// MongoDB Engine Commands
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn mongo_find_documents(
    state: State<'_, AppState>,
    connection_id: String,
    request: MongoFindRequest,
) -> CmdResult<MongoFindResponse> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    let doc_eng = driver
        .as_document()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not MongoDB".into()))?;
    doc_eng.find_documents(&request).await
}

#[tauri::command]
pub async fn mongo_aggregate_documents(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    pipeline_json: String,
) -> CmdResult<MongoFindResponse> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    let doc_eng = driver
        .as_document()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not MongoDB".into()))?;
    doc_eng
        .aggregate_documents(&database, &collection, &pipeline_json, cfg.read_only)
        .await
}

#[tauri::command]
pub async fn mongo_apply_mutation(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
    mutation: MongoMutation,
) -> CmdResult<String> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    let doc_eng = driver
        .as_document()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not MongoDB".into()))?;
    doc_eng
        .apply_document_mutation(&database, &collection, &mutation, cfg.read_only)
        .await
}

#[tauri::command]
pub async fn mongo_list_indexes(
    state: State<'_, AppState>,
    connection_id: String,
    database: String,
    collection: String,
) -> CmdResult<Vec<MongoIndexMeta>> {
    let (_, driver) = state.get_active_connection(&connection_id).await?;
    let doc_eng = driver
        .as_document()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not MongoDB".into()))?;
    doc_eng.list_indexes(&database, &collection).await
}

// ---------------------------------------------------------------------------
// Built-in AI MCP Server, Proposals, Audit Logs & Time Capsule
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_mcp_status(state: State<'_, AppState>) -> CmdResult<McpServerStatus> {
    state.mcp_status().await
}

#[tauri::command]
pub async fn start_mcp_server(
    app: AppHandle,
    state: State<'_, AppState>,
    port: Option<u16>,
) -> CmdResult<McpServerStatus> {
    {
        let guard = state.mcp_server.lock().await;
        if guard.is_some() {
            drop(guard);
            return state.mcp_status().await;
        }
    }

    let token = state.mcp_token.read().await.clone();
    let bridge = state.create_mcp_bridge(app);
    let server = McpHttpServer::start(
        port.unwrap_or(DEFAULT_MCP_PORT),
        token,
        Arc::clone(&state.storage),
        bridge,
    )
    .await?;

    *state.mcp_server.lock().await = Some(server);
    state.mcp_status().await
}

#[tauri::command]
pub async fn stop_mcp_server(state: State<'_, AppState>) -> CmdResult<McpServerStatus> {
    if let Some(mut srv) = state.mcp_server.lock().await.take() {
        srv.stop();
    }
    state.mcp_status().await
}

#[tauri::command]
pub async fn rotate_mcp_token(
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<McpServerStatus> {
    let new_token = generate_bearer_token();
    state
        .storage
        .set_workspace_value("mcp_bearer_token", &new_token)?;
    *state.mcp_token.write().await = new_token.clone();

    let was_running_port = {
        let mut guard = state.mcp_server.lock().await;
        guard.take().map(|mut srv| {
            let p = srv.addr.port();
            srv.stop();
            p
        })
    };

    if let Some(port) = was_running_port {
        let bridge = state.create_mcp_bridge(app);
        let server =
            McpHttpServer::start(port, new_token, Arc::clone(&state.storage), bridge).await?;
        *state.mcp_server.lock().await = Some(server);
    }

    state.mcp_status().await
}

#[tauri::command]
pub fn list_ai_proposals(
    state: State<'_, AppState>,
    status_filter: Option<ProposalStatus>,
    limit: Option<usize>,
) -> CmdResult<Vec<AiChangeProposal>> {
    state
        .storage
        .list_proposals(status_filter, limit.unwrap_or(100))
}

#[tauri::command]
pub async fn preflight_ai_proposal(
    app: AppHandle,
    state: State<'_, AppState>,
    proposal_id: String,
) -> CmdResult<Vec<StepPreflightResult>> {
    let proposal = state.storage.get_proposal(&proposal_id)?;
    let bridge = state.create_mcp_bridge(app);
    run_proposal_preflight(bridge.as_ref(), &proposal).await
}

#[tauri::command]
pub async fn approve_ai_proposal(
    app: AppHandle,
    state: State<'_, AppState>,
    req: ApproveProposalRequest,
) -> CmdResult<AiChangeProposal> {
    let bridge = state.create_mcp_bridge(app);
    approve_and_execute_proposal(&state.storage, bridge.as_ref(), req).await
}

#[tauri::command]
pub fn reject_ai_proposal(
    state: State<'_, AppState>,
    proposal_id: String,
    reviewer_note: String,
) -> CmdResult<AiChangeProposal> {
    reject_proposal(&state.storage, &proposal_id, &reviewer_note)
}

#[tauri::command]
pub async fn submit_ai_proposal_local(
    app: AppHandle,
    state: State<'_, AppState>,
    req: SubmitProposalRequest,
) -> CmdResult<AiChangeProposal> {
    let bridge = state.create_mcp_bridge(app);
    submit_change_proposal(&state.storage, bridge.as_ref(), req).await
}

#[tauri::command]
pub fn list_audit_logs(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> CmdResult<Vec<AuditLogEntry>> {
    state.storage.list_audit_logs(limit.unwrap_or(150))
}

#[tauri::command]
pub async fn update_workspace_context(
    state: State<'_, AppState>,
    ctx: WorkspaceContextSnapshot,
) -> CmdResult<()> {
    *state.workspace_context.write().await = ctx;
    Ok(())
}

#[tauri::command]
pub fn list_time_capsules(
    state: State<'_, AppState>,
    connection_id: Option<String>,
    limit: Option<usize>,
) -> CmdResult<Vec<TimeCapsuleSnapshot>> {
    state
        .storage
        .list_time_capsules(connection_id.as_deref(), limit.unwrap_or(100))
}

#[tauri::command]
pub fn delete_time_capsule(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.storage.delete_time_capsule(&id)
}

// ---------------------------------------------------------------------------
// Privacy Mask & Layout
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn set_privacy_mask_enabled(state: State<'_, AppState>, enabled: bool) -> bool {
    state.set_privacy_mask_enabled(enabled);
    enabled
}

#[tauri::command]
pub fn get_privacy_mask_state(state: State<'_, AppState>) -> CmdResult<PrivacyMaskState> {
    Ok(PrivacyMaskState {
        enabled: state.is_privacy_mask_enabled(),
        rules: state.storage.load_mask_rules()?,
    })
}

#[tauri::command]
pub async fn save_privacy_mask_rules(
    state: State<'_, AppState>,
    rules: Vec<MaskRuleConfig>,
) -> CmdResult<()> {
    state.storage.save_mask_rules(&rules)?;
    state.reload_masker(&rules).await;
    Ok(())
}

#[tauri::command]
pub fn load_workspace_layout(state: State<'_, AppState>) -> CmdResult<Option<String>> {
    state.storage.get_workspace_value("dockview_layout")
}

#[tauri::command]
pub fn save_workspace_layout(state: State<'_, AppState>, layout_json: String) -> CmdResult<()> {
    state
        .storage
        .set_workspace_value("dockview_layout", &layout_json)
}

// ---------------------------------------------------------------------------
// M3: Local File SQL Engine (DataFusion), Native File Dialogs, DDL Designer,
//     Visual EXPLAIN, Streaming Import/Export & SQL Snippets
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn pick_open_file(
    title: String,
    extensions: Vec<String>,
) -> CmdResult<Option<String>> {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(&title);
    if !extensions.is_empty() {
        let ext_refs: Vec<&str> = extensions.iter().map(String::as_str).collect();
        dialog = dialog.add_filter("Supported Files", &ext_refs);
    }
    Ok(dialog
        .pick_file()
        .await
        .map(|f| f.path().to_string_lossy().into_owned()))
}

#[tauri::command]
pub async fn pick_save_file(
    title: String,
    default_name: String,
    extensions: Vec<String>,
) -> CmdResult<Option<String>> {
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_title(&title)
        .set_file_name(&default_name);
    if !extensions.is_empty() {
        let ext_refs: Vec<&str> = extensions.iter().map(String::as_str).collect();
        dialog = dialog.add_filter("Export File", &ext_refs);
    }
    Ok(dialog
        .save_file()
        .await
        .map(|f| f.path().to_string_lossy().into_owned()))
}

#[tauri::command]
pub async fn mount_local_file(
    state: State<'_, AppState>,
    file_path: String,
) -> CmdResult<MountedFileInfo> {
    state.local_files.mount_file(&file_path).await
}

#[tauri::command]
pub async fn unmount_local_file(
    state: State<'_, AppState>,
    table_name: String,
) -> CmdResult<()> {
    state.local_files.unmount_file(&table_name).await
}

#[tauri::command]
pub async fn list_mounted_local_files(
    state: State<'_, AppState>,
) -> CmdResult<Vec<MountedFileInfo>> {
    Ok(state.local_files.list_mounted().await)
}

#[tauri::command]
pub async fn preview_create_table_ddl(
    state: State<'_, AppState>,
    connection_id: String,
    design: CreateTableDesign,
) -> CmdResult<Vec<String>> {
    let (cfg, _) = state.get_active_connection(&connection_id).await?;
    let dialect = SqlDialectKind::from_db_kind(cfg.kind)
        .ok_or_else(|| PaneError::UnsupportedOperation("Target engine is not SQL".into()))?;
    build_create_table_ddl(dialect, &design)
}

#[tauri::command]
pub async fn preview_alter_table_ddl(
    state: State<'_, AppState>,
    connection_id: String,
    schema: Option<String>,
    table: String,
    ops: Vec<AlterTableOp>,
) -> CmdResult<Vec<String>> {
    let (cfg, _) = state.get_active_connection(&connection_id).await?;
    let dialect = SqlDialectKind::from_db_kind(cfg.kind)
        .ok_or_else(|| PaneError::UnsupportedOperation("Target engine is not SQL".into()))?;
    build_alter_table_ddl(dialect, schema.as_deref(), &table, &ops)
}

#[tauri::command]
pub async fn execute_ddl_statements(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    statements: Vec<String>,
) -> CmdResult<MutationApplyResult> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    if cfg.read_only {
        return Err(PaneError::ReadOnlyViolation(
            "Connection is in read-only mode; DDL blocked".into(),
        ));
    }
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Driver is not relational".into()))?;
    let start = Instant::now();
    let script = statements.join("\n");
    rel.execute_sql(
        "ddl_designer",
        database.as_deref(),
        &script,
        false,
        10,
        CancellationToken::new(),
    )
    .await?;
    let elapsed_ms = start.elapsed().as_millis() as u64;

    let _ = state.storage.record_audit_log(&AuditLogEntry {
        id: Uuid::new_v4().to_string(),
        source: "table_designer".into(),
        connection_id,
        action: "execute_ddl".into(),
        summary: format!("Executed {} DDL statement(s)", statements.len()),
        payload_json: serde_json::to_string(&statements).ok(),
        succeeded: true,
        affected_rows: Some(0),
        elapsed_ms: Some(elapsed_ms),
        created_at: Utc::now(),
    });

    Ok(MutationApplyResult {
        statements_executed: statements.len(),
        total_affected_rows: 0,
        elapsed_ms,
    })
}

#[tauri::command]
pub async fn explain_sql_plan(
    state: State<'_, AppState>,
    connection_id: String,
    database: Option<String>,
    sql: String,
) -> CmdResult<ExplainReport> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("EXPLAIN only applies to SQL engines".into()))?;
    let dialect = SqlDialectKind::from_db_kind(cfg.kind).unwrap_or(SqlDialectKind::Postgres);
    let explain_sql = build_explain_sql(dialect, &sql);
    let start = Instant::now();
    let sets = rel
        .execute_sql(
            "explain_readonly",
            database.as_deref(),
            &explain_sql,
            true,
            500,
            CancellationToken::new(),
        )
        .await?;
    let elapsed_ms = start.elapsed().as_millis() as u64;

    let raw_output = sets
        .into_iter()
        .flat_map(|s| s.rows.into_iter())
        .map(|row| {
            row.iter()
                .map(|v| v.to_display_string())
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .collect::<Vec<_>>()
        .join("\n");

    Ok(parse_explain_output(dialect, &raw_output, elapsed_ms))
}

#[tauri::command]
pub async fn export_table_file(
    state: State<'_, AppState>,
    connection_id: String,
    request: ExportTableRequest,
) -> CmdResult<ExportResult> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Export requires a relational table".into()))?;
    export_table_streaming(cfg.kind, rel, &request).await
}

#[tauri::command]
pub async fn import_table_file(
    state: State<'_, AppState>,
    connection_id: String,
    request: ImportTableRequest,
) -> CmdResult<ImportResult> {
    let (cfg, driver) = state.get_active_connection(&connection_id).await?;
    let rel = driver
        .as_relational()
        .ok_or_else(|| PaneError::UnsupportedOperation("Import requires a relational table".into()))?;
    let res = import_file_streaming(rel, &request, cfg.read_only).await?;
    let _ = state.storage.record_audit_log(&AuditLogEntry {
        id: Uuid::new_v4().to_string(),
        source: "table_import".into(),
        connection_id,
        action: "import_table_file".into(),
        summary: format!("Imported {} rows into {}", res.rows_imported, request.table),
        payload_json: None,
        succeeded: true,
        affected_rows: Some(res.rows_imported),
        elapsed_ms: Some(res.elapsed_ms),
        created_at: Utc::now(),
    });
    Ok(res)
}

#[tauri::command]
pub fn list_sql_snippets(
    state: State<'_, AppState>,
    connection_id: Option<String>,
) -> CmdResult<Vec<SqlSnippet>> {
    state.storage.list_snippets(connection_id.as_deref())
}

#[tauri::command]
pub fn save_sql_snippet(
    state: State<'_, AppState>,
    req: SaveSnippetRequest,
) -> CmdResult<SqlSnippet> {
    state.storage.save_snippet(req)
}

#[tauri::command]
pub fn delete_sql_snippet(state: State<'_, AppState>, id: String) -> CmdResult<()> {
    state.storage.delete_snippet(&id)
}

// ---------------------------------------------------------------------------
// M4: Connection URI Parser & Live Multi-Pane Schema / Data Diff
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn parse_connection_uri_cmd(uri: String) -> CmdResult<ParsedConnectionUri> {
    parse_connection_uri(&uri)
}

fn format_diff_label(conn_name: &str, target: &DiffTargetSpec) -> String {
    match (&target.database, &target.schema) {
        (Some(db), Some(sc)) if !db.is_empty() && !sc.is_empty() => {
            format!("{conn_name} · {db}.{sc}.{}", target.table)
        }
        (Some(db), _) if !db.is_empty() => format!("{conn_name} · {db}.{}", target.table),
        (_, Some(sc)) if !sc.is_empty() => format!("{conn_name} · {sc}.{}", target.table),
        _ => format!("{conn_name} · {}", target.table),
    }
}

#[tauri::command]
pub async fn compare_table_schemas_cmd(
    state: State<'_, AppState>,
    left: DiffTargetSpec,
    right: DiffTargetSpec,
) -> CmdResult<SchemaDiffReport> {
    let (l_cfg, l_driver) = state.get_active_connection(&left.connection_id).await?;
    let (r_cfg, r_driver) = state.get_active_connection(&right.connection_id).await?;

    let l_rel = l_driver.as_relational().ok_or_else(|| {
        PaneError::UnsupportedOperation("Left target is not a relational engine".into())
    })?;
    let r_rel = r_driver.as_relational().ok_or_else(|| {
        PaneError::UnsupportedOperation("Right target is not a relational engine".into())
    })?;

    let (l_schema, r_schema) = tokio::try_join!(
        l_rel.describe_table(
            left.database.as_deref(),
            left.schema.as_deref(),
            &left.table
        ),
        r_rel.describe_table(
            right.database.as_deref(),
            right.schema.as_deref(),
            &right.table
        ),
    )?;

    let l_dialect = SqlDialectKind::from_db_kind(l_cfg.kind).unwrap_or(SqlDialectKind::Postgres);
    let r_dialect = SqlDialectKind::from_db_kind(r_cfg.kind).unwrap_or(SqlDialectKind::Postgres);

    Ok(compare_table_schemas(
        &l_schema,
        &r_schema,
        l_dialect,
        r_dialect,
        format_diff_label(&l_cfg.name, &left),
        format_diff_label(&r_cfg.name, &right),
    ))
}

#[tauri::command]
pub async fn compare_table_data_cmd(
    state: State<'_, AppState>,
    left: DiffTargetSpec,
    right: DiffTargetSpec,
    key_columns: Vec<String>,
    row_limit: Option<u64>,
) -> CmdResult<DataDiffReport> {
    let start = Instant::now();
    let limit = row_limit.unwrap_or(2000).clamp(1, 5000);

    let (l_cfg, l_driver) = state.get_active_connection(&left.connection_id).await?;
    let (r_cfg, r_driver) = state.get_active_connection(&right.connection_id).await?;

    let l_rel = l_driver.as_relational().ok_or_else(|| {
        PaneError::UnsupportedOperation("Left target is not a relational engine".into())
    })?;
    let r_rel = r_driver.as_relational().ok_or_else(|| {
        PaneError::UnsupportedOperation("Right target is not a relational engine".into())
    })?;

    // Inspect schemas first to pick deterministic sort column (PK or explicit key)
    let (l_schema, r_schema) = tokio::try_join!(
        l_rel.describe_table(
            left.database.as_deref(),
            left.schema.as_deref(),
            &left.table
        ),
        r_rel.describe_table(
            right.database.as_deref(),
            right.schema.as_deref(),
            &right.table
        ),
    )?;

    let choose_sort = |schema: &TableSchema| -> Option<SortSpec> {
        if let Some(first_key) = key_columns.first() {
            if let Some(col) = schema
                .columns
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(first_key))
            {
                return Some(SortSpec {
                    column: col.name.clone(),
                    direction: SortDirection::Asc,
                });
            }
        }
        schema
            .columns
            .iter()
            .find(|c| c.is_primary_key)
            .map(|c| SortSpec {
                column: c.name.clone(),
                direction: SortDirection::Asc,
            })
    };

    let l_req = TablePageRequest {
        database: left.database.clone(),
        schema: left.schema.clone(),
        table: left.table.clone(),
        limit,
        offset: 0,
        filters: vec![],
        sort: choose_sort(&l_schema),
    };
    let r_req = TablePageRequest {
        database: right.database.clone(),
        schema: right.schema.clone(),
        table: right.table.clone(),
        limit,
        offset: 0,
        filters: vec![],
        sort: choose_sort(&r_schema),
    };

    let (l_page, r_page) = tokio::try_join!(
        l_rel.fetch_table_page(&l_req),
        r_rel.fetch_table_page(&r_req),
    )?;

    let truncated = l_page.total_rows.map(|t| t > limit).unwrap_or(false)
        || r_page.total_rows.map(|t| t > limit).unwrap_or(false)
        || (l_page.rows.len() as u64 >= limit)
        || (r_page.rows.len() as u64 >= limit);

    let r_dialect = SqlDialectKind::from_db_kind(r_cfg.kind).unwrap_or(SqlDialectKind::Postgres);
    let elapsed_ms = start.elapsed().as_millis() as u64;

    let mut report = compare_table_rows(
        &l_page.schema,
        &l_page.rows,
        &r_page.schema,
        &r_page.rows,
        r_dialect,
        &key_columns,
        format_diff_label(&l_cfg.name, &left),
        format_diff_label(&r_cfg.name, &right),
        truncated,
        elapsed_ms,
    );

    // Honor engine-level Privacy Mask Mode so screen-sharing never exposes sensitive literals
    if state.privacy_mask_enabled.load(std::sync::atomic::Ordering::Relaxed) {
        let masker = state.masker.read().await;
        let col_metas: Vec<panedb_core::ColumnMeta> = report
            .columns
            .iter()
            .map(|name| panedb_core::ColumnMeta {
                name: name.clone(),
                data_type: "text".into(),
                nullable: true,
                is_primary_key: false,
                is_auto_increment: false,
                default_value: None,
                comment: None,
                foreign_key: None,
            })
            .collect();

        for row in &mut report.rows {
            if let Some(vals) = &mut row.left_values {
                let mut wrapped = vec![std::mem::take(vals)];
                wrapped = masker.mask_rows(&col_metas, &wrapped);
                *vals = wrapped.pop().unwrap_or_default();
            }
            if let Some(vals) = &mut row.right_values {
                let mut wrapped = vec![std::mem::take(vals)];
                wrapped = masker.mask_rows(&col_metas, &wrapped);
                *vals = wrapped.pop().unwrap_or_default();
            }
            for cell in &mut row.changed_cells {
                cell.left_value = masker.mask_value(&cell.column_name, &cell.left_value);
                cell.right_value = masker.mask_value(&cell.column_name, &cell.right_value);
            }
        }
        if !report.sync_left_to_right_sql.is_empty() {
            report.sync_left_to_right_sql.clear();
            report.warnings.push(
                "Privacy Mask Mode is ON: data values are masked and Sync SQL preview is hidden to prevent leaking sensitive literals."
                    .into(),
            );
        }
    }

    Ok(report)
}
