export type DatabaseKind =
  | "postgre_sql"
  | "my_sql"
  | "sql_server"
  | "redis"
  | "mongo_db"
  | "local_file";

export type EnvironmentTag = "local" | "dev" | "staging" | "production";

export type SslMode = "disable" | "prefer" | "require" | "verify_ca" | "verify_full";

export interface ConnectionSummary {
  id: string;
  name: string;
  kind: DatabaseKind;
  groupName: string | null;
  host: string;
  port: number;
  username: string;
  database: string | null;
  sslMode: SslMode;
  readOnly: boolean;
  environment: EnvironmentTag;
  colorHex: string | null;
  mcpEnabled: boolean;
  mcpMaskSensitive: boolean;
  sshEnabled: boolean;
  sshHost: string | null;
  sshPort: number | null;
  sshUsername: string | null;
  sshKeyPath: string | null;
  notes: string | null;
  createdAt: string;
  updatedAt: string;
  hasSavedPassword: boolean;
  connected: boolean;
}

export interface SaveConnectionRequest {
  id: string | null;
  name: string;
  kind: DatabaseKind;
  groupName: string | null;
  host: string;
  port: number;
  username: string;
  password: string | null;
  clearPassword: boolean;
  database: string | null;
  sslMode: SslMode;
  readOnly: boolean;
  environment: EnvironmentTag;
  colorHex: string | null;
  mcpEnabled: boolean;
  mcpMaskSensitive: boolean;
  sshEnabled?: boolean;
  sshHost?: string | null;
  sshPort?: number | null;
  sshUsername?: string | null;
  sshKeyPath?: string | null;
  sshPassword?: string | null;
  sshPassphrase?: string | null;
  notes: string | null;
}

export interface ServerInfo {
  version: string;
  kind: DatabaseKind;
  latencyMs: number;
  readOnlyServer: boolean;
}

export type DbValue =
  | { t: "null" }
  | { t: "bool"; v: boolean }
  | { t: "int"; v: string }
  | { t: "u_int"; v: string }
  | { t: "float"; v: number }
  | { t: "decimal"; v: string }
  | { t: "text"; v: string }
  | { t: "bytes"; v: string }
  | { t: "date"; v: string }
  | { t: "time"; v: string }
  | { t: "date_time"; v: string }
  | { t: "json"; v: string }
  | { t: "uuid"; v: string }
  | { t: "array"; v: DbValue[] }
  | { t: "typed_raw"; v: { type_name: string; display: string } };

export interface ForeignKeyRef {
  constraintName: string;
  targetSchema: string | null;
  targetTable: string;
  targetColumn: string;
}

export interface ColumnMeta {
  name: string;
  dataType: string;
  nullable: boolean;
  isPrimaryKey: boolean;
  isAutoIncrement: boolean;
  defaultValue: string | null;
  comment: string | null;
  foreignKey: ForeignKeyRef | null;
}

export interface IndexMeta {
  name: string;
  columns: string[];
  isUnique: boolean;
  isPrimary: boolean;
  indexType: string | null;
}

export interface TableSchema {
  database: string | null;
  schema: string | null;
  name: string;
  columns: ColumnMeta[];
  indexes: IndexMeta[];
  ddl: string | null;
  rowCountEstimate: number | null;
}

export type TreeNodeKind =
  | "database"
  | "schema"
  | "folder"
  | "table"
  | "view"
  | "materialized_view"
  | "function"
  | "procedure"
  | "collection"
  | "key_namespace"
  | "key";

export interface TreeNode {
  id: string;
  label: string;
  kind: TreeNodeKind;
  path: string[];
  hasChildren: boolean;
  meta: string | null;
}

export type FilterOperator =
  | "eq"
  | "neq"
  | "gt"
  | "gte"
  | "lt"
  | "lte"
  | "contains"
  | "starts_with"
  | "is_null"
  | "is_not_null";

export interface RowFilter {
  column: string;
  operator: FilterOperator;
  value: string | null;
}

export interface SortSpec {
  column: string;
  direction: "asc" | "desc";
}

export interface TablePageRequest {
  database: string | null;
  schema: string | null;
  table: string;
  limit: number;
  offset: number;
  filters: RowFilter[];
  sort: SortSpec | null;
}

export interface TablePageResponse {
  schema: TableSchema;
  rows: DbValue[][];
  totalRows: number | null;
  elapsedMs: number;
  generatedSql: string;
}

export type RowMutation =
  | { op: "insert"; values: Record<string, DbValue> }
  | { op: "update"; key_values: Record<string, DbValue>; changes: Record<string, DbValue> }
  | { op: "delete"; key_values: Record<string, DbValue> };

export interface MutationPreview {
  statements: string[];
  warnings: string[];
  totalOperations: number;
}

export interface MutationApplyResult {
  statementsExecuted: number;
  totalAffectedRows: number;
  elapsedMs: number;
}

export interface StatementExecutionMeta {
  index: number;
  statementSql: string;
  columnCount: number;
  totalRows: number;
  truncated: boolean;
  affectedRows: number | null;
  elapsedMs: number;
}

export interface QueryExecutionSummary {
  resultId: string;
  statementCount: number;
  totalElapsedMs: number;
  statements: StatementExecutionMeta[];
}

export interface QueryResultPage {
  resultId: string;
  statementIndex: number;
  columns: ColumnMeta[];
  rows: DbValue[][];
  totalRows: number;
  offset: number;
  limit: number;
  truncated: boolean;
  affectedRows: number | null;
  elapsedMs: number;
  statementSql: string;
}

export interface CompletionTable {
  schema: string | null;
  name: string;
  columns: string[];
}

export interface CompletionSchema {
  tables: CompletionTable[];
}

export interface SqlDiagnostic {
  severity: "info" | "warning" | "danger";
  code: string;
  message: string;
  statementIndex: number;
}

export interface QueryHistoryEntry {
  id: string;
  connectionId: string;
  sql: string;
  elapsedMs: number;
  rowCount: number | null;
  succeeded: boolean;
  errorMessage: string | null;
  executedAt: string;
}

export type EntityLanguage = "type_script" | "rust" | "go" | "java";

// ---------------------------------------------------------------------------
// M2: Redis, MongoDB, MCP Proposals, Audit Logs & Time Capsule Types
// ---------------------------------------------------------------------------

export type RedisKeyType =
  | "string"
  | "hash"
  | "list"
  | "set"
  | "z_set"
  | "stream"
  | { unknown: string };

export interface RedisKeySummary {
  key: string;
  keyType: RedisKeyType;
  ttlSeconds: number;
}

export interface RedisScanPage {
  db: number;
  cursor: number;
  keys: RedisKeySummary[];
  elapsedMs: number;
}

export interface RedisPrefixNode {
  id: string;
  label: string;
  fullKey: string | null;
  isFolder: boolean;
  keyCount: number;
  children: RedisPrefixNode[];
}

export type RedisValuePayload =
  | { kind: "string"; data: string }
  | { kind: "bytes_base64"; data: string }
  | { kind: "hash"; data: { field: string; value: string }[] }
  | { kind: "list"; data: string[] }
  | { kind: "set"; data: string[] }
  | { kind: "z_set"; data: { member: string; score: number }[] }
  | { kind: "stream"; data: { id: string; fields: Record<string, string> }[] }
  | { kind: "empty" };

export interface RedisKeyDetail {
  db: number;
  key: string;
  keyType: RedisKeyType;
  ttlSeconds: number;
  memoryBytes: number | null;
  payload: RedisValuePayload;
}

export type RedisMutation =
  | { op: "set_string"; value: string; ttl_seconds?: number | null }
  | { op: "set_hash_field"; field: string; value: string }
  | { op: "delete_hash_field"; field: string }
  | { op: "push_list"; value: string; left: boolean }
  | { op: "set_list_index"; index: number; value: string }
  | { op: "remove_list_value"; value: string }
  | { op: "add_set_member"; member: string }
  | { op: "remove_set_member"; member: string }
  | { op: "add_z_set_member"; member: string; score: number }
  | { op: "remove_z_set_member"; member: string }
  | { op: "set_ttl"; ttl_seconds: number }
  | { op: "delete_key" };

export interface RedisCommandResult {
  command: string;
  output: string;
  elapsedMs: number;
  isError: boolean;
}

export interface MongoFindRequest {
  database: string;
  collection: string;
  filterJson: string | null;
  sortJson: string | null;
  projectionJson: string | null;
  skip: number;
  limit: number;
}

export interface MongoDocumentItem {
  idDisplay: string;
  idEjson: string;
  ejson: string;
  flatPreview: Record<string, string>;
}

export interface MongoFindResponse {
  database: string;
  collection: string;
  documents: MongoDocumentItem[];
  inferredColumns: string[];
  totalCount: number | null;
  elapsedMs: number;
}

export interface MongoIndexMeta {
  name: string;
  keysJson: string;
  unique: boolean;
  sparse: boolean;
}

export type MongoMutation =
  | { op: "insert"; document_ejson: string }
  | { op: "replace"; id_ejson: string; document_ejson: string }
  | { op: "delete"; id_ejson: string };

export type ProposalRiskLevel = "low" | "medium" | "high" | "critical";
export type ProposalStatus =
  | "pending"
  | "approved_executed"
  | "partially_executed"
  | "rejected"
  | "failed";
export type ProposalStepKind = "sql" | "redis_command" | "mongo_operation";

export interface ProposalStep {
  index: number;
  description: string;
  kind: ProposalStepKind;
  database: string | null;
  schema: string | null;
  statement: string;
  enabled: boolean;
  editedStatement: string | null;
  riskLevel: ProposalRiskLevel;
  riskReasons: string[];
}

export interface StepPreflightResult {
  stepIndex: number;
  targetObject: string;
  estimatedAffectedRows: number | null;
  sampleColumns: string[];
  sampleRows: DbValue[][];
  note: string | null;
}

export interface ProposalStepExecutionOutcome {
  stepIndex: number;
  executedStatement: string;
  succeeded: boolean;
  affectedRows: number | null;
  elapsedMs: number;
  error: string | null;
  outputPreview: string | null;
}

export interface AiChangeProposal {
  id: string;
  connectionId: string;
  connectionName: string;
  databaseKind: DatabaseKind;
  environment: EnvironmentTag;
  clientName: string;
  title: string;
  reason: string;
  rollbackPlan: string;
  steps: ProposalStep[];
  overallRisk: ProposalRiskLevel;
  payloadHash: string;
  status: ProposalStatus;
  reviewerNote: string | null;
  executionReport: ProposalStepExecutionOutcome[] | null;
  createdAt: string;
  updatedAt: string;
}

export interface ApproveProposalRequest {
  proposalId: string;
  stepOverrides: { index: number; enabled: boolean; editedStatement: string | null }[];
  captureTimeCapsule: boolean;
  confirmationPhrase: string | null;
}

export interface AuditLogEntry {
  id: string;
  source: string;
  connectionId: string;
  action: string;
  summary: string;
  payloadJson: string | null;
  succeeded: boolean;
  affectedRows: number | null;
  elapsedMs: number | null;
  createdAt: string;
}

export interface McpServerStatus {
  running: boolean;
  bindAddr: string;
  endpointUrl: string;
  token: string;
  pendingProposalCount: number;
  authorizedConnectionCount: number;
}

export interface TimeCapsuleSnapshot {
  id: string;
  connectionId: string;
  database: string | null;
  schemaName: string | null;
  tableName: string;
  source: string;
  rowCount: number;
  rowsJson: string;
  reverseSql: string[];
  createdAt: string;
}

export interface WorkspaceContextSnapshot {
  activeConnectionId: string | null;
  activePaneKind: string | null;
  activeDatabase: string | null;
  activeSchema: string | null;
  activeTable: string | null;
  activeSql: string | null;
  lastError: string | null;
  openTabs: string[];
}

export interface SqlSnippet {
  id: string;
  title: string;
  connectionId: string | null;
  tags: string[];
  sql: string;
  createdAt: string;
  updatedAt: string;
}

export interface SaveSnippetRequest {
  id: string | null;
  title: string;
  connectionId: string | null;
  tags: string[];
  sql: string;
}

export interface ColumnDesignSpec {
  name: string;
  dataType: string;
  nullable: boolean;
  isPrimaryKey: boolean;
  isAutoIncrement: boolean;
  defaultValue: string | null;
  comment: string | null;
}

export interface CreateTableDesign {
  database: string | null;
  schema: string | null;
  tableName: string;
  columns: ColumnDesignSpec[];
}

export type AlterTableOp =
  | { op: "add_column"; column: ColumnDesignSpec }
  | { op: "drop_column"; name: string }
  | { op: "rename_column"; old_name: string; new_name: string }
  | { op: "alter_column_type"; name: string; new_type: string; nullable: boolean }
  | { op: "add_index"; name: string; columns: string[]; unique: boolean }
  | { op: "drop_index"; name: string };

export interface ExplainNode {
  label: string;
  relation: string | null;
  startupCost: number | null;
  totalCost: number | null;
  planRows: number | null;
  filter: string | null;
  indexName: string | null;
  isWarning: boolean;
  children: ExplainNode[];
}

export interface ExplainReport {
  dialect: string;
  roots: ExplainNode[];
  rawOutput: string;
  warnings: string[];
  elapsedMs: number;
}

export type ExportFormat = "csv" | "json" | "ndjson" | "sql_insert";
export type ImportFormat = "csv" | "json" | "ndjson";

export interface ExportTableRequest {
  database: string | null;
  schema: string | null;
  table: string;
  format: ExportFormat;
  outputPath: string;
  filters: RowFilter[];
  sort: SortSpec | null;
  maxRows: number | null;
}

export interface ExportResult {
  outputPath: string;
  rowsExported: number;
  bytesWritten: number;
  elapsedMs: number;
}

export interface ImportTableRequest {
  database: string | null;
  schema: string | null;
  table: string;
  format: ImportFormat;
  inputPath: string;
  batchSize: number | null;
}

export interface ImportResult {
  rowsImported: number;
  batchesExecuted: number;
  elapsedMs: number;
}

export interface MountedFileInfo {
  tableName: string;
  filePath: string;
  format: string;
  fileSizeBytes: number;
  columns: ColumnMeta[];
}

// ---------------------------------------------------------------------------
// M4: Connection URI Parser & Live Schema / Data Diff Types
// ---------------------------------------------------------------------------

export interface ParsedConnectionUri {
  suggestedName: string;
  kind: DatabaseKind;
  host: string;
  port: number;
  username: string;
  password: string | null;
  database: string | null;
  sslMode: SslMode;
  readOnly: boolean;
  environment: EnvironmentTag;
  notes: string | null;
}

export interface DiffTargetSpec {
  connectionId: string;
  database: string | null;
  schema: string | null;
  table: string;
}

export type DiffStatus = "identical" | "only_in_left" | "only_in_right" | "modified";

export interface ColumnDiffItem {
  columnName: string;
  status: DiffStatus;
  left: ColumnMeta | null;
  right: ColumnMeta | null;
  changes: string[];
}

export interface IndexDiffItem {
  indexName: string;
  status: DiffStatus;
  left: IndexMeta | null;
  right: IndexMeta | null;
  changes: string[];
}

export interface SchemaDiffReport {
  leftLabel: string;
  rightLabel: string;
  targetDialect: string;
  columns: ColumnDiffItem[];
  indexes: IndexDiffItem[];
  identicalColumns: number;
  onlyLeftColumns: number;
  onlyRightColumns: number;
  modifiedColumns: number;
  syncLeftToRightSql: string[];
  syncRightToLeftSql: string[];
  warnings: string[];
}

export interface CellDiffDetail {
  columnIndex: number;
  columnName: string;
  leftValue: DbValue;
  rightValue: DbValue;
}

export interface DataDiffRow {
  keyDisplay: string;
  status: DiffStatus;
  leftValues: DbValue[] | null;
  rightValues: DbValue[] | null;
  changedCells: CellDiffDetail[];
}

export interface DataDiffReport {
  leftLabel: string;
  rightLabel: string;
  keyColumns: string[];
  columns: string[];
  rows: DataDiffRow[];
  identicalCount: number;
  modifiedCount: number;
  onlyLeftCount: number;
  onlyRightCount: number;
  leftScanned: number;
  rightScanned: number;
  truncated: boolean;
  syncLeftToRightSql: string[];
  elapsedMs: number;
  warnings: string[];
}

export function formatDbValue(val: DbValue | undefined): string {
  if (!val || val.t === "null") return "NULL";
  switch (val.t) {
    case "bool":
      return val.v ? "true" : "false";
    case "int":
    case "u_int":
    case "decimal":
    case "text":
    case "date":
    case "time":
    case "date_time":
    case "json":
    case "uuid":
      return val.v;
    case "float":
      return String(val.v);
    case "bytes":
      return `[bytes: ${Math.floor((val.v.length * 3) / 4)} B]`;
    case "array":
      return `[${val.v.map(formatDbValue).join(", ")}]`;
    case "typed_raw":
      return val.v.display;
  }
}

export function parseEditedValue(input: string, original: DbValue | undefined, dataType: string): DbValue {
  if (input === "" && original?.t === "null") {
    return { t: "null" };
  }
  if (input.trim().toUpperCase() === "NULL") {
    return { t: "null" };
  }
  const dt = dataType.toLowerCase();
  if (original?.t === "bool" || dt.includes("bool")) {
    const low = input.trim().toLowerCase();
    if (low === "true" || low === "1") return { t: "bool", v: true };
    if (low === "false" || low === "0") return { t: "bool", v: false };
  }
  if (original?.t === "int" || (dt.includes("int") && !dt.includes("unsigned"))) {
    if (/^-?\d+$/.test(input.trim())) return { t: "int", v: input.trim() };
  }
  if (original?.t === "u_int" || dt.includes("unsigned")) {
    if (/^\d+$/.test(input.trim())) return { t: "u_int", v: input.trim() };
  }
  if (original?.t === "decimal" || dt.includes("decimal") || dt.includes("numeric")) {
    return { t: "decimal", v: input.trim() };
  }
  if (original?.t === "float" || dt.includes("float") || dt.includes("double") || dt.includes("real")) {
    const n = Number(input.trim());
    if (!Number.isNaN(n)) return { t: "float", v: n };
  }
  if (original?.t === "json" || dt.includes("json")) {
    return { t: "json", v: input };
  }
  return { t: "text", v: input };
}

export function defaultPortForKind(kind: DatabaseKind): number {
  switch (kind) {
    case "postgre_sql":
      return 5432;
    case "my_sql":
      return 3306;
    case "sql_server":
      return 1433;
    case "redis":
      return 6379;
    case "mongo_db":
      return 27017;
    case "local_file":
      return 0;
  }
}

export function envColorForTag(env: EnvironmentTag, customHex?: string | null): string {
  if (customHex) return customHex;
  switch (env) {
    case "local":
      return "#10B981";
    case "dev":
      return "#0EA5E9";
    case "staging":
      return "#F59E0B";
    case "production":
      return "#E11D48";
  }
}
