import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import type { IDockviewPanelProps } from "dockview";
import {
  AlertTriangle,
  ArrowLeftRight,
  Check,
  Copy,
  FileCode2,
  GitCompareArrows,
  Loader2,
  Play,
  Table2,
} from "lucide-react";
import { useAppStore, type DiffPaneParams } from "../../stores/appStore";
import {
  envColorForTag,
  formatDbValue,
  type CompletionTable,
  type DataDiffReport,
  type DiffStatus,
  type DiffTargetSpec,
  type SchemaDiffReport,
} from "../../types/panedb";
import { api, extractErrorMessage, isTauriRuntime } from "../../lib/ipc";
import { copyTextToClipboard } from "../../lib/copyAs";

interface SideState {
  connectionId: string;
  database: string;
  schema: string;
  table: string;
}

const RELATIONAL_KINDS = new Set(["postgre_sql", "my_sql", "sql_server", "local_file"]);

export function DiffPane({ params }: IDockviewPanelProps<DiffPaneParams>) {
  const { t } = useTranslation();
  const baseId = useId();
  const { connections, mountedFiles, openQueryPane, pushToast } = useAppStore();

  const availableConns = useMemo(() => {
    const connected = connections
      .filter((c) => c.connected && RELATIONAL_KINDS.has(c.kind))
      .map((c) => ({
        id: c.id,
        name: c.name,
        database: c.database ?? "",
        color: envColorForTag(c.environment, c.colorHex),
        kind: c.kind,
      }));
    if (mountedFiles.length > 0) {
      connected.push({
        id: "__local_files__",
        name: t("m3.localFiles"),
        database: "local",
        color: "#0EA5E9",
        kind: "local_file",
      });
    }
    return connected;
  }, [connections, mountedFiles, t]);

  const [left, setLeft] = useState<SideState>(() => ({
    connectionId: params.initialLeft?.connectionId ?? availableConns[0]?.id ?? "",
    database: params.initialLeft?.database ?? availableConns[0]?.database ?? "",
    schema: params.initialLeft?.schema ?? "",
    table: params.initialLeft?.table ?? "",
  }));

  const [right, setRight] = useState<SideState>(() => ({
    connectionId:
      params.initialRight?.connectionId ??
      availableConns[1]?.id ??
      availableConns[0]?.id ??
      "",
    database:
      params.initialRight?.database ??
      availableConns[1]?.database ??
      availableConns[0]?.database ??
      "",
    schema: params.initialRight?.schema ?? params.initialLeft?.schema ?? "",
    table: params.initialRight?.table ?? params.initialLeft?.table ?? "",
  }));

  const [leftTables, setLeftTables] = useState<CompletionTable[]>([]);
  const [rightTables, setRightTables] = useState<CompletionTable[]>([]);
  const [keyColumnsInput, setKeyColumnsInput] = useState("");
  const [rowLimit, setRowLimit] = useState(2000);

  const [activeTab, setActiveTab] = useState<"schema" | "data">("schema");
  const [dataFilter, setDataFilter] = useState<"all" | DiffStatus>("all");
  const [ddlDirection, setDdlDirection] = useState<"l2r" | "r2l">("l2r");
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [schemaReport, setSchemaReport] = useState<SchemaDiffReport | null>(null);
  const [dataReport, setDataReport] = useState<DataDiffReport | null>(null);

  // Sync default connections if user connects later
  useEffect(() => {
    if (!left.connectionId && availableConns[0]) {
      setLeft((s) => ({
        ...s,
        connectionId: availableConns[0].id,
        database: s.database || availableConns[0].database,
      }));
    }
    if (!right.connectionId && availableConns[0]) {
      const pick = availableConns[1] ?? availableConns[0];
      setRight((s) => ({
        ...s,
        connectionId: pick.id,
        database: s.database || pick.database,
      }));
    }
  }, [availableConns, left.connectionId, right.connectionId]);

  const loadTablesFor = useCallback(
    async (connId: string, database: string, setter: (tables: CompletionTable[]) => void) => {
      if (!connId || !isTauriRuntime()) {
        setter([]);
        return;
      }
      if (connId === "__local_files__") {
        setter(
          mountedFiles.map((f) => ({
            schema: null,
            name: f.tableName,
            columns: f.columns.map((c) => c.name),
          })),
        );
        return;
      }
      try {
        const res = await api.listCompletionSchema(connId, database.trim() || null);
        setter(res.tables);
      } catch {
        setter([]);
      }
    },
    [mountedFiles],
  );

  useEffect(() => {
    void loadTablesFor(left.connectionId, left.database, setLeftTables);
  }, [left.connectionId, left.database, loadTablesFor]);

  useEffect(() => {
    void loadTablesFor(right.connectionId, right.database, setRightTables);
  }, [right.connectionId, right.database, loadTablesFor]);

  const handleSwap = () => {
    const prevLeft = left;
    setLeft(right);
    setRight(prevLeft);
  };

  const handleRunDiff = async () => {
    if (!left.connectionId || !left.table.trim() || !right.connectionId || !right.table.trim()) {
      pushToast("warning", t("m4.diffPickBoth"));
      return;
    }
    setRunning(true);
    setError(null);
    const leftSpec: DiffTargetSpec = {
      connectionId: left.connectionId,
      database: left.database.trim() || null,
      schema: left.schema.trim() || null,
      table: left.table.trim(),
    };
    const rightSpec: DiffTargetSpec = {
      connectionId: right.connectionId,
      database: right.database.trim() || null,
      schema: right.schema.trim() || null,
      table: right.table.trim(),
    };
    const keys = keyColumnsInput
      .split(",")
      .map((k) => k.trim())
      .filter(Boolean);

    try {
      const [sRep, dRep] = await Promise.all([
        api.compareTableSchemas(leftSpec, rightSpec),
        api.compareTableData(leftSpec, rightSpec, keys, rowLimit),
      ]);
      setSchemaReport(sRep);
      setDataReport(dRep);
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setRunning(false);
    }
  };

  const filteredDataRows = useMemo(() => {
    if (!dataReport) return [];
    if (dataFilter === "all") return dataReport.rows;
    return dataReport.rows.filter((r) => r.status === dataFilter);
  }, [dataReport, dataFilter]);

  const activeSchemaSyncSql = useMemo(() => {
    if (!schemaReport) return [];
    return ddlDirection === "l2r"
      ? schemaReport.syncLeftToRightSql
      : schemaReport.syncRightToLeftSql;
  }, [schemaReport, ddlDirection]);

  const openSyncSqlInEditor = (stmts: string[], targetSide: SideState) => {
    if (stmts.length === 0) return;
    openQueryPane(
      {
        connectionId: targetSide.connectionId,
        database: targetSide.database.trim() || null,
        initialSql: `-- PaneDB Live Diff Sync Preview\n-- Review carefully before executing!\n\n${stmts.join("\n")}\n`,
      },
      true,
    );
  };

  const handleCopySql = async (stmts: string[]) => {
    if (stmts.length === 0) return;
    await copyTextToClipboard(stmts.join("\n"));
    pushToast("success", t("grid.copied"));
  };

  const schemaTabId = `${baseId}-tab-schema`;
  const dataTabId = `${baseId}-tab-data`;

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--bg-surface)]">
      {/* Dual Target Selector Header */}
      <div className="shrink-0 border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 py-2.5">
        <div className="grid grid-cols-[1fr_auto_1fr] items-center gap-2">
          <TargetPicker
            label={t("m4.diffLeft")}
            side={left}
            onChange={setLeft}
            connections={availableConns}
            tables={leftTables}
          />

          <button
            type="button"
            onClick={handleSwap}
            title={t("m4.diffSwap")}
            aria-label={t("m4.diffSwap")}
            className="mt-4 inline-flex h-8 w-8 items-center justify-center rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--ink-primary)]"
          >
            <ArrowLeftRight className="h-3.5 w-3.5" />
          </button>

          <TargetPicker
            label={t("m4.diffRight")}
            side={right}
            onChange={setRight}
            connections={availableConns}
            tables={rightTables}
          />
        </div>

        <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2 text-[11px]">
            <label className="flex items-center gap-1.5 text-[var(--ink-secondary)]">
              <span>{t("m4.diffKeyCols")}:</span>
              <input
                type="text"
                value={keyColumnsInput}
                onChange={(e) => setKeyColumnsInput(e.target.value)}
                placeholder="id"
                className="font-mono-tabular h-6.5 w-36 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
            <label className="flex items-center gap-1.5 text-[var(--ink-secondary)]">
              <span>{t("m4.diffRowLimit")}:</span>
              <select
                value={rowLimit}
                onChange={(e) => setRowLimit(Number(e.target.value))}
                className="font-mono-tabular h-6.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 text-[11px] text-[var(--ink-primary)]"
              >
                <option value={500}>500</option>
                <option value={2000}>2,000</option>
                <option value={5000}>5,000</option>
              </select>
            </label>
          </div>

          <button
            type="button"
            disabled={running}
            onClick={() => void handleRunDiff()}
            className="inline-flex h-7.5 items-center gap-1.5 rounded-md bg-[var(--accent)] px-3.5 text-[12px] font-medium text-[var(--accent-ink)] hover:opacity-90 disabled:opacity-60"
          >
            {running ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Play className="h-3.5 w-3.5" />
            )}
            <span>{running ? t("m4.diffRunning") : t("m4.diffRun")}</span>
          </button>
        </div>
      </div>

      {/* Accessible Tablist (shape-based underline indicator via border-b-2, not color alone) */}
      <div
        role="tablist"
        aria-label={t("m4.diffTitle")}
        className="flex shrink-0 items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3"
      >
        <div className="flex items-center gap-1">
          <button
            id={schemaTabId}
            type="button"
            role="tab"
            aria-selected={activeTab === "schema"}
            onClick={() => setActiveTab("schema")}
            onKeyDown={(e) => {
              if (e.key === "ArrowRight") setActiveTab("data");
            }}
            className={`relative inline-flex h-9 items-center gap-1.5 px-3 text-[12px] font-medium transition-colors ${
              activeTab === "schema"
                ? "text-[var(--accent)] after:absolute after:inset-x-0 after:bottom-0 after:border-b-2 after:border-[var(--accent)] after:content-['']"
                : "text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
            }`}
          >
            <GitCompareArrows className="h-3.5 w-3.5" />
            <span>{t("m4.diffSchemaTab")}</span>
            {schemaReport && (
              <span className="font-mono-tabular rounded bg-[var(--bg-elevated)] px-1.5 py-px text-[10px] text-[var(--ink-secondary)]">
                {schemaReport.modifiedColumns +
                  schemaReport.onlyLeftColumns +
                  schemaReport.onlyRightColumns}
              </span>
            )}
          </button>

          <button
            id={dataTabId}
            type="button"
            role="tab"
            aria-selected={activeTab === "data"}
            onClick={() => setActiveTab("data")}
            onKeyDown={(e) => {
              if (e.key === "ArrowLeft") setActiveTab("schema");
            }}
            className={`relative inline-flex h-9 items-center gap-1.5 px-3 text-[12px] font-medium transition-colors ${
              activeTab === "data"
                ? "text-[var(--accent)] after:absolute after:inset-x-0 after:bottom-0 after:border-b-2 after:border-[var(--accent)] after:content-['']"
                : "text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
            }`}
          >
            <Table2 className="h-3.5 w-3.5" />
            <span>{t("m4.diffDataTab")}</span>
            {dataReport && (
              <span className="font-mono-tabular rounded bg-[var(--bg-elevated)] px-1.5 py-px text-[10px] text-[var(--ink-secondary)]">
                {dataReport.modifiedCount + dataReport.onlyLeftCount + dataReport.onlyRightCount}
              </span>
            )}
          </button>
        </div>

        {dataReport && (
          <div className="font-mono-tabular text-[11px] text-[var(--ink-muted)]">
            {dataReport.elapsedMs} ms · L:{dataReport.leftScanned} / R:{dataReport.rightScanned}
          </div>
        )}
      </div>

      {error && (
        <div className="selectable flex shrink-0 items-center gap-2 border-b border-[var(--danger)]/35 bg-[var(--danger-bg)] px-3 py-2 text-[12px] text-[var(--danger)]">
          <AlertTriangle className="h-4 w-4 shrink-0" />
          <span className="break-all">{error}</span>
        </div>
      )}

      {/* Body */}
      {!schemaReport && !dataReport ? (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 p-8 text-center text-[var(--ink-secondary)]">
          <GitCompareArrows className="h-8 w-8 text-[var(--accent)] opacity-70" />
          <p className="m-0 max-w-[440px] text-[13px] leading-relaxed">{t("m4.diffPickBoth")}</p>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          {/* Schema Diff Panel */}
          <div
            role="tabpanel"
            aria-labelledby={schemaTabId}
            hidden={activeTab !== "schema"}
            className="flex min-h-0 flex-1 flex-col overflow-hidden"
          >
            {schemaReport && (
              <div className="flex min-h-0 flex-1 flex-col overflow-y-auto p-3 space-y-3">
                {/* Metric Pills */}
                <div className="flex flex-wrap items-center gap-2 text-[11px]">
                  <StatPill
                    label={t("m4.diffIdentical")}
                    count={schemaReport.identicalColumns}
                    tone="neutral"
                  />
                  <StatPill
                    label={t("m4.diffModified")}
                    count={schemaReport.modifiedColumns}
                    tone="warn"
                  />
                  <StatPill
                    label={t("m4.diffOnlyLeft")}
                    count={schemaReport.onlyLeftColumns}
                    tone="ok"
                  />
                  <StatPill
                    label={t("m4.diffOnlyRight")}
                    count={schemaReport.onlyRightColumns}
                    tone="danger"
                  />
                </div>

                {schemaReport.warnings.length > 0 && (
                  <div className="space-y-1 rounded-md border border-[var(--warn)]/35 bg-[var(--warn-bg)] px-3 py-2 text-[11px] text-[var(--warn)]">
                    {schemaReport.warnings.map((w, i) => (
                      <div key={i} className="flex items-start gap-1.5">
                        <AlertTriangle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                        <span>{w}</span>
                      </div>
                    ))}
                  </div>
                )}

                {/* Semantic Sticky-Header Column Diff Table */}
                <div
                  tabIndex={0}
                  role="region"
                  aria-label={t("m4.diffSchemaTab")}
                  className="overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]"
                >
                  <table className="w-full border-separate border-spacing-0 text-left text-[12px]">
                    <thead className="sticky top-0 z-10 bg-[var(--bg-elevated)] text-[11px] text-[var(--ink-secondary)]">
                      <tr>
                        <th className="border-b border-[var(--border-subtle)] px-3 py-2 font-semibold">
                          Column
                        </th>
                        <th className="border-b border-[var(--border-subtle)] px-3 py-2 font-semibold">
                          Status
                        </th>
                        <th className="border-b border-[var(--border-subtle)] px-3 py-2 font-semibold">
                          {schemaReport.leftLabel}
                        </th>
                        <th className="border-b border-[var(--border-subtle)] px-3 py-2 font-semibold">
                          {schemaReport.rightLabel}
                        </th>
                        <th className="border-b border-[var(--border-subtle)] px-3 py-2 font-semibold">
                          Details
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {schemaReport.columns.map((item) => (
                        <tr key={item.columnName} className={rowTintClass(item.status)}>
                          <th
                            scope="row"
                            className="font-mono-tabular border-b border-[var(--border-subtle)] px-3 py-1.5 font-medium text-[var(--ink-primary)]"
                          >
                            {item.columnName}
                          </th>
                          <td className="border-b border-[var(--border-subtle)] px-3 py-1.5">
                            <StatusBadge status={item.status} t={t} />
                          </td>
                          <td className="font-mono-tabular border-b border-[var(--border-subtle)] px-3 py-1.5 text-[11px] text-[var(--ink-secondary)]">
                            {item.left
                              ? `${item.left.dataType} ${item.left.nullable ? "NULL" : "NOT NULL"}${item.left.isPrimaryKey ? " PK" : ""}`
                              : "—"}
                          </td>
                          <td className="font-mono-tabular border-b border-[var(--border-subtle)] px-3 py-1.5 text-[11px] text-[var(--ink-secondary)]">
                            {item.right
                              ? `${item.right.dataType} ${item.right.nullable ? "NULL" : "NOT NULL"}${item.right.isPrimaryKey ? " PK" : ""}`
                              : "—"}
                          </td>
                          <td className="border-b border-[var(--border-subtle)] px-3 py-1.5 text-[11px] text-[var(--ink-primary)]">
                            {item.changes.length === 0 ? (
                              <span className="inline-flex items-center gap-1 text-[var(--ink-muted)]">
                                <Check className="h-3 w-3" />
                                {t("m4.diffIdentical")}
                              </span>
                            ) : (
                              item.changes.join(" · ")
                            )}
                          </td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>

                {/* Index Diffs */}
                {schemaReport.indexes.length > 0 && (
                  <div className="space-y-1.5">
                    <div className="text-[11px] font-semibold text-[var(--ink-secondary)]">
                      {t("m4.diffIndexes")}
                    </div>
                    <div className="overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]">
                      <table className="w-full border-separate border-spacing-0 text-left text-[11px]">
                        <thead className="bg-[var(--bg-elevated)] text-[var(--ink-secondary)]">
                          <tr>
                            <th className="border-b border-[var(--border-subtle)] px-3 py-1.5 font-semibold">
                              Index
                            </th>
                            <th className="border-b border-[var(--border-subtle)] px-3 py-1.5 font-semibold">
                              Status
                            </th>
                            <th className="border-b border-[var(--border-subtle)] px-3 py-1.5 font-semibold">
                              Left Columns
                            </th>
                            <th className="border-b border-[var(--border-subtle)] px-3 py-1.5 font-semibold">
                              Right Columns
                            </th>
                          </tr>
                        </thead>
                        <tbody>
                          {schemaReport.indexes.map((idx) => (
                            <tr key={idx.indexName} className={rowTintClass(idx.status)}>
                              <th
                                scope="row"
                                className="font-mono-tabular border-b border-[var(--border-subtle)] px-3 py-1.5 font-medium text-[var(--ink-primary)]"
                              >
                                {idx.indexName}
                              </th>
                              <td className="border-b border-[var(--border-subtle)] px-3 py-1.5">
                                <StatusBadge status={idx.status} t={t} />
                              </td>
                              <td className="font-mono-tabular border-b border-[var(--border-subtle)] px-3 py-1.5 text-[var(--ink-secondary)]">
                                {idx.left ? idx.left.columns.join(", ") : "—"}
                              </td>
                              <td className="font-mono-tabular border-b border-[var(--border-subtle)] px-3 py-1.5 text-[var(--ink-secondary)]">
                                {idx.right ? idx.right.columns.join(", ") : "—"}
                              </td>
                            </tr>
                          ))}
                        </tbody>
                      </table>
                    </div>
                  </div>
                )}

                {/* Sync DDL Preview Box */}
                <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
                  <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                    <div className="flex items-center gap-2">
                      <span className="text-[12px] font-semibold text-[var(--ink-primary)]">
                        {t("m4.diffSyncSql")}
                      </span>
                      <div className="inline-flex rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-0.5 text-[11px]">
                        <button
                          type="button"
                          onClick={() => setDdlDirection("l2r")}
                          className={`rounded px-2 py-0.5 ${
                            ddlDirection === "l2r"
                              ? "bg-[var(--bg-active)] font-medium text-[var(--ink-primary)]"
                              : "text-[var(--ink-secondary)]"
                          }`}
                        >
                          {t("m4.diffLeftToRight")}
                        </button>
                        <button
                          type="button"
                          onClick={() => setDdlDirection("r2l")}
                          className={`rounded px-2 py-0.5 ${
                            ddlDirection === "r2l"
                              ? "bg-[var(--bg-active)] font-medium text-[var(--ink-primary)]"
                              : "text-[var(--ink-secondary)]"
                          }`}
                        >
                          {t("m4.diffRightToLeft")}
                        </button>
                      </div>
                    </div>

                    {activeSchemaSyncSql.length > 0 && (
                      <div className="flex items-center gap-1.5">
                        <button
                          type="button"
                          onClick={() => void handleCopySql(activeSchemaSyncSql)}
                          className="inline-flex h-7 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
                        >
                          <Copy className="h-3 w-3" />
                          {t("inspector.copy")}
                        </button>
                        <button
                          type="button"
                          onClick={() =>
                            openSyncSqlInEditor(
                              activeSchemaSyncSql,
                              ddlDirection === "l2r" ? right : left,
                            )
                          }
                          className="inline-flex h-7 items-center gap-1 rounded bg-[var(--accent)] px-2.5 text-[11px] font-medium text-[var(--accent-ink)] hover:opacity-90"
                        >
                          <FileCode2 className="h-3 w-3" />
                          {t("m4.diffOpenEditor")}
                        </button>
                      </div>
                    )}
                  </div>

                  {activeSchemaSyncSql.length === 0 ? (
                    <div className="text-[12px] text-[var(--ok)]">{t("m4.diffNoChanges")}</div>
                  ) : (
                    <pre className="selectable font-mono-tabular m-0 max-h-48 overflow-auto rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5 text-[11px] leading-relaxed text-[var(--ink-primary)]">
                      {activeSchemaSyncSql.join("\n")}
                    </pre>
                  )}
                </div>
              </div>
            )}
          </div>

          {/* Data Diff Panel */}
          <div
            role="tabpanel"
            aria-labelledby={dataTabId}
            hidden={activeTab !== "data"}
            className="flex min-h-0 flex-1 flex-col overflow-hidden"
          >
            {dataReport && (
              <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-3 space-y-2.5">
                {/* Filter Bar + Key Badges */}
                <div className="flex shrink-0 flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
                    {(
                      [
                        { id: "all", label: t("m4.diffAll"), count: dataReport.rows.length },
                        {
                          id: "modified",
                          label: t("m4.diffModified"),
                          count: dataReport.modifiedCount,
                        },
                        {
                          id: "only_in_left",
                          label: t("m4.diffOnlyLeft"),
                          count: dataReport.onlyLeftCount,
                        },
                        {
                          id: "only_in_right",
                          label: t("m4.diffOnlyRight"),
                          count: dataReport.onlyRightCount,
                        },
                        {
                          id: "identical",
                          label: t("m4.diffIdentical"),
                          count: dataReport.identicalCount,
                        },
                      ] as const
                    ).map((pill) => (
                      <button
                        key={pill.id}
                        type="button"
                        onClick={() => setDataFilter(pill.id)}
                        className={`inline-flex items-center gap-1 rounded-full border px-2.5 py-0.5 font-medium ${
                          dataFilter === pill.id
                            ? "border-[var(--accent)] bg-[var(--bg-active)] text-[var(--ink-primary)]"
                            : "border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
                        }`}
                      >
                        <span>{pill.label}</span>
                        <span className="font-mono-tabular opacity-80">{pill.count}</span>
                      </button>
                    ))}
                  </div>

                  <div className="flex items-center gap-2 text-[11px] text-[var(--ink-secondary)]">
                    <span>
                      PK:{" "}
                      <code className="font-mono-tabular rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[var(--ink-primary)]">
                        {dataReport.keyColumns.join(", ") || "row#"}
                      </code>
                    </span>
                    {dataReport.syncLeftToRightSql.length > 0 && (
                      <>
                        <button
                          type="button"
                          onClick={() => void handleCopySql(dataReport.syncLeftToRightSql)}
                          className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[11px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
                        >
                          <Copy className="h-3 w-3" />
                          SQL ({dataReport.syncLeftToRightSql.length})
                        </button>
                        <button
                          type="button"
                          onClick={() =>
                            openSyncSqlInEditor(dataReport.syncLeftToRightSql, right)
                          }
                          className="inline-flex h-6.5 items-center gap-1 rounded bg-[var(--accent)] px-2 text-[11px] font-medium text-[var(--accent-ink)] hover:opacity-90"
                        >
                          <FileCode2 className="h-3 w-3" />
                          {t("m4.diffOpenEditor")}
                        </button>
                      </>
                    )}
                  </div>
                </div>

                {(dataReport.truncated || dataReport.warnings.length > 0) && (
                  <div className="shrink-0 space-y-1 rounded-md border border-[var(--warn)]/35 bg-[var(--warn-bg)] px-3 py-1.5 text-[11px] text-[var(--warn)]">
                    {dataReport.truncated && (
                      <div className="flex items-center gap-1.5">
                        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                        <span>{t("m4.diffTruncated", { limit: rowLimit })}</span>
                      </div>
                    )}
                    {dataReport.warnings.map((w, i) => (
                      <div key={i} className="flex items-center gap-1.5">
                        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                        <span>{w}</span>
                      </div>
                    ))}
                  </div>
                )}

                {/* Semantic Sticky-Header Data Diff Table */}
                <div
                  tabIndex={0}
                  role="region"
                  aria-label={t("m4.diffDataTab")}
                  className="min-h-0 flex-1 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]"
                >
                  <table className="w-full border-separate border-spacing-0 text-left text-[12px]">
                    <thead className="sticky top-0 z-10 bg-[var(--bg-elevated)] text-[11px] text-[var(--ink-secondary)]">
                      <tr>
                        <th className="sticky left-0 z-20 border-r border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 py-2 font-semibold">
                          Key
                        </th>
                        <th className="border-b border-[var(--border-subtle)] px-2.5 py-2 font-semibold">
                          Status
                        </th>
                        {dataReport.columns.map((col) => (
                          <th
                            key={col}
                            className="font-mono-tabular whitespace-nowrap border-b border-[var(--border-subtle)] px-2.5 py-2 font-semibold"
                          >
                            {col}
                          </th>
                        ))}
                      </tr>
                    </thead>
                    <tbody>
                      {filteredDataRows.slice(0, 1000).map((row, rIdx) => {
                        const changedMap = new Map(
                          row.changedCells.map((c) => [c.columnIndex, c]),
                        );
                        const vals = row.leftValues ?? row.rightValues ?? [];
                        return (
                          <tr key={`${row.keyDisplay}-${rIdx}`} className={rowTintClass(row.status)}>
                            <th
                              scope="row"
                              className="font-mono-tabular sticky left-0 z-[1] max-w-[160px] truncate border-r border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--ink-primary)]"
                              title={row.keyDisplay}
                            >
                              {row.keyDisplay}
                            </th>
                            <td className="whitespace-nowrap border-b border-[var(--border-subtle)] px-2.5 py-1.5">
                              <StatusBadge status={row.status} t={t} />
                            </td>
                            {dataReport.columns.map((col, ci) => {
                              const diff = changedMap.get(ci);
                              if (diff) {
                                const lText = formatDbValue(diff.leftValue);
                                const rText = formatDbValue(diff.rightValue);
                                return (
                                  <td
                                    key={col}
                                    title={`Left: ${lText}\nRight: ${rText}`}
                                    className="font-mono-tabular max-w-[260px] border-b border-[var(--border-subtle)] bg-[var(--warn-bg)] px-2.5 py-1.5 text-[11px]"
                                  >
                                    <div className="truncate-single">
                                      <span className="font-semibold text-[var(--ok)]">
                                        {lText}
                                      </span>
                                      <span className="mx-1 text-[var(--ink-muted)]">→</span>
                                      <span className="text-[var(--danger)] line-through opacity-85">
                                        {rText}
                                      </span>
                                    </div>
                                  </td>
                                );
                              }
                              const text = formatDbValue(vals[ci]);
                              return (
                                <td
                                  key={col}
                                  title={text}
                                  className="font-mono-tabular max-w-[220px] border-b border-[var(--border-subtle)] px-2.5 py-1.5 text-[11px] text-[var(--ink-secondary)]"
                                >
                                  <div className="truncate-single">{text}</div>
                                </td>
                              );
                            })}
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

function TargetPicker({
  label,
  side,
  onChange,
  connections,
  tables,
}: {
  label: string;
  side: SideState;
  onChange: (next: SideState) => void;
  connections: { id: string; name: string; database: string; color: string; kind: string }[];
  tables: CompletionTable[];
}) {
  const activeConn = connections.find((c) => c.id === side.connectionId);

  return (
    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2">
      <div className="mb-1.5 flex items-center gap-1.5 text-[11px] font-semibold text-[var(--ink-secondary)]">
        <span
          className="h-2 w-2 rounded-full"
          style={{ backgroundColor: activeConn?.color ?? "var(--border-strong)" }}
        />
        <span>{label}</span>
      </div>
      <div className="grid grid-cols-[1.15fr_0.7fr_1.15fr] gap-1.5">
        <select
          value={side.connectionId}
          onChange={(e) => {
            const nextConn = connections.find((c) => c.id === e.target.value);
            onChange({
              connectionId: e.target.value,
              database: nextConn?.database ?? "",
              schema: "",
              table: "",
            });
          }}
          className="h-7 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-1.5 text-[11px] text-[var(--ink-primary)]"
        >
          <option value="">-- Connection --</option>
          {connections.map((c) => (
            <option key={c.id} value={c.id}>
              {c.name}
            </option>
          ))}
        </select>

        <input
          type="text"
          value={side.schema}
          onChange={(e) => onChange({ ...side, schema: e.target.value })}
          placeholder="schema"
          className="font-mono-tabular h-7 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[11px] text-[var(--ink-primary)]"
        />

        <input
          type="text"
          list={`tables-${label}`}
          value={side.table}
          onChange={(e) => {
            const val = e.target.value;
            const match = tables.find(
              (tb) =>
                (tb.schema ? `${tb.schema}.${tb.name}` : tb.name) === val || tb.name === val,
            );
            if (match) {
              onChange({
                ...side,
                schema: match.schema ?? side.schema,
                table: match.name,
              });
            } else {
              onChange({ ...side, table: val });
            }
          }}
          placeholder="table_name"
          className="font-mono-tabular h-7 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[11px] text-[var(--ink-primary)]"
        />
        <datalist id={`tables-${label}`}>
          {tables.map((tb) => {
            const full = tb.schema ? `${tb.schema}.${tb.name}` : tb.name;
            return <option key={full} value={full} />;
          })}
        </datalist>
      </div>
    </div>
  );
}

function StatusBadge({
  status,
  t,
}: {
  status: DiffStatus;
  t: (key: string) => string;
}) {
  switch (status) {
    case "identical":
      return (
        <span className="inline-flex rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--ink-muted)]">
          = {t("m4.diffIdentical")}
        </span>
      );
    case "modified":
      return (
        <span className="inline-flex rounded bg-[var(--warn-bg)] px-1.5 py-0.5 text-[10px] font-semibold text-[var(--warn)]">
          ~ {t("m4.diffModified")}
        </span>
      );
    case "only_in_left":
      return (
        <span className="inline-flex rounded bg-[var(--ok-bg)] px-1.5 py-0.5 text-[10px] font-semibold text-[var(--ok)]">
          + {t("m4.diffOnlyLeft")}
        </span>
      );
    case "only_in_right":
      return (
        <span className="inline-flex rounded bg-[var(--danger-bg)] px-1.5 py-0.5 text-[10px] font-semibold text-[var(--danger)]">
          - {t("m4.diffOnlyRight")}
        </span>
      );
  }
}

function StatPill({
  label,
  count,
  tone,
}: {
  label: string;
  count: number;
  tone: "neutral" | "warn" | "ok" | "danger";
}) {
  const cls =
    tone === "ok"
      ? "border-[var(--ok)]/30 bg-[var(--ok-bg)] text-[var(--ok)]"
      : tone === "warn"
        ? "border-[var(--warn)]/30 bg-[var(--warn-bg)] text-[var(--warn)]"
        : tone === "danger"
          ? "border-[var(--danger)]/30 bg-[var(--danger-bg)] text-[var(--danger)]"
          : "border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-[var(--ink-secondary)]";
  return (
    <span className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 font-medium ${cls}`}>
      <span>{label}</span>
      <span className="font-mono-tabular font-semibold">{count}</span>
    </span>
  );
}

function rowTintClass(status: DiffStatus): string {
  switch (status) {
    case "only_in_left":
      return "bg-[var(--ok-bg)]/45";
    case "only_in_right":
      return "bg-[var(--danger-bg)]/45";
    case "modified":
      return "bg-[var(--warn-bg)]/25";
    case "identical":
      return "";
  }
}
