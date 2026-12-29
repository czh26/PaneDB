import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Eye, Loader2, Play, Plus, Trash2, X } from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import { api, extractErrorMessage } from "../../lib/ipc";
import type { ColumnDesignSpec } from "../../types/panedb";

function emptyColumn(): ColumnDesignSpec {
  return {
    name: "",
    dataType: "VARCHAR(255)",
    nullable: true,
    isPrimaryKey: false,
    isAutoIncrement: false,
    defaultValue: null,
    comment: null,
  };
}

export function TableDesignerModal() {
  const { t } = useTranslation();
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);

  const { tableDesignerTarget, closeTableDesigner, bumpExplorerRefresh, pushToast } = useAppStore();

  const [tableName, setTableName] = useState("");
  const [schema, setSchema] = useState("");
  const [columns, setColumns] = useState<ColumnDesignSpec[]>([
    {
      name: "id",
      dataType: "BIGINT",
      nullable: false,
      isPrimaryKey: true,
      isAutoIncrement: true,
      defaultValue: null,
      comment: null,
    },
    {
      name: "created_at",
      dataType: "TIMESTAMP",
      nullable: false,
      isPrimaryKey: false,
      isAutoIncrement: false,
      defaultValue: "CURRENT_TIMESTAMP",
      comment: null,
    },
  ]);
  const [previewSql, setPreviewSql] = useState<string[] | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (tableDesignerTarget) {
      setTableName("");
      setSchema(tableDesignerTarget.schema ?? "");
      setPreviewSql(null);
      if (!dialog.open) dialog.showModal();
    } else if (dialog.open) {
      dialog.close();
    }
  }, [tableDesignerTarget]);

  const close = () => {
    if (dialogRef.current) dialogRef.current.returnValue = "";
    closeTableDesigner();
  };

  const updateCol = (idx: number, patch: Partial<ColumnDesignSpec>) => {
    setColumns((prev) => prev.map((c, i) => (i === idx ? { ...c, ...patch } : c)));
    setPreviewSql(null);
  };

  const handlePreview = async () => {
    if (!tableDesignerTarget) return;
    try {
      const stmts = await api.previewCreateTableDdl(tableDesignerTarget.connectionId, {
        database: tableDesignerTarget.database,
        schema: schema.trim() || null,
        tableName: tableName.trim(),
        columns,
      });
      setPreviewSql(stmts);
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleExecute = async () => {
    if (!tableDesignerTarget) return;
    setBusy(true);
    try {
      const stmts =
        previewSql ??
        (await api.previewCreateTableDdl(tableDesignerTarget.connectionId, {
          database: tableDesignerTarget.database,
          schema: schema.trim() || null,
          tableName: tableName.trim(),
          columns,
        }));
      await api.executeDdlStatements(
        tableDesignerTarget.connectionId,
        tableDesignerTarget.database,
        stmts,
      );
      pushToast("success", `Created table "${tableName.trim()}"`);
      bumpExplorerRefresh();
      close();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <dialog
      ref={dialogRef}
      className="panedb-dialog w-[740px]"
      aria-labelledby={titleId}
      onClose={close}
      {...({ closedby: "closerequest" } as Record<string, string>)}
    >
      <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-5 py-3">
        <h1 id={titleId} className="m-0 text-[15px] font-semibold">
          {t("m3.tableDesigner")}
        </h1>
        <button
          type="button"
          onClick={close}
          className="inline-flex h-7 w-7 items-center justify-center rounded hover:bg-[var(--bg-hover)]"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <div className="flex-1 space-y-4 overflow-y-auto p-5">
        <div className="grid grid-cols-[180px_1fr] gap-3">
          <label className="block">
            <span className="mb-1 block text-[11px] text-[var(--ink-secondary)]">Schema</span>
            <input
              type="text"
              value={schema}
              onChange={(e) => setSchema(e.target.value)}
              placeholder="public / dbo"
              className="font-mono-tabular h-8 w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[12px]"
            />
          </label>
          <label className="block">
            <span className="mb-1 block text-[11px] text-[var(--ink-secondary)]">Table Name</span>
            <input
              type="text"
              autoFocus
              value={tableName}
              onChange={(e) => setTableName(e.target.value)}
              placeholder="orders"
              className="font-mono-tabular h-8 w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[12px]"
            />
          </label>
        </div>

        <div className="space-y-1.5">
          <div className="flex items-center justify-between">
            <span className="text-[12px] font-semibold">Columns</span>
            <button
              type="button"
              onClick={() => setColumns((c) => [...c, emptyColumn()])}
              className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[11px] hover:bg-[var(--bg-hover)]"
            >
              <Plus className="h-3 w-3 text-[var(--accent)]" />
              {t("m3.addColumn")}
            </button>
          </div>

          <div className="overflow-x-auto rounded-lg border border-[var(--border-subtle)]">
            <table className="w-full border-collapse text-left text-[12px]">
              <thead className="bg-[var(--bg-elevated)] text-[11px] text-[var(--ink-secondary)]">
                <tr>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1.5">Name</th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1.5">Type</th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1.5 text-center">PK</th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1.5 text-center">Auto</th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1.5 text-center">Null</th>
                  <th className="border-b border-[var(--border-subtle)] px-2 py-1.5">Default</th>
                  <th className="w-8 border-b border-[var(--border-subtle)]" />
                </tr>
              </thead>
              <tbody>
                {columns.map((col, idx) => (
                  <tr key={idx} className="border-b border-[var(--border-subtle)] last:border-b-0">
                    <td className="p-1">
                      <input
                        type="text"
                        value={col.name}
                        onChange={(e) => updateCol(idx, { name: e.target.value })}
                        className="font-mono-tabular h-7 w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                      />
                    </td>
                    <td className="p-1">
                      <input
                        type="text"
                        value={col.dataType}
                        onChange={(e) => updateCol(idx, { dataType: e.target.value })}
                        className="font-mono-tabular h-7 w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                      />
                    </td>
                    <td className="text-center">
                      <input
                        type="checkbox"
                        checked={col.isPrimaryKey}
                        onChange={(e) =>
                          updateCol(idx, {
                            isPrimaryKey: e.target.checked,
                            nullable: e.target.checked ? false : col.nullable,
                          })
                        }
                      />
                    </td>
                    <td className="text-center">
                      <input
                        type="checkbox"
                        checked={col.isAutoIncrement}
                        onChange={(e) => updateCol(idx, { isAutoIncrement: e.target.checked })}
                      />
                    </td>
                    <td className="text-center">
                      <input
                        type="checkbox"
                        checked={col.nullable}
                        onChange={(e) => updateCol(idx, { nullable: e.target.checked })}
                      />
                    </td>
                    <td className="p-1">
                      <input
                        type="text"
                        value={col.defaultValue ?? ""}
                        onChange={(e) =>
                          updateCol(idx, { defaultValue: e.target.value || null })
                        }
                        className="font-mono-tabular h-7 w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                      />
                    </td>
                    <td className="text-center">
                      <button
                        type="button"
                        onClick={() => setColumns((prev) => prev.filter((_, i) => i !== idx))}
                        className="text-[var(--ink-muted)] hover:text-[var(--danger)]"
                      >
                        <Trash2 className="h-3.5 w-3.5" />
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>

        {previewSql && (
          <pre className="selectable font-mono-tabular m-0 overflow-x-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px]">
            {previewSql.join("\n")}
          </pre>
        )}
      </div>

      <div className="flex items-center justify-between border-t border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-5 py-3">
        <button
          type="button"
          onClick={() => void handlePreview()}
          className="inline-flex h-8 items-center gap-1.5 rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 text-[12px] font-medium hover:bg-[var(--bg-hover)]"
        >
          <Eye className="h-3.5 w-3.5 text-[var(--accent)]" />
          {t("m3.previewDdl")}
        </button>
        <div className="flex items-center gap-2">
          <button
            type="button"
            onClick={close}
            className="h-8 rounded px-3 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
          >
            {t("connections.cancel")}
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => void handleExecute()}
            className="inline-flex h-8 items-center gap-1.5 rounded bg-[var(--accent)] px-4 text-[12px] font-medium text-[var(--accent-ink)] disabled:opacity-60"
          >
            {busy ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Play className="h-3.5 w-3.5" />}
            {t("m3.executeDdl")}
          </button>
        </div>
      </div>
    </dialog>
  );
}
