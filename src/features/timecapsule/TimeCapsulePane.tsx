import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, FileCode2, History, RefreshCw, Trash2 } from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import { api, extractErrorMessage } from "../../lib/ipc";
import { copyTextToClipboard } from "../../lib/copyAs";
import type { TimeCapsuleSnapshot } from "../../types/panedb";

export function TimeCapsulePane() {
  const { t } = useTranslation();
  const { openQueryPane, pushToast } = useAppStore();

  const [snapshots, setSnapshots] = useState<TimeCapsuleSnapshot[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      const list = await api.listTimeCapsules(null, 100);
      setSnapshots(list);
      setSelectedId((prev) =>
        prev && list.some((s) => s.id === prev) ? prev : (list[0]?.id ?? null),
      );
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  }, [pushToast]);

  useEffect(() => {
    void load();
  }, [load]);

  const selected = snapshots.find((s) => s.id === selectedId) ?? null;

  const handleDelete = async (id: string) => {
    await api.deleteTimeCapsule(id);
    await load();
  };

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--bg-surface)]">
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3">
        <div className="flex items-center gap-2">
          <History className="h-4 w-4 text-[var(--accent)]" />
          <span className="text-[13px] font-semibold">{t("capsule.title")}</span>
        </div>
        <button
          type="button"
          onClick={() => void load()}
          className="inline-flex h-6 w-6 items-center justify-center rounded hover:bg-[var(--bg-hover)]"
        >
          <RefreshCw className="h-3.5 w-3.5" />
        </button>
      </div>

      {snapshots.length === 0 ? (
        <div className="flex flex-1 flex-col items-center justify-center p-8 text-center">
          <p className="m-0 text-[13px] font-medium text-[var(--ink-secondary)]">
            {t("capsule.empty")}
          </p>
          <p className="mt-1.5 max-w-[420px] text-[12px] text-[var(--ink-muted)]">
            {t("capsule.emptyHint")}
          </p>
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          <div className="w-[290px] shrink-0 space-y-1 overflow-y-auto border-r border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-2">
            {snapshots.map((snap) => (
              <div
                key={snap.id}
                onClick={() => setSelectedId(snap.id)}
                className={`group cursor-pointer rounded-lg border p-2.5 ${
                  snap.id === selectedId
                    ? "border-[var(--accent)] bg-[var(--bg-surface)]"
                    : "border-[var(--border-subtle)] bg-[var(--bg-surface)]/70 hover:border-[var(--border-strong)]"
                }`}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate-single font-mono-tabular text-[12px] font-semibold">
                    {snap.schemaName ? `${snap.schemaName}.${snap.tableName}` : snap.tableName}
                  </span>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      void handleDelete(snap.id);
                    }}
                    className="hidden h-5 w-5 items-center justify-center rounded text-[var(--ink-muted)] hover:bg-[var(--danger-bg)] hover:text-[var(--danger)] group-hover:inline-flex"
                  >
                    <Trash2 className="h-3 w-3" />
                  </button>
                </div>
                <div className="font-mono-tabular mt-1 flex items-center justify-between text-[10px] text-[var(--ink-muted)]">
                  <span>{t("capsule.rowsCaptured", { count: snap.rowCount })}</span>
                  <span>{snap.source}</span>
                </div>
                <div className="font-mono-tabular mt-0.5 text-[10px] text-[var(--ink-muted)]">
                  {new Date(snap.createdAt).toLocaleString()}
                </div>
              </div>
            ))}
          </div>

          {selected && (
            <div className="flex min-w-0 flex-1 flex-col overflow-hidden p-4">
              <div className="mb-3 flex flex-wrap items-center justify-between gap-2">
                <div>
                  <h2 className="font-mono-tabular m-0 text-[14px] font-semibold">
                    {selected.schemaName
                      ? `${selected.schemaName}.${selected.tableName}`
                      : selected.tableName}
                  </h2>
                  <div className="font-mono-tabular mt-0.5 text-[11px] text-[var(--ink-muted)]">
                    {selected.id} · {selected.source} · {new Date(selected.createdAt).toLocaleString()}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => {
                      void copyTextToClipboard(selected.reverseSql.join("\n"));
                      pushToast("success", t("grid.copied"));
                    }}
                    className="inline-flex h-7 items-center gap-1 rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 text-[11px] font-medium hover:bg-[var(--bg-hover)]"
                  >
                    <Copy className="h-3 w-3" />
                    {t("capsule.copyReverseSql")}
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      openQueryPane({
                        connectionId: selected.connectionId,
                        database: selected.database,
                        initialSql: `-- Time Capsule Rollback (${selected.id})\nBEGIN;\n${selected.reverseSql.join("\n")}\n-- Review before COMMIT;\n`,
                      })
                    }
                    className="inline-flex h-7 items-center gap-1 rounded bg-[var(--accent)] px-3 text-[11px] font-medium text-[var(--accent-ink)] hover:opacity-90"
                  >
                    <FileCode2 className="h-3 w-3" />
                    {t("capsule.openRollbackSql")}
                  </button>
                </div>
              </div>

              <pre className="selectable font-mono-tabular m-0 flex-1 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px] leading-relaxed">
                {selected.reverseSql.join("\n")}
              </pre>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
