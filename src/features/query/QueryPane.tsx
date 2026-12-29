import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { IDockviewPanelProps } from "dockview";
import { useVirtualizer } from "@tanstack/react-virtual";
import { EditorState, Compartment } from "@codemirror/state";
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, placeholder as cmPlaceholder } from "@codemirror/view";
import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
import { sql as sqlLang, PostgreSQL, MySQL } from "@codemirror/lang-sql";
import { defaultHighlightStyle, syntaxHighlighting, bracketMatching } from "@codemirror/language";
import { autocompletion, completionKeymap } from "@codemirror/autocomplete";
import {
  Activity,
  AlertTriangle,
  Bookmark,
  Copy,
  Database,
  History,
  Loader2,
  Play,
  Plus,
  Square,
  Trash2,
  TrendingDown,
  TrendingUp,
} from "lucide-react";
import { useAppStore, type QueryPaneParams } from "../../stores/appStore";
import {
  envColorForTag,
  formatDbValue,
  type ExplainNode,
  type ExplainReport,
  type QueryExecutionSummary,
  type QueryHistoryEntry,
  type QueryResultPage,
  type SqlDiagnostic,
  type SqlSnippet,
} from "../../types/panedb";
import { api, extractErrorMessage } from "../../lib/ipc";
import {
  copyTextToClipboard,
  formatJsonArray,
  formatMarkdownTable,
  formatSqlInList,
  formatTsv,
} from "../../lib/copyAs";

const RESULT_PAGE_SIZE = 500;

export function QueryPane({ params }: IDockviewPanelProps<QueryPaneParams>) {
  const { t } = useTranslation();
  const { connections, maskToggleTick, setInspectorSelection, pushToast } = useAppStore();

  const conn = connections.find((c) => c.id === params.connectionId) ?? null;
  const envColor = conn ? envColorForTag(conn.environment, conn.colorHex) : "var(--accent)";

  const sessionIdRef = useRef(`sess_${Date.now()}_${Math.random().toString(36).slice(2, 8)}`);
  const editorHostRef = useRef<HTMLDivElement>(null);
  const editorViewRef = useRef<EditorView | null>(null);
  const sqlCompartmentRef = useRef(new Compartment());
  const resultScrollRef = useRef<HTMLDivElement>(null);

  const [database, setDatabase] = useState(params.database ?? conn?.database ?? "");
  const [sqlText, setSqlText] = useState(params.initialSql ?? "");
  const [diagnostics, setDiagnostics] = useState<SqlDiagnostic[]>([]);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [summary, setSummary] = useState<QueryExecutionSummary | null>(null);
  const [activeStmtIdx, setActiveStmtIdx] = useState(0);
  const [resultPage, setResultPage] = useState<QueryResultPage | null>(null);
  const [prevElapsedMs, setPrevElapsedMs] = useState<number | null>(null);
  const [lastElapsedMs, setLastElapsedMs] = useState<number | null>(null);

  const [historyOpen, setHistoryOpen] = useState(false);
  const [historyEntries, setHistoryEntries] = useState<QueryHistoryEntry[]>([]);
  const [snippetsOpen, setSnippetsOpen] = useState(false);
  const [snippets, setSnippets] = useState<SqlSnippet[]>([]);
  const [snippetTitle, setSnippetTitle] = useState("");
  const [explainReport, setExplainReport] = useState<ExplainReport | null>(null);
  const [explaining, setExplaining] = useState(false);
  const [copyMenuOpen, setCopyMenuOpen] = useState(false);
  const [selectedCell, setSelectedCell] = useState<{ row: number; col: number } | null>(null);

  const runSqlRef = useRef<() => void>(() => {});

  const handleRun = useCallback(async () => {
    const view = editorViewRef.current;
    if (!view || running) return;

    const sel = view.state.selection.main;
    const chosenSql = sel.empty
      ? view.state.doc.toString()
      : view.state.sliceDoc(sel.from, sel.to);

    if (!chosenSql.trim()) return;

    const previousResultId = summary?.resultId;
    setRunning(true);
    setError(null);
    setExplainReport(null);

    try {
      const exec = await api.executeSql(
        params.connectionId,
        sessionIdRef.current,
        database.trim() || null,
        chosenSql,
      );
      if (previousResultId) {
        void api.releaseQueryResult(previousResultId);
      }
      setPrevElapsedMs(lastElapsedMs);
      setLastElapsedMs(exec.totalElapsedMs);
      setSummary(exec);
      setActiveStmtIdx(0);
      if (exec.statementCount > 0) {
        const page = await api.fetchQueryResultPage(exec.resultId, 0, 0, RESULT_PAGE_SIZE);
        setResultPage(page);
      } else {
        setResultPage(null);
      }
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setRunning(false);
    }
  }, [running, summary?.resultId, params.connectionId, database, lastElapsedMs]);

  useEffect(() => {
    runSqlRef.current = () => {
      void handleRun();
    };
  }, [handleRun]);

  // Mount CodeMirror 6 once
  useEffect(() => {
    const host = editorHostRef.current;
    if (!host) return;

    const dialect = conn?.kind === "my_sql" ? MySQL : PostgreSQL;
    const state = EditorState.create({
      doc: params.initialSql ?? "",
      extensions: [
        lineNumbers(),
        highlightActiveLine(),
        highlightActiveLineGutter(),
        history(),
        bracketMatching(),
        autocompletion(),
        syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
        cmPlaceholder(t("query.placeholder")),
        sqlCompartmentRef.current.of(sqlLang({ dialect })),
        keymap.of([
          {
            key: "Mod-Enter",
            run: () => {
              runSqlRef.current();
              return true;
            },
          },
          ...completionKeymap,
          ...defaultKeymap,
          ...historyKeymap,
        ]),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) {
            setSqlText(update.state.doc.toString());
          }
        }),
      ],
    });

    const view = new EditorView({ state, parent: host });
    editorViewRef.current = view;
    return () => {
      view.destroy();
      editorViewRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Load schema autocomplete from Rust backend
  useEffect(() => {
    if (!conn?.connected) return;
    let cancelled = false;
    api
      .listCompletionSchema(params.connectionId, database.trim() || null)
      .then((schema) => {
        if (cancelled || !editorViewRef.current) return;
        const map: Record<string, string[]> = {};
        for (const tbl of schema.tables) {
          map[tbl.name] = tbl.columns;
          if (tbl.schema) {
            map[`${tbl.schema}.${tbl.name}`] = tbl.columns;
          }
        }
        const dialect = conn.kind === "my_sql" ? MySQL : PostgreSQL;
        editorViewRef.current.dispatch({
          effects: sqlCompartmentRef.current.reconfigure(sqlLang({ dialect, schema: map })),
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [conn?.connected, conn?.kind, params.connectionId, database]);

  // Debounced real-time danger SQL linter
  useEffect(() => {
    if (!conn || !sqlText.trim()) {
      setDiagnostics([]);
      return;
    }
    const timer = window.setTimeout(() => {
      void api
        .lintSql(conn.kind, sqlText)
        .then(setDiagnostics)
        .catch(() => {});
    }, 260);
    return () => window.clearTimeout(timer);
  }, [conn, sqlText]);

  // Re-fetch current result page if privacy mask toggled or statement tab changed
  useEffect(() => {
    if (!summary || summary.statementCount === 0) return;
    let cancelled = false;
    api
      .fetchQueryResultPage(summary.resultId, activeStmtIdx, 0, RESULT_PAGE_SIZE)
      .then((page) => {
        if (!cancelled) setResultPage(page);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [summary, activeStmtIdx, maskToggleTick]);

  // Release cached result set when pane unmounts
  useEffect(() => {
    return () => {
      if (summary?.resultId) {
        void api.releaseQueryResult(summary.resultId);
      }
    };
  }, [summary?.resultId]);

  const handleStop = async () => {
    await api.cancelRunningQuery(sessionIdRef.current);
  };

  const handleToggleHistory = async () => {
    const next = !historyOpen;
    setHistoryOpen(next);
    if (next) {
      setSnippetsOpen(false);
      try {
        const items = await api.listQueryHistory(params.connectionId, 50);
        setHistoryEntries(items);
      } catch (err) {
        pushToast("error", extractErrorMessage(err));
      }
    }
  };

  const handleToggleSnippets = async () => {
    const next = !snippetsOpen;
    setSnippetsOpen(next);
    if (next) {
      setHistoryOpen(false);
      try {
        const items = await api.listSqlSnippets(params.connectionId);
        setSnippets(items);
      } catch (err) {
        pushToast("error", extractErrorMessage(err));
      }
    }
  };

  const handleSaveSnippet = async (e: React.FormEvent) => {
    e.preventDefault();
    const view = editorViewRef.current;
    const text = view ? view.state.doc.toString() : sqlText;
    if (!snippetTitle.trim() || !text.trim()) return;
    try {
      await api.saveSqlSnippet({
        id: null,
        title: snippetTitle.trim(),
        connectionId: params.connectionId === "__local_files__" ? null : params.connectionId,
        tags: [],
        sql: text,
      });
      setSnippetTitle("");
      const items = await api.listSqlSnippets(params.connectionId);
      setSnippets(items);
      pushToast("success", "Saved SQL snippet");
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleExplain = async () => {
    const view = editorViewRef.current;
    if (!view) return;
    const sel = view.state.selection.main;
    const targetSql = sel.empty
      ? view.state.doc.toString()
      : view.state.sliceDoc(sel.from, sel.to);
    if (!targetSql.trim()) return;
    setExplaining(true);
    setError(null);
    try {
      const rep = await api.explainSqlPlan(
        params.connectionId,
        database.trim() || null,
        targetSql,
      );
      setExplainReport(rep);
    } catch (err) {
      setError(extractErrorMessage(err));
    } finally {
      setExplaining(false);
    }
  };

  const loadSqlIntoEditor = (text: string) => {
    const view = editorViewRef.current;
    if (!view) return;
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: text },
    });
    setSqlText(text);
    setHistoryOpen(false);
  };

  const columns = resultPage?.columns ?? [];
  const rows = resultPage?.rows ?? [];

  const rowVirtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => resultScrollRef.current,
    estimateSize: () => 28,
    overscan: 16,
  });

  const colWidths = useMemo(
    () => columns.map((c) => Math.min(Math.max(c.name.length * 8 + 42, 112), 240)),
    [columns],
  );
  const totalWidth = useMemo(() => 48 + colWidths.reduce((a, b) => a + b, 0), [colWidths]);

  // Speed comparison badge when optimizing queries
  const speedBadge = useMemo(() => {
    if (prevElapsedMs === null || lastElapsedMs === null || prevElapsedMs === 0 || lastElapsedMs === 0) {
      return null;
    }
    if (lastElapsedMs < prevElapsedMs && prevElapsedMs / lastElapsedMs >= 1.15) {
      return {
        faster: true,
        ratio: (prevElapsedMs / lastElapsedMs).toFixed(1),
        prev: prevElapsedMs,
      };
    }
    if (lastElapsedMs > prevElapsedMs && lastElapsedMs / prevElapsedMs >= 1.25) {
      return {
        faster: false,
        ratio: (lastElapsedMs / prevElapsedMs).toFixed(1),
        prev: prevElapsedMs,
      };
    }
    return null;
  }, [prevElapsedMs, lastElapsedMs]);

  const handleCopyResult = async (mode: "sql_in" | "markdown" | "json" | "tsv") => {
    setCopyMenuOpen(false);
    if (!resultPage) return;
    if (mode === "sql_in") {
      const colIdx = selectedCell?.col ?? 0;
      await copyTextToClipboard(formatSqlInList(rows.map((r) => r[colIdx] ?? { t: "null" })));
    } else if (mode === "markdown") {
      await copyTextToClipboard(formatMarkdownTable(columns, rows));
    } else if (mode === "json") {
      await copyTextToClipboard(formatJsonArray(columns, rows));
    } else {
      await copyTextToClipboard(formatTsv(columns, rows));
    }
    pushToast("success", t("grid.copied"));
  };

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--bg-surface)]">
      {/* Environment 2px stripe */}
      <div className="h-[2px] w-full shrink-0" style={{ backgroundColor: envColor }} />

      {/* Query Toolbar */}
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2.5">
        <div className="flex items-center gap-2">
          <button
            type="button"
            disabled={running}
            onClick={() => void handleRun()}
            className="inline-flex h-6.5 items-center gap-1.5 rounded-md bg-[var(--accent)] px-3 text-[12px] font-medium text-[var(--accent-ink)] hover:opacity-90 disabled:opacity-50"
          >
            {running ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Play className="h-3 w-3 fill-current" />
            )}
            <span>{running ? t("query.running") : t("query.run")}</span>
          </button>

          <button
            type="button"
            disabled={running || explaining}
            onClick={() => void handleExplain()}
            className="inline-flex h-6.5 items-center gap-1 rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 text-[11px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] disabled:opacity-50"
          >
            {explaining ? (
              <Loader2 className="h-3 w-3 animate-spin" />
            ) : (
              <Activity className="h-3 w-3 text-[var(--accent)]" />
            )}
            <span>{t("m3.explain")}</span>
          </button>

          {running && (
            <button
              type="button"
              onClick={() => void handleStop()}
              className="inline-flex h-6.5 items-center gap-1 rounded-md bg-[var(--danger)] px-2.5 text-[12px] font-medium text-white hover:opacity-90"
            >
              <Square className="h-3 w-3 fill-current" />
              {t("query.stop")}
            </button>
          )}

          <div className="flex items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-0.5 text-[12px]">
            <Database className="h-3 w-3 text-[var(--ink-muted)]" />
            <input
              type="text"
              value={database}
              onChange={(e) => setDatabase(e.target.value)}
              placeholder={t("query.database")}
              className="font-mono-tabular w-28 bg-transparent text-[12px] text-[var(--ink-primary)] outline-none"
            />
          </div>

          {lastElapsedMs !== null && (
            <span className="font-mono-tabular text-[11px] text-[var(--ink-secondary)]">
              {lastElapsedMs} ms
            </span>
          )}

          {speedBadge && (
            <span
              className={`font-mono-tabular inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ${
                speedBadge.faster
                  ? "bg-[var(--ok-bg)] text-[var(--ok)]"
                  : "bg-[var(--warn-bg)] text-[var(--warn)]"
              }`}
            >
              {speedBadge.faster ? (
                <TrendingDown className="h-3 w-3" />
              ) : (
                <TrendingUp className="h-3 w-3" />
              )}
              {speedBadge.faster
                ? t("query.faster", { ratio: speedBadge.ratio, prev: speedBadge.prev })
                : t("query.slower", { ratio: speedBadge.ratio, prev: speedBadge.prev })}
            </span>
          )}
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={() => void handleToggleSnippets()}
            className={`inline-flex h-6.5 items-center gap-1 rounded border px-2 text-[11px] ${
              snippetsOpen
                ? "border-[var(--accent)] bg-[var(--bg-active)] text-[var(--accent)]"
                : "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
            }`}
          >
            <Bookmark className="h-3 w-3" />
            {t("m3.snippets")}
          </button>
          <button
            type="button"
            onClick={() => void handleToggleHistory()}
            className={`inline-flex h-6.5 items-center gap-1 rounded border px-2 text-[11px] ${
              historyOpen
                ? "border-[var(--accent)] bg-[var(--bg-active)] text-[var(--accent)]"
                : "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
            }`}
          >
            <History className="h-3 w-3" />
            {t("query.history")}
          </button>
        </div>
      </div>

      {/* Editor + Optional History / Snippets Sidebar */}
      <div className="flex h-[44%] min-h-[140px] shrink-0 border-b border-[var(--border-strong)]">
        <div ref={editorHostRef} className="selectable h-full flex-1 overflow-hidden" />
        {snippetsOpen && (
          <div className="flex w-[290px] shrink-0 flex-col border-l border-[var(--border-subtle)] bg-[var(--bg-elevated)]">
            <div className="border-b border-[var(--border-subtle)] px-2.5 py-1.5 text-[11px] font-semibold text-[var(--ink-secondary)]">
              {t("m3.snippets")}
            </div>
            <form
              onSubmit={(e) => void handleSaveSnippet(e)}
              className="flex gap-1 border-b border-[var(--border-subtle)] p-1.5"
            >
              <input
                type="text"
                value={snippetTitle}
                onChange={(e) => setSnippetTitle(e.target.value)}
                placeholder={t("m3.snippetTitlePlaceholder")}
                className="h-7 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px]"
              />
              <button
                type="submit"
                className="inline-flex h-7 items-center gap-0.5 rounded bg-[var(--accent)] px-2 text-[11px] text-[var(--accent-ink)]"
                title={t("m3.saveSnippet")}
              >
                <Plus className="h-3 w-3" />
              </button>
            </form>
            <div className="flex-1 space-y-1 overflow-y-auto p-1.5">
              {snippets.map((item) => (
                <div
                  key={item.id}
                  onClick={() => {
                    loadSqlIntoEditor(item.sql);
                    setSnippetsOpen(false);
                  }}
                  className="group cursor-pointer rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2 hover:border-[var(--accent)]"
                >
                  <div className="flex items-center justify-between gap-1">
                    <span className="truncate-single text-[12px] font-medium">{item.title}</span>
                    <button
                      type="button"
                      onClick={async (e) => {
                        e.stopPropagation();
                        await api.deleteSqlSnippet(item.id);
                        setSnippets((s) => s.filter((x) => x.id !== item.id));
                      }}
                      className="hidden h-4 w-4 items-center justify-center rounded text-[var(--danger)] hover:bg-[var(--danger-bg)] group-hover:inline-flex"
                    >
                      <Trash2 className="h-3 w-3" />
                    </button>
                  </div>
                  <div className="font-mono-tabular mt-1 line-clamp-2 text-[11px] text-[var(--ink-muted)]">
                    {item.sql}
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}
        {historyOpen && (
          <div className="flex w-[280px] shrink-0 flex-col border-l border-[var(--border-subtle)] bg-[var(--bg-elevated)]">
            <div className="border-b border-[var(--border-subtle)] px-2.5 py-1.5 text-[11px] font-semibold text-[var(--ink-secondary)]">
              {t("query.history")}
            </div>
            <div className="flex-1 space-y-1 overflow-y-auto p-1.5">
              {historyEntries.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => loadSqlIntoEditor(item.sql)}
                  className="block w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2 text-left hover:border-[var(--accent)]"
                >
                  <div className="font-mono-tabular line-clamp-2 text-[11px] text-[var(--ink-primary)]">
                    {item.sql}
                  </div>
                  <div className="font-mono-tabular mt-1 flex items-center justify-between text-[10px] text-[var(--ink-muted)]">
                    <span className={item.succeeded ? "text-[var(--ok)]" : "text-[var(--danger)]"}>
                      {item.succeeded ? `${item.elapsedMs} ms` : "ERR"}
                    </span>
                    <span>{new Date(item.executedAt).toLocaleTimeString()}</span>
                  </div>
                </button>
              ))}
            </div>
          </div>
        )}
      </div>

      {/* Real-time Danger SQL Linter Banner */}
      {diagnostics.length > 0 && (
        <div className="flex shrink-0 flex-col gap-1 border-b border-[var(--border-subtle)] bg-[var(--danger-bg)] px-3 py-1.5">
          {diagnostics.map((d, idx) => (
            <div
              key={`${d.code}-${idx}`}
              className={`flex items-center gap-1.5 text-[12px] ${
                d.severity === "danger" ? "text-[var(--danger)]" : "text-[var(--warn)]"
              }`}
            >
              <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
              <span className="font-mono-tabular text-[11px] font-semibold">[{d.code}]</span>
              <span>{d.message}</span>
            </div>
          ))}
        </div>
      )}

      {/* Result Pane */}
      <div className="flex min-h-0 flex-1 flex-col">
        {summary && summary.statementCount > 0 && (
          <div className="flex h-8 shrink-0 items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-2">
            <div className="flex items-center gap-1 overflow-x-auto">
              {summary.statements.map((st) => (
                <button
                  key={st.index}
                  type="button"
                  onClick={() => setActiveStmtIdx(st.index)}
                  className={`rounded px-2 py-0.5 text-[11px] font-medium ${
                    activeStmtIdx === st.index
                      ? "bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-xs"
                      : "text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
                  }`}
                >
                  {t("query.statements", { n: st.index + 1 })}{" "}
                  <span className="font-mono-tabular text-[10px] text-[var(--ink-muted)]">
                    ({st.affectedRows !== null ? `${st.affectedRows} aff` : `${st.totalRows} rows`} · {st.elapsedMs}ms)
                  </span>
                </button>
              ))}
            </div>

            {columns.length > 0 && (
              <div className="relative">
                <button
                  type="button"
                  onClick={() => setCopyMenuOpen((o) => !o)}
                  className="inline-flex h-6 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] hover:bg-[var(--bg-hover)]"
                >
                  <Copy className="h-3 w-3 text-[var(--accent)]" />
                  {t("grid.copyAs")}
                </button>
                {copyMenuOpen && (
                  <div
                    className="absolute right-0 z-30 mt-1 w-48 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] p-1 shadow-xl"
                    onMouseLeave={() => setCopyMenuOpen(false)}
                  >
                    <button
                      type="button"
                      onClick={() => void handleCopyResult("sql_in")}
                      className="block w-full rounded px-2.5 py-1.5 text-left text-[12px] hover:bg-[var(--bg-hover)]"
                    >
                      {t("grid.copySqlIn")}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCopyResult("markdown")}
                      className="block w-full rounded px-2.5 py-1.5 text-left text-[12px] hover:bg-[var(--bg-hover)]"
                    >
                      {t("grid.copyMarkdown")}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCopyResult("json")}
                      className="block w-full rounded px-2.5 py-1.5 text-left text-[12px] hover:bg-[var(--bg-hover)]"
                    >
                      {t("grid.copyJson")}
                    </button>
                    <button
                      type="button"
                      onClick={() => void handleCopyResult("tsv")}
                      className="block w-full rounded px-2.5 py-1.5 text-left text-[12px] hover:bg-[var(--bg-hover)]"
                    >
                      {t("grid.copyTsv")}
                    </button>
                  </div>
                )}
              </div>
            )}
          </div>
        )}

        {error ? (
          <div className="selectable m-3 rounded-lg border border-[var(--danger)]/40 bg-[var(--danger-bg)] p-3 font-mono-tabular text-[12px] text-[var(--danger)]">
            {error}
          </div>
        ) : explainReport ? (
          <div className="flex-1 space-y-3 overflow-auto p-3.5">
            <div className="flex items-center justify-between">
              <span className="text-[12px] font-semibold">
                EXPLAIN Plan · {explainReport.dialect} ({explainReport.elapsedMs} ms)
              </span>
              <button
                type="button"
                onClick={() => setExplainReport(null)}
                className="rounded border border-[var(--border-subtle)] px-2 py-0.5 text-[11px] hover:bg-[var(--bg-hover)]"
              >
                Back to Results
              </button>
            </div>
            {explainReport.warnings.length > 0 && (
              <div className="space-y-1 rounded-lg border border-[var(--warn)]/40 bg-[var(--warn-bg)] p-2.5 text-[12px] text-[var(--warn)]">
                {explainReport.warnings.map((w, i) => (
                  <div key={i} className="flex items-center gap-1.5">
                    <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                    <span>{w}</span>
                  </div>
                ))}
              </div>
            )}
            <div className="space-y-1.5">
              {explainReport.roots.map((node, i) => (
                <ExplainTreeNode key={i} node={node} depth={0} />
              ))}
            </div>
          </div>
        ) : !resultPage ? (
          <div className="flex flex-1 items-center justify-center text-[12px] text-[var(--ink-muted)]">
            {t("query.noResult")}
          </div>
        ) : columns.length === 0 ? (
          <div className="flex flex-1 items-center justify-center text-[13px] text-[var(--ok)]">
            {t("query.affected", { count: resultPage.affectedRows ?? 0 })} ({resultPage.elapsedMs} ms)
          </div>
        ) : (
          <div ref={resultScrollRef} className="relative flex-1 overflow-auto">
            <div style={{ width: `${totalWidth}px`, minWidth: "100%" }}>
              <div className="sticky top-0 z-10 flex h-7.5 border-b border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[12px] font-medium">
                <div className="font-mono-tabular flex w-[48px] shrink-0 items-center justify-center border-r border-[var(--border-subtle)] text-[11px] text-[var(--ink-muted)]">
                  #
                </div>
                {columns.map((c, idx) => (
                  <div
                    key={`${c.name}-${idx}`}
                    style={{ width: `${colWidths[idx]}px` }}
                    className="flex shrink-0 items-center justify-between border-r border-[var(--border-subtle)] px-2"
                  >
                    <span className="truncate-single text-[var(--ink-primary)]">{c.name}</span>
                    <span className="font-mono-tabular text-[10px] text-[var(--ink-muted)]">
                      {c.dataType}
                    </span>
                  </div>
                ))}
              </div>
              <div className="relative" style={{ height: `${rowVirtualizer.getTotalSize()}px` }}>
                {rowVirtualizer.getVirtualItems().map((vRow) => {
                  const row = rows[vRow.index];
                  return (
                    <div
                      key={vRow.key}
                      className={`font-mono-tabular absolute top-0 left-0 flex h-[28px] w-full border-b border-[var(--border-subtle)] text-[12px] ${
                        vRow.index % 2 === 1 ? "bg-[var(--bg-canvas)]/45" : "bg-[var(--bg-surface)]"
                      }`}
                      style={{ transform: `translateY(${vRow.start}px)` }}
                    >
                      <div className="flex w-[48px] shrink-0 items-center justify-center border-r border-[var(--border-subtle)] text-[11px] text-[var(--ink-muted)]">
                        {vRow.index + 1}
                      </div>
                      {columns.map((col, colIdx) => {
                        const val = row[colIdx] ?? { t: "null" };
                        const isSel =
                          selectedCell?.row === vRow.index && selectedCell?.col === colIdx;
                        return (
                          <div
                            key={`${col.name}-${colIdx}`}
                            style={{ width: `${colWidths[colIdx]}px` }}
                            onClick={() => {
                              setSelectedCell({ row: vRow.index, col: colIdx });
                              setInspectorSelection({
                                connectionId: params.connectionId,
                                database: database || null,
                                schema: null,
                                table: null,
                                column: col,
                                value: val,
                              });
                            }}
                            className={`flex shrink-0 items-center border-r border-[var(--border-subtle)] px-2 ${
                              isSel ? "ring-2 ring-[var(--accent)] ring-inset" : ""
                            }`}
                          >
                            <span
                              className={`truncate-single w-full ${
                                val.t === "null"
                                  ? "italic text-[var(--ink-muted)]"
                                  : "text-[var(--ink-primary)]"
                              }`}
                            >
                              {formatDbValue(val)}
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function ExplainTreeNode({ node, depth }: { node: ExplainNode; depth: number }) {
  return (
    <div style={{ marginLeft: `${depth * 18}px` }} className="space-y-1">
      <div
        className={`rounded-md border px-3 py-2 text-[12px] ${
          node.isWarning
            ? "border-[var(--warn)]/50 bg-[var(--warn-bg)]"
            : "border-[var(--border-subtle)] bg-[var(--bg-canvas)]"
        }`}
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <span className="font-semibold text-[var(--ink-primary)]">{node.label}</span>
            {node.relation && (
              <span className="font-mono-tabular rounded bg-[var(--bg-surface)] px-1.5 py-0.5 text-[11px] text-[var(--accent)]">
                {node.relation}
              </span>
            )}
            {node.indexName && (
              <span className="font-mono-tabular rounded bg-[var(--ok-bg)] px-1.5 py-0.5 text-[11px] text-[var(--ok)]">
                IDX: {node.indexName}
              </span>
            )}
          </div>
          <div className="font-mono-tabular flex items-center gap-3 text-[11px] text-[var(--ink-secondary)]">
            {node.totalCost !== null && <span>cost: {node.totalCost.toFixed(1)}</span>}
            {node.planRows !== null && <span>rows: {node.planRows}</span>}
          </div>
        </div>
        {node.filter && (
          <div className="selectable font-mono-tabular mt-1 text-[11px] text-[var(--ink-muted)]">
            Filter: {node.filter}
          </div>
        )}
      </div>
      {node.children.map((child, idx) => (
        <ExplainTreeNode key={idx} node={child} depth={depth + 1} />
      ))}
    </div>
  );
}
