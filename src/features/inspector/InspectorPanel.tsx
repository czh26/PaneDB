import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Copy, ExternalLink, EyeOff, KeyRound, Link2, X } from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import { formatDbValue } from "../../types/panedb";
import { copyTextToClipboard } from "../../lib/copyAs";

function toHexDump(input: string, isBase64: boolean): string {
  let bytes: Uint8Array;
  if (isBase64) {
    try {
      const bin = atob(input);
      bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0));
    } catch {
      bytes = new TextEncoder().encode(input);
    }
  } else {
    bytes = new TextEncoder().encode(input);
  }

  const lines: string[] = [];
  const maxBytes = Math.min(bytes.length, 4096);
  for (let offset = 0; offset < maxBytes; offset += 16) {
    const slice = bytes.slice(offset, offset + 16);
    const addr = offset.toString(16).padStart(6, "0");
    const hex = Array.from(slice)
      .map((b) => b.toString(16).padStart(2, "0"))
      .join(" ")
      .padEnd(47, " ");
    const ascii = Array.from(slice)
      .map((b) => (b >= 32 && b <= 126 ? String.fromCharCode(b) : "."))
      .join("");
    lines.push(`${addr}  ${hex}  ${ascii}`);
  }
  if (bytes.length > maxBytes) {
    lines.push(`… (${bytes.length - maxBytes} more bytes)`);
  }
  return lines.join("\n");
}

export function InspectorPanel() {
  const { t } = useTranslation();
  const {
    inspectorOpen,
    setInspectorOpen,
    inspectorSelection,
    privacyMaskEnabled,
    connections,
    openForeignKeyTarget,
    openRedisPane,
    pushToast,
  } = useAppStore();

  const connectedRedis = connections.find((c) => c.kind === "redis" && c.connected) ?? null;

  const [tab, setTab] = useState<"value" | "hex" | "meta">("value");

  const formattedContent = useMemo(() => {
    if (!inspectorSelection) return "";
    const { value } = inspectorSelection;
    const raw = formatDbValue(value);
    if (value.t === "json" || (value.t === "text" && (raw.startsWith("{") || raw.startsWith("[")))) {
      try {
        return JSON.stringify(JSON.parse(raw), null, 2);
      } catch {
        return raw;
      }
    }
    return raw;
  }, [inspectorSelection]);

  const hexDump = useMemo(() => {
    if (!inspectorSelection) return "";
    const { value } = inspectorSelection;
    if (value.t === "bytes") return toHexDump(value.v, true);
    return toHexDump(formatDbValue(value), false);
  }, [inspectorSelection]);

  if (!inspectorOpen) return null;

  const handleCopy = async () => {
    if (!inspectorSelection) return;
    await copyTextToClipboard(tab === "hex" ? hexDump : formattedContent);
    pushToast("success", t("grid.copied"));
  };

  return (
    <aside className="flex h-full w-[310px] shrink-0 flex-col border-l border-[var(--border-subtle)] bg-[var(--bg-elevated)]">
      <div className="flex h-8 shrink-0 items-center justify-between border-b border-[var(--border-subtle)] px-3">
        <span className="text-[11px] font-semibold tracking-wide text-[var(--ink-secondary)]">
          {t("inspector.title")}
        </span>
        <button
          type="button"
          onClick={() => setInspectorOpen(false)}
          className="inline-flex h-6 w-6 items-center justify-center rounded text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
          aria-label="Close Inspector"
        >
          <X className="h-3.5 w-3.5" />
        </button>
      </div>

      {!inspectorSelection ? (
        <div className="flex flex-1 items-center justify-center px-5 text-center text-[12px] text-[var(--ink-muted)]">
          {t("inspector.empty")}
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col">
          {/* Header summary */}
          <div className="space-y-1.5 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex min-w-0 items-center gap-1.5">
                {inspectorSelection.column.isPrimaryKey && (
                  <KeyRound className="h-3.5 w-3.5 shrink-0 text-[var(--warn)]" />
                )}
                {inspectorSelection.column.foreignKey && (
                  <Link2 className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]" />
                )}
                <span className="truncate-single font-mono-tabular text-[13px] font-semibold text-[var(--ink-primary)]">
                  {inspectorSelection.column.name}
                </span>
              </div>
              <button
                type="button"
                onClick={() => void handleCopy()}
                className="inline-flex h-6 items-center gap-1 rounded px-1.5 text-[11px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
              >
                <Copy className="h-3 w-3" />
                <span>{t("inspector.copy")}</span>
              </button>
            </div>

            <div className="flex flex-wrap items-center gap-1.5 text-[11px]">
              <span className="font-mono-tabular rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[var(--ink-secondary)]">
                {inspectorSelection.column.dataType}
              </span>
              {inspectorSelection.column.nullable && (
                <span className="rounded bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[var(--ink-muted)]">
                  NULLABLE
                </span>
              )}
              {inspectorSelection.table && (
                <span className="truncate-single text-[var(--ink-muted)]">
                  {inspectorSelection.schema
                    ? `${inspectorSelection.schema}.${inspectorSelection.table}`
                    : inspectorSelection.table}
                </span>
              )}
            </div>

            {inspectorSelection.column.foreignKey && inspectorSelection.value.t !== "null" && (
              <button
                type="button"
                onClick={() =>
                  openForeignKeyTarget(
                    inspectorSelection.connectionId,
                    inspectorSelection.database,
                    inspectorSelection.column.foreignKey!,
                    inspectorSelection.value,
                  )
                }
                className="mt-1 inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-[var(--accent)]/40 bg-[var(--bg-active)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--accent)] hover:opacity-90"
              >
                <ExternalLink className="h-3 w-3" />
                <span className="truncate-single">
                  {t("inspector.fkAction")} ({inspectorSelection.column.foreignKey.targetTable}.
                  {inspectorSelection.column.foreignKey.targetColumn})
                </span>
              </button>
            )}

            {connectedRedis && inspectorSelection.value.t !== "null" && (
              <button
                type="button"
                onClick={() =>
                  openRedisPane(
                    {
                      connectionId: connectedRedis.id,
                      db: 0,
                      initialKey: `*${formatDbValue(inspectorSelection.value)}*`,
                    },
                    true,
                  )
                }
                className="mt-1 inline-flex w-full items-center justify-center gap-1.5 rounded-md border border-[var(--border-strong)] bg-[var(--bg-canvas)] px-2.5 py-1 text-[11px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
              >
                <ExternalLink className="h-3 w-3" />
                <span className="truncate-single">
                  Redis X-Ray ({connectedRedis.name}: *{formatDbValue(inspectorSelection.value)}*)
                </span>
              </button>
            )}
          </div>

          {privacyMaskEnabled && (
            <div className="flex items-center gap-1.5 border-b border-[var(--border-subtle)] bg-[var(--warn-bg)] px-3 py-1.5 text-[11px] text-[var(--warn)]">
              <EyeOff className="h-3.5 w-3.5 shrink-0" />
              <span>{t("inspector.maskedNotice")}</span>
            </div>
          )}

          {/* Inspector mode tabs */}
          <div className="flex border-b border-[var(--border-subtle)] px-2 pt-1">
            {(["value", "hex", "meta"] as const).map((key) => (
              <button
                key={key}
                type="button"
                onClick={() => setTab(key)}
                className={`border-b-2 px-2.5 py-1 text-[11px] font-medium ${
                  tab === key
                    ? "border-[var(--accent)] text-[var(--ink-primary)]"
                    : "border-transparent text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
                }`}
              >
                {key === "value"
                  ? t("inspector.valueTab")
                  : key === "hex"
                    ? t("inspector.hexTab")
                    : t("inspector.metaTab")}
              </button>
            ))}
          </div>

          <div className="flex-1 overflow-auto p-3">
            {tab === "value" && (
              <pre className="selectable font-mono-tabular m-0 whitespace-pre-wrap break-all rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5 text-[12px] leading-relaxed text-[var(--ink-primary)]">
                {formattedContent}
              </pre>
            )}
            {tab === "hex" && (
              <pre className="selectable font-mono-tabular m-0 whitespace-pre overflow-x-auto rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5 text-[11px] leading-relaxed text-[var(--ink-secondary)]">
                {hexDump}
              </pre>
            )}
            {tab === "meta" && (
              <dl className="selectable m-0 space-y-2 text-[12px]">
                <MetaRow label="Column" value={inspectorSelection.column.name} />
                <MetaRow label="Type" value={inspectorSelection.column.dataType} />
                <MetaRow
                  label="Primary Key"
                  value={inspectorSelection.column.isPrimaryKey ? "Yes" : "No"}
                />
                <MetaRow
                  label="Nullable"
                  value={inspectorSelection.column.nullable ? "Yes" : "No"}
                />
                <MetaRow
                  label="Auto Increment"
                  value={inspectorSelection.column.isAutoIncrement ? "Yes" : "No"}
                />
                <MetaRow
                  label="Default"
                  value={inspectorSelection.column.defaultValue ?? "—"}
                />
                <MetaRow label="Comment" value={inspectorSelection.column.comment ?? "—"} />
                {inspectorSelection.column.foreignKey && (
                  <MetaRow
                    label="Foreign Key"
                    value={`${inspectorSelection.column.foreignKey.targetTable}.${inspectorSelection.column.foreignKey.targetColumn}`}
                  />
                )}
              </dl>
            )}
          </div>
        </div>
      )}
    </aside>
  );
}

function MetaRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5">
      <dt className="text-[11px] text-[var(--ink-muted)]">{label}</dt>
      <dd className="font-mono-tabular m-0 mt-0.5 break-all text-[12px] text-[var(--ink-primary)]">
        {value}
      </dd>
    </div>
  );
}
