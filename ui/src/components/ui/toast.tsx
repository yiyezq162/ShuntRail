import { useEffect, useRef, useState } from "react";
import { AlertCircle, AlertTriangle, CheckCircle2, Info, X } from "lucide-react";
import { cn } from "../../lib/utils";
import { useAppStore, type ToastItem, type ToastTone } from "../../store/useAppStore";

const AUTO_DISMISS_MS = 4000;
const MAX_VISIBLE_TOASTS = 3;

const TONE_META: Record<
  ToastTone,
  {
    icon: typeof Info;
    borderClass: string;
    iconClass: string;
    badgeClass: string;
  }
> = {
  error: {
    icon: AlertCircle,
    borderClass: "border-rose-500/35 dark:border-rose-400/35",
    iconClass: "text-rose-600 dark:text-rose-400",
    badgeClass: "bg-rose-500/10",
  },
  warn: {
    icon: AlertTriangle,
    borderClass: "border-amber-500/35 dark:border-amber-400/35",
    iconClass: "text-amber-600 dark:text-amber-400",
    badgeClass: "bg-amber-500/10",
  },
  success: {
    icon: CheckCircle2,
    borderClass: "border-emerald-500/35 dark:border-emerald-400/35",
    iconClass: "text-emerald-600 dark:text-emerald-400",
    badgeClass: "bg-emerald-500/10",
  },
  info: {
    icon: Info,
    borderClass: "border-sky-500/30 dark:border-sky-400/30",
    iconClass: "text-sky-600 dark:text-sky-400",
    badgeClass: "bg-sky-500/10",
  },
};

function ToastRow({
  toast,
  onDismiss,
}: {
  toast: ToastItem;
  onDismiss: (id: string) => void;
}) {
  const [paused, setPaused] = useState(false);
  const remainingRef = useRef<number>(AUTO_DISMISS_MS);
  const startedAtRef = useRef<number>(Date.now());

  useEffect(() => {
    if (paused) return;
    startedAtRef.current = Date.now();
    const timer = window.setTimeout(() => {
      onDismiss(toast.id);
    }, Math.max(0, remainingRef.current));

    return () => {
      window.clearTimeout(timer);
      const elapsed = Date.now() - startedAtRef.current;
      remainingRef.current = Math.max(0, remainingRef.current - elapsed);
    };
  }, [paused, toast.id, onDismiss]);

  const meta = TONE_META[toast.tone];
  const Icon = meta.icon;

  return (
    <div
      role={toast.tone === "error" ? "alert" : "status"}
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      className={cn(
        "popover-surface pointer-events-auto flex w-[340px] max-w-[calc(100vw-2.5rem)] items-start gap-2.5 rounded-lg border bg-card/95 px-3 py-2.5 backdrop-blur-md shadow-lg transition-all duration-150",
        meta.borderClass,
      )}
    >
      <span
        className={cn(
          "mt-0.5 flex h-5 w-5 shrink-0 items-center justify-center rounded-md",
          meta.badgeClass,
        )}
      >
        <Icon className={cn("h-3.5 w-3.5", meta.iconClass)} />
      </span>
      <p className="min-w-0 flex-1 break-words text-xs leading-relaxed text-foreground">
        {toast.message}
      </p>
      <button
        type="button"
        onClick={() => onDismiss(toast.id)}
        aria-label="关闭提示"
        className="shrink-0 rounded p-0.5 text-muted-foreground transition-colors hover:bg-muted hover:text-foreground"
      >
        <X className="h-3.5 w-3.5" />
      </button>
    </div>
  );
}

export function ToastContainer() {
  const toasts = useAppStore((s) => s.toasts);
  const dismissToast = useAppStore((s) => s.dismissToast);

  if (toasts.length === 0) return null;

  const visible = toasts.slice(-MAX_VISIBLE_TOASTS);

  return (
    <div
      aria-live="polite"
      className="pointer-events-none fixed bottom-5 right-5 z-50 flex flex-col items-end gap-2"
    >
      {visible.map((toast) => (
        <ToastRow key={toast.id} toast={toast} onDismiss={dismissToast} />
      ))}
    </div>
  );
}
