import { create } from "zustand";
import type { DockviewApi } from "dockview";
import type {
  ColumnMeta,
  ConnectionSummary,
  DbValue,
  ForeignKeyRef,
  McpServerStatus,
  MountedFileInfo,
  RowFilter,
  ServerInfo,
} from "../types/panedb";
import { api, extractErrorMessage, isTauriRuntime } from "../lib/ipc";
import i18n from "../i18n";

export type ThemeMode = "system" | "light" | "dark";

export interface InspectorSelection {
  connectionId: string;
  database: string | null;
  schema: string | null;
  table: string | null;
  column: ColumnMeta;
  value: DbValue;
  rowSnapshot?: Record<string, DbValue>;
}

export interface ToastItem {
  id: string;
  kind: "info" | "success" | "error" | "warning";
  message: string;
}

export interface TablePaneParams {
  connectionId: string;
  database: string | null;
  schema: string | null;
  table: string;
  initialFilters?: RowFilter[];
}

export interface QueryPaneParams {
  connectionId: string;
  database: string | null;
  initialSql?: string;
}

export interface RedisPaneParams {
  connectionId: string;
  db: number;
  initialKey?: string;
}

export interface MongoPaneParams {
  connectionId: string;
  database: string;
  collection: string;
}

export interface DiffPaneParams {
  initialLeft?: {
    connectionId: string;
    database: string | null;
    schema: string | null;
    table: string;
  };
  initialRight?: {
    connectionId: string;
    database: string | null;
    schema: string | null;
    table: string;
  };
}

interface AppStoreState {
  connections: ConnectionSummary[];
  loadingConnections: boolean;
  activeConnectionId: string | null;
  serverInfoMap: Record<string, ServerInfo>;
  themeMode: ThemeMode;
  language: "zh-CN" | "en-US";
  privacyMaskEnabled: boolean;
  inspectorOpen: boolean;
  inspectorSelection: InspectorSelection | null;
  connectionModalOpen: boolean;
  editingConnection: ConnectionSummary | null;
  connectionModalInitialUri: string | null;
  toasts: ToastItem[];
  dockApi: DockviewApi | null;
  explorerRefreshTick: number;
  maskToggleTick: number;
  mcpStatus: McpServerStatus | null;
  mcpInboxRefreshTick: number;
  commandPaletteOpen: boolean;
  mountedFiles: MountedFileInfo[];
  tableDesignerTarget: { connectionId: string; database: string | null; schema: string | null } | null;

  setDockApi: (api: DockviewApi | null) => void;
  setCommandPaletteOpen: (open: boolean) => void;
  openTableDesigner: (target: { connectionId: string; database: string | null; schema: string | null }) => void;
  closeTableDesigner: () => void;
  loadMountedFiles: () => Promise<void>;
  mountLocalFileByDialog: () => Promise<void>;
  mountLocalFileByPath: (filePath: string) => Promise<void>;
  unmountLocalFile: (tableName: string) => Promise<void>;
  loadConnections: () => Promise<void>;
  loadMcpStatus: () => Promise<void>;
  startMcp: () => Promise<void>;
  stopMcp: () => Promise<void>;
  rotateMcpToken: () => Promise<void>;
  bumpMcpInboxRefresh: () => void;
  selectConnection: (id: string | null) => void;
  connectTo: (id: string) => Promise<void>;
  disconnectFrom: (id: string) => Promise<void>;
  deleteConnection: (id: string) => Promise<void>;
  openConnectionModal: (editing?: ConnectionSummary | null, initialUri?: string | null) => void;
  closeConnectionModal: () => void;
  setThemeMode: (mode: ThemeMode) => void;
  cycleThemeMode: () => void;
  toggleLanguage: () => void;
  togglePrivacyMask: () => Promise<void>;
  setInspectorOpen: (open: boolean) => void;
  setInspectorSelection: (sel: InspectorSelection | null) => void;
  pushToast: (kind: ToastItem["kind"], message: string) => void;
  dismissToast: (id: string) => void;
  bumpExplorerRefresh: () => void;

  openTablePane: (params: TablePaneParams, splitRight?: boolean) => void;
  openQueryPane: (params?: Partial<QueryPaneParams>, splitRight?: boolean) => void;
  openRedisPane: (params: RedisPaneParams, splitRight?: boolean) => void;
  openMongoPane: (params: MongoPaneParams, splitRight?: boolean) => void;
  openMcpCenterPane: () => void;
  openTimeCapsulePane: () => void;
  openDiffPane: (params?: DiffPaneParams) => void;
  openForeignKeyTarget: (
    connectionId: string,
    database: string | null,
    fk: ForeignKeyRef,
    value: DbValue,
  ) => void;
}

function readStoredTheme(): ThemeMode {
  try {
    const raw = localStorage.getItem("panedb-color-scheme");
    if (raw === "light") return "light";
    if (raw === "dark") return "dark";
  } catch {
    // ignore storage access issues
  }
  return "system";
}

function applyThemeToMeta(mode: ThemeMode) {
  const metaContent = mode === "system" ? "light dark" : mode;
  const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
  if (meta) {
    meta.content = metaContent;
  }
  try {
    if (mode === "system") {
      localStorage.removeItem("panedb-color-scheme");
    } else {
      localStorage.setItem("panedb-color-scheme", mode);
    }
  } catch {
    // ignore
  }
}

let paneSeq = 1;

export const useAppStore = create<AppStoreState>((set, get) => ({
  connections: [],
  loadingConnections: false,
  activeConnectionId: null,
  serverInfoMap: {},
  themeMode: readStoredTheme(),
  language: (i18n.language === "en-US" ? "en-US" : "zh-CN"),
  privacyMaskEnabled: false,
  inspectorOpen: true,
  inspectorSelection: null,
  connectionModalOpen: false,
  editingConnection: null,
  connectionModalInitialUri: null,
  toasts: [],
  dockApi: null,
  explorerRefreshTick: 0,
  maskToggleTick: 0,
  mcpStatus: null,
  mcpInboxRefreshTick: 0,
  commandPaletteOpen: false,
  mountedFiles: [],
  tableDesignerTarget: null,

  setDockApi: (dockApi) => set({ dockApi }),
  setCommandPaletteOpen: (commandPaletteOpen) => set({ commandPaletteOpen }),
  openTableDesigner: (tableDesignerTarget) => set({ tableDesignerTarget }),
  closeTableDesigner: () => set({ tableDesignerTarget: null }),

  loadMountedFiles: async () => {
    if (!isTauriRuntime()) return;
    try {
      const mountedFiles = await api.listMountedLocalFiles();
      set({ mountedFiles });
    } catch {
      // ignore
    }
  },

  mountLocalFileByDialog: async () => {
    if (!isTauriRuntime()) return;
    const picked = await api.pickOpenFile("Mount Local File (CSV / JSON / Parquet)", [
      "csv",
      "tsv",
      "json",
      "ndjson",
      "jsonl",
      "parquet",
    ]);
    if (picked) {
      await get().mountLocalFileByPath(picked);
    }
  },

  mountLocalFileByPath: async (filePath: string) => {
    try {
      const info = await api.mountLocalFile(filePath);
      await get().loadMountedFiles();
      get().pushToast("success", `Mounted ${info.tableName} (${info.format})`);
      get().openTablePane({
        connectionId: "__local_files__",
        database: "local",
        schema: null,
        table: info.tableName,
      });
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  unmountLocalFile: async (tableName: string) => {
    try {
      await api.unmountLocalFile(tableName);
      await get().loadMountedFiles();
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  loadMcpStatus: async () => {
    if (!isTauriRuntime()) return;
    try {
      const mcpStatus = await api.getMcpStatus();
      set({ mcpStatus });
    } catch {
      // ignore
    }
  },

  startMcp: async () => {
    try {
      const mcpStatus = await api.startMcpServer();
      set({ mcpStatus });
      get().pushToast("success", `MCP Server listening on ${mcpStatus.endpointUrl}`);
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  stopMcp: async () => {
    try {
      const mcpStatus = await api.stopMcpServer();
      set({ mcpStatus });
      get().pushToast("info", "MCP Server stopped");
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  rotateMcpToken: async () => {
    try {
      const mcpStatus = await api.rotateMcpToken();
      set({ mcpStatus });
      get().pushToast("success", "MCP Bearer token rotated");
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  bumpMcpInboxRefresh: () =>
    set((s) => ({ mcpInboxRefreshTick: s.mcpInboxRefreshTick + 1 })),

  loadConnections: async () => {
    if (!isTauriRuntime()) return;
    set({ loadingConnections: true });
    try {
      const list = await api.listConnections();
      const maskState = await api.getPrivacyMaskState();
      set((s) => ({
        connections: list,
        privacyMaskEnabled: maskState.enabled,
        activeConnectionId:
          s.activeConnectionId && list.some((c) => c.id === s.activeConnectionId)
            ? s.activeConnectionId
            : (list.find((c) => c.connected)?.id ?? list[0]?.id ?? null),
      }));
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    } finally {
      set({ loadingConnections: false });
    }
  },

  selectConnection: (id) => set({ activeConnectionId: id }),

  connectTo: async (id) => {
    try {
      const info = await api.connectDatabase(id);
      set((s) => ({
        activeConnectionId: id,
        serverInfoMap: { ...s.serverInfoMap, [id]: info },
        connections: s.connections.map((c) =>
          c.id === id ? { ...c, connected: true } : c,
        ),
        explorerRefreshTick: s.explorerRefreshTick + 1,
      }));
      get().pushToast("success", `${info.version.split("\n")[0]} (${info.latencyMs} ms)`);
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  disconnectFrom: async (id) => {
    try {
      await api.disconnectDatabase(id);
      set((s) => {
        const nextInfo = { ...s.serverInfoMap };
        delete nextInfo[id];
        return {
          serverInfoMap: nextInfo,
          connections: s.connections.map((c) =>
            c.id === id ? { ...c, connected: false } : c,
          ),
        };
      });
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  deleteConnection: async (id) => {
    try {
      await api.deleteConnection(id);
      await get().loadConnections();
    } catch (err) {
      get().pushToast("error", extractErrorMessage(err));
    }
  },

  openConnectionModal: (editing = null, initialUri = null) =>
    set({
      connectionModalOpen: true,
      editingConnection: editing,
      connectionModalInitialUri: initialUri,
    }),

  closeConnectionModal: () =>
    set({
      connectionModalOpen: false,
      editingConnection: null,
      connectionModalInitialUri: null,
    }),

  setThemeMode: (mode) => {
    applyThemeToMeta(mode);
    set({ themeMode: mode });
  },

  cycleThemeMode: () => {
    const cur = get().themeMode;
    const next: ThemeMode =
      cur === "system" ? "dark" : cur === "dark" ? "light" : "system";
    get().setThemeMode(next);
  },

  toggleLanguage: () => {
    const next = get().language === "zh-CN" ? "en-US" : "zh-CN";
    void i18n.changeLanguage(next);
    try {
      localStorage.setItem("panedb-lang", next);
    } catch {
      // ignore
    }
    set({ language: next });
  },

  togglePrivacyMask: async () => {
    const next = !get().privacyMaskEnabled;
    if (isTauriRuntime()) {
      await api.setPrivacyMaskEnabled(next);
    }
    set((s) => ({
      privacyMaskEnabled: next,
      maskToggleTick: s.maskToggleTick + 1,
    }));
  },

  setInspectorOpen: (inspectorOpen) => set({ inspectorOpen }),

  setInspectorSelection: (inspectorSelection) =>
    set({ inspectorSelection, inspectorOpen: inspectorSelection ? true : get().inspectorOpen }),

  pushToast: (kind, message) => {
    const id = `t_${Date.now()}_${Math.random().toString(36).slice(2, 6)}`;
    set((s) => ({ toasts: [...s.toasts.slice(-4), { id, kind, message }] }));
    window.setTimeout(() => {
      get().dismissToast(id);
    }, 4200);
  },

  dismissToast: (id) =>
    set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),

  bumpExplorerRefresh: () =>
    set((s) => ({ explorerRefreshTick: s.explorerRefreshTick + 1 })),

  openTablePane: (params, splitRight = false) => {
    const dock = get().dockApi;
    if (!dock) return;
    const hasFilter = Boolean(params.initialFilters?.length);
    const baseId = `table:${params.connectionId}:${params.database ?? ""}:${params.schema ?? ""}:${params.table}`;
    const panelId = hasFilter || splitRight ? `${baseId}#${paneSeq++}` : baseId;

    const existing = dock.getPanel(panelId);
    if (existing) {
      existing.api.setActive();
      return;
    }

    const activePanel = dock.activePanel;
    const position =
      splitRight && activePanel
        ? { referencePanel: activePanel.id, direction: "right" as const }
        : undefined;

    dock.addPanel({
      id: panelId,
      component: "table",
      title: params.table,
      params,
      position,
    });
  },

  openQueryPane: (partial, splitRight = false) => {
    const dock = get().dockApi;
    if (!dock) return;
    const connId =
      partial?.connectionId ??
      get().activeConnectionId ??
      get().connections.find((c) => c.connected)?.id;
    if (!connId) {
      get().pushToast("warning", i18n.t("explorer.noConnection"));
      return;
    }
    const conn = get().connections.find((c) => c.id === connId);
    const id = `query:${paneSeq++}`;
    const activePanel = dock.activePanel;
    const position =
      splitRight && activePanel
        ? { referencePanel: activePanel.id, direction: "right" as const }
        : undefined;

    dock.addPanel({
      id,
      component: "query",
      title: `SQL · ${conn?.name ?? "Query"}`,
      params: {
        connectionId: connId,
        database: partial?.database ?? conn?.database ?? null,
        initialSql: partial?.initialSql,
      } satisfies QueryPaneParams,
      position,
    });
  },

  openRedisPane: (params, splitRight = false) => {
    const dock = get().dockApi;
    if (!dock) return;
    const panelId = splitRight
      ? `redis:${params.connectionId}:${params.db}#${paneSeq++}`
      : `redis:${params.connectionId}:${params.db}`;
    const existing = dock.getPanel(panelId);
    if (existing) {
      existing.api.setActive();
      return;
    }
    const activePanel = dock.activePanel;
    const position =
      splitRight && activePanel
        ? { referencePanel: activePanel.id, direction: "right" as const }
        : undefined;
    dock.addPanel({
      id: panelId,
      component: "redis",
      title: `Redis DB ${params.db}`,
      params,
      position,
    });
  },

  openMongoPane: (params, splitRight = false) => {
    const dock = get().dockApi;
    if (!dock) return;
    const panelId = splitRight
      ? `mongo:${params.connectionId}:${params.database}:${params.collection}#${paneSeq++}`
      : `mongo:${params.connectionId}:${params.database}:${params.collection}`;
    const existing = dock.getPanel(panelId);
    if (existing) {
      existing.api.setActive();
      return;
    }
    const activePanel = dock.activePanel;
    const position =
      splitRight && activePanel
        ? { referencePanel: activePanel.id, direction: "right" as const }
        : undefined;
    dock.addPanel({
      id: panelId,
      component: "mongo",
      title: `${params.collection}`,
      params,
      position,
    });
  },

  openMcpCenterPane: () => {
    const dock = get().dockApi;
    if (!dock) return;
    const existing = dock.getPanel("mcp-center");
    if (existing) {
      existing.api.setActive();
      return;
    }
    dock.addPanel({
      id: "mcp-center",
      component: "mcp",
      title: i18n.t("mcp.title"),
      params: {},
    });
  },

  openTimeCapsulePane: () => {
    const dock = get().dockApi;
    if (!dock) return;
    const existing = dock.getPanel("time-capsule");
    if (existing) {
      existing.api.setActive();
      return;
    }
    dock.addPanel({
      id: "time-capsule",
      component: "capsule",
      title: i18n.t("capsule.title"),
      params: {},
    });
  },

  openDiffPane: (params = {}) => {
    const dock = get().dockApi;
    if (!dock) return;
    const id = `diff:${paneSeq++}`;
    const title = params.initialLeft
      ? `${i18n.t("m4.diffTitle")} · ${params.initialLeft.table}`
      : i18n.t("m4.diffTitle");
    dock.addPanel({
      id,
      component: "diff",
      title,
      params,
    });
  },

  openForeignKeyTarget: (connectionId, database, fk, value) => {
    if (value.t === "null") return;
    const rawVal =
      value.t === "int" || value.t === "u_int" || value.t === "decimal" || value.t === "text" || value.t === "uuid"
        ? value.v
        : value.t === "float" || value.t === "bool"
          ? String(value.v)
          : "";
    get().openTablePane(
      {
        connectionId,
        database,
        schema: fk.targetSchema,
        table: fk.targetTable,
        initialFilters: [
          {
            column: fk.targetColumn,
            operator: "eq",
            value: rawVal,
          },
        ],
      },
      true,
    );
  },
}));
