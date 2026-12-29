import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { CheckCircle2, Link2, Loader2, ShieldAlert, X, Zap } from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import {
  defaultPortForKind,
  envColorForTag,
  type DatabaseKind,
  type EnvironmentTag,
  type SaveConnectionRequest,
  type SslMode,
} from "../../types/panedb";
import { api, extractErrorMessage } from "../../lib/ipc";

const DB_OPTIONS: { kind: DatabaseKind; label: string; badge: string; ready: boolean }[] = [
  { kind: "postgre_sql", label: "PostgreSQL", badge: "PG", ready: true },
  { kind: "my_sql", label: "MySQL / MariaDB", badge: "MY", ready: true },
  { kind: "sql_server", label: "SQL Server", badge: "MS", ready: true },
  { kind: "redis", label: "Redis", badge: "RD", ready: true },
  { kind: "mongo_db", label: "MongoDB", badge: "MG", ready: true },
];

const ENV_OPTIONS: EnvironmentTag[] = ["local", "dev", "staging", "production"];
const SSL_OPTIONS: { value: SslMode; label: string }[] = [
  { value: "disable", label: "Disable" },
  { value: "prefer", label: "Prefer" },
  { value: "require", label: "Require" },
  { value: "verify_ca", label: "Verify CA" },
  { value: "verify_full", label: "Verify Full" },
];

export function ConnectionModal() {
  const { t } = useTranslation();
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);

  const {
    connectionModalOpen,
    editingConnection,
    connectionModalInitialUri,
    closeConnectionModal,
    loadConnections,
    pushToast,
  } = useAppStore();

  const [uriInput, setUriInput] = useState("");
  const [parsingUri, setParsingUri] = useState(false);

  const [name, setName] = useState("");
  const [kind, setKind] = useState<DatabaseKind>("postgre_sql");
  const [groupName, setGroupName] = useState("");
  const [host, setHost] = useState("127.0.0.1");
  const [port, setPort] = useState(5432);
  const [username, setUsername] = useState("postgres");
  const [password, setPassword] = useState("");
  const [database, setDatabase] = useState("postgres");
  const [sslMode, setSslMode] = useState<SslMode>("prefer");
  const [environment, setEnvironment] = useState<EnvironmentTag>("local");
  const [colorHex, setColorHex] = useState("#10B981");
  const [readOnly, setReadOnly] = useState(false);
  const [mcpEnabled, setMcpEnabled] = useState(false);
  const [mcpMaskSensitive, setMcpMaskSensitive] = useState(true);
  const [sshEnabled, setSshEnabled] = useState(false);
  const [sshHost, setSshHost] = useState("");
  const [sshPort, setSshPort] = useState(22);
  const [sshUsername, setSshUsername] = useState("root");
  const [sshKeyPath, setSshKeyPath] = useState("");
  const [sshPassword, setSshPassword] = useState("");
  const [sshPassphrase, setSshPassphrase] = useState("");
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const [testBanner, setTestBanner] = useState<{ ok: boolean; text: string } | null>(null);

  const applyParsedUri = useCallback(
    async (raw: string) => {
      const trimmed = raw.trim();
      if (!trimmed) return;
      setParsingUri(true);
      try {
        const parsed = await api.parseConnectionUri(trimmed);
        setKind(parsed.kind);
        setName(parsed.suggestedName);
        setHost(parsed.host);
        setPort(parsed.port);
        setUsername(parsed.username);
        if (parsed.password !== null) {
          setPassword(parsed.password);
        }
        setDatabase(parsed.database ?? "");
        setSslMode(parsed.sslMode);
        setReadOnly(parsed.readOnly || parsed.environment === "production");
        setEnvironment(parsed.environment);
        setColorHex(envColorForTag(parsed.environment));
        setTestBanner({
          ok: true,
          text: t("m4.uriParsedOk", { kind: parsed.kind.replace("_", " ") }),
        });
      } catch (err) {
        setTestBanner({ ok: false, text: extractErrorMessage(err) });
      } finally {
        setParsingUri(false);
      }
    },
    [t],
  );

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;

    if (connectionModalOpen) {
      setTestBanner(null);
      setUriInput(connectionModalInitialUri ?? "");
      if (editingConnection) {
        setName(editingConnection.name);
        setKind(editingConnection.kind);
        setGroupName(editingConnection.groupName ?? "");
        setHost(editingConnection.host);
        setPort(editingConnection.port);
        setUsername(editingConnection.username);
        setPassword("");
        setDatabase(editingConnection.database ?? "");
        setSslMode(editingConnection.sslMode);
        setEnvironment(editingConnection.environment);
        setColorHex(envColorForTag(editingConnection.environment, editingConnection.colorHex));
        setReadOnly(editingConnection.readOnly);
        setMcpEnabled(editingConnection.mcpEnabled);
        setMcpMaskSensitive(editingConnection.mcpMaskSensitive);
        setSshEnabled(editingConnection.sshEnabled);
        setSshHost(editingConnection.sshHost ?? "");
        setSshPort(editingConnection.sshPort ?? 22);
        setSshUsername(editingConnection.sshUsername ?? "root");
        setSshKeyPath(editingConnection.sshKeyPath ?? "");
        setSshPassword("");
        setSshPassphrase("");
      } else {
        setName("Local PostgreSQL");
        setKind("postgre_sql");
        setGroupName("");
        setHost("127.0.0.1");
        setPort(5432);
        setUsername("postgres");
        setPassword("");
        setDatabase("postgres");
        setSslMode("prefer");
        setEnvironment("local");
        setColorHex("#10B981");
        setReadOnly(false);
        setMcpEnabled(false);
        setMcpMaskSensitive(true);
        setSshEnabled(false);
        setSshHost("");
        setSshPort(22);
        setSshUsername("root");
        setSshKeyPath("");
        setSshPassword("");
        setSshPassphrase("");
        if (connectionModalInitialUri) {
          void applyParsedUri(connectionModalInitialUri);
        }
      }

      if (!dialog.open) {
        dialog.showModal();
      }
    } else if (dialog.open) {
      dialog.close();
    }
  }, [connectionModalOpen, editingConnection, connectionModalInitialUri, applyParsedUri]);

  const handleClose = () => {
    const dialog = dialogRef.current;
    if (dialog) {
      dialog.returnValue = "";
    }
    closeConnectionModal();
  };

  const handleKindSelect = (nextKind: DatabaseKind) => {
    setKind(nextKind);
    setPort(defaultPortForKind(nextKind));
    if (!editingConnection) {
      if (nextKind === "my_sql") {
        setUsername("root");
        setDatabase("");
        setName("Local MySQL");
      } else if (nextKind === "postgre_sql") {
        setUsername("postgres");
        setDatabase("postgres");
        setName("Local PostgreSQL");
      } else if (nextKind === "sql_server") {
        setUsername("sa");
        setDatabase("master");
        setName("Local SQL Server");
      } else if (nextKind === "redis") {
        setUsername("");
        setDatabase("0");
        setSslMode("disable");
        setName("Local Redis");
      } else if (nextKind === "mongo_db") {
        setUsername("");
        setDatabase("admin");
        setSslMode("disable");
        setName("Local MongoDB");
      }
    }
  };

  const handleEnvSelect = (env: EnvironmentTag) => {
    setEnvironment(env);
    setColorHex(envColorForTag(env));
    if (env === "production") {
      setReadOnly(true);
      setMcpEnabled(false);
    }
  };

  const buildPayload = (): SaveConnectionRequest => ({
    id: editingConnection?.id ?? null,
    name: name.trim(),
    kind,
    groupName: groupName.trim() || null,
    host: host.trim(),
    port: Number(port) || defaultPortForKind(kind),
    username: username.trim(),
    password: password.length > 0 ? password : null,
    clearPassword: false,
    database: database.trim() || null,
    sslMode,
    readOnly,
    environment,
    colorHex,
    mcpEnabled,
    mcpMaskSensitive,
    sshEnabled,
    sshHost: sshHost.trim() || null,
    sshPort: Number(sshPort) || 22,
    sshUsername: sshUsername.trim() || null,
    sshKeyPath: sshKeyPath.trim() || null,
    sshPassword: sshPassword.length > 0 ? sshPassword : null,
    sshPassphrase: sshPassphrase.length > 0 ? sshPassphrase : null,
    notes: null,
  });

  const handleTest = async () => {
    setTesting(true);
    setTestBanner(null);
    try {
      const info = await api.testConnection(buildPayload());
      setTestBanner({
        ok: true,
        text: t("connections.testSuccess", {
          version: info.version.split("\n")[0].slice(0, 60),
          latency: info.latencyMs,
        }),
      });
    } catch (err) {
      setTestBanner({ ok: false, text: extractErrorMessage(err) });
    } finally {
      setTesting(false);
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setSaving(true);
    try {
      await api.saveConnection(buildPayload());
      await loadConnections();
      pushToast("success", t("connections.save"));
      handleClose();
    } catch (err) {
      setTestBanner({ ok: false, text: extractErrorMessage(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <dialog
      ref={dialogRef}
      className="panedb-dialog w-[640px]"
      aria-labelledby={titleId}
      onClose={handleClose}
      {...({ closedby: "closerequest" } as Record<string, string>)}
    >
      {/* Environment color accent bar */}
      <div className="h-[3px] w-full shrink-0" style={{ backgroundColor: colorHex }} />

      <div className="flex items-center justify-between border-b border-[var(--border-subtle)] px-5 py-3.5">
        <h1 id={titleId} className="m-0 text-[15px] font-semibold text-[var(--ink-primary)]">
          {editingConnection ? t("connections.edit") : t("connections.add")}
        </h1>
        <button
          type="button"
          onClick={handleClose}
          className="inline-flex h-7 w-7 items-center justify-center rounded-md text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
          aria-label={t("connections.cancel")}
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <form onSubmit={(e) => void handleSubmit(e)} className="flex flex-1 flex-col overflow-hidden">
        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {/* One-Click Connection URI Paste Parser */}
          {!editingConnection && (
            <div className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-2.5">
              <div className="mb-1.5 flex items-center gap-1.5 text-[11px] font-medium text-[var(--ink-secondary)]">
                <Link2 className="h-3.5 w-3.5 text-[var(--accent)]" />
                <span>{t("m4.uriTitle")}</span>
              </div>
              <div className="flex gap-1.5">
                <input
                  type="text"
                  value={uriInput}
                  onChange={(e) => setUriInput(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && uriInput.trim()) {
                      e.preventDefault();
                      void applyParsedUri(uriInput);
                    }
                  }}
                  placeholder={t("m4.uriPlaceholder")}
                  className="font-mono-tabular h-7.5 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
                />
                <button
                  type="button"
                  disabled={!uriInput.trim() || parsingUri}
                  onClick={() => void applyParsedUri(uriInput)}
                  className="inline-flex h-7.5 items-center gap-1 rounded bg-[var(--accent)] px-2.5 text-[11px] font-medium text-[var(--accent-ink)] hover:opacity-90 disabled:opacity-50"
                >
                  {parsingUri && <Loader2 className="h-3 w-3 animate-spin" />}
                  <span>{t("m4.uriParse")}</span>
                </button>
              </div>
            </div>
          )}

          {/* Engine Picker */}
          <div>
            <span className="mb-1.5 block text-[12px] font-medium text-[var(--ink-secondary)]">
              {t("connections.fields.kind")}
            </span>
            <div className="grid grid-cols-5 gap-2">
              {DB_OPTIONS.map((opt) => {
                const active = kind === opt.kind;
                return (
                  <button
                    key={opt.kind}
                    type="button"
                    disabled={!opt.ready}
                    onClick={() => handleKindSelect(opt.kind)}
                    className={`relative flex flex-col items-start rounded-lg border px-2.5 py-2 text-left transition-colors ${
                      active
                        ? "border-[var(--accent)] bg-[var(--bg-active)] text-[var(--ink-primary)]"
                        : opt.ready
                          ? "border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-[var(--ink-secondary)] hover:border-[var(--border-strong)]"
                          : "cursor-not-allowed border-[var(--border-subtle)] bg-[var(--bg-canvas)]/50 text-[var(--ink-muted)] opacity-60"
                    }`}
                  >
                    <span className="font-mono-tabular text-[11px] font-bold">{opt.badge}</span>
                    <span className="truncate-single mt-0.5 w-full text-[11px]">{opt.label}</span>
                    {!opt.ready && (
                      <span className="mt-0.5 rounded bg-[var(--bg-elevated)] px-1 text-[9px] text-[var(--ink-muted)]">
                        {t("connections.m2Soon")}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.name")}
              </span>
              <input
                type="text"
                required
                autoFocus
                value={name}
                onChange={(e) => setName(e.target.value)}
                className="h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.group")}
              </span>
              <input
                type="text"
                value={groupName}
                onChange={(e) => setGroupName(e.target.value)}
                placeholder="Work / Personal"
                className="h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
          </div>

          <div className="grid grid-cols-[1fr_110px] gap-3">
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.host")}
              </span>
              <input
                type="text"
                required
                value={host}
                onChange={(e) => setHost(e.target.value)}
                className="font-mono-tabular h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.port")}
              </span>
              <input
                type="number"
                required
                min={1}
                max={65535}
                value={port}
                onChange={(e) => setPort(Number(e.target.value))}
                className="font-mono-tabular h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.username")}
              </span>
              <input
                type="text"
                value={username}
                onChange={(e) => setUsername(e.target.value)}
                className="font-mono-tabular h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.password")}
              </span>
              <input
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={
                  editingConnection?.hasSavedPassword
                    ? t("connections.fields.passwordPlaceholderSaved")
                    : ""
                }
                className="h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
          </div>

          <div className="grid grid-cols-2 gap-3">
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.database")}
              </span>
              <input
                type="text"
                value={database}
                onChange={(e) => setDatabase(e.target.value)}
                className="font-mono-tabular h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              />
            </label>
            <label className="block">
              <span className="mb-1 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.sslMode")}
              </span>
              <select
                value={sslMode}
                onChange={(e) => setSslMode(e.target.value as SslMode)}
                className="h-8 w-full rounded-md border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 text-[13px] text-[var(--ink-primary)] focus:border-[var(--accent)] focus:outline-none"
              >
                {SSL_OPTIONS.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
            </label>
          </div>

          {/* Environment & Color */}
          <div className="grid grid-cols-[1fr_auto] items-end gap-3">
            <div>
              <span className="mb-1.5 block text-[12px] font-medium text-[var(--ink-secondary)]">
                {t("connections.fields.environment")}
              </span>
              <div className="flex gap-2">
                {ENV_OPTIONS.map((env) => {
                  const active = environment === env;
                  const swatch = envColorForTag(env);
                  return (
                    <button
                      key={env}
                      type="button"
                      onClick={() => handleEnvSelect(env)}
                      className={`inline-flex items-center gap-1.5 rounded-md border px-2.5 py-1 text-[12px] ${
                        active
                          ? "border-[var(--accent)] bg-[var(--bg-active)] font-medium text-[var(--ink-primary)]"
                          : "border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)]"
                      }`}
                    >
                      <span className="h-2 w-2 rounded-full" style={{ backgroundColor: swatch }} />
                      {t(`connections.env.${env}`)}
                    </button>
                  );
                })}
              </div>
            </div>
            <label className="flex items-center gap-2 text-[12px] text-[var(--ink-secondary)]">
              <span>{t("connections.fields.color")}</span>
              <input
                type="color"
                value={colorHex}
                onChange={(e) => setColorHex(e.target.value)}
                className="h-7 w-9 cursor-pointer rounded border border-[var(--border-subtle)] bg-transparent p-0.5"
              />
            </label>
          </div>

          {/* Built-in Pure-Rust SSH Tunnel (russh) */}
          <div className="space-y-2.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
            <label className="flex cursor-pointer items-center gap-2 text-[12px] font-medium text-[var(--ink-primary)]">
              <input
                type="checkbox"
                checked={sshEnabled}
                onChange={(e) => setSshEnabled(e.target.checked)}
                className="h-3.5 w-3.5"
              />
              <span>{t("m3.sshTitle")}</span>
            </label>
            {sshEnabled && (
              <div className="space-y-2.5 pt-1">
                <div className="grid grid-cols-[1fr_90px_1fr] gap-2">
                  <input
                    type="text"
                    value={sshHost}
                    onChange={(e) => setSshHost(e.target.value)}
                    placeholder={t("m3.sshHost")}
                    className="font-mono-tabular h-7.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                  <input
                    type="number"
                    value={sshPort}
                    onChange={(e) => setSshPort(Number(e.target.value))}
                    placeholder={t("m3.sshPort")}
                    className="font-mono-tabular h-7.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                  <input
                    type="text"
                    value={sshUsername}
                    onChange={(e) => setSshUsername(e.target.value)}
                    placeholder={t("m3.sshUser")}
                    className="font-mono-tabular h-7.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                </div>
                <div className="flex gap-2">
                  <input
                    type="text"
                    value={sshKeyPath}
                    onChange={(e) => setSshKeyPath(e.target.value)}
                    placeholder={t("m3.sshKeyPath")}
                    className="font-mono-tabular h-7.5 flex-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                  <button
                    type="button"
                    onClick={async () => {
                      const picked = await api.pickOpenFile("Select SSH Private Key", []);
                      if (picked) setSshKeyPath(picked);
                    }}
                    className="h-7.5 rounded border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 text-[11px] hover:bg-[var(--bg-hover)]"
                  >
                    Browse…
                  </button>
                </div>
                <div className="grid grid-cols-2 gap-2">
                  <input
                    type="password"
                    value={sshPassword}
                    onChange={(e) => setSshPassword(e.target.value)}
                    placeholder={t("m3.sshPassword")}
                    className="h-7.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                  <input
                    type="password"
                    value={sshPassphrase}
                    onChange={(e) => setSshPassphrase(e.target.value)}
                    placeholder={t("m3.sshPassphrase")}
                    className="h-7.5 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[12px]"
                  />
                </div>
              </div>
            )}
          </div>

          {/* Safety toggles */}
          <div className="space-y-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-3">
            <label className="flex cursor-pointer items-center gap-2 text-[12px] text-[var(--ink-primary)]">
              <input
                type="checkbox"
                checked={readOnly}
                onChange={(e) => setReadOnly(e.target.checked)}
                className="h-3.5 w-3.5"
              />
              <span>{t("connections.fields.readOnly")}</span>
            </label>
            <label className="flex cursor-pointer items-center gap-2 text-[12px] text-[var(--ink-secondary)]">
              <input
                type="checkbox"
                checked={mcpEnabled}
                onChange={(e) => setMcpEnabled(e.target.checked)}
                className="h-3.5 w-3.5"
              />
              <span>{t("connections.fields.mcpEnabled")}</span>
            </label>
            <label className="flex cursor-pointer items-center gap-2 text-[12px] text-[var(--ink-secondary)]">
              <input
                type="checkbox"
                checked={mcpMaskSensitive}
                onChange={(e) => setMcpMaskSensitive(e.target.checked)}
                className="h-3.5 w-3.5"
              />
              <span>{t("connections.fields.mcpMask")}</span>
            </label>
          </div>

          {testBanner && (
            <div
              className={`selectable flex items-start gap-2 rounded-md border px-3 py-2 text-[12px] ${
                testBanner.ok
                  ? "border-[var(--ok)]/40 bg-[var(--ok-bg)] text-[var(--ok)]"
                  : "border-[var(--danger)]/40 bg-[var(--danger-bg)] text-[var(--danger)]"
              }`}
            >
              {testBanner.ok ? (
                <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0" />
              ) : (
                <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0" />
              )}
              <span className="break-all">{testBanner.text}</span>
            </div>
          )}
        </div>

        <div className="flex items-center justify-between border-t border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-5 py-3">
          <button
            type="button"
            disabled={testing}
            onClick={() => void handleTest()}
            className="inline-flex h-8 items-center gap-1.5 rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 text-[12px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] disabled:opacity-60"
          >
            {testing ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <Zap className="h-3.5 w-3.5 text-[var(--accent)]" />
            )}
            <span>{testing ? t("connections.testing") : t("connections.test")}</span>
          </button>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={handleClose}
              className="inline-flex h-8 items-center rounded-md px-3 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            >
              {t("connections.cancel")}
            </button>
            <button
              type="submit"
              disabled={saving}
              className="inline-flex h-8 items-center gap-1.5 rounded-md bg-[var(--accent)] px-4 text-[12px] font-medium text-[var(--accent-ink)] hover:opacity-90 disabled:opacity-60"
            >
              {saving && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
              <span>{t("connections.save")}</span>
            </button>
          </div>
        </div>
      </form>
    </dialog>
  );
}
