import { useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Bookmark,
  Bot,
  Columns2,
  Database,
  EyeOff,
  FileCode2,
  FileSpreadsheet,
  GitCompareArrows,
  History,
  Languages,
  Link2,
  Moon,
  Plus,
  Search,
  Terminal,
} from "lucide-react";
import { useAppStore } from "../../stores/appStore";
import { api, isTauriRuntime } from "../../lib/ipc";
import type { SqlSnippet } from "../../types/panedb";

interface PaletteItem {
  id: string;
  group: string;
  label: string;
  hint?: string;
  icon: React.ReactNode;
  run: () => void;
}

export function CommandPalette() {
  const { t } = useTranslation();
  const titleId = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const {
    commandPaletteOpen,
    setCommandPaletteOpen,
    connections,
    mountedFiles,
    connectTo,
    selectConnection,
    openConnectionModal,
    openQueryPane,
    openTablePane,
    openMcpCenterPane,
    openTimeCapsulePane,
    openDiffPane,
    togglePrivacyMask,
    cycleThemeMode,
    toggleLanguage,
    mountLocalFileByDialog,
  } = useAppStore();

  const [query, setQuery] = useState("");
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [snippets, setSnippets] = useState<SqlSnippet[]>([]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (commandPaletteOpen) {
      setQuery("");
      setSelectedIndex(0);
      if (isTauriRuntime()) {
        void api.listSqlSnippets(null).then(setSnippets).catch(() => {});
      }
      if (!dialog.open) dialog.showModal();
      window.setTimeout(() => inputRef.current?.focus(), 0);
    } else if (dialog.open) {
      dialog.close();
    }
  }, [commandPaletteOpen]);

  const close = () => {
    if (dialogRef.current) dialogRef.current.returnValue = "";
    setCommandPaletteOpen(false);
  };

  const allItems = useMemo<PaletteItem[]>(() => {
    const items: PaletteItem[] = [
      {
        id: "cmd:new-conn",
        group: "Commands",
        label: `> new — ${t("connections.add")}`,
        icon: <Plus className="h-3.5 w-3.5 text-[var(--accent)]" />,
        run: () => openConnectionModal(null),
      },
      {
        id: "cmd:new-query",
        group: "Commands",
        label: `> query — ${t("app.newQuery")}`,
        hint: "Ctrl+N",
        icon: <FileCode2 className="h-3.5 w-3.5 text-[var(--accent)]" />,
        run: () => openQueryPane(),
      },
      {
        id: "cmd:split",
        group: "Commands",
        label: `> split — ${t("app.splitPane")}`,
        icon: <Columns2 className="h-3.5 w-3.5 text-[var(--accent)]" />,
        run: () => openQueryPane(undefined, true),
      },
      {
        id: "cmd:diff",
        group: "Commands",
        label: `> diff — ${t("m4.diffTitle")} (Schema & Data Diff)`,
        icon: <GitCompareArrows className="h-3.5 w-3.5 text-[var(--accent)]" />,
        run: () => openDiffPane(),
      },
      {
        id: "cmd:mask",
        group: "Commands",
        label: `> mask — ${t("app.privacyMaskTooltip")}`,
        icon: <EyeOff className="h-3.5 w-3.5 text-[var(--warn)]" />,
        run: () => void togglePrivacyMask(),
      },
      {
        id: "cmd:mcp",
        group: "Commands",
        label: `> mcp — ${t("mcp.title")}`,
        icon: <Bot className="h-3.5 w-3.5 text-[var(--ok)]" />,
        run: () => openMcpCenterPane(),
      },
      {
        id: "cmd:capsule",
        group: "Commands",
        label: `> capsule — ${t("capsule.title")}`,
        icon: <History className="h-3.5 w-3.5 text-[var(--accent)]" />,
        run: () => openTimeCapsulePane(),
      },
      {
        id: "cmd:mount",
        group: "Commands",
        label: `> mount — ${t("m3.mountFile")} (CSV / JSON / Parquet)`,
        icon: <FileSpreadsheet className="h-3.5 w-3.5 text-sky-500" />,
        run: () => void mountLocalFileByDialog(),
      },
      {
        id: "cmd:theme",
        group: "Commands",
        label: "> theme — Cycle Light / Dark / System",
        icon: <Moon className="h-3.5 w-3.5 text-[var(--ink-secondary)]" />,
        run: () => cycleThemeMode(),
      },
      {
        id: "cmd:lang",
        group: "Commands",
        label: "> lang — Switch 中文 / English",
        icon: <Languages className="h-3.5 w-3.5 text-[var(--ink-secondary)]" />,
        run: () => toggleLanguage(),
      },
    ];

    for (const conn of connections) {
      items.push({
        id: `conn:${conn.id}`,
        group: "Connections",
        label: conn.name,
        hint: `${conn.host}:${conn.port} · ${conn.connected ? "Connected" : "Connect"}`,
        icon: <Database className="h-3.5 w-3.5 text-[var(--ok)]" />,
        run: () => {
          selectConnection(conn.id);
          if (!conn.connected) void connectTo(conn.id);
        },
      });
    }

    for (const file of mountedFiles) {
      items.push({
        id: `local:${file.tableName}`,
        group: "Local Files",
        label: file.tableName,
        hint: `${file.format.toUpperCase()} · ${file.filePath}`,
        icon: <FileSpreadsheet className="h-3.5 w-3.5 text-sky-500" />,
        run: () =>
          openTablePane({
            connectionId: "__local_files__",
            database: "local",
            schema: null,
            table: file.tableName,
          }),
      });
    }

    for (const snp of snippets) {
      items.push({
        id: `snp:${snp.id}`,
        group: "SQL Snippets",
        label: snp.title,
        hint: snp.sql.slice(0, 60),
        icon: <Bookmark className="h-3.5 w-3.5 text-[var(--warn)]" />,
        run: () =>
          openQueryPane({
            connectionId: snp.connectionId ?? undefined,
            initialSql: snp.sql,
          }),
      });
    }

    return items;
  }, [
    connections,
    mountedFiles,
    snippets,
    t,
    openConnectionModal,
    openQueryPane,
    togglePrivacyMask,
    openMcpCenterPane,
    openTimeCapsulePane,
    openDiffPane,
    mountLocalFileByDialog,
    cycleThemeMode,
    toggleLanguage,
    selectConnection,
    connectTo,
    openTablePane,
  ]);

  const looksLikeUri = useMemo(() => {
    const trimmed = query.trim();
    return (
      /^(postgres|postgresql|mysql|mariadb|mssql|sqlserver|rediss?|mongodb(\+srv)?):\/\//i.test(
        trimmed,
      ) || (/^(server|data source)=/i.test(trimmed) && trimmed.includes(";"))
    );
  }, [query]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const uriItems: PaletteItem[] = looksLikeUri
      ? [
          {
            id: "cmd:parse-uri",
            group: "Connection URI",
            label: t("m4.uriPaletteAction"),
            hint: query.trim().slice(0, 60),
            icon: <Link2 className="h-3.5 w-3.5 text-[var(--ok)]" />,
            run: () => openConnectionModal(null, query.trim()),
          },
        ]
      : [];
    if (!q) return allItems;
    const matched = allItems.filter(
      (item) =>
        item.label.toLowerCase().includes(q) ||
        (item.hint?.toLowerCase().includes(q) ?? false) ||
        item.group.toLowerCase().includes(q),
    );
    return [...uriItems, ...matched];
  }, [allItems, query, looksLikeUri, openConnectionModal, t]);

  useEffect(() => {
    setSelectedIndex(0);
  }, [query]);

  const executeItem = (item: PaletteItem) => {
    close();
    item.run();
  };

  return (
    <dialog
      ref={dialogRef}
      className="panedb-dialog w-[580px]"
      aria-labelledby={titleId}
      onClose={close}
      {...({ closedby: "any" } as Record<string, string>)}
    >
      <h1 id={titleId} className="sr-only">
        Command Palette
      </h1>
      <div className="flex items-center gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2.5">
        <Search className="h-4 w-4 shrink-0 text-[var(--accent)]" />
        <input
          ref={inputRef}
          type="text"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "ArrowDown") {
              e.preventDefault();
              setSelectedIndex((i) => Math.min(i + 1, Math.max(filtered.length - 1, 0)));
            } else if (e.key === "ArrowUp") {
              e.preventDefault();
              setSelectedIndex((i) => Math.max(i - 1, 0));
            } else if (e.key === "Enter" && filtered[selectedIndex]) {
              e.preventDefault();
              executeItem(filtered[selectedIndex]);
            }
          }}
          placeholder={t("m3.palettePlaceholder")}
          className="h-7 flex-1 bg-transparent text-[13px] text-[var(--ink-primary)] outline-none placeholder:text-[var(--ink-muted)]"
        />
        <kbd className="font-mono-tabular rounded border border-[var(--border-subtle)] bg-[var(--bg-elevated)] px-1.5 py-0.5 text-[10px] text-[var(--ink-muted)]">
          ESC
        </kbd>
      </div>

      <div className="max-h-[380px] overflow-y-auto p-1.5">
        {filtered.length === 0 ? (
          <div className="flex items-center justify-center gap-2 py-8 text-[12px] text-[var(--ink-muted)]">
            <Terminal className="h-4 w-4" />
            <span>No matching commands or objects</span>
          </div>
        ) : (
          filtered.map((item, idx) => (
            <button
              key={item.id}
              type="button"
              onMouseEnter={() => setSelectedIndex(idx)}
              onClick={() => executeItem(item)}
              className={`flex w-full items-center justify-between gap-3 rounded-md px-2.5 py-2 text-left text-[12px] ${
                idx === selectedIndex
                  ? "bg-[var(--bg-active)] text-[var(--ink-primary)]"
                  : "text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
              }`}
            >
              <span className="flex min-w-0 items-center gap-2">
                {item.icon}
                <span className="truncate-single font-medium">{item.label}</span>
              </span>
              <span className="truncate-single font-mono-tabular max-w-[200px] shrink-0 text-[11px] text-[var(--ink-muted)]">
                {item.hint ?? item.group}
              </span>
            </button>
          ))
        )}
      </div>
    </dialog>
  );
}
