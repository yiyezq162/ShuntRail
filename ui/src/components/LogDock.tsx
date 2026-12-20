import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowDownToLine,
  Copy,
  Download,
  Loader2,
  PanelRightClose,
  Terminal,
  Trash2,
} from "lucide-react";
import {
  LOG_FILTER_OPTIONS,
  getLogLevelMeta,
  getLogSourceLabel,
} from "../lib/logMap";
import { cn, formatLogTimestamp } from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Button } from "./ui/button";

export function LogDock() {
  const isTauri = useAppStore((s) => s.isTauri);
  const logDockOpen = useAppStore((s) => s.logDockOpen);
  const logs = useAppStore((s) => s.logs);
  const logLevelFilter = useAppStore((s) => s.logLevelFilter);
  const logAutoScroll = useAppStore((s) => s.logAutoScroll);

  const setLogDockOpen = useAppStore((s) => s.setLogDockOpen);
  const setLogLevelFilter = useAppStore((s) => s.setLogLevelFilter);
  const setLogAutoScroll = useAppStore((s) => s.setLogAutoScroll);
  const clearLogs = useAppStore((s) => s.clearLogs);
  const exportDiagnosticLogs = useAppStore((s) => s.exportDiagnosticLogs);
  const pushToast = useAppStore((s) => s.pushToast);

  const [exporting, setExporting] = useState(false);
  const scrollContainerRef = useRef<HTMLDivElement>(null);

  const filteredLogs = useMemo(() => {
    if (logLevelFilter === "ALL") return logs;
    return logs.filter((entry) => entry.level === logLevelFilter);
  }, [logs, logLevelFilter]);

  async function handleCopyLogs() {
    if (filteredLogs.length === 0) {
      pushToast("info", "当前暂无可复制的日志");
      return;
    }
    const text = filteredLogs
      .map((entry) => {
        const levelMeta = getLogLevelMeta(entry.level);
        const sourceLabel = getLogSourceLabel(entry.source);
        return `[${formatLogTimestamp(entry.ts_ms)}] [${levelMeta.zh}] [${sourceLabel}] ${entry.message}`;
      })
      .join("\n");
    try {
      await navigator.clipboard.writeText(text);
      pushToast("success", `已复制 ${filteredLogs.length} 条日志`);
    } catch {
      pushToast("error", "复制到剪贴板失败");
    }
  }

  async function handleExportLogs() {
    if (!isTauri || exporting) return;
    setExporting(true);
    try {
      await exportDiagnosticLogs();
    } finally {
      setExporting(false);
    }
  }

  useEffect(() => {
    if (!logAutoScroll || !logDockOpen) return;
    const el = scrollContainerRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
  }, [filteredLogs.length, logAutoScroll, logDockOpen]);

  if (!logDockOpen) {
    return null;
  }

  return (
    <aside className="panel-surface w-[340px] shrink-0 overflow-hidden flex flex-col min-h-0">
      {/* Header */}
      <div className="h-9 shrink-0 border-b border-border bg-surface-subtle/80 px-2.5 flex items-center justify-between gap-1.5">
        <div className="flex items-center gap-2 min-w-0">
          <Terminal className="h-3.5 w-3.5 text-primary/85 shrink-0" />
          <span className="text-[12px] font-semibold text-foreground truncate">
            实时日志流
          </span>
          <span className="rounded bg-card px-1.5 py-0.5 font-mono text-[10px] font-medium leading-none tabular-nums text-muted-foreground ring-1 ring-border">
            {filteredLogs.length}/{logs.length}
          </span>
        </div>

        <div className="flex items-center gap-0.5 shrink-0">
          <button
            type="button"
            role="switch"
            aria-checked={logAutoScroll}
            onClick={() => setLogAutoScroll(!logAutoScroll)}
            title={logAutoScroll ? "已开启自动滚动到底部" : "已暂停自动滚动"}
            className={cn(
              "inline-flex h-6 items-center gap-1 rounded-md px-1.5 text-[10.5px] font-medium transition-colors duration-150 cursor-pointer",
              logAutoScroll
                ? "bg-primary/10 text-primary ring-1 ring-inset ring-primary/25 dark:bg-primary/18 dark:text-blue-300"
                : "text-muted-foreground hover:bg-muted hover:text-foreground",
            )}
          >
            <ArrowDownToLine className="h-3 w-3" />
            <span>跟随</span>
          </button>

          <Button
            variant="ghost"
            size="icon"
            onClick={() => void handleCopyLogs()}
            title="复制当前日志"
            aria-label="复制当前日志"
            className="h-6 w-6 text-muted-foreground hover:text-foreground"
          >
            <Copy className="h-3 w-3" />
          </Button>

          <Button
            variant="ghost"
            size="icon"
            onClick={() => void handleExportLogs()}
            disabled={!isTauri || exporting}
            title="导出脱敏日志文件"
            aria-label="导出脱敏日志文件"
            className="h-6 w-6 text-muted-foreground hover:text-foreground"
          >
            {exporting ? (
              <Loader2 className="h-3 w-3 animate-spin" />
            ) : (
              <Download className="h-3 w-3" />
            )}
          </Button>

          <Button
            variant="ghost"
            size="icon"
            onClick={clearLogs}
            title="清空日志缓冲"
            aria-label="清空日志缓冲"
            className="h-6 w-6 text-muted-foreground hover:text-destructive"
          >
            <Trash2 className="h-3 w-3" />
          </Button>

          <Button
            variant="ghost"
            size="icon"
            onClick={() => setLogDockOpen(false)}
            title="收起日志面板"
            aria-label="收起日志面板"
            className="h-6 w-6 text-muted-foreground hover:text-foreground"
          >
            <PanelRightClose className="h-3.5 w-3.5" />
          </Button>
        </div>
      </div>

      {/* Segmented Level Filter Bar */}
      <div className="shrink-0 border-b border-border bg-card px-2.5 py-1.5">
        <div
          className="grid grid-cols-5 gap-0.5 rounded-lg bg-surface-subtle p-0.5 ring-1 ring-inset ring-border"
          role="group"
          aria-label="日志级别过滤"
        >
          {LOG_FILTER_OPTIONS.map((opt) => {
            const active = logLevelFilter === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                onClick={() => setLogLevelFilter(opt.value)}
                className={cn(
                  "h-5.5 rounded-md text-[10.5px] font-medium transition-all duration-150 cursor-pointer",
                  active
                    ? "bg-card text-foreground shadow-2xs ring-1 ring-border"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {opt.label}
              </button>
            );
          })}
        </div>
      </div>

      {/* Log Stream Body */}
      <div
        ref={scrollContainerRef}
        className="flex-1 min-h-0 overflow-y-auto px-2 py-2 font-mono text-[11px] leading-[1.45] select-text space-y-1 bg-card"
      >
        {filteredLogs.length === 0 ? (
          <div className="flex h-full min-h-[120px] flex-col items-center justify-center gap-1.5 text-center font-sans text-[11.5px] text-muted-foreground">
            <Terminal className="h-4.5 w-4.5 text-muted-foreground/45" />
            <span>
              {logs.length === 0
                ? "等待后端日志事件流入..."
                : "当前级别过滤下暂无日志"}
            </span>
          </div>
        ) : (
          filteredLogs.map((entry) => {
            const levelMeta = getLogLevelMeta(entry.level);
            const sourceLabel = getLogSourceLabel(entry.source);
            return (
              <div
                key={entry.id}
                className="group rounded-md px-1.5 py-1 transition-colors duration-100 hover:bg-surface-subtle/90"
              >
                <div className="flex items-center gap-1.5 mb-0.5">
                  <span
                    className={cn(
                      "h-1.5 w-1.5 rounded-full shrink-0",
                      levelMeta.dotClass,
                    )}
                    aria-hidden="true"
                  />
                  <span
                    className={cn(
                      "shrink-0 rounded px-1 py-[1px] font-sans text-[9.5px] font-medium leading-none",
                      levelMeta.badgeClass,
                    )}
                  >
                    {levelMeta.zh}
                  </span>
                  <span className="shrink-0 rounded bg-muted px-1 py-[1px] font-sans text-[9.5px] font-medium leading-none text-muted-foreground">
                    {sourceLabel}
                  </span>
                  <span className="ml-auto shrink-0 text-[10px] text-muted-foreground/75 tabular-nums">
                    {formatLogTimestamp(entry.ts_ms)}
                  </span>
                </div>
                <div
                  className={cn(
                    "pl-3 break-words text-[11px] leading-[1.45]",
                    levelMeta.textClass,
                  )}
                >
                  {entry.message}
                </div>
              </div>
            );
          })
        )}
      </div>
    </aside>
  );
}
