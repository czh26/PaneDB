import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { IDockviewPanelProps } from "dockview";
import {
  Braces,
  ChevronLeft,
  ChevronRight,
  Edit3,
  ListTree,
  Loader2,
  Play,
  Plus,
  Table2,
  Trash2,
  X,
} from "lucide-react";
import { useAppStore, type MongoPaneParams } from "../../stores/appStore";
import { api, extractErrorMessage } from "../../lib/ipc";
import {
  envColorForTag,
  type MongoDocumentItem,
  type MongoFindResponse,
  type MongoIndexMeta,
} from "../../types/panedb";

const PAGE_LIMIT = 50;

export function MongoPane({ params }: IDockviewPanelProps<MongoPaneParams>) {
  const { t } = useTranslation();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const dialogTitleId = useId();
  const { connections, pushToast } = useAppStore();

  const conn = connections.find((c) => c.id === params.connectionId) ?? null;
  const isReadOnly = conn?.readOnly ?? false;
  const envColor = conn ? envColorForTag(conn.environment, conn.colorHex) : "var(--accent)";

  const [queryMode, setQueryMode] = useState<"find" | "aggregate" | "indexes">("find");
  const [viewMode, setViewMode] = useState<"tree" | "table" | "raw">("tree");
  const [filterJson, setFilterJson] = useState("{}");
  const [sortJson, setSortJson] = useState("");
  const [pipelineJson, setPipelineJson] = useState('[\n  { "$match": {} },\n  { "$limit": 50 }\n]');
  const [skip, setSkip] = useState(0);

  const [data, setData] = useState<MongoFindResponse | null>(null);
  const [indexes, setIndexes] = useState<MongoIndexMeta[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [editingDoc, setEditingDoc] = useState<{ idEjson: string | null; draft: string } | null>(
    null,
  );

  const runQuery = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      if (queryMode === "indexes") {
        const idx = await api.mongoListIndexes(
          params.connectionId,
          params.database,
          params.collection,
        );
        setIndexes(idx);
      } else if (queryMode === "aggregate") {
        const res = await api.mongoAggregateDocuments(
          params.connectionId,
          params.database,
          params.collection,
          pipelineJson,
        );
        setData(res);
      } else {
        const res = await api.mongoFindDocuments(params.connectionId, {
          database: params.database,
          collection: params.collection,
          filterJson: filterJson.trim() || null,
          sortJson: sortJson.trim() || null,
          projectionJson: null,
          skip,
          limit: PAGE_LIMIT,
        });
        setData(res);
      }
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setLoading(false);
    }
  }, [
    queryMode,
    params.connectionId,
    params.database,
    params.collection,
    filterJson,
    sortJson,
    pipelineJson,
    skip,
  ]);

  useEffect(() => {
    void runQuery();
  }, [runQuery]);

  const openEditor = (doc: MongoDocumentItem | null) => {
    setEditingDoc({
      idEjson: doc?.idEjson ?? null,
      draft: doc?.ejson ?? '{\n  "name": ""\n}',
    });
    dialogRef.current?.showModal();
  };

  const handleSaveDoc = async () => {
    if (!editingDoc) return;
    try {
      const msg = await api.mongoApplyMutation(
        params.connectionId,
        params.database,
        params.collection,
        editingDoc.idEjson
          ? { op: "replace", id_ejson: editingDoc.idEjson, document_ejson: editingDoc.draft }
          : { op: "insert", document_ejson: editingDoc.draft },
      );
      dialogRef.current?.close();
      setEditingDoc(null);
      pushToast("success", msg);
      await runQuery();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleDeleteDoc = async (doc: MongoDocumentItem) => {
    if (!window.confirm(`Delete document ${doc.idDisplay}?`)) return;
    try {
      const msg = await api.mongoApplyMutation(
        params.connectionId,
        params.database,
        params.collection,
        { op: "delete", id_ejson: doc.idEjson },
      );
      pushToast("success", msg);
      await runQuery();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const docs = data?.documents ?? [];
  const cols = data?.inferredColumns ?? [];

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--bg-surface)]">
      <div className="h-[2px] w-full shrink-0" style={{ backgroundColor: envColor }} />

      {/* Top Toolbar */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5 py-1.5">
        <div className="flex items-center gap-2">
          <div className="inline-flex rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-0.5 text-[11px]">
            {(["find", "aggregate", "indexes"] as const).map((m) => (
              <button
                key={m}
                type="button"
                onClick={() => setQueryMode(m)}
                className={`rounded px-2 py-0.5 font-medium ${
                  queryMode === m
                    ? "bg-[var(--bg-surface)] text-[var(--ink-primary)]"
                    : "text-[var(--ink-secondary)]"
                }`}
              >
                {m === "find"
                  ? t("mongo.findMode")
                  : m === "aggregate"
                    ? t("mongo.aggMode")
                    : t("mongo.indexes")}
              </button>
            ))}
          </div>

          {queryMode !== "indexes" && (
            <div className="inline-flex rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-0.5 text-[11px]">
              <button
                type="button"
                onClick={() => setViewMode("tree")}
                className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${
                  viewMode === "tree" ? "bg-[var(--bg-surface)] font-medium" : "text-[var(--ink-secondary)]"
                }`}
              >
                <ListTree className="h-3 w-3" /> {t("mongo.treeView")}
              </button>
              <button
                type="button"
                onClick={() => setViewMode("table")}
                className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${
                  viewMode === "table" ? "bg-[var(--bg-surface)] font-medium" : "text-[var(--ink-secondary)]"
                }`}
              >
                <Table2 className="h-3 w-3" /> {t("mongo.tableView")}
              </button>
              <button
                type="button"
                onClick={() => setViewMode("raw")}
                className={`inline-flex items-center gap-1 rounded px-2 py-0.5 ${
                  viewMode === "raw" ? "bg-[var(--bg-surface)] font-medium" : "text-[var(--ink-secondary)]"
                }`}
              >
                <Braces className="h-3 w-3" /> {t("mongo.rawView")}
              </button>
            </div>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          {!isReadOnly && queryMode !== "indexes" && (
            <button
              type="button"
              onClick={() => openEditor(null)}
              className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] hover:bg-[var(--bg-hover)]"
            >
              <Plus className="h-3 w-3 text-[var(--ok)]" />
              {t("mongo.addDoc")}
            </button>
          )}
          <button
            type="button"
            disabled={loading}
            onClick={() => void runQuery()}
            className="inline-flex h-6.5 items-center gap-1 rounded bg-[var(--accent)] px-3 text-[11px] font-medium text-[var(--accent-ink)]"
          >
            {loading ? <Loader2 className="h-3 w-3 animate-spin" /> : <Play className="h-3 w-3 fill-current" />}
            {t("mongo.runQuery")}
          </button>
        </div>
      </div>

      {/* Filter / Pipeline Input */}
      {queryMode === "find" && (
        <div className="flex shrink-0 items-center gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-3 py-1.5">
          <input
            type="text"
            value={filterJson}
            onChange={(e) => setFilterJson(e.target.value)}
            placeholder='Filter EJSON, e.g. { "status": "active" }'
            className="font-mono-tabular h-7 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
          />
          <input
            type="text"
            value={sortJson}
            onChange={(e) => setSortJson(e.target.value)}
            placeholder='Sort, e.g. { "_id": -1 }'
            className="font-mono-tabular h-7 w-48 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
          />
        </div>
      )}

      {queryMode === "aggregate" && (
        <div className="shrink-0 border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-2">
          <textarea
            rows={4}
            value={pipelineJson}
            onChange={(e) => setPipelineJson(e.target.value)}
            className="selectable font-mono-tabular w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2 text-[12px]"
          />
        </div>
      )}

      {/* Results Area */}
      <div className="flex-1 overflow-auto p-3">
        {error ? (
          <div className="selectable rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-bg)] p-3 font-mono-tabular text-[12px] text-[var(--danger)]">
            {error}
          </div>
        ) : queryMode === "indexes" ? (
          <table className="font-mono-tabular w-full border-collapse text-left text-[12px]">
            <thead className="bg-[var(--bg-elevated)] text-[11px]">
              <tr>
                <th className="border border-[var(--border-subtle)] px-3 py-1.5">Index Name</th>
                <th className="border border-[var(--border-subtle)] px-3 py-1.5">Keys</th>
                <th className="border border-[var(--border-subtle)] px-3 py-1.5">Unique</th>
                <th className="border border-[var(--border-subtle)] px-3 py-1.5">Sparse</th>
              </tr>
            </thead>
            <tbody>
              {indexes.map((idx) => (
                <tr key={idx.name}>
                  <td className="border border-[var(--border-subtle)] px-3 py-1.5 font-medium">
                    {idx.name}
                  </td>
                  <td className="selectable border border-[var(--border-subtle)] px-3 py-1.5">
                    {idx.keysJson}
                  </td>
                  <td className="border border-[var(--border-subtle)] px-3 py-1.5">
                    {idx.unique ? "YES" : "—"}
                  </td>
                  <td className="border border-[var(--border-subtle)] px-3 py-1.5">
                    {idx.sparse ? "YES" : "—"}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ) : viewMode === "tree" ? (
          <div className="space-y-2.5">
            {docs.map((doc, idx) => (
              <div
                key={`${doc.idDisplay}-${idx}`}
                className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]"
              >
                <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-3 py-1.5 text-[11px]">
                  <span className="font-mono-tabular font-semibold text-[var(--accent)]">
                    _id: {doc.idDisplay}
                  </span>
                  {!isReadOnly && (
                    <div className="flex items-center gap-1">
                      <button
                        type="button"
                        onClick={() => openEditor(doc)}
                        className="inline-flex h-6 items-center gap-1 rounded px-2 text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
                      >
                        <Edit3 className="h-3 w-3" /> {t("mongo.editDoc")}
                      </button>
                      <button
                        type="button"
                        onClick={() => void handleDeleteDoc(doc)}
                        className="inline-flex h-6 items-center gap-1 rounded px-2 text-[var(--danger)] hover:bg-[var(--danger-bg)]"
                      >
                        <Trash2 className="h-3 w-3" /> {t("mongo.deleteDoc")}
                      </button>
                    </div>
                  )}
                </div>
                <pre className="selectable font-mono-tabular m-0 overflow-x-auto p-3 text-[12px] leading-relaxed">
                  {doc.ejson}
                </pre>
              </div>
            ))}
          </div>
        ) : viewMode === "table" ? (
          <div className="overflow-x-auto rounded-lg border border-[var(--border-subtle)]">
            <table className="font-mono-tabular w-full border-collapse text-left text-[12px]">
              <thead className="bg-[var(--bg-elevated)] text-[11px]">
                <tr>
                  {cols.map((c) => (
                    <th key={c} className="border border-[var(--border-subtle)] px-2.5 py-1.5">
                      {c}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {docs.map((doc, i) => (
                  <tr key={i} className="hover:bg-[var(--bg-hover)]/40">
                    {cols.map((c) => (
                      <td
                        key={c}
                        className="selectable max-w-[220px] truncate border border-[var(--border-subtle)] px-2.5 py-1"
                      >
                        {doc.flatPreview[c] ?? "—"}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <pre className="selectable font-mono-tabular m-0 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px]">
            {`[\n${docs.map((d) => d.ejson).join(",\n")}\n]`}
          </pre>
        )}
      </div>

      {/* Footer */}
      {queryMode === "find" && (
        <div className="flex h-7 shrink-0 items-center justify-between border-t border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[11px] text-[var(--ink-secondary)]">
          <span className="font-mono-tabular">
            {docs.length} docs (total {data?.totalCount ?? "?"}) · {data?.elapsedMs ?? 0} ms
          </span>
          <div className="flex items-center gap-1">
            <button
              type="button"
              disabled={skip === 0}
              onClick={() => setSkip((s) => Math.max(0, s - PAGE_LIMIT))}
              className="inline-flex h-5 items-center rounded px-1.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
            >
              <ChevronLeft className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              disabled={docs.length < PAGE_LIMIT}
              onClick={() => setSkip((s) => s + PAGE_LIMIT)}
              className="inline-flex h-5 items-center rounded px-1.5 hover:bg-[var(--bg-hover)] disabled:opacity-40"
            >
              <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>
      )}

      {/* Lossless EJSON Document Editor <dialog> */}
      <dialog
        ref={dialogRef}
        className="panedb-dialog w-[640px]"
        aria-labelledby={dialogTitleId}
        onClose={() => {
          if (dialogRef.current) dialogRef.current.returnValue = "";
        }}
        {...({ closedby: "closerequest" } as Record<string, string>)}
      >
        <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-4 py-3">
          <h1 id={dialogTitleId} className="m-0 text-[14px] font-semibold">
            {editingDoc?.idEjson ? t("mongo.editDoc") : t("mongo.addDoc")} (Lossless EJSON)
          </h1>
          <button
            type="button"
            onClick={() => dialogRef.current?.close()}
            className="inline-flex h-7 w-7 items-center justify-center rounded hover:bg-[var(--bg-hover)]"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
        <div className="p-4">
          <textarea
            rows={14}
            value={editingDoc?.draft ?? ""}
            onChange={(e) =>
              setEditingDoc((prev) => (prev ? { ...prev, draft: e.target.value } : null))
            }
            className="selectable font-mono-tabular w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px]"
          />
        </div>
        <div className="flex justify-end gap-2 border-t border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-4 py-2.5">
          <button
            type="button"
            onClick={() => dialogRef.current?.close()}
            className="h-8 rounded px-3 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
          >
            {t("connections.cancel")}
          </button>
          <button
            type="button"
            onClick={() => void handleSaveDoc()}
            className="h-8 rounded bg-[var(--accent)] px-4 text-[12px] font-medium text-[var(--accent-ink)]"
          >
            Save EJSON
          </button>
        </div>
      </dialog>
    </div>
  );
}
