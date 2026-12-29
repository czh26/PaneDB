mod commands;
mod state;

use panedb_storage::LocalStore;
use state::AppState;
use tauri::Manager;
use tracing_subscriber::EnvFilter;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

    let storage = LocalStore::open_default().expect("Failed to initialize PaneDB local storage");
    let app_state = AppState::new(storage).expect("Failed to initialize PaneDB state");

    tauri::Builder::default()
        .manage(app_state)
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_focus();
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_connections,
            commands::save_connection,
            commands::delete_connection,
            commands::test_connection,
            commands::connect_database,
            commands::disconnect_database,
            commands::list_tree_nodes,
            commands::describe_table,
            commands::list_completion_schema,
            commands::fetch_table_page,
            commands::preview_table_mutations,
            commands::apply_table_mutations,
            commands::execute_sql,
            commands::fetch_query_result_page,
            commands::release_query_result,
            commands::cancel_running_query,
            commands::lint_sql_query,
            commands::generate_entity_code_cmd,
            commands::list_query_history,
            commands::redis_scan_keys,
            commands::redis_build_prefix_tree,
            commands::redis_get_key_detail,
            commands::redis_mutate_key,
            commands::redis_execute_command,
            commands::mongo_find_documents,
            commands::mongo_aggregate_documents,
            commands::mongo_apply_mutation,
            commands::mongo_list_indexes,
            commands::get_mcp_status,
            commands::start_mcp_server,
            commands::stop_mcp_server,
            commands::rotate_mcp_token,
            commands::list_ai_proposals,
            commands::preflight_ai_proposal,
            commands::approve_ai_proposal,
            commands::reject_ai_proposal,
            commands::submit_ai_proposal_local,
            commands::list_audit_logs,
            commands::update_workspace_context,
            commands::list_time_capsules,
            commands::delete_time_capsule,
            commands::set_privacy_mask_enabled,
            commands::get_privacy_mask_state,
            commands::save_privacy_mask_rules,
            commands::load_workspace_layout,
            commands::save_workspace_layout,
            commands::pick_open_file,
            commands::pick_save_file,
            commands::mount_local_file,
            commands::unmount_local_file,
            commands::list_mounted_local_files,
            commands::preview_create_table_ddl,
            commands::preview_alter_table_ddl,
            commands::execute_ddl_statements,
            commands::explain_sql_plan,
            commands::export_table_file,
            commands::import_table_file,
            commands::list_sql_snippets,
            commands::save_sql_snippet,
            commands::delete_sql_snippet,
            commands::parse_connection_uri_cmd,
            commands::compare_table_schemas_cmd,
            commands::compare_table_data_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PaneDB");
}
