import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { IDockviewPanelProps } from "dockview";
import {
  ArrowDown,
  ArrowUp,
  Check,
  ChevronLeft,
  ChevronRight,
  Code2,
  Copy,
  Download,
  Eye,
  Filter,
  GitCompareArrows,
  KeyRound,
  Link2,
  Loader2,
  Lock,
  Plus,
  RefreshCw,
  RotateCcw,
  Table2,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { useAppStore, type TablePaneParams } from "../../stores/appStore";
import {
  envColorForTag,
  formatDbValue,
  parseEditedValue,
  type DbValue,
  type EntityLanguage,
  type ExportFormat,
  type FilterOperator,
  type ImportFormat,
  type MutationPreview,
  type RowFilter,
  type RowMutation,
  type SortSpec,
  type TablePageResponse,
} from "../../types/panedb";
import { api, extractErrorMessage } from "../../lib/ipc";
import {
  copyTextToClipboard,
  formatInsertStatements,
  formatJsonArray,
  formatMarkdownTable,
  formatSqlInList,
  formatTsv,
} from "../../lib/copyAs";

const PAGE_SIZE = 200;

const FILTER_OPS: { value: FilterOperator; label: string }[] = [
  { value: "eq", label: "=" },
  { value: "neq", label: "!=" },
  { value: "contains", label: "Contains" },
  { value: "starts_with", label: "Starts" },
  { value: "gt", label: ">" },
  { value: "gte", label: ">=" },
  { value: "lt", label: "<" },
  { value: "lte", label: "<=" },
  { value: "is_null", label: "IS NULL" },
  { value: "is_not_null", label: "IS NOT NULL" },
];

export function TablePane({ params }: IDockviewPanelProps<TablePaneParams>) {
  const { t } = useTranslation();
  const previewTitleId = useId();
  const previewDialogRef = useRef<HTMLDialogElement>(null);
  const scrollRef = useRef<HTMLDivElement>(null);

  const {
    connections,
    maskToggleTick,
    setInspectorSelection,
    openForeignKeyTarget,
    openDiffPane,
    pushToast,
  } = useAppStore();

  const conn = connections.find((c) => c.id === params.connectionId) ?? null;
  const isReadOnly = conn?.readOnly ?? false;
  const envColor = conn ? envColorForTag(conn.environment, conn.colorHex) : "var(--accent)";

  const [viewMode, setViewMode] = useState<"data" | "structure">("data");
  const [pageData, setPageData] = useState<TablePageResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [offset, setOffset] = useState(0);
  const [sort, setSort] = useState<SortSpec | null>(null);
  const [filters, setFilters] = useState<RowFilter[]>(params.initialFilters ?? []);
  const [filterCol, setFilterCol] = useState<string>(params.initialFilters?.[0]?.column ?? "");
  const [filterOp, setFilterOp] = useState<FilterOperator>(
    params.initialFilters?.[0]?.operator ?? "eq",
  );
  const [filterVal, setFilterVal] = useState<string>(params.initialFilters?.[0]?.value ?? "");

  // Selection & inline editing
  const [selectedCell, setSelectedCell] = useState<{ row: number; col: number } | null>(null);
  const [editingCell, setEditingCell] = useState<{
    row: number;
    col: number;
    draft: string;
    isNew?: boolean;
  } | null>(null);

  // Safe Edit staging state
  const [updatedCells, setUpdatedCells] = useState<Record<number, Record<number, DbValue>>>({});
  const [deletedRows, setDeletedRows] = useState<Set<number>>(new Set());
  const [insertedRows, setInsertedRows] = useState<Record<string, DbValue>[]>([]);
  const [committing, setCommitting] = useState(false);
  const [previewData, setPreviewData] = useState<MutationPreview | null>(null);
  const [copyMenuOpen, setCopyMenuOpen] = useState(false);
  const [ioMenuOpen, setIoMenuOpen] = useState(false);
  const [ioBusy, setIoBusy] = useState(false);

  // Visual Alter Table Designer inside Structure tab
  const [newColName, setNewColName] = useState("");
  const [newColType, setNewColType] = useState("VARCHAR(255)");
  const [newColNullable, setNewColNullable] = useState(true);
  const [alterPreviewSql, setAlterPreviewSql] = useState<string[] | null>(null);

  const loadPage = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await api.fetchTablePage(params.connectionId, {
        database: params.database,
        schema: params.schema,
        table: params.table,
        limit: PAGE_SIZE,
        offset,
        filters,
        sort,
      });
      setPageData(res);
      if (!filterCol && res.schema.columns.length > 0) {
        setFilterCol(res.schema.columns[0].name);
      }
      setUpdatedCells({});
      setDeletedRows(new Set());
      setInsertedRows([]);
      setEditingCell(null);
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setLoading(false);
    }
  }, [
    params.connectionId,
    params.database,
    params.schema,
    params.table,
    offset,
    filters,
    sort,
    filterCol,
  ]);

  useEffect(() => {
    void loadPage();
  }, [loadPage, maskToggleTick]);

  const columns = pageData?.schema.columns ?? [];
  const rows = pageData?.rows ?? [];

  const totalPendingChanges =
    Object.values(updatedCells).reduce((acc, rowMap) => acc + Object.keys(rowMap).length, 0) +
    deletedRows.size +
    insertedRows.length;

  const totalVirtualRows = insertedRows.length + rows.length;
  const rowVirtualizer = useVirtualizer({
    count: totalVirtualRows,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 29,
    overscan: 16,
  });

  const buildMutations = useCallback((): RowMutation[] => {
    if (!pageData) return [];
    const cols = pageData.schema.columns;
    const pkIndices = cols
      .map((c, idx) => (c.isPrimaryKey ? idx : -1))
      .filter((idx) => idx >= 0);

    const keyIndices = pkIndices.length > 0 ? pkIndices : cols.map((_, idx) => idx);
    const mutations: RowMutation[] = [];

    for (const newRow of insertedRows) {
      mutations.push({ op: "insert", values: newRow });
    }

    for (const [rowIdxStr, cellMap] of Object.entries(updatedCells)) {
      const rowIdx = Number(rowIdxStr);
      if (deletedRows.has(rowIdx)) continue;
      const origRow = rows[rowIdx];
      if (!origRow) continue;

      const key_values: Record<string, DbValue> = {};
      for (const ki of keyIndices) {
        key_values[cols[ki].name] = origRow[ki] ?? { t: "null" };
      }
      const changes: Record<string, DbValue> = {};
      for (const [colIdxStr, val] of Object.entries(cellMap)) {
        const col = cols[Number(colIdxStr)];
        if (col) changes[col.name] = val;
      }
      if (Object.keys(changes).length > 0) {
        mutations.push({ op: "update", key_values, changes });
      }
    }

    for (const rowIdx of deletedRows) {
      const origRow = rows[rowIdx];
      if (!origRow) continue;
      const key_values: Record<string, DbValue> = {};
      for (const ki of keyIndices) {
        key_values[cols[ki].name] = origRow[ki] ?? { t: "null" };
      }
      mutations.push({ op: "delete", key_values });
    }

    return mutations;
  }, [pageData, insertedRows, updatedCells, deletedRows, rows]);

  const handlePreviewMutations = async () => {
    const mutations = buildMutations();
    if (mutations.length === 0) return;
    try {
      const preview = await api.previewTableMutations(
        params.connectionId,
        params.schema,
        params.table,
        mutations,
      );
      setPreviewData(preview);
      previewDialogRef.current?.showModal();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleCommitMutations = async () => {
    const mutations = buildMutations();
    if (mutations.length === 0) return;
    setCommitting(true);
    try {
      const res = await api.applyTableMutations(
        params.connectionId,
        params.database,
        params.schema,
        params.table,
        mutations,
      );
      previewDialogRef.current?.close();
      setPreviewData(null);
      pushToast(
        "success",
        t("grid.commitSuccess", {
          stmts: res.statementsExecuted,
          rows: res.totalAffectedRows,
          ms: res.elapsedMs,
        }),
      );
      await loadPage();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    } finally {
      setCommitting(false);
    }
  };

  const handleDiscard = () => {
    setUpdatedCells({});
    setDeletedRows(new Set());
    setInsertedRows([]);
    setEditingCell(null);
  };

  const handleAddRow = () => {
    if (isReadOnly || !pageData) return;
    const blank: Record<string, DbValue> = {};
    for (const col of pageData.schema.columns) {
      if (!col.isAutoIncrement && !col.defaultValue) {
        blank[col.name] = col.nullable ? { t: "null" } : { t: "text", v: "" };
      }
    }
    setInsertedRows((prev) => [blank, ...prev]);
  };

  const handleToggleDeleteSelected = () => {
    if (isReadOnly || !selectedCell) return;
    const dataRowIdx = selectedCell.row - insertedRows.length;
    if (dataRowIdx < 0) {
      setInsertedRows((prev) => prev.filter((_, idx) => idx !== selectedCell.row));
      setSelectedCell(null);
      return;
    }
    setDeletedRows((prev) => {
      const next = new Set(prev);
      if (next.has(dataRowIdx)) next.delete(dataRowIdx);
      else next.add(dataRowIdx);
      return next;
    });
  };

  const handleSort = (colName: string) => {
    setOffset(0);
    setSort((prev) => {
      if (!prev || prev.column !== colName) return { column: colName, direction: "asc" };
      if (prev.direction === "asc") return { column: colName, direction: "desc" };
      return null;
    });
  };

  const handleApplyFilter = (e: React.FormEvent) => {
    e.preventDefault();
    if (!filterCol) return;
    setOffset(0);
    if (filterOp === "is_null" || filterOp === "is_not_null") {
      setFilters([{ column: filterCol, operator: filterOp, value: null }]);
    } else if (filterVal.trim() === "") {
      setFilters([]);
    } else {
      setFilters([{ column: filterCol, operator: filterOp, value: filterVal }]);
    }
  };

  const handleClearFilter = () => {
    setFilterVal("");
    setFilters([]);
    setOffset(0);
  };

  const commitInlineEdit = () => {
    if (!editingCell || !pageData) return;
    const col = pageData.schema.columns[editingCell.col];
    if (!col) {
      setEditingCell(null);
      return;
    }

    if (editingCell.isNew) {
      const parsed = parseEditedValue(editingCell.draft, undefined, col.dataType);
      setInsertedRows((prev) =>
        prev.map((r, idx) => (idx === editingCell.row ? { ...r, [col.name]: parsed } : r)),
      );
    } else {
      const dataRowIdx = editingCell.row - insertedRows.length;
      const orig = rows[dataRowIdx]?.[editingCell.col];
      const parsed = parseEditedValue(editingCell.draft, orig, col.dataType);
      if (formatDbValue(parsed) === formatDbValue(orig) && parsed.t === orig?.t) {
        setUpdatedCells((prev) => {
          const copy = { ...prev };
          if (copy[dataRowIdx]) {
            const rowCopy = { ...copy[dataRowIdx] };
            delete rowCopy[editingCell.col];
            if (Object.keys(rowCopy).length === 0) delete copy[dataRowIdx];
            else copy[dataRowIdx] = rowCopy;
          }
          return copy;
        });
      } else {
        setUpdatedCells((prev) => ({
          ...prev,
          [dataRowIdx]: { ...(prev[dataRowIdx] ?? {}), [editingCell.col]: parsed },
        }));
      }
    }
    setEditingCell(null);
  };

  const handleCopyAction = async (
    mode: "cell" | "sql_in" | "markdown" | "json" | "insert" | "tsv" | EntityLanguage,
  ) => {
    setCopyMenuOpen(false);
    if (!pageData) return;

    try {
      if (mode === "type_script" || mode === "rust" || mode === "go" || mode === "java") {
        const code = await api.generateEntityCode(pageData.schema, mode);
        await copyTextToClipboard(code);
        pushToast("success", t("grid.copied"));
        return;
      }

      const targetRows =
        selectedCell && selectedCell.row >= insertedRows.length
          ? [rows[selectedCell.row - insertedRows.length]]
          : rows;

      if (mode === "cell" && selectedCell && selectedCell.row >= insertedRows.length) {
        const val = rows[selectedCell.row - insertedRows.length]?.[selectedCell.col];
        await copyTextToClipboard(formatDbValue(val));
      } else if (mode === "sql_in") {
        const colIdx = selectedCell?.col ?? 0;
        const vals = rows.map((r) => r[colIdx] ?? { t: "null" });
        await copyTextToClipboard(formatSqlInList(vals));
      } else if (mode === "markdown") {
        await copyTextToClipboard(formatMarkdownTable(columns, targetRows));
      } else if (mode === "json") {
        await copyTextToClipboard(formatJsonArray(columns, targetRows));
      } else if (mode === "insert") {
        await copyTextToClipboard(
          formatInsertStatements(
            conn?.kind ?? "postgre_sql",
            params.schema,
            params.table,
            columns,
            targetRows,
          ),
        );
      } else if (mode === "tsv") {
        await copyTextToClipboard(formatTsv(columns, targetRows));
      }
      pushToast("success", t("grid.copied"));
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleExport = async (format: ExportFormat) => {
    setIoMenuOpen(false);
    const ext = format === "sql_insert" ? "sql" : format;
    const outputPath = await api.pickSaveFile(
      `Export ${params.table} (${format.toUpperCase()})`,
      `${params.table}.${ext}`,
      [ext],
    );
    if (!outputPath) return;
    setIoBusy(true);
    try {
      const res = await api.exportTableFile(params.connectionId, {
        database: params.database,
        schema: params.schema,
        table: params.table,
        format,
        outputPath,
        filters,
        sort,
        maxRows: null,
      });
      pushToast(
        "success",
        t("m3.exportSuccess", {
          rows: res.rowsExported,
          kb: Math.max(1, Math.round(res.bytesWritten / 1024)),
          ms: res.elapsedMs,
        }),
      );
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    } finally {
      setIoBusy(false);
    }
  };

  const handleImport = async (format: ImportFormat) => {
    setIoMenuOpen(false);
    const inputPath = await api.pickOpenFile(
      `Import ${format.toUpperCase()} into ${params.table}`,
      [format, ...(format === "ndjson" ? ["jsonl"] : [])],
    );
    if (!inputPath) return;
    setIoBusy(true);
    try {
      const res = await api.importTableFile(params.connectionId, {
        database: params.database,
        schema: params.schema,
        table: params.table,
        format,
        inputPath,
        batchSize: 200,
      });
      pushToast(
        "success",
        t("m3.importSuccess", {
          rows: res.rowsImported,
          batches: res.batchesExecuted,
          ms: res.elapsedMs,
        }),
      );
      await loadPage();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    } finally {
      setIoBusy(false);
    }
  };

  const handlePreviewAddColumn = async () => {
    if (!newColName.trim()) return;
    try {
      const stmts = await api.previewAlterTableDdl(
        params.connectionId,
        params.schema,
        params.table,
        [
          {
            op: "add_column",
            column: {
              name: newColName.trim(),
              dataType: newColType.trim() || "VARCHAR(255)",
              nullable: newColNullable,
              isPrimaryKey: false,
              isAutoIncrement: false,
              defaultValue: null,
              comment: null,
            },
          },
        ],
      );
      setAlterPreviewSql(stmts);
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleDropColumnPreview = async (colName: string) => {
    try {
      const stmts = await api.previewAlterTableDdl(
        params.connectionId,
        params.schema,
        params.table,
        [{ op: "drop_column", name: colName }],
      );
      setAlterPreviewSql(stmts);
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleExecuteAlterDdl = async () => {
    if (!alterPreviewSql || alterPreviewSql.length === 0) return;
    try {
      await api.executeDdlStatements(params.connectionId, params.database, alterPreviewSql);
      setAlterPreviewSql(null);
      setNewColName("");
      pushToast("success", "ALTER TABLE executed");
      await loadPage();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const colWidths = useMemo(
    () =>
      columns.map((c) => {
        const base = Math.max(c.name.length * 8 + 44, 118);
        return Math.min(base, 240);
      }),
    [columns],
  );

  const totalTableWidth = useMemo(
    () => 48 + colWidths.reduce((a, b) => a + b, 0),
    [colWidths],
  );

  const fromRow = rows.length === 0 ? 0 : offset + 1;
  const toRow = offset + rows.length;
  const totalCount = pageData?.totalRows ?? toRow;

  return (
    <div className="relative flex h-full w-full flex-col overflow-hidden bg-[var(--bg-surface)]">
      {/* Environment 2px stripe */}
      <div className="h-[2px] w-full shrink-0" style={{ backgroundColor: envColor }} />

      {isReadOnly && (
        <div className="flex h-6 shrink-0 items-center gap-1.5 border-b border-[var(--border-subtle)] bg-[var(--warn-bg)] px-3 text-[11px] font-medium text-[var(--warn)]">
          <Lock className="h-3 w-3" />
          <span>{t("grid.readOnlyBanner")}</span>
        </div>
      )}

      {/* Top Toolbar */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 py-1.5">
        <div className="flex items-center gap-1.5">
          {/* Data / Structure switcher */}
          <div className="inline-flex rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-0.5 text-[11px]">
            <button
              type="button"
              onClick={() => setViewMode("data")}
              className={`inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium ${
                viewMode === "data"
                  ? "bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-xs"
                  : "text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
              }`}
            >
              <Table2 className="h-3 w-3" />
              {t("grid.data")}
            </button>
            <button
              type="button"
              onClick={() => setViewMode("structure")}
              className={`inline-flex items-center gap-1 rounded px-2 py-0.5 font-medium ${
                viewMode === "structure"
                  ? "bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-xs"
                  : "text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
              }`}
            >
              <Code2 className="h-3 w-3" />
              {t("grid.structure")}
            </button>
          </div>

          {viewMode === "data" && (
            <form onSubmit={handleApplyFilter} className="flex items-center gap-1">
              <Filter className="h-3.5 w-3.5 text-[var(--ink-muted)]" />
              <select
                value={filterCol}
                onChange={(e) => setFilterCol(e.target.value)}
                aria-label={t("grid.filterColumn")}
                className="h-6.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 text-[12px] text-[var(--ink-primary)]"
              >
                {columns.map((c) => (
                  <option key={c.name} value={c.name}>
                    {c.name}
                  </option>
                ))}
              </select>
              <select
                value={filterOp}
                onChange={(e) => setFilterOp(e.target.value as FilterOperator)}
                className="h-6.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 text-[12px] text-[var(--ink-primary)]"
              >
                {FILTER_OPS.map((op) => (
                  <option key={op.value} value={op.value}>
                    {op.label}
                  </option>
                ))}
              </select>
              {filterOp !== "is_null" && filterOp !== "is_not_null" && (
                <input
                  type="text"
                  value={filterVal}
                  onChange={(e) => setFilterVal(e.target.value)}
                  placeholder={t("grid.filterValue")}
                  className="font-mono-tabular h-6.5 w-36 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
                />
              )}
              <button
                type="submit"
                className="h-6.5 rounded bg-[var(--accent)] px-2 text-[11px] font-medium text-[var(--accent-ink)] hover:opacity-90"
              >
                {t("grid.applyFilter")}
              </button>
              {filters.length > 0 && (
                <button
                  type="button"
                  onClick={handleClearFilter}
                  className="h-6.5 rounded px-1.5 text-[11px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
                >
                  {t("grid.clearFilter")}
                </button>
              )}
            </form>
          )}
        </div>

        <div className="flex items-center gap-1">
          {viewMode === "data" && !isReadOnly && (
            <>
              <button
                type="button"
                onClick={handleAddRow}
                className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
              >
                <Plus className="h-3 w-3 text-[var(--ok)]" />
                {t("grid.addRow")}
              </button>
              <button
                type="button"
                disabled={!selectedCell}
                onClick={handleToggleDeleteSelected}
                className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] hover:bg-[var(--danger-bg)] hover:text-[var(--danger)] disabled:opacity-45"
              >
                <Trash2 className="h-3 w-3" />
                {t("grid.deleteRow")}
              </button>
            </>
          )}

          <button
            type="button"
            onClick={() =>
              openDiffPane({
                initialLeft: {
                  connectionId: params.connectionId,
                  database: params.database,
                  schema: params.schema,
                  table: params.table,
                },
              })
            }
            className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
            title={t("m4.diffTitle")}
          >
            <GitCompareArrows className="h-3 w-3 text-[var(--accent)]" />
            {t("m4.diffCompareBtn")}
          </button>

          {/* Streaming Import / Export menu */}
          <div className="relative">
            <button
              type="button"
              disabled={ioBusy}
              onClick={() => setIoMenuOpen((o) => !o)}
              className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
            >
              {ioBusy ? (
                <Loader2 className="h-3 w-3 animate-spin" />
              ) : (
                <Download className="h-3 w-3 text-[var(--ok)]" />
              )}
              {t("m3.export")} / {t("m3.import")}
            </button>
            {ioMenuOpen && (
              <div
                className="absolute right-0 z-30 mt-1 w-48 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] p-1 shadow-xl"
                onMouseLeave={() => setIoMenuOpen(false)}
              >
                <div className="px-2 py-1 text-[10px] font-semibold text-[var(--ink-muted)]">
                  {t("m3.export")}
                </div>
                <CopyItem label="Export CSV (.csv)" onClick={() => void handleExport("csv")} />
                <CopyItem label="Export JSON (.json)" onClick={() => void handleExport("json")} />
                <CopyItem label="Export NDJSON (.ndjson)" onClick={() => void handleExport("ndjson")} />
                <CopyItem label="Export SQL INSERT (.sql)" onClick={() => void handleExport("sql_insert")} />
                {!isReadOnly && params.connectionId !== "__local_files__" && (
                  <>
                    <div className="my-1 h-px bg-[var(--border-subtle)]" />
                    <div className="flex items-center gap-1 px-2 py-1 text-[10px] font-semibold text-[var(--ink-muted)]">
                      <Upload className="h-2.5 w-2.5" />
                      {t("m3.import")}
                    </div>
                    <CopyItem label="Import CSV (.csv)" onClick={() => void handleImport("csv")} />
                    <CopyItem label="Import JSON (.json)" onClick={() => void handleImport("json")} />
                    <CopyItem label="Import NDJSON (.ndjson)" onClick={() => void handleImport("ndjson")} />
                  </>
                )}
              </div>
            )}
          </div>

          {/* Copy As dropdown */}
          <div className="relative">
            <button
              type="button"
              onClick={() => setCopyMenuOpen((o) => !o)}
              className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
            >
              <Copy className="h-3 w-3 text-[var(--accent)]" />
              {t("grid.copyAs")}
            </button>
            {copyMenuOpen && (
              <div
                className="absolute right-0 z-30 mt-1 w-52 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] p-1 shadow-xl"
                onMouseLeave={() => setCopyMenuOpen(false)}
              >
                <CopyItem label={t("grid.copyValue")} onClick={() => void handleCopyAction("cell")} />
                <CopyItem label={t("grid.copySqlIn")} onClick={() => void handleCopyAction("sql_in")} />
                <CopyItem label={t("grid.copyMarkdown")} onClick={() => void handleCopyAction("markdown")} />
                <CopyItem label={t("grid.copyJson")} onClick={() => void handleCopyAction("json")} />
                <CopyItem label={t("grid.copyInsert")} onClick={() => void handleCopyAction("insert")} />
                <CopyItem label={t("grid.copyTsv")} onClick={() => void handleCopyAction("tsv")} />
                <div className="my-1 h-px bg-[var(--border-subtle)]" />
                <CopyItem label={t("grid.copyEntityTs")} onClick={() => void handleCopyAction("type_script")} />
                <CopyItem label={t("grid.copyEntityRust")} onClick={() => void handleCopyAction("rust")} />
                <CopyItem label={t("grid.copyEntityGo")} onClick={() => void handleCopyAction("go")} />
                <CopyItem label={t("grid.copyEntityJava")} onClick={() => void handleCopyAction("java")} />
              </div>
            )}
          </div>

          <button
            type="button"
            onClick={() => void loadPage()}
            className="inline-flex h-6.5 w-6.5 items-center justify-center rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            title={t("grid.refresh")}
          >
            <RefreshCw className={`h-3 w-3 ${loading ? "animate-spin" : ""}`} />
          </button>
        </div>
      </div>

      {/* Main Content */}
      {error ? (
        <div className="selectable m-4 rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-bg)] p-3 text-[12px] text-[var(--danger)]">
          {error}
        </div>
      ) : viewMode === "structure" && pageData ? (
        <div className="flex-1 space-y-5 overflow-auto p-4">
          <section>
            <h2 className="mb-2 text-[13px] font-semibold text-[var(--ink-primary)]">
              Columns ({pageData.schema.columns.length})
            </h2>
            <div className="overflow-x-auto rounded-lg border border-[var(--border-subtle)]">
              <table className="w-full border-collapse text-left text-[12px]">
                <thead className="bg-[var(--bg-elevated)] text-[var(--ink-secondary)]">
                  <tr>
                    <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Name</th>
                    <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Type</th>
                    <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Null</th>
                    <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Default</th>
                    <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Reference</th>
                    <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Comment</th>
                  </tr>
                </thead>
                <tbody className="font-mono-tabular">
                  {pageData.schema.columns.map((c) => (
                    <tr
                      key={c.name}
                      className="border-b border-[var(--border-subtle)] last:border-b-0 hover:bg-[var(--bg-hover)]/50"
                    >
                      <td className="px-3 py-1.5 font-medium text-[var(--ink-primary)]">
                        <span className="inline-flex items-center gap-1.5">
                          {c.isPrimaryKey && <KeyRound className="h-3 w-3 text-[var(--warn)]" />}
                          {c.name}
                        </span>
                      </td>
                      <td className="px-3 py-1.5 text-[var(--accent)]">{c.dataType}</td>
                      <td className="px-3 py-1.5 text-[var(--ink-secondary)]">
                        {c.nullable ? "YES" : "NO"}
                      </td>
                      <td className="px-3 py-1.5 text-[var(--ink-muted)]">
                        {c.defaultValue ?? "—"}
                      </td>
                      <td className="px-3 py-1.5 text-[var(--ink-secondary)]">
                        {c.foreignKey
                          ? `${c.foreignKey.targetTable}.${c.foreignKey.targetColumn}`
                          : "—"}
                      </td>
                      <td className="px-3 py-1.5 font-sans text-[var(--ink-secondary)]">
                        <div className="flex items-center justify-between gap-2">
                          <span>{c.comment ?? "—"}</span>
                          {!isReadOnly && params.connectionId !== "__local_files__" && (
                            <button
                              type="button"
                              onClick={() => void handleDropColumnPreview(c.name)}
                              className="rounded px-1.5 py-0.5 text-[10px] text-[var(--danger)] hover:bg-[var(--danger-bg)]"
                              title="Preview DROP COLUMN"
                            >
                              Drop
                            </button>
                          )}
                        </div>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>

            {/* Visual ALTER TABLE Designer (Add Column / Preview DDL) */}
            {!isReadOnly && params.connectionId !== "__local_files__" && (
              <div className="mt-3 space-y-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
                <div className="text-[11px] font-semibold text-[var(--ink-secondary)]">
                  Visual ALTER TABLE — {t("m3.addColumn")}
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <input
                    type="text"
                    value={newColName}
                    onChange={(e) => setNewColName(e.target.value)}
                    placeholder="column_name"
                    className="font-mono-tabular h-7 w-44 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                  <input
                    type="text"
                    value={newColType}
                    onChange={(e) => setNewColType(e.target.value)}
                    placeholder="VARCHAR(255)"
                    className="font-mono-tabular h-7 w-40 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                  <label className="flex items-center gap-1 text-[12px]">
                    <input
                      type="checkbox"
                      checked={newColNullable}
                      onChange={(e) => setNewColNullable(e.target.checked)}
                    />
                    Nullable
                  </label>
                  <button
                    type="button"
                    onClick={() => void handlePreviewAddColumn()}
                    className="inline-flex h-7 items-center gap-1 rounded border border-[var(--accent)]/50 bg-[var(--bg-surface)] px-2.5 text-[11px] font-medium text-[var(--accent)] hover:bg-[var(--bg-active)]"
                  >
                    <Eye className="h-3 w-3" />
                    {t("m3.previewDdl")}
                  </button>
                </div>
                {alterPreviewSql && (
                  <div className="space-y-2 pt-1">
                    <pre className="selectable font-mono-tabular m-0 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5 text-[12px]">
                      {alterPreviewSql.join("\n")}
                    </pre>
                    <div className="flex justify-end gap-2">
                      <button
                        type="button"
                        onClick={() => setAlterPreviewSql(null)}
                        className="h-7 rounded px-2.5 text-[11px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
                      >
                        {t("connections.cancel")}
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleExecuteAlterDdl()}
                        className="h-7 rounded bg-[var(--accent)] px-3 text-[11px] font-medium text-[var(--accent-ink)]"
                      >
                        {t("m3.executeDdl")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            )}
          </section>

          {pageData.schema.indexes.length > 0 && (
            <section>
              <h2 className="mb-2 text-[13px] font-semibold text-[var(--ink-primary)]">
                Indexes ({pageData.schema.indexes.length})
              </h2>
              <div className="overflow-x-auto rounded-lg border border-[var(--border-subtle)]">
                <table className="w-full border-collapse text-left text-[12px]">
                  <thead className="bg-[var(--bg-elevated)] text-[var(--ink-secondary)]">
                    <tr>
                      <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Index</th>
                      <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Columns</th>
                      <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Unique</th>
                      <th className="border-b border-[var(--border-subtle)] px-3 py-1.5">Type</th>
                    </tr>
                  </thead>
                  <tbody className="font-mono-tabular">
                    {pageData.schema.indexes.map((idx) => (
                      <tr
                        key={idx.name}
                        className="border-b border-[var(--border-subtle)] last:border-b-0"
                      >
                        <td className="px-3 py-1.5 font-medium">{idx.name}</td>
                        <td className="px-3 py-1.5">{idx.columns.join(", ")}</td>
                        <td className="px-3 py-1.5">{idx.isUnique ? "UNIQUE" : "—"}</td>
                        <td className="px-3 py-1.5 text-[var(--ink-muted)]">
                          {idx.indexType ?? "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </section>
          )}

          {pageData.schema.ddl && (
            <section>
              <div className="mb-2 flex items-center justify-between">
                <h2 className="m-0 text-[13px] font-semibold text-[var(--ink-primary)]">DDL</h2>
                <button
                  type="button"
                  onClick={() => {
                    void copyTextToClipboard(pageData.schema.ddl!);
                    pushToast("success", t("grid.copied"));
                  }}
                  className="inline-flex h-6 items-center gap-1 rounded border border-[var(--border-subtle)] px-2 text-[11px] hover:bg-[var(--bg-hover)]"
                >
                  <Copy className="h-3 w-3" />
                  {t("inspector.copy")}
                </button>
              </div>
              <pre className="selectable font-mono-tabular m-0 overflow-x-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px] leading-relaxed text-[var(--ink-primary)]">
                {pageData.schema.ddl}
              </pre>
            </section>
          )}
        </div>
      ) : (
        <div ref={scrollRef} className="relative flex-1 overflow-auto">
          {loading && !pageData ? (
            <div className="flex h-full items-center justify-center gap-2 text-[12px] text-[var(--ink-muted)]">
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>Loading…</span>
            </div>
          ) : (
            <div style={{ width: `${totalTableWidth}px`, minWidth: "100%" }}>
              {/* Sticky header */}
              <div className="sticky top-0 z-10 flex h-8 border-b border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[12px] font-medium text-[var(--ink-secondary)]">
                <div className="font-mono-tabular flex w-[48px] shrink-0 items-center justify-center border-r border-[var(--border-subtle)] text-[11px] text-[var(--ink-muted)]">
                  #
                </div>
                {columns.map((col, idx) => {
                  const isSorted = sort?.column === col.name;
                  return (
                    <button
                      key={col.name}
                      type="button"
                      onClick={() => handleSort(col.name)}
                      style={{ width: `${colWidths[idx]}px` }}
                      className="flex shrink-0 items-center justify-between gap-1 border-r border-[var(--border-subtle)] px-2 text-left hover:bg-[var(--bg-hover)]"
                    >
                      <span className="flex min-w-0 items-center gap-1">
                        {col.isPrimaryKey && (
                          <KeyRound className="h-3 w-3 shrink-0 text-[var(--warn)]" />
                        )}
                        {col.foreignKey && (
                          <Link2 className="h-3 w-3 shrink-0 text-[var(--accent)]" />
                        )}
                        <span className="truncate-single text-[var(--ink-primary)]">
                          {col.name}
                        </span>
                      </span>
                      <span className="flex shrink-0 items-center gap-1">
                        <span className="font-mono-tabular text-[10px] text-[var(--ink-muted)]">
                          {col.dataType.split("(")[0].slice(0, 10)}
                        </span>
                        {isSorted &&
                          (sort.direction === "asc" ? (
                            <ArrowUp className="h-3 w-3 text-[var(--accent)]" />
                          ) : (
                            <ArrowDown className="h-3 w-3 text-[var(--accent)]" />
                          ))}
                      </span>
                    </button>
                  );
                })}
              </div>

              {/* Virtualized rows */}
              {totalVirtualRows === 0 ? (
                <div className="px-4 py-10 text-center text-[12px] text-[var(--ink-muted)]">
                  {t("grid.emptyTable")}
                </div>
              ) : (
                <div
                  className="relative"
                  style={{ height: `${rowVirtualizer.getTotalSize()}px` }}
                >
                  {rowVirtualizer.getVirtualItems().map((vRow) => {
                    const isNewRow = vRow.index < insertedRows.length;
                    const dataRowIdx = vRow.index - insertedRows.length;
                    const isDeleted = !isNewRow && deletedRows.has(dataRowIdx);

                    const rowBg = isNewRow
                      ? "bg-[var(--ok-bg)]"
                      : isDeleted
                        ? "bg-[var(--danger-bg)] line-through opacity-75"
                        : vRow.index % 2 === 1
                          ? "bg-[var(--bg-canvas)]/45"
                          : "bg-[var(--bg-surface)]";

                    return (
                      <div
                        key={vRow.key}
                        className={`font-mono-tabular absolute top-0 left-0 flex h-[29px] w-full border-b border-[var(--border-subtle)] text-[12px] ${rowBg}`}
                        style={{ transform: `translateY(${vRow.start}px)` }}
                      >
                        <div className="flex w-[48px] shrink-0 items-center justify-center border-r border-[var(--border-subtle)] text-[11px] text-[var(--ink-muted)]">
                          {isNewRow ? "+" : offset + dataRowIdx + 1}
                        </div>
                        {columns.map((col, colIdx) => {
                          const stagedVal = isNewRow
                            ? insertedRows[vRow.index][col.name]
                            : updatedCells[dataRowIdx]?.[colIdx];
                          const origVal = isNewRow
                            ? undefined
                            : rows[dataRowIdx]?.[colIdx];
                          const val: DbValue = stagedVal ?? origVal ?? { t: "null" };
                          const isUpdated = !isNewRow && stagedVal !== undefined;
                          const isSelected =
                            selectedCell?.row === vRow.index && selectedCell?.col === colIdx;
                          const isEditing =
                            editingCell?.row === vRow.index && editingCell?.col === colIdx;

                          const fkTarget = col.foreignKey
                            ? `${col.foreignKey.targetTable}.${col.foreignKey.targetColumn}`
                            : null;

                          return (
                            <div
                              key={col.name}
                              style={{ width: `${colWidths[colIdx]}px` }}
                              title={
                                fkTarget && val.t !== "null"
                                  ? t("grid.fkHint", { target: fkTarget })
                                  : undefined
                              }
                              onClick={(e) => {
                                setSelectedCell({ row: vRow.index, col: colIdx });
                                setInspectorSelection({
                                  connectionId: params.connectionId,
                                  database: params.database,
                                  schema: params.schema,
                                  table: params.table,
                                  column: col,
                                  value: val,
                                });
                                // Ctrl+Click Foreign Key X-Ray -> jump to referenced table in split pane!
                                if ((e.ctrlKey || e.metaKey) && col.foreignKey && val.t !== "null") {
                                  openForeignKeyTarget(
                                    params.connectionId,
                                    params.database,
                                    col.foreignKey,
                                    val,
                                  );
                                }
                              }}
                              onDoubleClick={() => {
                                if (isReadOnly || isDeleted) return;
                                setEditingCell({
                                  row: vRow.index,
                                  col: colIdx,
                                  draft: val.t === "null" ? "" : formatDbValue(val),
                                  isNew: isNewRow,
                                });
                              }}
                              className={`flex shrink-0 cursor-default items-center border-r border-[var(--border-subtle)] px-2 ${
                                isUpdated ? "bg-[var(--warn-bg)] text-[var(--warn)]" : ""
                              } ${isSelected ? "ring-2 ring-[var(--accent)] ring-inset" : ""}`}
                            >
                              {isEditing ? (
                                <input
                                  type="text"
                                  autoFocus
                                  value={editingCell.draft}
                                  onChange={(e) =>
                                    setEditingCell((prev) =>
                                      prev ? { ...prev, draft: e.target.value } : null,
                                    )
                                  }
                                  onBlur={commitInlineEdit}
                                  onKeyDown={(e) => {
                                    if (e.key === "Enter") commitInlineEdit();
                                    if (e.key === "Escape") setEditingCell(null);
                                  }}
                                  className="h-full w-full bg-[var(--bg-surface)] text-[12px] text-[var(--ink-primary)] outline-none"
                                />
                              ) : (
                                <span
                                  className={`truncate-single w-full ${
                                    val.t === "null"
                                      ? "italic text-[var(--ink-muted)]"
                                      : fkTarget
                                        ? "text-[var(--accent)] underline decoration-dotted underline-offset-2"
                                        : "text-[var(--ink-primary)]"
                                  }`}
                                >
                                  {formatDbValue(val)}
                                </span>
                              )}
                            </div>
                          );
                        })}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}
        </div>
      )}

      {/* Floating Safe Edit Staging Bar */}
      {totalPendingChanges > 0 && (
        <div className="flex shrink-0 items-center justify-between border-t border-[var(--warn)]/40 bg-[var(--warn-bg)] px-3 py-1.5 text-[12px]">
          <span className="font-medium text-[var(--warn)]">
            {t("grid.pendingChanges", { count: totalPendingChanges })}
          </span>
          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={handleDiscard}
              className="inline-flex h-7 items-center gap-1 rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 text-[12px] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
            >
              <RotateCcw className="h-3 w-3" />
              {t("grid.discard")}
            </button>
            <button
              type="button"
              onClick={() => void handlePreviewMutations()}
              className="inline-flex h-7 items-center gap-1 rounded border border-[var(--accent)]/50 bg-[var(--bg-surface)] px-2.5 text-[12px] font-medium text-[var(--accent)] hover:bg-[var(--bg-active)]"
            >
              <Eye className="h-3.5 w-3.5" />
              {t("grid.previewSql")}
            </button>
            <button
              type="button"
              disabled={committing}
              onClick={() => void handleCommitMutations()}
              className="inline-flex h-7 items-center gap-1 rounded bg-[var(--accent)] px-3 text-[12px] font-medium text-[var(--accent-ink)] hover:opacity-90 disabled:opacity-60"
            >
              {committing ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Check className="h-3.5 w-3.5" />
              )}
              {t("grid.commit")}
            </button>
          </div>
        </div>
      )}

      {/* Pagination Footer */}
      <div className="flex h-7 shrink-0 items-center justify-between border-t border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[11px] text-[var(--ink-secondary)]">
        <div className="font-mono-tabular flex items-center gap-3">
          <span>{t("grid.rowsInfo", { from: fromRow, to: toRow, total: totalCount })}</span>
          {pageData && <span>{pageData.elapsedMs} ms</span>}
        </div>
        <div className="flex items-center gap-1">
          <button
            type="button"
            disabled={offset === 0}
            onClick={() => setOffset((o) => Math.max(0, o - PAGE_SIZE))}
            className="inline-flex h-5 items-center gap-0.5 rounded px-1.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
          >
            <ChevronLeft className="h-3.5 w-3.5" />
            {t("grid.prevPage")}
          </button>
          <button
            type="button"
            disabled={rows.length < PAGE_SIZE}
            onClick={() => setOffset((o) => o + PAGE_SIZE)}
            className="inline-flex h-5 items-center gap-0.5 rounded px-1.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
          >
            {t("grid.nextPage")}
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* Native <dialog> Safe Edit SQL Preview */}
      <dialog
        ref={previewDialogRef}
        className="panedb-dialog w-[680px]"
        aria-labelledby={previewTitleId}
        onClose={() => {
          if (previewDialogRef.current) previewDialogRef.current.returnValue = "";
        }}
        {...({ closedby: "any" } as Record<string, string>)}
      >
        <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-4 py-3">
          <h1 id={previewTitleId} className="m-0 text-[14px] font-semibold">
            {t("grid.previewTitle")}
          </h1>
          <button
            type="button"
            onClick={() => previewDialogRef.current?.close()}
            className="inline-flex h-7 w-7 items-center justify-center rounded hover:bg-[var(--bg-hover)]"
            aria-label="Close"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="flex-1 space-y-3 overflow-auto p-4">
          <p className="m-0 text-[12px] text-[var(--ink-secondary)]">{t("grid.previewHint")}</p>
          <pre className="selectable font-mono-tabular m-0 max-h-[360px] overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px] leading-relaxed text-[var(--ink-primary)]">
            {previewData?.statements.map((s) => `${s};`).join("\n")}
          </pre>
        </div>
        <div className="flex items-center justify-end gap-2 border-t border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-4 py-2.5">
          <button
            type="button"
            onClick={() => previewDialogRef.current?.close()}
            className="h-8 rounded-md px-3 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
          >
            {t("connections.cancel")}
          </button>
          <button
            type="button"
            disabled={committing}
            onClick={() => void handleCommitMutations()}
            className="inline-flex h-8 items-center gap-1.5 rounded-md bg-[var(--accent)] px-4 text-[12px] font-medium text-[var(--accent-ink)] hover:opacity-90 disabled:opacity-60"
          >
            {committing && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
            {t("grid.confirmCommit")}
          </button>
        </div>
      </dialog>
    </div>
  );
}

function CopyItem({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex w-full items-center rounded px-2.5 py-1.5 text-left text-[12px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
    >
      {label}
    </button>
  );
}
