import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { IDockviewPanelProps } from "dockview";
import {
  ChevronDown,
  ChevronRight,
  Clock,
  Folder,
  Key,
  Loader2,
  Plus,
  RefreshCw,
  Save,
  Search,
  Terminal,
  Trash2,
} from "lucide-react";
import { useAppStore, type RedisPaneParams } from "../../stores/appStore";
import { api, extractErrorMessage } from "../../lib/ipc";
import {
  envColorForTag,
  type RedisCommandResult,
  type RedisKeyDetail,
  type RedisKeySummary,
  type RedisPrefixNode,
} from "../../types/panedb";

export function RedisPane({ params }: IDockviewPanelProps<RedisPaneParams>) {
  const { t } = useTranslation();
  const { connections, pushToast } = useAppStore();

  const conn = connections.find((c) => c.id === params.connectionId) ?? null;
  const isReadOnly = conn?.readOnly ?? false;
  const envColor = conn ? envColorForTag(conn.environment, conn.colorHex) : "var(--accent)";

  const [pattern, setPattern] = useState(params.initialKey ?? "*");
  const [keys, setKeys] = useState<RedisKeySummary[]>([]);
  const [cursor, setCursor] = useState(0);
  const [tree, setTree] = useState<RedisPrefixNode[]>([]);
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [scanning, setScanning] = useState(false);

  const [selectedKey, setSelectedKey] = useState<string | null>(params.initialKey ?? null);
  const [detail, setDetail] = useState<RedisKeyDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [stringDraft, setStringDraft] = useState("");
  const [ttlDraft, setTtlDraft] = useState("-1");

  // Hash/List/Set/ZSet quick add inputs
  const [addField, setAddField] = useState("");
  const [addValue, setAddValue] = useState("");
  const [addScore, setAddScore] = useState("0");

  // Built-in Redis CLI console
  const [cliInput, setCliInput] = useState("");
  const [cliLogs, setCliLogs] = useState<RedisCommandResult[]>([]);

  const runScan = useCallback(
    async (startCursor: number, append: boolean) => {
      setScanning(true);
      try {
        const page = await api.redisScanKeys(
          params.connectionId,
          params.db,
          startCursor,
          pattern,
          200,
        );
        const merged = append
          ? [...keys, ...page.keys.filter((k) => !keys.some((e) => e.key === k.key))]
          : page.keys;
        setKeys(merged);
        setCursor(page.cursor);
        const built = await api.redisBuildPrefixTree(
          merged.map((k) => k.key),
          ":",
        );
        setTree(built);
      } catch (err) {
        pushToast("error", extractErrorMessage(err));
      } finally {
        setScanning(false);
      }
    },
    [params.connectionId, params.db, pattern, keys, pushToast],
  );

  const loadKey = useCallback(
    async (key: string) => {
      setSelectedKey(key);
      setLoadingDetail(true);
      try {
        const d = await api.redisGetKeyDetail(params.connectionId, params.db, key);
        setDetail(d);
        setTtlDraft(String(d.ttlSeconds));
        if (d.payload.kind === "string") {
          setStringDraft(d.payload.data);
        } else {
          setStringDraft("");
        }
      } catch (err) {
        pushToast("error", extractErrorMessage(err));
      } finally {
        setLoadingDetail(false);
      }
    },
    [params.connectionId, params.db, pushToast],
  );

  useEffect(() => {
    void runScan(0, false);
    if (params.initialKey) {
      void loadKey(params.initialKey);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [params.connectionId, params.db]);

  const handleSaveString = async () => {
    if (!detail) return;
    try {
      await api.redisMutateKey(params.connectionId, params.db, detail.key, {
        op: "set_string",
        value: stringDraft,
        ttl_seconds: detail.ttlSeconds > 0 ? detail.ttlSeconds : null,
      });
      pushToast("success", "Saved string key");
      await loadKey(detail.key);
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleSaveTtl = async () => {
    if (!detail) return;
    try {
      await api.redisMutateKey(params.connectionId, params.db, detail.key, {
        op: "set_ttl",
        ttl_seconds: Number(ttlDraft) || -1,
      });
      pushToast("success", "Updated TTL");
      await loadKey(detail.key);
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleDeleteKey = async () => {
    if (!detail) return;
    if (!window.confirm(`Delete Redis key "${detail.key}"?`)) return;
    try {
      await api.redisMutateKey(params.connectionId, params.db, detail.key, { op: "delete_key" });
      setDetail(null);
      setSelectedKey(null);
      await runScan(0, false);
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleRunCli = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!cliInput.trim()) return;
    try {
      const res = await api.redisExecuteCommand(params.connectionId, params.db, cliInput);
      setCliLogs((prev) => [...prev.slice(-30), res]);
      setCliInput("");
    } catch (err) {
      setCliLogs((prev) => [
        ...prev.slice(-30),
        { command: cliInput, output: extractErrorMessage(err), elapsedMs: 0, isError: true },
      ]);
    }
  };

  const renderTree = (nodes: RedisPrefixNode[], depth: number) =>
    nodes.map((node) => {
      const isExp = Boolean(expanded[node.id]);
      const isSel = !node.isFolder && node.fullKey === selectedKey;
      return (
        <div key={node.id}>
          <div
            onClick={() => {
              if (node.isFolder) {
                setExpanded((s) => ({ ...s, [node.id]: !isExp }));
              } else if (node.fullKey) {
                void loadKey(node.fullKey);
              }
            }}
            style={{ paddingLeft: `${8 + depth * 13}px` }}
            className={`flex h-[26px] cursor-pointer items-center gap-1.5 rounded pr-2 text-[12px] ${
              isSel
                ? "bg-[var(--bg-active)] text-[var(--ink-primary)]"
                : "text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
            }`}
          >
            {node.isFolder ? (
              <>
                {isExp ? (
                  <ChevronDown className="h-3 w-3 shrink-0 text-[var(--ink-muted)]" />
                ) : (
                  <ChevronRight className="h-3 w-3 shrink-0 text-[var(--ink-muted)]" />
                )}
                <Folder className="h-3.5 w-3.5 shrink-0 text-[var(--warn)]" />
                <span className="truncate-single flex-1 font-medium">{node.label}</span>
                <span className="font-mono-tabular text-[10px] text-[var(--ink-muted)]">
                  {node.keyCount}
                </span>
              </>
            ) : (
              <>
                <Key className="h-3 w-3 shrink-0 text-[var(--accent)]" />
                <span className="truncate-single font-mono-tabular flex-1">{node.label}</span>
              </>
            )}
          </div>
          {node.isFolder && isExp && renderTree(node.children, depth + 1)}
        </div>
      );
    });

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--bg-surface)]">
      <div className="h-[2px] w-full shrink-0" style={{ backgroundColor: envColor }} />

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {/* Left: SCAN Prefix Tree */}
        <div className="flex w-[280px] shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-canvas)]">
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void runScan(0, false);
            }}
            className="flex items-center gap-1 border-b border-[var(--border-subtle)] p-2"
          >
            <div className="relative flex flex-1 items-center">
              <Search className="pointer-events-none absolute left-2 h-3.5 w-3.5 text-[var(--ink-muted)]" />
              <input
                type="text"
                value={pattern}
                onChange={(e) => setPattern(e.target.value)}
                placeholder={t("redis.patternPlaceholder")}
                className="font-mono-tabular h-7 w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] pr-2 pl-7 text-[12px]"
              />
            </div>
            <button
              type="submit"
              disabled={scanning}
              className="inline-flex h-7 items-center rounded bg-[var(--accent)] px-2.5 text-[11px] font-medium text-[var(--accent-ink)]"
            >
              {scanning ? <Loader2 className="h-3 w-3 animate-spin" /> : t("redis.scan")}
            </button>
          </form>

          <div className="flex-1 overflow-y-auto p-1">{renderTree(tree, 0)}</div>

          {cursor !== 0 && (
            <div className="border-t border-[var(--border-subtle)] p-1.5">
              <button
                type="button"
                disabled={scanning}
                onClick={() => void runScan(cursor, true)}
                className="w-full rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] py-1 text-[11px] hover:bg-[var(--bg-hover)]"
              >
                {t("redis.loadMore")} (cursor {cursor})
              </button>
            </div>
          )}
        </div>

        {/* Right: Key Detail Editor + CLI */}
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          <div className="flex min-h-0 flex-1 flex-col overflow-auto p-4">
            {loadingDetail ? (
              <div className="flex flex-1 items-center justify-center gap-2 text-[12px] text-[var(--ink-muted)]">
                <Loader2 className="h-4 w-4 animate-spin" />
                Loading…
              </div>
            ) : !detail ? (
              <div className="flex flex-1 items-center justify-center text-[12px] text-[var(--ink-muted)]">
                {t("redis.noKey")}
              </div>
            ) : (
              <div className="flex flex-1 flex-col gap-3">
                {/* Key Meta Toolbar */}
                <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-3 py-2">
                  <div className="flex min-w-0 items-center gap-2">
                    <span className="font-mono-tabular rounded bg-[var(--bg-active)] px-1.5 py-0.5 text-[10px] font-bold uppercase text-[var(--accent)]">
                      {typeof detail.keyType === "string" ? detail.keyType : detail.keyType.unknown}
                    </span>
                    <span className="selectable truncate-single font-mono-tabular text-[13px] font-semibold">
                      {detail.key}
                    </span>
                    {detail.memoryBytes !== null && (
                      <span className="font-mono-tabular text-[11px] text-[var(--ink-muted)]">
                        {detail.memoryBytes} B
                      </span>
                    )}
                  </div>

                  <div className="flex items-center gap-1.5">
                    <Clock className="h-3.5 w-3.5 text-[var(--ink-muted)]" />
                    <input
                      type="number"
                      disabled={isReadOnly}
                      value={ttlDraft}
                      onChange={(e) => setTtlDraft(e.target.value)}
                      title={t("redis.ttl")}
                      className="font-mono-tabular h-6.5 w-20 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 text-[12px]"
                    />
                    {!isReadOnly && (
                      <button
                        type="button"
                        onClick={() => void handleSaveTtl()}
                        className="h-6.5 rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2 text-[11px] hover:bg-[var(--bg-hover)]"
                      >
                        TTL
                      </button>
                    )}
                    <button
                      type="button"
                      onClick={() => void loadKey(detail.key)}
                      className="inline-flex h-6.5 w-6.5 items-center justify-center rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)]"
                    >
                      <RefreshCw className="h-3 w-3" />
                    </button>
                    {!isReadOnly && (
                      <button
                        type="button"
                        onClick={() => void handleDeleteKey()}
                        className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--danger)]/40 bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--danger)] hover:bg-[var(--danger-bg)]"
                      >
                        <Trash2 className="h-3 w-3" />
                        {t("redis.deleteKey")}
                      </button>
                    )}
                  </div>
                </div>

                {/* Type-specific Payload Editor */}
                {detail.payload.kind === "string" && (
                  <div className="flex flex-1 flex-col gap-2">
                    <textarea
                      readOnly={isReadOnly}
                      value={stringDraft}
                      onChange={(e) => setStringDraft(e.target.value)}
                      className="selectable font-mono-tabular min-h-[180px] flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px]"
                    />
                    {!isReadOnly && (
                      <div className="flex justify-end">
                        <button
                          type="button"
                          onClick={() => void handleSaveString()}
                          className="inline-flex h-7.5 items-center gap-1.5 rounded bg-[var(--accent)] px-3 text-[12px] font-medium text-[var(--accent-ink)]"
                        >
                          <Save className="h-3.5 w-3.5" />
                          {t("redis.saveValue")}
                        </button>
                      </div>
                    )}
                  </div>
                )}

                {detail.payload.kind === "hash" && (
                  <div className="space-y-2">
                    {!isReadOnly && (
                      <div className="flex gap-2">
                        <input
                          type="text"
                          placeholder="Field"
                          value={addField}
                          onChange={(e) => setAddField(e.target.value)}
                          className="font-mono-tabular h-7 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                        />
                        <input
                          type="text"
                          placeholder="Value"
                          value={addValue}
                          onChange={(e) => setAddValue(e.target.value)}
                          className="font-mono-tabular h-7 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                        />
                        <button
                          type="button"
                          onClick={async () => {
                            if (!addField) return;
                            await api.redisMutateKey(params.connectionId, params.db, detail.key, {
                              op: "set_hash_field",
                              field: addField,
                              value: addValue,
                            });
                            setAddField("");
                            setAddValue("");
                            await loadKey(detail.key);
                          }}
                          className="inline-flex h-7 items-center gap-1 rounded bg-[var(--accent)] px-2.5 text-[11px] text-[var(--accent-ink)]"
                        >
                          <Plus className="h-3 w-3" /> HSET
                        </button>
                      </div>
                    )}
                    <table className="font-mono-tabular w-full border-collapse text-left text-[12px]">
                      <thead className="bg-[var(--bg-elevated)] text-[11px]">
                        <tr>
                          <th className="border border-[var(--border-subtle)] px-2.5 py-1">Field</th>
                          <th className="border border-[var(--border-subtle)] px-2.5 py-1">Value</th>
                          {!isReadOnly && <th className="w-12 border border-[var(--border-subtle)]" />}
                        </tr>
                      </thead>
                      <tbody>
                        {detail.payload.data.map((f) => (
                          <tr key={f.field}>
                            <td className="selectable border border-[var(--border-subtle)] px-2.5 py-1 font-medium">
                              {f.field}
                            </td>
                            <td className="selectable border border-[var(--border-subtle)] px-2.5 py-1">
                              {f.value}
                            </td>
                            {!isReadOnly && (
                              <td className="border border-[var(--border-subtle)] text-center">
                                <button
                                  type="button"
                                  onClick={async () => {
                                    await api.redisMutateKey(
                                      params.connectionId,
                                      params.db,
                                      detail.key,
                                      { op: "delete_hash_field", field: f.field },
                                    );
                                    await loadKey(detail.key);
                                  }}
                                  className="text-[var(--danger)] hover:opacity-80"
                                >
                                  <Trash2 className="h-3 w-3" />
                                </button>
                              </td>
                            )}
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}

                {(detail.payload.kind === "list" || detail.payload.kind === "set") && (
                  <div className="space-y-2">
                    {!isReadOnly && (
                      <div className="flex gap-2">
                        <input
                          type="text"
                          placeholder="Member / Value"
                          value={addValue}
                          onChange={(e) => setAddValue(e.target.value)}
                          className="font-mono-tabular h-7 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                        />
                        <button
                          type="button"
                          onClick={async () => {
                            if (!addValue) return;
                            await api.redisMutateKey(
                              params.connectionId,
                              params.db,
                              detail.key,
                              detail.payload.kind === "list"
                                ? { op: "push_list", value: addValue, left: false }
                                : { op: "add_set_member", member: addValue },
                            );
                            setAddValue("");
                            await loadKey(detail.key);
                          }}
                          className="inline-flex h-7 items-center gap-1 rounded bg-[var(--accent)] px-2.5 text-[11px] text-[var(--accent-ink)]"
                        >
                          <Plus className="h-3 w-3" /> Add
                        </button>
                      </div>
                    )}
                    <div className="space-y-1">
                      {detail.payload.data.map((item, idx) => (
                        <div
                          key={`${idx}-${item}`}
                          className="selectable font-mono-tabular flex items-center justify-between rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1 text-[12px]"
                        >
                          <span>
                            <span className="mr-2 text-[var(--ink-muted)]">{idx}</span>
                            {item}
                          </span>
                        </div>
                      ))}
                    </div>
                  </div>
                )}

                {detail.payload.kind === "z_set" && (
                  <div className="space-y-2">
                    {!isReadOnly && (
                      <div className="flex gap-2">
                        <input
                          type="number"
                          step="any"
                          placeholder="Score"
                          value={addScore}
                          onChange={(e) => setAddScore(e.target.value)}
                          className="font-mono-tabular h-7 w-24 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                        />
                        <input
                          type="text"
                          placeholder="Member"
                          value={addValue}
                          onChange={(e) => setAddValue(e.target.value)}
                          className="font-mono-tabular h-7 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[12px]"
                        />
                        <button
                          type="button"
                          onClick={async () => {
                            if (!addValue) return;
                            await api.redisMutateKey(params.connectionId, params.db, detail.key, {
                              op: "add_z_set_member",
                              member: addValue,
                              score: Number(addScore) || 0,
                            });
                            setAddValue("");
                            await loadKey(detail.key);
                          }}
                          className="inline-flex h-7 items-center gap-1 rounded bg-[var(--accent)] px-2.5 text-[11px] text-[var(--accent-ink)]"
                        >
                          <Plus className="h-3 w-3" /> ZADD
                        </button>
                      </div>
                    )}
                    <table className="font-mono-tabular w-full border-collapse text-left text-[12px]">
                      <thead className="bg-[var(--bg-elevated)] text-[11px]">
                        <tr>
                          <th className="w-28 border border-[var(--border-subtle)] px-2.5 py-1">Score</th>
                          <th className="border border-[var(--border-subtle)] px-2.5 py-1">Member</th>
                        </tr>
                      </thead>
                      <tbody>
                        {detail.payload.data.map((m) => (
                          <tr key={m.member}>
                            <td className="border border-[var(--border-subtle)] px-2.5 py-1 text-[var(--accent)]">
                              {m.score}
                            </td>
                            <td className="selectable border border-[var(--border-subtle)] px-2.5 py-1">
                              {m.member}
                            </td>
                          </tr>
                        ))}
                      </tbody>
                    </table>
                  </div>
                )}

                {(detail.payload.kind === "stream" || detail.payload.kind === "bytes_base64") && (
                  <pre className="selectable font-mono-tabular m-0 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3 text-[12px]">
                    {JSON.stringify(detail.payload.data, null, 2)}
                  </pre>
                )}
              </div>
            )}
          </div>

          {/* Bottom Interactive Redis CLI Console */}
          <div className="flex h-[180px] shrink-0 flex-col border-t border-[var(--border-strong)] bg-[var(--bg-canvas)]">
            <div className="flex h-7 shrink-0 items-center gap-1.5 border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3 text-[11px] font-semibold text-[var(--ink-secondary)]">
              <Terminal className="h-3.5 w-3.5 text-[var(--accent)]" />
              <span>Redis CLI · DB {params.db}</span>
            </div>
            <div className="selectable font-mono-tabular flex-1 space-y-1.5 overflow-y-auto p-2 text-[11px]">
              {cliLogs.map((log, idx) => (
                <div key={idx}>
                  <div className="text-[var(--accent)]">&gt; {log.command}</div>
                  <pre
                    className={`m-0 whitespace-pre-wrap ${
                      log.isError ? "text-[var(--danger)]" : "text-[var(--ink-primary)]"
                    }`}
                  >
                    {log.output}
                  </pre>
                </div>
              ))}
            </div>
            <form
              onSubmit={(e) => void handleRunCli(e)}
              className="flex border-t border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1"
            >
              <input
                type="text"
                value={cliInput}
                onChange={(e) => setCliInput(e.target.value)}
                placeholder={t("redis.cliPlaceholder")}
                className="font-mono-tabular h-7 flex-1 bg-transparent text-[12px] text-[var(--ink-primary)] outline-none"
              />
            </form>
          </div>
        </div>
      </div>
    </div>
  );
}
