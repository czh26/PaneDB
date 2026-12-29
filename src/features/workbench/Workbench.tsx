import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { DockviewReact, type DockviewReadyEvent } from "dockview";
import { Bot, Columns2, FileCode2, Plus, ShieldCheck, Table2 } from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import { TablePane } from "../datagrid/TablePane";
import { QueryPane } from "../query/QueryPane";
import { RedisPane } from "../redis/RedisPane";
import { MongoPane } from "../mongodb/MongoPane";
import { McpCenterPane } from "../mcp/McpCenterPane";
import { TimeCapsulePane } from "../timecapsule/TimeCapsulePane";
import { DiffPane } from "../diff/DiffPane";

const PANEL_COMPONENTS = {
  table: TablePane,
  query: QueryPane,
  redis: RedisPane,
  mongo: MongoPane,
  mcp: McpCenterPane,
  capsule: TimeCapsulePane,
  diff: DiffPane,
};

export function Workbench() {
  const { t } = useTranslation();
  const { setDockApi, openConnectionModal, openQueryPane, openMcpCenterPane, connections } =
    useAppStore();
  const [panelCount, setPanelCount] = useState(0);

  const handleReady = (event: DockviewReadyEvent) => {
    setDockApi(event.api);
    setPanelCount(event.api.panels.length);

    event.api.onDidAddPanel(() => {
      setPanelCount(event.api.panels.length);
    });
    event.api.onDidRemovePanel(() => {
      setPanelCount(event.api.panels.length);
    });
  };

  useEffect(() => {
    return () => setDockApi(null);
  }, [setDockApi]);

  const hasConnected = connections.some((c) => c.connected);

  return (
    <main className="relative flex min-w-0 flex-1 overflow-hidden bg-[var(--bg-canvas)]">
      <DockviewReact
        className="panedb-dockview h-full w-full"
        components={PANEL_COMPONENTS}
        onReady={handleReady}
      />

      {panelCount === 0 && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-8">
          <div className="pointer-events-auto w-full max-w-[560px]">
            <h1 className="m-0 text-[22px] font-semibold tracking-tight text-[var(--ink-primary)]">
              {t("welcome.title")}
            </h1>
            <p className="mt-2 mb-6 text-[13px] leading-relaxed text-[var(--ink-secondary)]">
              {t("welcome.subtitle")}
            </p>

            <div className="grid grid-cols-3 gap-3">
              <FeatureNote
                icon={<Columns2 className="h-4 w-4 text-[var(--accent)]" />}
                title={t("welcome.tip1Title")}
                desc={t("welcome.tip1Desc")}
              />
              <FeatureNote
                icon={<Table2 className="h-4 w-4 text-[var(--ok)]" />}
                title={t("welcome.tip2Title")}
                desc={t("welcome.tip2Desc")}
              />
              <FeatureNote
                icon={<ShieldCheck className="h-4 w-4 text-[var(--warn)]" />}
                title={t("welcome.tip3Title")}
                desc={t("welcome.tip3Desc")}
              />
            </div>

            <div className="mt-6 flex items-center gap-2.5">
              <button
                type="button"
                onClick={() => openConnectionModal(null)}
                className="inline-flex h-9 items-center gap-1.5 rounded-md bg-[var(--accent)] px-4 text-[13px] font-medium text-[var(--accent-ink)] hover:opacity-90"
              >
                <Plus className="h-4 w-4" />
                {t("welcome.createConnection")}
              </button>
              {hasConnected && (
                <button
                  type="button"
                  onClick={() => openQueryPane()}
                  className="inline-flex h-9 items-center gap-1.5 rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-4 text-[13px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
                >
                  <FileCode2 className="h-4 w-4 text-[var(--accent)]" />
                  {t("app.newQuery")}
                </button>
              )}
              <button
                type="button"
                onClick={openMcpCenterPane}
                className="inline-flex h-9 items-center gap-1.5 rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-4 text-[13px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
              >
                <Bot className="h-4 w-4 text-[var(--accent)]" />
                {t("mcp.title")}
              </button>
            </div>
          </div>
        </div>
      )}
    </main>
  );
}

function FeatureNote({
  icon,
  title,
  desc,
}: {
  icon: React.ReactNode;
  title: string;
  desc: string;
}) {
  return (
    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3">
      <div className="mb-2">{icon}</div>
      <div className="text-[12px] font-semibold text-[var(--ink-primary)]">{title}</div>
      <p className="mt-1 mb-0 text-[11px] leading-relaxed text-[var(--ink-secondary)]">{desc}</p>
    </div>
  );
}
