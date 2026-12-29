import { invoke } from "@tauri-apps/api/core";
import type {
  AiChangeProposal,
  AlterTableOp,
  ApproveProposalRequest,
  AuditLogEntry,
  CompletionSchema,
  ConnectionSummary,
  CreateTableDesign,
  DataDiffReport,
  DatabaseKind,
  DiffTargetSpec,
  EntityLanguage,
  ExplainReport,
  ExportResult,
  ExportTableRequest,
  ImportResult,
  ImportTableRequest,
  McpServerStatus,
  MongoFindRequest,
  MongoFindResponse,
  MongoIndexMeta,
  MongoMutation,
  MountedFileInfo,
  MutationApplyResult,
  MutationPreview,
  ParsedConnectionUri,
  ProposalStatus,
  QueryExecutionSummary,
  QueryHistoryEntry,
  QueryResultPage,
  RedisCommandResult,
  RedisKeyDetail,
  RedisMutation,
  RedisPrefixNode,
  RedisScanPage,
  RowMutation,
  SaveConnectionRequest,
  SaveSnippetRequest,
  SchemaDiffReport,
  ServerInfo,
  SqlDiagnostic,
  SqlSnippet,
  StepPreflightResult,
  TablePageRequest,
  TablePageResponse,
  TableSchema,
  TimeCapsuleSnapshot,
  TreeNode,
  WorkspaceContextSnapshot,
} from "../types/panedb";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function extractErrorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object") {
    const rec = err as Record<string, unknown>;
    if (typeof rec.message === "string") return rec.message;
    if (typeof rec.code === "string" && typeof rec.message === "string") {
      return `[${rec.code}] ${rec.message}`;
    }
  }
  return String(err);
}

export const api = {
  listConnections: () => invoke<ConnectionSummary[]>("list_connections"),

  saveConnection: (req: SaveConnectionRequest) =>
    invoke<ConnectionSummary>("save_connection", { req }),

  deleteConnection: (id: string) => invoke<void>("delete_connection", { id }),

  testConnection: (req: SaveConnectionRequest) =>
    invoke<ServerInfo>("test_connection", { req }),

  connectDatabase: (id: string) => invoke<ServerInfo>("connect_database", { id }),

  disconnectDatabase: (id: string) => invoke<void>("disconnect_database", { id }),

  listTreeNodes: (connectionId: string, parentPath: string[]) =>
    invoke<TreeNode[]>("list_tree_nodes", { connectionId, parentPath }),

  describeTable: (
    connectionId: string,
    database: string | null,
    schema: string | null,
    table: string,
  ) => invoke<TableSchema>("describe_table", { connectionId, database, schema, table }),

  listCompletionSchema: (connectionId: string, database: string | null) =>
    invoke<CompletionSchema>("list_completion_schema", { connectionId, database }),

  fetchTablePage: (connectionId: string, request: TablePageRequest) =>
    invoke<TablePageResponse>("fetch_table_page", { connectionId, request }),

  previewTableMutations: (
    connectionId: string,
    schema: string | null,
    table: string,
    mutations: RowMutation[],
  ) =>
    invoke<MutationPreview>("preview_table_mutations", {
      connectionId,
      schema,
      table,
      mutations,
    }),

  applyTableMutations: (
    connectionId: string,
    database: string | null,
    schema: string | null,
    table: string,
    mutations: RowMutation[],
  ) =>
    invoke<MutationApplyResult>("apply_table_mutations", {
      connectionId,
      database,
      schema,
      table,
      mutations,
    }),

  executeSql: (
    connectionId: string,
    sessionId: string,
    database: string | null,
    sql: string,
    maxRows?: number,
  ) =>
    invoke<QueryExecutionSummary>("execute_sql", {
      connectionId,
      sessionId,
      database,
      sql,
      maxRows: maxRows ?? null,
    }),

  fetchQueryResultPage: (
    resultId: string,
    statementIndex: number,
    offset: number,
    limit: number,
  ) =>
    invoke<QueryResultPage>("fetch_query_result_page", {
      resultId,
      statementIndex,
      offset,
      limit,
    }),

  releaseQueryResult: (resultId: string) =>
    invoke<void>("release_query_result", { resultId }),

  cancelRunningQuery: (sessionId: string) =>
    invoke<boolean>("cancel_running_query", { sessionId }),

  lintSql: (kind: DatabaseKind, sql: string) =>
    invoke<SqlDiagnostic[]>("lint_sql_query", { kind, sql }),

  generateEntityCode: (table: TableSchema, language: EntityLanguage) =>
    invoke<string>("generate_entity_code_cmd", { table, language }),

  listQueryHistory: (connectionId: string | null, limit = 80) =>
    invoke<QueryHistoryEntry[]>("list_query_history", { connectionId, limit }),

  setPrivacyMaskEnabled: (enabled: boolean) =>
    invoke<boolean>("set_privacy_mask_enabled", { enabled }),

  getPrivacyMaskState: () =>
    invoke<{ enabled: boolean; rules: unknown[] }>("get_privacy_mask_state"),

  loadWorkspaceLayout: () => invoke<string | null>("load_workspace_layout"),

  saveWorkspaceLayout: (layoutJson: string) =>
    invoke<void>("save_workspace_layout", { layoutJson }),

  // Redis
  redisScanKeys: (
    connectionId: string,
    db: number,
    cursor: number,
    pattern: string,
    count = 200,
  ) => invoke<RedisScanPage>("redis_scan_keys", { connectionId, db, cursor, pattern, count }),

  redisBuildPrefixTree: (keys: string[], delimiter = ":") =>
    invoke<RedisPrefixNode[]>("redis_build_prefix_tree", { keys, delimiter }),

  redisGetKeyDetail: (connectionId: string, db: number, key: string) =>
    invoke<RedisKeyDetail>("redis_get_key_detail", { connectionId, db, key }),

  redisMutateKey: (connectionId: string, db: number, key: string, mutation: RedisMutation) =>
    invoke<string>("redis_mutate_key", { connectionId, db, key, mutation }),

  redisExecuteCommand: (connectionId: string, db: number, commandLine: string) =>
    invoke<RedisCommandResult>("redis_execute_command", { connectionId, db, commandLine }),

  // MongoDB
  mongoFindDocuments: (connectionId: string, request: MongoFindRequest) =>
    invoke<MongoFindResponse>("mongo_find_documents", { connectionId, request }),

  mongoAggregateDocuments: (
    connectionId: string,
    database: string,
    collection: string,
    pipelineJson: string,
  ) =>
    invoke<MongoFindResponse>("mongo_aggregate_documents", {
      connectionId,
      database,
      collection,
      pipelineJson,
    }),

  mongoApplyMutation: (
    connectionId: string,
    database: string,
    collection: string,
    mutation: MongoMutation,
  ) => invoke<string>("mongo_apply_mutation", { connectionId, database, collection, mutation }),

  mongoListIndexes: (connectionId: string, database: string, collection: string) =>
    invoke<MongoIndexMeta[]>("mongo_list_indexes", { connectionId, database, collection }),

  // MCP Server, Proposals, Audit Logs & Time Capsule
  getMcpStatus: () => invoke<McpServerStatus>("get_mcp_status"),

  startMcpServer: (port?: number) =>
    invoke<McpServerStatus>("start_mcp_server", { port: port ?? null }),

  stopMcpServer: () => invoke<McpServerStatus>("stop_mcp_server"),

  rotateMcpToken: () => invoke<McpServerStatus>("rotate_mcp_token"),

  listAiProposals: (statusFilter?: ProposalStatus | null, limit = 100) =>
    invoke<AiChangeProposal[]>("list_ai_proposals", {
      statusFilter: statusFilter ?? null,
      limit,
    }),

  preflightAiProposal: (proposalId: string) =>
    invoke<StepPreflightResult[]>("preflight_ai_proposal", { proposalId }),

  approveAiProposal: (req: ApproveProposalRequest) =>
    invoke<AiChangeProposal>("approve_ai_proposal", { req }),

  rejectAiProposal: (proposalId: string, reviewerNote: string) =>
    invoke<AiChangeProposal>("reject_ai_proposal", { proposalId, reviewerNote }),

  listAuditLogs: (limit = 150) => invoke<AuditLogEntry[]>("list_audit_logs", { limit }),

  updateWorkspaceContext: (ctx: WorkspaceContextSnapshot) =>
    invoke<void>("update_workspace_context", { ctx }),

  listTimeCapsules: (connectionId?: string | null, limit = 100) =>
    invoke<TimeCapsuleSnapshot[]>("list_time_capsules", {
      connectionId: connectionId ?? null,
      limit,
    }),

  deleteTimeCapsule: (id: string) => invoke<void>("delete_time_capsule", { id }),

  // M3: Native Dialogs, Local File SQL, DDL Designer, EXPLAIN, Streaming IO & Snippets
  pickOpenFile: (title: string, extensions: string[]) =>
    invoke<string | null>("pick_open_file", { title, extensions }),

  pickSaveFile: (title: string, defaultName: string, extensions: string[]) =>
    invoke<string | null>("pick_save_file", { title, defaultName, extensions }),

  mountLocalFile: (filePath: string) =>
    invoke<MountedFileInfo>("mount_local_file", { filePath }),

  unmountLocalFile: (tableName: string) =>
    invoke<void>("unmount_local_file", { tableName }),

  listMountedLocalFiles: () => invoke<MountedFileInfo[]>("list_mounted_local_files"),

  previewCreateTableDdl: (connectionId: string, design: CreateTableDesign) =>
    invoke<string[]>("preview_create_table_ddl", { connectionId, design }),

  previewAlterTableDdl: (
    connectionId: string,
    schema: string | null,
    table: string,
    ops: AlterTableOp[],
  ) => invoke<string[]>("preview_alter_table_ddl", { connectionId, schema, table, ops }),

  executeDdlStatements: (
    connectionId: string,
    database: string | null,
    statements: string[],
  ) =>
    invoke<MutationApplyResult>("execute_ddl_statements", {
      connectionId,
      database,
      statements,
    }),

  explainSqlPlan: (connectionId: string, database: string | null, sql: string) =>
    invoke<ExplainReport>("explain_sql_plan", { connectionId, database, sql }),

  exportTableFile: (connectionId: string, request: ExportTableRequest) =>
    invoke<ExportResult>("export_table_file", { connectionId, request }),

  importTableFile: (connectionId: string, request: ImportTableRequest) =>
    invoke<ImportResult>("import_table_file", { connectionId, request }),

  listSqlSnippets: (connectionId?: string | null) =>
    invoke<SqlSnippet[]>("list_sql_snippets", { connectionId: connectionId ?? null }),

  saveSqlSnippet: (req: SaveSnippetRequest) => invoke<SqlSnippet>("save_sql_snippet", { req }),

  deleteSqlSnippet: (id: string) => invoke<void>("delete_sql_snippet", { id }),

  // M4: URI Parser & Live Schema / Data Diff
  parseConnectionUri: (uri: string) =>
    invoke<ParsedConnectionUri>("parse_connection_uri_cmd", { uri }),

  compareTableSchemas: (left: DiffTargetSpec, right: DiffTargetSpec) =>
    invoke<SchemaDiffReport>("compare_table_schemas_cmd", { left, right }),

  compareTableData: (
    left: DiffTargetSpec,
    right: DiffTargetSpec,
    keyColumns: string[],
    rowLimit?: number | null,
  ) =>
    invoke<DataDiffReport>("compare_table_data_cmd", {
      left,
      right,
      keyColumns,
      rowLimit: rowLimit ?? null,
    }),
};
