import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlertCircle,
  ArrowDownToLine,
  CheckCircle2,
  ExternalLink,
  Loader2,
  RefreshCw,
  X,
} from "lucide-react";
import {
  GITHUB_RELEASES_PAGE_URL,
  formatBytesCompact,
} from "../lib/updater";
import { cn } from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Button } from "./ui/button";

export function UpdateEntryButton() {
  const isTauri = useAppStore((s) => s.isTauri);
  const updateInfo = useAppStore((s) => s.updateInfo);
  const updateChecking = useAppStore((s) => s.updateChecking);
  const updateProgress = useAppStore((s) => s.updateProgress);
  const updateError = useAppStore((s) => s.updateError);
  const checkAppUpdate = useAppStore((s) => s.checkAppUpdate);
  const installAppUpdate = useAppStore((s) => s.installAppUpdate);
  const clearUpdateError = useAppStore((s) => s.clearUpdateError);

  const [open, setOpen] = useState(false);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState<{ top: number; left: number } | null>(null);

  const hasUpdate = updateInfo?.has_update === true;
  const stage = updateProgress?.stage ?? "idle";
  const isBusy =
    stage === "downloading" ||
    stage === "installing" ||
    stage === "restarting";
  const hasError = stage === "error" || Boolean(updateError);
  const shouldShowEntry = hasUpdate || isBusy;

  useLayoutEffect(() => {
    if (!open) {
      setPos(null);
      return;
    }
    const compute = () => {
      const trigger = triggerRef.current;
      if (!trigger) return;
      const rect = trigger.getBoundingClientRect();
      const popWidth = popoverRef.current?.offsetWidth ?? 336;
      const margin = 8;
      const top = Math.max(margin, rect.bottom + 6);
      const left = Math.max(
        margin,
        Math.min(rect.right - popWidth, window.innerWidth - popWidth - margin),
      );
      setPos({ top, left });
    };
    compute();
    window.addEventListener("resize", compute);
    return () => window.removeEventListener("resize", compute);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (triggerRef.current?.contains(target)) return;
      if (popoverRef.current?.contains(target)) return;
      setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpen(false);
    };
    document.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open]);

  if (!shouldShowEntry || !updateInfo) {
    return null;
  }

  const manualDownloadUrl =
    updateInfo.download_url ??
    updateInfo.release_url ??
    GITHUB_RELEASES_PAGE_URL;
  const canInAppInstall =
    isTauri && updateInfo.supports_in_app_install !== false;
  const percent =
    updateProgress?.percent !== null && updateProgress?.percent !== undefined
      ? updateProgress.percent
      : updateProgress?.total_bytes
        ? Math.min(
            100,
            Math.round(
              (updateProgress.downloaded_bytes / updateProgress.total_bytes) *
                100,
            ),
          )
        : null;

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        onClick={() => setOpen((prev) => !prev)}
        aria-label={`应用更新 v${updateInfo.latest_version}`}
        aria-expanded={open}
        title={`发现新版本 v${updateInfo.latest_version}（当前 v${updateInfo.current_version}），点击查看并更新`}
        className={cn(
          "inline-flex h-7 items-center gap-1.5 rounded-lg border px-2.5 text-[11.5px] font-medium transition-colors cursor-pointer whitespace-nowrap",
          hasError
            ? "border-rose-500/40 bg-rose-500/12 text-rose-700 hover:bg-rose-500/18 dark:text-rose-300"
            : "border-primary/40 bg-primary/12 text-primary hover:bg-primary/18 dark:border-blue-400/40 dark:bg-blue-500/18 dark:text-blue-200",
        )}
      >
        {isBusy ? (
          <Loader2 className="h-3 w-3 animate-spin shrink-0" />
        ) : hasError ? (
          <AlertCircle className="h-3 w-3 shrink-0" />
        ) : (
          <ArrowDownToLine className="h-3 w-3 shrink-0" />
        )}
        <span>
          {isBusy
            ? percent !== null
              ? `更新中 ${percent}%`
              : "更新中..."
            : hasError
              ? "更新失败"
              : `更新 v${updateInfo.latest_version}`}
        </span>
      </button>

      {open &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={popoverRef}
            role="dialog"
            aria-label="应用更新"
            style={{
              position: "fixed",
              top: pos?.top ?? -9999,
              left: pos?.left ?? -9999,
              visibility: pos ? "visible" : "hidden",
            }}
            className="popover-surface z-50 w-[336px] rounded-xl border border-border-strong bg-card p-3.5 text-xs shadow-xl flex flex-col gap-2.5"
          >
            <div className="flex items-start justify-between gap-2">
              <div className="min-w-0">
                <div className="font-semibold text-foreground text-[13px]">
                  发现新版本 v{updateInfo.latest_version}
                </div>
                <div className="font-mono text-[11px] text-muted-foreground mt-0.5 tabular-nums">
                  当前 v{updateInfo.current_version} → 最新 v
                  {updateInfo.latest_version}
                </div>
              </div>
              <button
                type="button"
                aria-label="关闭更新窗口"
                onClick={() => setOpen(false)}
                className="rounded p-1 text-muted-foreground hover:bg-muted hover:text-foreground cursor-pointer"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>

            {updateInfo.release_notes ? (
              <div className="max-h-28 overflow-y-auto rounded-md bg-surface-subtle/80 p-2 text-[11px] leading-relaxed text-muted-foreground whitespace-pre-wrap select-text ring-1 ring-inset ring-border">
                {updateInfo.release_notes}
              </div>
            ) : null}

            {updateProgress && stage !== "idle" && stage !== "error" ? (
              <div className="flex flex-col gap-1.5 rounded-md bg-primary/[0.06] p-2 ring-1 ring-inset ring-primary/25">
                <div className="flex items-center justify-between gap-2 text-[11px]">
                  <span className="flex items-center gap-1.5 font-medium text-foreground">
                    {stage === "done" ? (
                      <CheckCircle2 className="h-3.5 w-3.5 text-emerald-500" />
                    ) : (
                      <Loader2 className="h-3.5 w-3.5 animate-spin text-primary" />
                    )}
                    <span>{updateProgress.message}</span>
                  </span>
                  {percent !== null ? (
                    <span className="font-mono font-semibold text-primary tabular-nums">
                      {percent}%
                    </span>
                  ) : null}
                </div>
                <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                  <div
                    className={cn(
                      "h-full rounded-full bg-primary transition-all duration-200",
                      percent === null && "w-1/2 animate-pulse",
                    )}
                    style={
                      percent !== null ? { width: `${percent}%` } : undefined
                    }
                  />
                </div>
                {updateProgress.downloaded_bytes > 0 ? (
                  <div className="font-mono text-[10px] text-muted-foreground tabular-nums">
                    {formatBytesCompact(updateProgress.downloaded_bytes)}
                    {updateProgress.total_bytes
                      ? ` / ${formatBytesCompact(updateProgress.total_bytes)}`
                      : ""}
                  </div>
                ) : null}
              </div>
            ) : null}

            {hasError ? (
              <div
                role="alert"
                className="flex items-start gap-1.5 rounded-md border border-rose-500/35 bg-rose-500/10 px-2.5 py-2 text-[11px] text-rose-700 dark:text-rose-300"
              >
                <AlertCircle className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                <span className="min-w-0 flex-1 break-words">
                  {updateError ?? updateProgress?.message ?? "更新过程出现错误"}
                </span>
              </div>
            ) : null}

            <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border pt-2.5">
              <a
                href={manualDownloadUrl}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1 text-[11px] font-medium text-muted-foreground hover:text-foreground underline-offset-2 hover:underline"
              >
                <ExternalLink className="h-3 w-3" />
                <span>手动下载</span>
              </a>

              <div className="flex items-center gap-1.5">
                <Button
                  type="button"
                  variant="ghost"
                  size="xs"
                  disabled={updateChecking || isBusy}
                  onClick={() => {
                    clearUpdateError();
                    void checkAppUpdate({ silent: false });
                  }}
                  title="重新检查最新版本"
                  className="h-7 px-2"
                >
                  <RefreshCw
                    className={cn(
                      "h-3 w-3",
                      updateChecking && "animate-spin",
                    )}
                  />
                  <span>重检</span>
                </Button>

                {canInAppInstall ? (
                  <Button
                    type="button"
                    variant="default"
                    size="xs"
                    disabled={isBusy}
                    onClick={() => void installAppUpdate()}
                    className="h-7 px-3"
                  >
                    {isBusy ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <ArrowDownToLine className="h-3 w-3" />
                    )}
                    <span>{hasError ? "重试更新" : "立即更新"}</span>
                  </Button>
                ) : (
                  <a
                    href={manualDownloadUrl}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="btn-rail-primary inline-flex h-7 items-center gap-1.5 rounded-md px-3 text-[11px] font-medium"
                  >
                    <ExternalLink className="h-3 w-3" />
                    <span>前往下载页</span>
                  </a>
                )}
              </div>
            </div>
          </div>,
          document.body,
        )}
    </>
  );
}
