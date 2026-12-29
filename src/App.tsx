import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { Bot, EyeOff, Lock, X } from "lucide-react";
import { Titlebar } from "./components/Titlebar";
import { Sidebar } from "./features/explorer/Sidebar";
import { Workbench } from "./features/workbench/Workbench";
import { InspectorPanel } from "./features/inspector/InspectorPanel";
import { ConnectionModal } from "./features/connections/ConnectionModal";
import { CommandPalette } from "./features/palette/CommandPalette";
import { TableDesignerModal } from "./features/designer/TableDesignerModal";
import { useAppStore } from "./stores/appStore";
import { api, isTauriRuntime } from "./lib/ipc";
import type { AiChangeProposal } from "./types/panedb";

export function App() {
  const { t } = useTranslation();
  const {
    loadConnections,
    loadMcpStatus,
    loadMountedFiles,
    mountLocalFileByPath,
    bumpMcpInboxRefresh,
    setCommandPaletteOpen,
    openQueryPane,
    openTablePane,
    openMcpCenterPane,
    pushToast,
    connections,
    activeConnectionId,
    serverInfoMap,
    mcpStatus,
    privacyMaskEnabled,
    toasts,
    dismissToast,
  } = useAppStore();

  useEffect(() => {
    void loadConnections();
    void loadMcpStatus();
    void loadMountedFiles();
  }, [loadConnections, loadMcpStatus, loadMountedFiles]);

  // Native drag-and-drop local CSV / JSON / Parquet mounting
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const unlistenDrop = listen<{ paths?: string[] }>("tauri://drag-drop", (event) => {
      const paths = event.payload?.paths ?? [];
      for (const p of paths) {
        if (/\.(csv|tsv|json|ndjson|jsonl|parquet|pq)$/i.test(p)) {
          void mountLocalFileByPath(p);
        }
      }
    });
    return () => {
      void unlistenDrop.then((fn) => fn());
    };
  }, [mountLocalFileByPath]);

  // Listen for live MCP proposal submissions & AI workspace navigation events
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const unlistenProposal = listen<AiChangeProposal>("panedb://proposal-created", (event) => {
      bumpMcpInboxRefresh();
      void loadMcpStatus();
      pushToast("warning", t("mcp.newProposalToast", { title: event.payload.title }));
    });
    const unlistenUiAction = listen<{
      action: string;
      connectionId: string;
      database?: string | null;
      schema?: string | null;
      table?: string;
      sql?: string;
    }>("panedb://ui-action", (event) => {
      const p = event.payload;
      if (p.action === "open_table" && p.table) {
        openTablePane({
          connectionId: p.connectionId,
          database: p.database ?? null,
          schema: p.schema ?? null,
          table: p.table,
        });
      } else if (p.action === "open_query") {
        openQueryPane({
          connectionId: p.connectionId,
          database: p.database ?? null,
          initialSql: p.sql ?? "",
        });
      }
    });
    return () => {
      void unlistenProposal.then((fn) => fn());
      void unlistenUiAction.then((fn) => fn());
    };
  }, [bumpMcpInboxRefresh, loadMcpStatus, openQueryPane, openTablePane, pushToast, t]);

  // Keep Rust MCP server updated with active workspace context for `get_workspace_context`
  useEffect(() => {
    if (!isTauriRuntime()) return;
    const active = connections.find((c) => c.id === activeConnectionId);
    void api
      .updateWorkspaceContext({
        activeConnectionId,
        activePaneKind: null,
        activeDatabase: active?.database ?? null,
        activeSchema: null,
        activeTable: null,
        activeSql: null,
        lastError: null,
        openTabs: [],
      })
      .catch(() => {});
  }, [activeConnectionId, connections]);

  // Global keyboard shortcuts (Ctrl+K Command Palette, Ctrl+N New SQL Tab)
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      if (mod && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCommandPaletteOpen(true);
      } else if (mod && e.key.toLowerCase() === "n") {
        e.preventDefault();
        openQueryPane();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [openQueryPane, setCommandPaletteOpen]);

  const activeConn = connections.find((c) => c.id === activeConnectionId) ?? null;
  const activeInfo = activeConnectionId ? serverInfoMap[activeConnectionId] : null;

  return (
    <div className="flex h-screen w-screen flex-col overflow-hidden bg-[var(--bg-canvas)] text-[var(--ink-primary)]">
      <Titlebar />

      <div className="flex min-h-0 flex-1 overflow-hidden">
        <Sidebar />
        <Workbench />
        <InspectorPanel />
      </div>

      {/* Bottom Status Bar */}
      <footer className="flex h-6 shrink-0 items-center justify-between border-t border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[11px] text-[var(--ink-secondary)]">
        <div className="flex min-w-0 items-center gap-3">
          <span className="font-medium text-[var(--ink-primary)]">{t("app.ready")}</span>
          {activeConn && (
            <span className="truncate-single font-mono-tabular">
              {activeConn.host}:{activeConn.port}
              {activeInfo ? ` · ${activeInfo.version.split("\n")[0].slice(0, 48)}` : ""}
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-3">
          {mcpStatus?.running && (
            <button
              type="button"
              onClick={openMcpCenterPane}
              className="inline-flex items-center gap-1 font-medium text-[var(--ok)] hover:underline"
            >
              <Bot className="h-3 w-3" />
              MCP {mcpStatus.bindAddr}
            </button>
          )}
          {activeConn?.readOnly && (
            <span className="inline-flex items-center gap-1 font-medium text-[var(--warn)]">
              <Lock className="h-3 w-3" />
              Read-Only
            </span>
          )}
          {privacyMaskEnabled && (
            <span className="inline-flex items-center gap-1 font-medium text-[var(--warn)]">
              <EyeOff className="h-3 w-3" />
              {t("app.privacyMaskOn")}
            </span>
          )}
          <span className="font-mono-tabular text-[var(--ink-muted)]">PaneDB v0.1.0</span>
        </div>
      </footer>

      <ConnectionModal />
      <CommandPalette />
      <TableDesignerModal />

      {/* Toast stack */}
      {toasts.length > 0 && (
        <div className="pointer-events-none fixed right-4 bottom-9 z-50 flex flex-col gap-2">
          {toasts.map((toast) => (
            <div
              key={toast.id}
              className={`pointer-events-auto flex max-w-[380px] items-start gap-2 rounded-lg border px-3 py-2 text-[12px] shadow-lg ${
                toast.kind === "error"
                  ? "border-[var(--danger)]/40 bg-[var(--danger-bg)] text-[var(--danger)]"
                  : toast.kind === "success"
                    ? "border-[var(--ok)]/40 bg-[var(--ok-bg)] text-[var(--ok)]"
                    : toast.kind === "warning"
                      ? "border-[var(--warn)]/40 bg-[var(--warn-bg)] text-[var(--warn)]"
                      : "border-[var(--border-strong)] bg-[var(--bg-surface)] text-[var(--ink-primary)]"
              }`}
            >
              <span className="selectable flex-1 break-words">{toast.message}</span>
              <button
                type="button"
                onClick={() => dismissToast(toast.id)}
                className="shrink-0 opacity-70 hover:opacity-100"
                aria-label="Dismiss"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

export default App;
