import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  ChevronRight,
  Columns2,
  Database,
  Edit3,
  Eye,
  FileCode2,
  FileSpreadsheet,
  Folder,
  FunctionSquare,
  Layers,
  Loader2,
  Lock,
  Plug,
  PlugZap,
  Plus,
  RefreshCw,
  Search,
  Table2,
  Trash2,
  X,
} from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import { envColorForTag, type ConnectionSummary, type TreeNode } from "../../types/panedb";
import { api, extractErrorMessage } from "../../lib/ipc";

function dbShortTag(kind: ConnectionSummary["kind"]): string {
  switch (kind) {
    case "postgre_sql":
      return "PG";
    case "my_sql":
      return "MY";
    case "sql_server":
      return "MS";
    case "redis":
      return "RD";
    case "mongo_db":
      return "MG";
    case "local_file":
      return "FS";
  }
}

export function Sidebar() {
  const { t } = useTranslation();
  const {
    connections,
    activeConnectionId,
    selectConnection,
    connectTo,
    disconnectFrom,
    deleteConnection,
    openConnectionModal,
    openTablePane,
    openQueryPane,
    openRedisPane,
    openMongoPane,
    openTableDesigner,
    mountedFiles,
    mountLocalFileByDialog,
    unmountLocalFile,
    explorerRefreshTick,
    bumpExplorerRefresh,
    pushToast,
  } = useAppStore();

  const [connectingId, setConnectingId] = useState<string | null>(null);
  const [search, setSearch] = useState("");
  const [rootNodes, setRootNodes] = useState<TreeNode[]>([]);
  const [childrenMap, setChildrenMap] = useState<Record<string, TreeNode[]>>({});
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [loadingNode, setLoadingNode] = useState<Record<string, boolean>>({});

  const activeConn = connections.find((c) => c.id === activeConnectionId) ?? null;

  useEffect(() => {
    setRootNodes([]);
    setChildrenMap({});
    setExpanded({});
    if (!activeConn || !activeConn.connected) return;

    let cancelled = false;
    setLoadingNode({ __root__: true });
    api
      .listTreeNodes(activeConn.id, [])
      .then((nodes) => {
        if (!cancelled) setRootNodes(nodes);
      })
      .catch((err) => {
        if (!cancelled) pushToast("error", extractErrorMessage(err));
      })
      .finally(() => {
        if (!cancelled) setLoadingNode((s) => ({ ...s, __root__: false }));
      });
    return () => {
      cancelled = true;
    };
  }, [activeConn?.id, activeConn?.connected, explorerRefreshTick, pushToast]);

  const handleConnectToggle = async (conn: ConnectionSummary) => {
    if (conn.connected) {
      await disconnectFrom(conn.id);
      return;
    }
    setConnectingId(conn.id);
    try {
      await connectTo(conn.id);
    } finally {
      setConnectingId(null);
    }
  };

  const handleDelete = async (conn: ConnectionSummary) => {
    if (window.confirm(t("connections.deleteConfirm", { name: conn.name }))) {
      await deleteConnection(conn.id);
    }
  };

  const toggleNode = async (node: TreeNode) => {
    if (!activeConn) return;
    if (!node.hasChildren) {
      openNodeInWorkbench(node, false);
      return;
    }

    const willExpand = !expanded[node.id];
    setExpanded((s) => ({ ...s, [node.id]: willExpand }));

    if (willExpand && !childrenMap[node.id]) {
      setLoadingNode((s) => ({ ...s, [node.id]: true }));
      try {
        const nodes = await api.listTreeNodes(activeConn.id, node.path);
        setChildrenMap((s) => ({ ...s, [node.id]: nodes }));
      } catch (err) {
        pushToast("error", extractErrorMessage(err));
      } finally {
        setLoadingNode((s) => ({ ...s, [node.id]: false }));
      }
    }
  };

  const openNodeInWorkbench = (node: TreeNode, splitRight: boolean) => {
    if (!activeConn) return;
    if (activeConn.kind === "redis" && node.kind === "database") {
      const dbIdx = Number(node.path[0] ?? "0") || 0;
      openRedisPane({ connectionId: activeConn.id, db: dbIdx }, splitRight);
      return;
    }
    if (
      activeConn.kind === "mongo_db" &&
      (node.kind === "collection" || node.kind === "view")
    ) {
      const database = node.path[0] ?? activeConn.database ?? "admin";
      openMongoPane(
        { connectionId: activeConn.id, database, collection: node.label },
        splitRight,
      );
      return;
    }
    if (node.kind === "table" || node.kind === "view" || node.kind === "materialized_view") {
      // PG & SQL Server path: [db, schema, "tables", table] ; MySQL path: [db, "tables", table]
      const database = node.path[0] ?? activeConn.database;
      const hasSchemaLevel =
        activeConn.kind === "postgre_sql" || activeConn.kind === "sql_server";
      const defaultSchema = activeConn.kind === "sql_server" ? "dbo" : "public";
      const schema = hasSchemaLevel ? (node.path[1] ?? defaultSchema) : database;
      openTablePane(
        {
          connectionId: activeConn.id,
          database,
          schema,
          table: node.label,
        },
        splitRight,
      );
    }
  };

  const filteredTree = useMemo(() => {
    const q = search.trim().toLowerCase();
    if (!q) return rootNodes;
    const matchesNode = (node: TreeNode): boolean => {
      if (node.label.toLowerCase().includes(q)) return true;
      const kids = childrenMap[node.id];
      return kids ? kids.some(matchesNode) : false;
    };
    return rootNodes.filter(matchesNode);
  }, [rootNodes, childrenMap, search]);

  const renderNode = (node: TreeNode, depth: number) => {
    const isExp = Boolean(expanded[node.id]);
    const isLoading = Boolean(loadingNode[node.id]);
    const kids = childrenMap[node.id] ?? [];
    const q = search.trim().toLowerCase();
    const visibleKids = q
      ? kids.filter(
          (k) =>
            k.label.toLowerCase().includes(q) ||
            (childrenMap[k.id]?.some((c) => c.label.toLowerCase().includes(q)) ?? false),
        )
      : kids;

    const isOpenableTable =
      node.kind === "table" ||
      node.kind === "view" ||
      node.kind === "materialized_view" ||
      node.kind === "collection" ||
      (activeConn?.kind === "redis" && node.kind === "database");

    return (
      <div key={node.id}>
        <div
          className="group flex h-[27px] cursor-pointer items-center gap-1 rounded pr-1.5 text-[12px] text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
          style={{ paddingLeft: `${8 + depth * 14}px` }}
          onClick={() => void toggleNode(node)}
        >
          <span className="flex h-4 w-4 shrink-0 items-center justify-center text-[var(--ink-muted)]">
            {node.hasChildren ? (
              isLoading ? (
                <Loader2 className="h-3 w-3 animate-spin" />
              ) : isExp ? (
                <ChevronDown className="h-3.5 w-3.5" />
              ) : (
                <ChevronRight className="h-3.5 w-3.5" />
              )
            ) : null}
          </span>
          <NodeIcon kind={node.kind} />
          <span className="truncate-single flex-1">{node.label}</span>
          {node.meta && (
            <span className="font-mono-tabular shrink-0 text-[10px] text-[var(--ink-muted)] group-hover:hidden">
              {node.meta}
            </span>
          )}
          {isOpenableTable && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                openNodeInWorkbench(node, true);
              }}
              className="hidden h-5 w-5 shrink-0 items-center justify-center rounded text-[var(--ink-secondary)] hover:bg-[var(--bg-active)] hover:text-[var(--accent)] group-hover:inline-flex"
              title={t("explorer.openSplit")}
            >
              <Columns2 className="h-3 w-3" />
            </button>
          )}
          {node.kind === "database" &&
            activeConn &&
            activeConn.kind !== "redis" &&
            activeConn.kind !== "mongo_db" && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                openQueryPane({ connectionId: activeConn.id, database: node.label });
              }}
              className="hidden h-5 w-5 shrink-0 items-center justify-center rounded text-[var(--ink-secondary)] hover:bg-[var(--bg-active)] hover:text-[var(--accent)] group-hover:inline-flex"
              title={t("app.newQuery")}
            >
              <FileCode2 className="h-3 w-3" />
            </button>
          )}
        </div>
        {isExp && visibleKids.map((child) => renderNode(child, depth + 1))}
      </div>
    );
  };

  return (
    <aside className="flex h-full w-[264px] shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-elevated)]">
      {/* Top section: Connections */}
      <div className="flex max-h-[42%] flex-col border-b border-[var(--border-subtle)]">
        <div className="flex h-8 shrink-0 items-center justify-between px-3">
          <span className="text-[11px] font-semibold tracking-wide text-[var(--ink-secondary)]">
            {t("connections.title")}
          </span>
          <button
            type="button"
            onClick={() => openConnectionModal(null)}
            className="inline-flex h-6 items-center gap-1 rounded px-1.5 text-[11px] font-medium text-[var(--accent)] hover:bg-[var(--bg-hover)]"
            title={t("connections.add")}
          >
            <Plus className="h-3.5 w-3.5" />
            <span>{t("connections.add")}</span>
          </button>
        </div>

        <div className="flex-1 space-y-0.5 overflow-y-auto px-1.5 pb-2">
          {connections.length === 0 ? (
            <div className="px-2.5 py-4 text-[12px] text-[var(--ink-muted)]">
              <p className="m-0 font-medium text-[var(--ink-secondary)]">
                {t("connections.empty")}
              </p>
              <p className="mt-1 mb-0 text-[11px]">{t("connections.emptyHint")}</p>
            </div>
          ) : (
            connections.map((conn) => {
              const selected = conn.id === activeConnectionId;
              const busy = connectingId === conn.id;
              const color = envColorForTag(conn.environment, conn.colorHex);
              return (
                <div
                  key={conn.id}
                  onClick={() => selectConnection(conn.id)}
                  onDoubleClick={() => void handleConnectToggle(conn)}
                  className={`group flex h-8 cursor-pointer items-center gap-2 rounded-md px-2 text-[12px] ${
                    selected
                      ? "bg-[var(--bg-active)] text-[var(--ink-primary)]"
                      : "text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
                  }`}
                >
                  <span
                    className={`h-2 w-2 shrink-0 rounded-full ${
                      conn.connected ? "ring-2 ring-[var(--ok)]/40" : "opacity-55"
                    }`}
                    style={{ backgroundColor: color }}
                  />
                  <span className="font-mono-tabular shrink-0 rounded bg-[var(--bg-surface)] px-1 py-px text-[10px] font-semibold text-[var(--ink-secondary)]">
                    {dbShortTag(conn.kind)}
                  </span>
                  <span className="truncate-single flex-1 font-medium">{conn.name}</span>
                  {conn.readOnly && (
                    <Lock
                      className="h-3 w-3 shrink-0 text-[var(--warn)]"
                      aria-label={t("grid.readOnlyBanner")}
                    />
                  )}
                  <div className="hidden shrink-0 items-center gap-0.5 group-hover:flex">
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        void handleConnectToggle(conn);
                      }}
                      className="inline-flex h-5 w-5 items-center justify-center rounded hover:bg-[var(--bg-surface)]"
                      title={conn.connected ? t("connections.disconnect") : t("connections.connect")}
                    >
                      {busy ? (
                        <Loader2 className="h-3 w-3 animate-spin text-[var(--accent)]" />
                      ) : conn.connected ? (
                        <PlugZap className="h-3 w-3 text-[var(--ok)]" />
                      ) : (
                        <Plug className="h-3 w-3 text-[var(--ink-secondary)]" />
                      )}
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        openConnectionModal(conn);
                      }}
                      className="inline-flex h-5 w-5 items-center justify-center rounded text-[var(--ink-secondary)] hover:bg-[var(--bg-surface)] hover:text-[var(--ink-primary)]"
                      title={t("connections.edit")}
                    >
                      <Edit3 className="h-3 w-3" />
                    </button>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        void handleDelete(conn);
                      }}
                      className="inline-flex h-5 w-5 items-center justify-center rounded text-[var(--ink-secondary)] hover:bg-[var(--danger-bg)] hover:text-[var(--danger)]"
                      title={t("connections.delete")}
                    >
                      <Trash2 className="h-3 w-3" />
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </div>

      {/* Bottom section: Object Explorer */}
      <div className="flex min-h-0 flex-1 flex-col">
        <div className="flex h-8 shrink-0 items-center justify-between px-3">
          <span className="text-[11px] font-semibold tracking-wide text-[var(--ink-secondary)]">
            {t("explorer.title")}
          </span>
          {activeConn?.connected && (
            <div className="flex items-center gap-1">
              {(activeConn.kind === "postgre_sql" ||
                activeConn.kind === "my_sql" ||
                activeConn.kind === "sql_server") &&
                !activeConn.readOnly && (
                  <button
                    type="button"
                    onClick={() =>
                      openTableDesigner({
                        connectionId: activeConn.id,
                        database: activeConn.database,
                        schema:
                          activeConn.kind === "postgre_sql"
                            ? "public"
                            : activeConn.kind === "sql_server"
                              ? "dbo"
                              : activeConn.database,
                      })
                    }
                    className="inline-flex h-6 items-center gap-0.5 rounded px-1.5 text-[11px] text-[var(--accent)] hover:bg-[var(--bg-hover)]"
                    title={t("m3.newTable")}
                  >
                    <Plus className="h-3 w-3" />
                    <span>{t("m3.newTable")}</span>
                  </button>
                )}
              <button
                type="button"
                onClick={bumpExplorerRefresh}
                className="inline-flex h-6 w-6 items-center justify-center rounded text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
                title={t("explorer.refresh")}
              >
                <RefreshCw className="h-3 w-3" />
              </button>
            </div>
          )}
        </div>

        {activeConn?.connected ? (
          <>
            <div className="px-2 pb-1.5">
              <div className="relative flex items-center">
                <Search className="pointer-events-none absolute left-2 h-3.5 w-3.5 text-[var(--ink-muted)]" />
                <input
                  type="search"
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                  placeholder={t("explorer.searchPlaceholder")}
                  className="h-7 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] pr-2 pl-7 text-[12px] text-[var(--ink-primary)] placeholder:text-[var(--ink-muted)] focus:border-[var(--accent)] focus:outline-none"
                />
              </div>
            </div>
            <div className="flex-1 overflow-y-auto px-1 pb-3">
              {loadingNode.__root__ ? (
                <div className="flex items-center gap-2 px-3 py-4 text-[12px] text-[var(--ink-muted)]">
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  <span>Loading…</span>
                </div>
              ) : (
                filteredTree.map((node) => renderNode(node, 0))
              )}
            </div>
          </>
        ) : (
          <div className="flex flex-1 flex-col items-start justify-center px-4 text-[12px] text-[var(--ink-muted)]">
            <p className="m-0">{t("explorer.noConnection")}</p>
            {activeConn && !activeConn.connected && (
              <button
                type="button"
                onClick={() => void handleConnectToggle(activeConn)}
                className="mt-2.5 inline-flex h-7 items-center gap-1.5 rounded-md bg-[var(--accent)] px-3 text-[12px] font-medium text-[var(--accent-ink)] hover:opacity-90"
              >
                <Plug className="h-3.5 w-3.5" />
                <span>
                  {t("connections.connect")} · {activeConn.name}
                </span>
              </button>
            )}
          </div>
        )}
      </div>

      {/* Local File SQL Engine (DataFusion CSV / JSON / Parquet) */}
      <div className="flex max-h-[26%] shrink-0 flex-col border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)]/60">
        <div className="flex h-8 shrink-0 items-center justify-between px-3">
          <span className="truncate-single text-[11px] font-semibold text-[var(--ink-secondary)]">
            {t("m3.localFiles")}
          </span>
          <div className="flex items-center gap-1">
            {mountedFiles.length > 0 && (
              <button
                type="button"
                onClick={() =>
                  openQueryPane({
                    connectionId: "__local_files__",
                    database: "local",
                    initialSql: `SELECT * FROM ${mountedFiles[0].tableName} LIMIT 100;`,
                  })
                }
                className="inline-flex h-5.5 items-center rounded px-1.5 text-[10px] font-medium text-[var(--accent)] hover:bg-[var(--bg-hover)]"
                title={t("m3.queryLocalFiles")}
              >
                SQL
              </button>
            )}
            <button
              type="button"
              onClick={() => void mountLocalFileByDialog()}
              className="inline-flex h-5.5 items-center gap-0.5 rounded px-1.5 text-[11px] font-medium text-[var(--accent)] hover:bg-[var(--bg-hover)]"
            >
              <Plus className="h-3 w-3" />
              {t("m3.mountFile")}
            </button>
          </div>
        </div>
        <div className="flex-1 overflow-y-auto px-1.5 pb-2">
          {mountedFiles.length === 0 ? (
            <div className="px-2 py-1.5 text-[11px] text-[var(--ink-muted)]">
              {t("m3.localFilesHint")}
            </div>
          ) : (
            mountedFiles.map((f) => (
              <div
                key={f.tableName}
                onClick={() =>
                  openTablePane({
                    connectionId: "__local_files__",
                    database: "local",
                    schema: null,
                    table: f.tableName,
                  })
                }
                className="group flex h-7 cursor-pointer items-center gap-1.5 rounded px-2 text-[12px] hover:bg-[var(--bg-hover)]"
              >
                <FileSpreadsheet className="h-3.5 w-3.5 shrink-0 text-sky-500" />
                <span className="truncate-single font-mono-tabular flex-1">{f.tableName}</span>
                <span className="font-mono-tabular text-[10px] uppercase text-[var(--ink-muted)]">
                  {f.format}
                </span>
                <button
                  type="button"
                  onClick={(e) => {
                    e.stopPropagation();
                    void unmountLocalFile(f.tableName);
                  }}
                  className="hidden h-4 w-4 items-center justify-center rounded hover:bg-[var(--danger-bg)] hover:text-[var(--danger)] group-hover:inline-flex"
                  title="Unmount"
                >
                  <X className="h-3 w-3" />
                </button>
              </div>
            ))
          )}
        </div>
      </div>
    </aside>
  );
}

function NodeIcon({ kind }: { kind: TreeNode["kind"] }) {
  const cls = "h-3.5 w-3.5 shrink-0";
  switch (kind) {
    case "database":
      return <Database className={`${cls} text-[var(--accent)]`} />;
    case "schema":
      return <Layers className={`${cls} text-[var(--warn)]`} />;
    case "folder":
      return <Folder className={`${cls} text-[var(--ink-muted)]`} />;
    case "table":
      return <Table2 className={`${cls} text-[var(--ok)]`} />;
    case "view":
    case "materialized_view":
      return <Eye className={`${cls} text-sky-500`} />;
    case "function":
    case "procedure":
      return <FunctionSquare className={`${cls} text-indigo-400`} />;
    default:
      return <Table2 className={`${cls} text-[var(--ink-muted)]`} />;
  }
}
