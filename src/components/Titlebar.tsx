import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  Bot,
  Columns2,
  Eye,
  EyeOff,
  FileCode2,
  GitCompareArrows,
  History,
  Languages,
  Lock,
  Minus,
  Monitor,
  Moon,
  PanelRight,
  Search,
  Square,
  Sun,
  X,
} from "lucide-react";
import { useAppStore } from "../stores/appStore";
import { envColorForTag } from "../types/panedb";
import { isTauriRuntime } from "../lib/ipc";

export function Titlebar() {
  const { t } = useTranslation();
  const {
    connections,
    activeConnectionId,
    themeMode,
    cycleThemeMode,
    language,
    toggleLanguage,
    privacyMaskEnabled,
    togglePrivacyMask,
    inspectorOpen,
    setInspectorOpen,
    openQueryPane,
    mcpStatus,
    openMcpCenterPane,
    openTimeCapsulePane,
    openDiffPane,
    setCommandPaletteOpen,
  } = useAppStore();

  const [maximized, setMaximized] = useState(false);

  const activeConn = connections.find((c) => c.id === activeConnectionId) ?? null;

  useEffect(() => {
    if (!isTauriRuntime()) return;
    const win = getCurrentWindow();
    void win.isMaximized().then(setMaximized).catch(() => {});
    const unlistenPromise = win.onResized(() => {
      void win.isMaximized().then(setMaximized).catch(() => {});
    });
    return () => {
      void unlistenPromise.then((fn) => fn());
    };
  }, []);

  const handleMinimize = () => {
    if (isTauriRuntime()) void getCurrentWindow().minimize();
  };

  const handleToggleMaximize = async () => {
    if (!isTauriRuntime()) return;
    const win = getCurrentWindow();
    await win.toggleMaximize();
    setMaximized(await win.isMaximized());
  };

  const handleClose = () => {
    if (isTauriRuntime()) void getCurrentWindow().close();
  };

  const ThemeIcon = themeMode === "dark" ? Moon : themeMode === "light" ? Sun : Monitor;
  const themeLabel =
    themeMode === "dark"
      ? t("app.themeDark")
      : themeMode === "light"
        ? t("app.themeLight")
        : t("app.themeSystem");

  return (
    <header
      className="flex h-[38px] shrink-0 items-center justify-between border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] pl-3 select-none"
      data-tauri-drag-region
    >
      {/* Left: Brand mark + active connection pill */}
      <div className="flex min-w-0 items-center gap-2.5" data-tauri-drag-region>
        <div className="flex items-center gap-2" data-tauri-drag-region>
          <svg
            width="18"
            height="18"
            viewBox="0 0 24 24"
            fill="none"
            aria-hidden="true"
            className="shrink-0"
          >
            <rect width="24" height="24" rx="5.5" fill="var(--accent)" />
            <rect x="4.5" y="4.5" width="5" height="15" rx="1.2" fill="#ECF4FF" />
            <rect x="11.2" y="4.5" width="8.3" height="7.5" rx="1.2" fill="#FFFFFF" />
            <rect x="11.2" y="13.5" width="8.3" height="6" rx="1.2" fill="#7DD3FC" />
          </svg>
          <span className="text-[13px] font-semibold tracking-tight text-[var(--ink-primary)]">
            PaneDB
          </span>
        </div>

        {activeConn && (
          <div className="flex min-w-0 items-center gap-1.5 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-0.5 text-[12px]">
            <span
              className="h-2 w-2 shrink-0 rounded-full"
              style={{ backgroundColor: envColorForTag(activeConn.environment, activeConn.colorHex) }}
            />
            <span className="truncate-single max-w-[180px] font-medium text-[var(--ink-primary)]">
              {activeConn.name}
            </span>
            <span className="rounded bg-[var(--bg-elevated)] px-1 py-px text-[10px] font-medium text-[var(--ink-secondary)]">
              {t(`connections.env.${activeConn.environment}`)}
            </span>
            {activeConn.readOnly && (
              <span
                className="inline-flex items-center gap-0.5 rounded bg-[var(--warn-bg)] px-1 py-px text-[10px] font-medium text-[var(--warn)]"
                title={t("grid.readOnlyBanner")}
              >
                <Lock className="h-2.5 w-2.5" />
                RO
              </span>
            )}
          </div>
        )}
      </div>

      {/* Right: Workbench controls + Windows window buttons */}
      <div className="flex h-full items-center">
        <div className="mr-2 flex items-center gap-1">
          <button
            type="button"
            onClick={() => setCommandPaletteOpen(true)}
            className="inline-flex h-6.5 items-center gap-1.5 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11px] text-[var(--ink-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--ink-primary)]"
            title="Command Palette (Ctrl+K)"
          >
            <Search className="h-3 w-3" />
            <kbd className="font-mono-tabular text-[10px]">Ctrl+K</kbd>
          </button>

          <button
            type="button"
            onClick={() => openQueryPane()}
            className="inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-[12px] font-medium text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
            title={`${t("app.newQuery")} (Ctrl+N)`}
          >
            <FileCode2 className="h-3.5 w-3.5 text-[var(--accent)]" />
            <span>{t("app.newQuery")}</span>
          </button>

          <button
            type="button"
            onClick={() => openQueryPane(undefined, true)}
            className="inline-flex h-7 items-center gap-1 rounded-md px-2 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            title={t("app.splitPane")}
          >
            <Columns2 className="h-3.5 w-3.5" />
          </button>

          <button
            type="button"
            onClick={() => openDiffPane()}
            className="inline-flex h-7 items-center gap-1 rounded-md px-2 text-[12px] text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            title={t("m4.diffTitle")}
            aria-label={t("m4.diffTitle")}
          >
            <GitCompareArrows className="h-3.5 w-3.5" />
          </button>

          <div className="mx-1 h-4 w-px bg-[var(--border-subtle)]" />

          <button
            type="button"
            onClick={openMcpCenterPane}
            className={`relative inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-[12px] font-medium transition-colors ${
              mcpStatus?.running
                ? "bg-[var(--ok-bg)] text-[var(--ok)] ring-1 ring-[var(--ok)]/35"
                : "text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            }`}
            title={t("mcp.title")}
          >
            <Bot className="h-3.5 w-3.5" />
            <span>{mcpStatus?.running ? t("mcp.serverOn") : t("mcp.serverOff")}</span>
            {(mcpStatus?.pendingProposalCount ?? 0) > 0 && (
              <span className="font-mono-tabular inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-[var(--danger)] px-1 text-[10px] font-bold text-white">
                {mcpStatus!.pendingProposalCount}
              </span>
            )}
          </button>

          <button
            type="button"
            onClick={openTimeCapsulePane}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            title={t("capsule.title")}
            aria-label={t("capsule.title")}
          >
            <History className="h-3.5 w-3.5" />
          </button>

          <button
            type="button"
            onClick={() => void togglePrivacyMask()}
            className={`inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-[12px] font-medium transition-colors ${
              privacyMaskEnabled
                ? "bg-[var(--warn-bg)] text-[var(--warn)] ring-1 ring-[var(--warn)]/40"
                : "text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            }`}
            title={t("app.privacyMaskTooltip")}
          >
            {privacyMaskEnabled ? (
              <EyeOff className="h-3.5 w-3.5" />
            ) : (
              <Eye className="h-3.5 w-3.5" />
            )}
            <span>{privacyMaskEnabled ? t("app.privacyMaskOn") : t("app.privacyMaskOff")}</span>
          </button>

          <button
            type="button"
            onClick={cycleThemeMode}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            title={themeLabel}
            aria-label={themeLabel}
          >
            <ThemeIcon className="h-3.5 w-3.5" />
          </button>

          <button
            type="button"
            onClick={toggleLanguage}
            className="inline-flex h-7 items-center gap-1 rounded-md px-1.5 text-[11px] font-medium text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            title="Switch Language / 切换语言"
          >
            <Languages className="h-3.5 w-3.5" />
            <span>{language === "zh-CN" ? "中" : "EN"}</span>
          </button>

          <button
            type="button"
            onClick={() => setInspectorOpen(!inspectorOpen)}
            className={`inline-flex h-7 w-7 items-center justify-center rounded-md ${
              inspectorOpen
                ? "bg-[var(--bg-active)] text-[var(--accent)]"
                : "text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            }`}
            title={t("app.toggleInspector")}
            aria-label={t("app.toggleInspector")}
          >
            <PanelRight className="h-3.5 w-3.5" />
          </button>
        </div>

        {/* Native Windows 11 caption buttons */}
        <div className="flex h-full items-stretch border-l border-[var(--border-subtle)]">
          <button
            type="button"
            onClick={handleMinimize}
            className="flex w-[44px] items-center justify-center text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            aria-label="Minimize"
          >
            <Minus className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => void handleToggleMaximize()}
            className="flex w-[44px] items-center justify-center text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]"
            aria-label={maximized ? "Restore" : "Maximize"}
          >
            <Square className="h-3 w-3" />
          </button>
          <button
            type="button"
            onClick={handleClose}
            className="flex w-[44px] items-center justify-center text-[var(--ink-secondary)] hover:bg-[#d1242f] hover:text-white"
            aria-label="Close"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </div>
    </header>
  );
}
