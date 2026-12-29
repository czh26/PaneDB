import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertOctagon,
  Bot,
  CheckCircle2,
  ClipboardCopy,
  Clock,
  Eye,
  EyeOff,
  Loader2,
  Play,
  Power,
  RefreshCw,
  RotateCw,
  ScrollText,
  ShieldAlert,
  ShieldCheck,
  XCircle,
} from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import { api, extractErrorMessage } from "../../lib/ipc";
import { copyTextToClipboard } from "../../lib/copyAs";
import {
  envColorForTag,
  formatDbValue,
  type AiChangeProposal,
  type AuditLogEntry,
  type ProposalRiskLevel,
  type ProposalStatus,
  type StepPreflightResult,
} from "../../types/panedb";

function riskBadgeStyle(risk: ProposalRiskLevel): string {
  switch (risk) {
    case "critical":
      return "bg-[var(--danger-bg)] text-[var(--danger)] border-[var(--danger)]/40";
    case "high":
      return "bg-[var(--warn-bg)] text-[var(--warn)] border-[var(--warn)]/40";
    case "medium":
      return "bg-[var(--bg-active)] text-[var(--accent)] border-[var(--accent)]/30";
    case "low":
      return "bg-[var(--ok-bg)] text-[var(--ok)] border-[var(--ok)]/40";
  }
}

function statusBadgeStyle(status: ProposalStatus): string {
  switch (status) {
    case "pending":
      return "bg-[var(--warn-bg)] text-[var(--warn)]";
    case "approved_executed":
      return "bg-[var(--ok-bg)] text-[var(--ok)]";
    case "rejected":
      return "bg-[var(--bg-elevated)] text-[var(--ink-secondary)]";
    case "partially_executed":
    case "failed":
      return "bg-[var(--danger-bg)] text-[var(--danger)]";
  }
}

export function McpCenterPane() {
  const { t } = useTranslation();
  const {
    mcpStatus,
    loadMcpStatus,
    startMcp,
    stopMcp,
    rotateMcpToken,
    mcpInboxRefreshTick,
    pushToast,
  } = useAppStore();

  const [tab, setTab] = useState<"inbox" | "setup" | "audit">("inbox");
  const [proposals, setProposals] = useState<AiChangeProposal[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [preflight, setPreflight] = useState<StepPreflightResult[]>([]);
  const [loadingPreflight, setLoadingPreflight] = useState(false);

  const [stepEnabled, setStepEnabled] = useState<Record<number, boolean>>({});
  const [stepEdits, setStepEdits] = useState<Record<number, string>>({});
  const [captureCapsule, setCaptureCapsule] = useState(true);
  const [confirmPhrase, setConfirmPhrase] = useState("");
  const [rejectNote, setRejectNote] = useState("");
  const [executing, setExecuting] = useState(false);

  const [auditLogs, setAuditLogs] = useState<AuditLogEntry[]>([]);
  const [showToken, setShowToken] = useState(false);

  const loadInbox = useCallback(async () => {
    try {
      const list = await api.listAiProposals(null, 100);
      setProposals(list);
      setSelectedId((prev) =>
        prev && list.some((p) => p.id === prev) ? prev : (list[0]?.id ?? null),
      );
      await loadMcpStatus();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  }, [loadMcpStatus, pushToast]);

  const loadAudit = useCallback(async () => {
    try {
      const logs = await api.listAuditLogs(150);
      setAuditLogs(logs);
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  }, [pushToast]);

  useEffect(() => {
    void loadInbox();
  }, [loadInbox, mcpInboxRefreshTick]);

  useEffect(() => {
    if (tab === "audit") {
      void loadAudit();
    }
  }, [tab, loadAudit]);

  const selected = useMemo(
    () => proposals.find((p) => p.id === selectedId) ?? null,
    [proposals, selectedId],
  );

  const refreshPreflight = useCallback(
    async (proposal: AiChangeProposal) => {
      if (proposal.status !== "pending") {
        setPreflight([]);
        return;
      }
      setLoadingPreflight(true);
      try {
        const res = await api.preflightAiProposal(proposal.id);
        setPreflight(res);
      } catch {
        setPreflight([]);
      } finally {
        setLoadingPreflight(false);
      }
    },
    [],
  );

  useEffect(() => {
    if (!selected) return;
    const enabledMap: Record<number, boolean> = {};
    const editMap: Record<number, string> = {};
    for (const s of selected.steps) {
      enabledMap[s.index] = s.enabled;
      editMap[s.index] = s.editedStatement ?? s.statement;
    }
    setStepEnabled(enabledMap);
    setStepEdits(editMap);
    setConfirmPhrase("");
    setRejectNote(selected.reviewerNote ?? "");
    void refreshPreflight(selected);
  }, [selected, refreshPreflight]);

  const requiresDoubleConfirm = useMemo(() => {
    if (!selected) return false;
    if (selected.environment === "production") return true;
    return selected.steps.some(
      (s) => (stepEnabled[s.index] ?? s.enabled) && s.riskLevel === "critical",
    );
  }, [selected, stepEnabled]);

  const handleApprove = async () => {
    if (!selected) return;
    setExecuting(true);
    try {
      const updated = await api.approveAiProposal({
        proposalId: selected.id,
        stepOverrides: selected.steps.map((s) => ({
          index: s.index,
          enabled: stepEnabled[s.index] ?? s.enabled,
          editedStatement: stepEdits[s.index] ?? s.statement,
        })),
        captureTimeCapsule: captureCapsule,
        confirmationPhrase: confirmPhrase.trim() || null,
      });
      pushToast("success", `Proposal ${updated.id}: ${updated.status}`);
      await loadInbox();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    } finally {
      setExecuting(false);
    }
  };

  const handleReject = async () => {
    if (!selected) return;
    try {
      await api.rejectAiProposal(selected.id, rejectNote);
      pushToast("info", `Rejected ${selected.id}`);
      await loadInbox();
    } catch (err) {
      pushToast("error", extractErrorMessage(err));
    }
  };

  const handleCopyRejectionFeedback = async () => {
    if (!selected) return;
    const text = [
      `PaneDB Proposal Rejected (${selected.id})`,
      `Title: ${selected.title}`,
      `Reason: ${selected.reviewerNote || rejectNote || "Please revise the statements."}`,
      `Call get_proposal_status("${selected.id}") or resubmit a revised change proposal.`,
    ].join("\n");
    await copyTextToClipboard(text);
    pushToast("success", t("grid.copied"));
  };

  const httpConfigSnippet = useMemo(() => {
    const url = mcpStatus?.endpointUrl ?? "http://127.0.0.1:38471/mcp";
    const token = mcpStatus?.token ?? "<start-mcp-server>";
    return JSON.stringify(
      {
        mcpServers: {
          panedb: {
            url,
            headers: {
              Authorization: `Bearer ${token}`,
            },
          },
        },
      },
      null,
      2,
    );
  }, [mcpStatus]);

  const stdioConfigSnippet = useMemo(() => {
    const url = mcpStatus?.endpointUrl ?? "http://127.0.0.1:38471/mcp";
    const token = mcpStatus?.token ?? "<start-mcp-server>";
    return JSON.stringify(
      {
        mcpServers: {
          panedb: {
            command: "panedb-mcp-bridge.exe",
            env: {
              PANEDB_MCP_URL: url,
              PANEDB_MCP_TOKEN: token,
            },
          },
        },
      },
      null,
      2,
    );
  }, [mcpStatus]);

  return (
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--bg-surface)]">
      {/* Header Bar */}
      <div className="flex h-10 shrink-0 items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-3">
        <div className="flex items-center gap-2">
          <Bot className="h-4 w-4 text-[var(--accent)]" />
          <span className="text-[13px] font-semibold">{t("mcp.title")}</span>
          <div className="ml-2 inline-flex rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-0.5 text-[11px]">
            {(["inbox", "setup", "audit"] as const).map((k) => (
              <button
                key={k}
                type="button"
                onClick={() => setTab(k)}
                className={`rounded px-2.5 py-0.5 font-medium ${
                  tab === k
                    ? "bg-[var(--bg-surface)] text-[var(--ink-primary)] shadow-xs"
                    : "text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
                }`}
              >
                {k === "inbox"
                  ? `${t("mcp.inboxTab")} (${mcpStatus?.pendingProposalCount ?? 0})`
                  : k === "setup"
                    ? t("mcp.setupTab")
                    : t("mcp.auditTab")}
              </button>
            ))}
          </div>
        </div>

        <div className="flex items-center gap-2">
          <span
            className={`inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-[11px] font-medium ${
              mcpStatus?.running
                ? "bg-[var(--ok-bg)] text-[var(--ok)]"
                : "bg-[var(--bg-surface)] text-[var(--ink-muted)]"
            }`}
          >
            <span
              className={`h-1.5 w-1.5 rounded-full ${
                mcpStatus?.running ? "bg-[var(--ok)]" : "bg-[var(--ink-muted)]"
              }`}
            />
            {mcpStatus?.running ? t("mcp.serverOn") : t("mcp.serverOff")}
          </span>

          <button
            type="button"
            onClick={() => void (mcpStatus?.running ? stopMcp() : startMcp())}
            className={`inline-flex h-7 items-center gap-1 rounded-md px-2.5 text-[11px] font-medium ${
              mcpStatus?.running
                ? "border border-[var(--border-strong)] bg-[var(--bg-surface)] text-[var(--ink-primary)] hover:bg-[var(--danger-bg)] hover:text-[var(--danger)]"
                : "bg-[var(--accent)] text-[var(--accent-ink)] hover:opacity-90"
            }`}
          >
            <Power className="h-3 w-3" />
            {mcpStatus?.running ? t("mcp.stop") : t("mcp.start")}
          </button>
        </div>
      </div>

      {/* Tab 1: Async Batch Change Proposal Approval Inbox */}
      {tab === "inbox" && (
        <div className="flex min-h-0 flex-1 overflow-hidden">
          {/* Left proposal list */}
          <div className="flex w-[300px] shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-canvas)]">
            <div className="flex h-8 shrink-0 items-center justify-between border-b border-[var(--border-subtle)] px-3 text-[11px] text-[var(--ink-secondary)]">
              <span>{proposals.length} proposals</span>
              <button
                type="button"
                onClick={() => void loadInbox()}
                className="inline-flex h-5 w-5 items-center justify-center rounded hover:bg-[var(--bg-hover)]"
              >
                <RefreshCw className="h-3 w-3" />
              </button>
            </div>
            <div className="flex-1 space-y-1 overflow-y-auto p-2">
              {proposals.length === 0 ? (
                <div className="px-2 py-8 text-[12px] text-[var(--ink-muted)]">
                  <p className="m-0 font-medium text-[var(--ink-secondary)]">
                    {t("mcp.noProposals")}
                  </p>
                  <p className="mt-1.5 mb-0 text-[11px] leading-relaxed">
                    {t("mcp.noProposalsHint")}
                  </p>
                </div>
              ) : (
                proposals.map((p) => (
                  <button
                    key={p.id}
                    type="button"
                    onClick={() => setSelectedId(p.id)}
                    className={`block w-full rounded-lg border p-2.5 text-left transition-colors ${
                      p.id === selectedId
                        ? "border-[var(--accent)] bg-[var(--bg-surface)]"
                        : "border-[var(--border-subtle)] bg-[var(--bg-surface)]/70 hover:border-[var(--border-strong)]"
                    }`}
                  >
                    <div className="flex items-center justify-between gap-1.5">
                      <span className="inline-flex items-center gap-1.5 text-[11px] font-medium text-[var(--ink-secondary)]">
                        <span
                          className="h-2 w-2 rounded-full"
                          style={{ backgroundColor: envColorForTag(p.environment) }}
                        />
                        {p.connectionName}
                      </span>
                      <span
                        className={`rounded px-1.5 py-px text-[10px] font-medium ${statusBadgeStyle(p.status)}`}
                      >
                        {p.status}
                      </span>
                    </div>
                    <div className="truncate-single mt-1 text-[12px] font-semibold text-[var(--ink-primary)]">
                      {p.title}
                    </div>
                    <div className="font-mono-tabular mt-1.5 flex items-center justify-between text-[10px] text-[var(--ink-muted)]">
                      <span>
                        {p.clientName} · {p.steps.length} steps
                      </span>
                      <span
                        className={`rounded border px-1 py-px uppercase ${riskBadgeStyle(p.overallRisk)}`}
                      >
                        {p.overallRisk}
                      </span>
                    </div>
                  </button>
                ))
              )}
            </div>
          </div>

          {/* Right proposal detail & autonomous executor */}
          <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
            {!selected ? (
              <div className="flex flex-1 items-center justify-center text-[12px] text-[var(--ink-muted)]">
                {t("mcp.noProposals")}
              </div>
            ) : (
              <>
                <div
                  className="h-[3px] w-full shrink-0"
                  style={{ backgroundColor: envColorForTag(selected.environment) }}
                />
                <div className="flex-1 space-y-4 overflow-y-auto p-4">
                  {/* Proposal Meta Header */}
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div>
                      <div className="flex items-center gap-2">
                        <h2 className="m-0 text-[16px] font-semibold text-[var(--ink-primary)]">
                          {selected.title}
                        </h2>
                        <span
                          className={`rounded border px-1.5 py-0.5 text-[10px] font-semibold uppercase ${riskBadgeStyle(selected.overallRisk)}`}
                        >
                          {selected.overallRisk}
                        </span>
                      </div>
                      <div className="font-mono-tabular mt-1 text-[11px] text-[var(--ink-muted)]">
                        {selected.id} · {selected.clientName} → {selected.connectionName} (
                        {t(`connections.env.${selected.environment}`)}) · SHA-256{" "}
                        {selected.payloadHash.slice(0, 12)}
                      </div>
                    </div>
                    <span
                      className={`rounded-md px-2 py-1 text-[11px] font-medium ${statusBadgeStyle(selected.status)}`}
                    >
                      {selected.status}
                    </span>
                  </div>

                  {/* AI Rationale & Rollback Plan */}
                  <div className="grid grid-cols-2 gap-3">
                    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
                      <div className="text-[11px] font-semibold text-[var(--ink-secondary)]">
                        {t("mcp.aiReason")}
                      </div>
                      <p className="selectable mt-1 mb-0 whitespace-pre-wrap text-[12px] text-[var(--ink-primary)]">
                        {selected.reason}
                      </p>
                    </div>
                    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
                      <div className="text-[11px] font-semibold text-[var(--ink-secondary)]">
                        {t("mcp.rollbackPlan")}
                      </div>
                      <p className="selectable mt-1 mb-0 whitespace-pre-wrap text-[12px] text-[var(--ink-primary)]">
                        {selected.rollbackPlan || "—"}
                      </p>
                    </div>
                  </div>

                  {/* Live Pre-flight Check (objective engine impact report) */}
                  {selected.status === "pending" && (
                    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
                      <div className="mb-2 flex items-center justify-between">
                        <span className="inline-flex items-center gap-1.5 text-[12px] font-semibold text-[var(--ink-primary)]">
                          <ShieldCheck className="h-4 w-4 text-[var(--accent)]" />
                          {t("mcp.preflightTitle")}
                        </span>
                        <button
                          type="button"
                          onClick={() => void refreshPreflight(selected)}
                          className="inline-flex h-6 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] hover:bg-[var(--bg-hover)]"
                        >
                          <RefreshCw
                            className={`h-3 w-3 ${loadingPreflight ? "animate-spin" : ""}`}
                          />
                          {t("mcp.preflightRefresh")}
                        </button>
                      </div>
                      {loadingPreflight ? (
                        <div className="flex items-center gap-2 text-[12px] text-[var(--ink-muted)]">
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                          <span>Running read-only COUNT & sample check…</span>
                        </div>
                      ) : preflight.length === 0 ? (
                        <div className="text-[11px] text-[var(--ink-muted)]">
                          No UPDATE/DELETE SQL pre-flight targets (or connection offline).
                        </div>
                      ) : (
                        <div className="space-y-2.5">
                          {preflight.map((pf, idx) => (
                            <div
                              key={`${pf.stepIndex}-${idx}`}
                              className="rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5"
                            >
                              <div className="flex items-center justify-between text-[12px]">
                                <span className="font-mono-tabular font-semibold">
                                  Step #{pf.stepIndex + 1} · {pf.targetObject}
                                </span>
                                {pf.estimatedAffectedRows !== null && (
                                  <span
                                    className={`font-mono-tabular rounded px-2 py-0.5 text-[11px] font-semibold ${
                                      pf.estimatedAffectedRows > 100
                                        ? "bg-[var(--danger-bg)] text-[var(--danger)]"
                                        : "bg-[var(--warn-bg)] text-[var(--warn)]"
                                    }`}
                                  >
                                    {t("mcp.estimatedRows", { count: pf.estimatedAffectedRows })}
                                  </span>
                                )}
                              </div>
                              {pf.sampleRows.length > 0 && (
                                <div className="mt-2 overflow-x-auto">
                                  <table className="font-mono-tabular w-full border-collapse text-[11px]">
                                    <thead>
                                      <tr className="bg-[var(--bg-elevated)] text-left text-[var(--ink-secondary)]">
                                        {pf.sampleColumns.map((c) => (
                                          <th
                                            key={c}
                                            className="border border-[var(--border-subtle)] px-2 py-1"
                                          >
                                            {c}
                                          </th>
                                        ))}
                                      </tr>
                                    </thead>
                                    <tbody>
                                      {pf.sampleRows.map((row, rIdx) => (
                                        <tr key={rIdx}>
                                          {row.map((val, cIdx) => (
                                            <td
                                              key={cIdx}
                                              className="max-w-[180px] truncate border border-[var(--border-subtle)] px-2 py-1"
                                            >
                                              {formatDbValue(val)}
                                            </td>
                                          ))}
                                        </tr>
                                      ))}
                                    </tbody>
                                  </table>
                                </div>
                              )}
                            </div>
                          ))}
                        </div>
                      )}
                    </div>
                  )}

                  {/* Bundled Steps (checkbox + inline editable) */}
                  <div className="space-y-2">
                    <div className="text-[12px] font-semibold text-[var(--ink-primary)]">
                      {t("mcp.stepsTitle")}
                    </div>
                    {selected.steps.map((step) => {
                      const isChecked = stepEnabled[step.index] ?? step.enabled;
                      return (
                        <div
                          key={step.index}
                          className={`rounded-lg border p-3 ${
                            isChecked
                              ? "border-[var(--border-strong)] bg-[var(--bg-canvas)]"
                              : "border-[var(--border-subtle)] bg-[var(--bg-canvas)]/40 opacity-60"
                          }`}
                        >
                          <div className="mb-1.5 flex items-center justify-between gap-2">
                            <label className="flex cursor-pointer items-center gap-2 text-[12px] font-medium">
                              <input
                                type="checkbox"
                                disabled={selected.status !== "pending"}
                                checked={isChecked}
                                onChange={(e) =>
                                  setStepEnabled((prev) => ({
                                    ...prev,
                                    [step.index]: e.target.checked,
                                  }))
                                }
                              />
                              <span>
                                #{step.index + 1} · {step.description}
                              </span>
                            </label>
                            <span
                              className={`rounded border px-1.5 py-px text-[10px] font-semibold uppercase ${riskBadgeStyle(step.riskLevel)}`}
                            >
                              {step.riskLevel}
                            </span>
                          </div>
                          {step.riskReasons.length > 0 && (
                            <div className="mb-2 space-y-0.5 text-[11px] text-[var(--danger)]">
                              {step.riskReasons.map((r, i) => (
                                <div key={i} className="flex items-center gap-1">
                                  <ShieldAlert className="h-3 w-3 shrink-0" />
                                  <span>{r}</span>
                                </div>
                              ))}
                            </div>
                          )}
                          <textarea
                            readOnly={selected.status !== "pending"}
                            value={stepEdits[step.index] ?? step.statement}
                            onChange={(e) =>
                              setStepEdits((prev) => ({
                                ...prev,
                                [step.index]: e.target.value,
                              }))
                            }
                            rows={Math.min(Math.max(step.statement.split("\n").length + 1, 2), 8)}
                            className="selectable font-mono-tabular w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2 text-[12px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
                          />
                        </div>
                      );
                    })}
                  </div>

                  {/* Execution Report (after approval) */}
                  {selected.executionReport && selected.executionReport.length > 0 && (
                    <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
                      <div className="mb-2 text-[12px] font-semibold">
                        {t("mcp.executionReport")}
                      </div>
                      <div className="space-y-1.5">
                        {selected.executionReport.map((item) => (
                          <div
                            key={item.stepIndex}
                            className="flex items-start justify-between gap-2 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[12px]"
                          >
                            <div className="flex items-start gap-2">
                              {item.succeeded ? (
                                <CheckCircle2 className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--ok)]" />
                              ) : (
                                <XCircle className="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--danger)]" />
                              )}
                              <div>
                                <div className="font-mono-tabular text-[11px]">
                                  Step #{item.stepIndex + 1}: {item.outputPreview ?? item.error}
                                </div>
                              </div>
                            </div>
                            <span className="font-mono-tabular shrink-0 text-[11px] text-[var(--ink-muted)]">
                              {item.elapsedMs} ms
                            </span>
                          </div>
                        ))}
                      </div>
                    </div>
                  )}

                  {/* Reviewer Rejection Note + Copy Feedback */}
                  {selected.status === "rejected" && (
                    <div className="flex items-center justify-between rounded-lg border border-[var(--border-strong)] bg-[var(--bg-elevated)] p-3 text-[12px]">
                      <div>
                        <div className="font-semibold text-[var(--ink-primary)]">
                          Rejected Note
                        </div>
                        <div className="mt-0.5 text-[var(--ink-secondary)]">
                          {selected.reviewerNote || "—"}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => void handleCopyRejectionFeedback()}
                        className="inline-flex h-7 items-center gap-1 rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 text-[11px] font-medium hover:bg-[var(--bg-hover)]"
                      >
                        <ClipboardCopy className="h-3 w-3" />
                        {t("mcp.copyFeedback")}
                      </button>
                    </div>
                  )}
                </div>

                {/* Approval Action Bar (only while pending) */}
                {selected.status === "pending" && (
                  <div className="shrink-0 space-y-2.5 border-t border-[var(--border-strong)] bg-[var(--bg-elevated)] p-3">
                    <label className="flex cursor-pointer items-center gap-2 text-[12px] text-[var(--ink-primary)]">
                      <input
                        type="checkbox"
                        checked={captureCapsule}
                        onChange={(e) => setCaptureCapsule(e.target.checked)}
                      />
                      <span>{t("mcp.captureCapsule")}</span>
                    </label>

                    {requiresDoubleConfirm && (
                      <div className="flex items-center gap-2 rounded-md border border-[var(--danger)]/40 bg-[var(--danger-bg)] px-2.5 py-2 text-[12px] text-[var(--danger)]">
                        <AlertOctagon className="h-4 w-4 shrink-0" />
                        <span className="flex-1">
                          {t("mcp.doubleConfirmLabel", { name: selected.connectionName })}
                        </span>
                        <input
                          type="text"
                          value={confirmPhrase}
                          onChange={(e) => setConfirmPhrase(e.target.value)}
                          placeholder={selected.connectionName}
                          className="font-mono-tabular h-7 w-44 rounded border border-[var(--danger)]/40 bg-[var(--bg-surface)] px-2 text-[12px] text-[var(--ink-primary)]"
                        />
                      </div>
                    )}

                    <div className="flex items-center gap-2">
                      <input
                        type="text"
                        value={rejectNote}
                        onChange={(e) => setRejectNote(e.target.value)}
                        placeholder={t("mcp.rejectPlaceholder")}
                        className="h-8 flex-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-[12px] text-[var(--ink-primary)]"
                      />
                      <button
                        type="button"
                        onClick={() => void handleReject()}
                        className="inline-flex h-8 items-center gap-1 rounded-md border border-[var(--danger)]/40 bg-[var(--bg-surface)] px-3 text-[12px] font-medium text-[var(--danger)] hover:bg-[var(--danger-bg)]"
                      >
                        <XCircle className="h-3.5 w-3.5" />
                        {t("mcp.reject")}
                      </button>
                      <button
                        type="button"
                        disabled={executing}
                        onClick={() => void handleApprove()}
                        className="inline-flex h-8 items-center gap-1.5 rounded-md bg-[var(--accent)] px-4 text-[12px] font-medium text-[var(--accent-ink)] hover:opacity-90 disabled:opacity-60"
                      >
                        {executing ? (
                          <Loader2 className="h-3.5 w-3.5 animate-spin" />
                        ) : (
                          <Play className="h-3.5 w-3.5 fill-current" />
                        )}
                        {t("mcp.approveAndExecute")}
                      </button>
                    </div>
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      )}

      {/* Tab 2: Server & Client Setup */}
      {tab === "setup" && (
        <div className="flex-1 space-y-4 overflow-y-auto p-5">
          <div className="grid grid-cols-3 gap-3">
            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
              <div className="text-[11px] text-[var(--ink-muted)]">Endpoint (Streamable HTTP)</div>
              <div className="selectable font-mono-tabular mt-1 text-[13px] font-semibold">
                {mcpStatus?.endpointUrl ?? "http://127.0.0.1:38471/mcp"}
              </div>
            </div>
            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
              <div className="text-[11px] text-[var(--ink-muted)]">Authorized Connections</div>
              <div className="font-mono-tabular mt-1 text-[18px] font-semibold text-[var(--accent)]">
                {mcpStatus?.authorizedConnectionCount ?? 0}
              </div>
            </div>
            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
              <div className="flex items-center justify-between text-[11px] text-[var(--ink-muted)]">
                <span>Bearer Token</span>
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    onClick={() => setShowToken((v) => !v)}
                    className="rounded p-0.5 hover:bg-[var(--bg-hover)]"
                  >
                    {showToken ? <EyeOff className="h-3 w-3" /> : <Eye className="h-3 w-3" />}
                  </button>
                  <button
                    type="button"
                    onClick={() => void rotateMcpToken()}
                    className="inline-flex items-center gap-0.5 rounded px-1 hover:bg-[var(--bg-hover)]"
                    title={t("mcp.rotateToken")}
                  >
                    <RotateCw className="h-3 w-3" />
                  </button>
                </div>
              </div>
              <div className="selectable font-mono-tabular truncate-single mt-1 text-[12px]">
                {showToken ? (mcpStatus?.token ?? "—") : "••••••••••••••••••••••••"}
              </div>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-4">
            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3.5">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-[12px] font-semibold">
                  Streamable HTTP (Claude / Cursor / Antigravity / VS Code)
                </span>
                <button
                  type="button"
                  onClick={() => {
                    void copyTextToClipboard(httpConfigSnippet);
                    pushToast("success", t("grid.copied"));
                  }}
                  className="inline-flex h-6.5 items-center gap-1 rounded bg-[var(--accent)] px-2.5 text-[11px] font-medium text-[var(--accent-ink)]"
                >
                  <ClipboardCopy className="h-3 w-3" />
                  {t("mcp.copyHttpConfig")}
                </button>
              </div>
              <pre className="selectable font-mono-tabular m-0 overflow-x-auto rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3 text-[11px]">
                {httpConfigSnippet}
              </pre>
            </div>

            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3.5">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-[12px] font-semibold">
                  Legacy stdio Bridge (`panedb-mcp-bridge.exe`)
                </span>
                <button
                  type="button"
                  onClick={() => {
                    void copyTextToClipboard(stdioConfigSnippet);
                    pushToast("success", t("grid.copied"));
                  }}
                  className="inline-flex h-6.5 items-center gap-1 rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 text-[11px] font-medium hover:bg-[var(--bg-hover)]"
                >
                  <ClipboardCopy className="h-3 w-3" />
                  {t("mcp.copyStdioConfig")}
                </button>
              </div>
              <pre className="selectable font-mono-tabular m-0 overflow-x-auto rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3 text-[11px]">
                {stdioConfigSnippet}
              </pre>
            </div>
          </div>
        </div>
      )}

      {/* Tab 3: Immutable Audit Log */}
      {tab === "audit" && (
        <div className="flex flex-1 flex-col overflow-hidden">
          <div className="flex h-8 shrink-0 items-center justify-between border-b border-[var(--border-subtle)] px-3 text-[11px] text-[var(--ink-secondary)]">
            <span className="inline-flex items-center gap-1.5">
              <ScrollText className="h-3.5 w-3.5" />
              {auditLogs.length} audit records
            </span>
            <button
              type="button"
              onClick={() => void loadAudit()}
              className="inline-flex h-6 items-center gap-1 rounded px-2 hover:bg-[var(--bg-hover)]"
            >
              <RefreshCw className="h-3 w-3" />
              Refresh
            </button>
          </div>
          <div className="flex-1 overflow-auto p-3">
            <table className="w-full border-collapse text-left text-[12px]">
              <thead className="bg-[var(--bg-elevated)] text-[11px] text-[var(--ink-secondary)]">
                <tr>
                  <th className="border-b border-[var(--border-subtle)] px-2.5 py-1.5">Time</th>
                  <th className="border-b border-[var(--border-subtle)] px-2.5 py-1.5">Source</th>
                  <th className="border-b border-[var(--border-subtle)] px-2.5 py-1.5">Action</th>
                  <th className="border-b border-[var(--border-subtle)] px-2.5 py-1.5">Summary</th>
                  <th className="border-b border-[var(--border-subtle)] px-2.5 py-1.5">Status</th>
                </tr>
              </thead>
              <tbody className="font-mono-tabular">
                {auditLogs.map((log) => (
                  <tr
                    key={log.id}
                    className="border-b border-[var(--border-subtle)] hover:bg-[var(--bg-hover)]/40"
                  >
                    <td className="whitespace-nowrap px-2.5 py-1.5 text-[11px] text-[var(--ink-muted)]">
                      <span className="inline-flex items-center gap-1">
                        <Clock className="h-3 w-3" />
                        {new Date(log.createdAt).toLocaleString()}
                      </span>
                    </td>
                    <td className="px-2.5 py-1.5 text-[11px]">{log.source}</td>
                    <td className="px-2.5 py-1.5 text-[11px] text-[var(--accent)]">{log.action}</td>
                    <td className="selectable max-w-[440px] truncate px-2.5 py-1.5 font-sans text-[12px]">
                      {log.summary}
                    </td>
                    <td className="px-2.5 py-1.5 text-[11px]">
                      <span className={log.succeeded ? "text-[var(--ok)]" : "text-[var(--danger)]"}>
                        {log.succeeded ? "OK" : "ERR"}
                        {log.elapsedMs !== null ? ` · ${log.elapsedMs}ms` : ""}
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </div>
  );
}
