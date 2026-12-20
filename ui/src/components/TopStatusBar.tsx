import { useEffect, useState } from "react";
import {
  BellRing,
  Clock,
  CreditCard,
  Layers,
  Loader2,
  LogIn,
  LogOut,
  Moon,
  OctagonX,
  PanelRightClose,
  PanelRightOpen,
  Search,
  Sun,
} from "lucide-react";
import { cn, formatClockHMS, isKnownOrderIntentStatus } from "../lib/utils";
import { useAppStore, type PrimaryViewId } from "../store/useAppStore";
import { UpdateEntryButton } from "./UpdateEntryButton";
import { Button } from "./ui/button";

function ShuntRailLogo() {
  return (
    <div
      className="relative flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-white shadow-xs"
      style={{
        background: "linear-gradient(135deg, #3b82f6 0%, #1d4ed8 100%)",
        boxShadow:
          "inset 0 1px 0 rgba(255,255,255,0.28), 0 1px 3px rgba(37,99,235,0.35)",
      }}
      aria-hidden="true"
    >
      <svg
        viewBox="0 0 24 24"
        fill="none"
        className="h-4 w-4"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      >
        <path d="M4 17h16" />
        <path d="M4 7h6.5c2 0 3.2 1.2 4.3 3.2L17 14" />
        <path d="M16 7h4" />
        <circle cx="17.5" cy="17" r="1.4" fill="currentColor" stroke="none" />
        <circle cx="6.5" cy="7" r="1.4" fill="currentColor" stroke="none" />
      </svg>
    </div>
  );
}

export function TopStatusBar() {
  const theme = useAppStore((s) => s.theme);
  const toggleTheme = useAppStore((s) => s.toggleTheme);
  const isTauri = useAppStore((s) => s.isTauri);
  const activeView = useAppStore((s) => s.activeView);
  const setActiveView = useAppStore((s) => s.setActiveView);

  const appStatus = useAppStore((s) => s.appStatus);
  const tasks = useAppStore((s) => s.tasks);
  const orderIntents = useAppStore((s) => s.orderIntents);
  const paySession = useAppStore((s) => s.paySession);
  const autoPaySettings = useAppStore((s) => s.autoPaySettings);
  const cdnStatus = useAppStore((s) => s.cdnStatus);
  const taskMutationId = useAppStore((s) => s.taskMutationId);
  const clockSyncing = useAppStore((s) => s.clockSyncing);
  const sessionBusy = useAppStore((s) => s.sessionBusy);
  const loginWaitingSinceMs = useAppStore((s) => s.loginWaitingSinceMs);
  const lastQueryPath = useAppStore((s) => s.lastQueryPath);
  const logDockOpen = useAppStore((s) => s.logDockOpen);

  const syncClock = useAppStore((s) => s.syncClock);
  const openLoginWindow = useAppStore((s) => s.openLoginWindow);
  const logoutSession = useAppStore((s) => s.logoutSession);
  const stopAllTasks = useAppStore((s) => s.stopAllTasks);
  const setLogDockOpen = useAppStore((s) => s.setLogDockOpen);

  const offsetMs = appStatus?.clock.offset_ms ?? 0;
  const [nowMs, setNowMs] = useState<number>(() => Date.now());

  useEffect(() => {
    const id = window.setInterval(() => {
      setNowMs(Date.now());
    }, 200);
    return () => window.clearInterval(id);
  }, []);

  const serverNowStr = formatClockHMS(nowMs + offsetMs);
  const clockSynced = appStatus?.clock.synced ?? false;
  const rttMs = appStatus?.clock.rtt_ms ?? null;
  const queryPathDisplay = lastQueryPath ?? appStatus?.query_path ?? null;

  const session = appStatus?.session;
  const loggedIn = session?.logged_in === true;

  const monitoringCount = tasks.filter(
    (t) => t.state === "Monitoring" || t.state === "WaitlistActive",
  ).length;
  const lockedCount = tasks.filter(
    (t) => t.state === "LockedPendingPay",
  ).length;
  const unresolvedIntentCount = orderIntents.filter(
    (i) => i.status === "UnknownResult" || !isKnownOrderIntentStatus(i.status),
  ).length;

  const stoppingAll = taskMutationId === "__stop_all__";

  const clockTooltipParts = [
    clockSynced
      ? `12306 服务器校时已同步（偏移 ${offsetMs >= 0 ? "+" : ""}${offsetMs}ms${rttMs !== null ? ` · RTT ${rttMs}ms` : ""}）`
      : "正在等待后台校时或点击立即同步 12306 时钟",
    queryPathDisplay ? `查询端点：${queryPathDisplay}` : null,
    "点击可手动刷新校时",
  ].filter(Boolean);

  const navItems: ReadonlyArray<{
    id: PrimaryViewId;
    label: string;
    icon: typeof Search;
  }> = [
    { id: "tickets", label: "查票", icon: Search },
    { id: "tasks", label: "我的任务", icon: Layers },
    { id: "autopay", label: "自动支付", icon: CreditCard },
    { id: "settings", label: "通知与加速", icon: BellRing },
  ];

  return (
    <header className="h-12 shrink-0 overflow-x-auto overflow-y-hidden border-b border-border bg-card/92 backdrop-blur-md px-3 flex items-center justify-between gap-3 z-20">
      {/* Left Zone: Brand + 4 Primary Navigation Tabs */}
      <div className="flex items-center gap-3 shrink-0">
        <div className="flex items-center gap-2">
          <ShuntRailLogo />
          <span className="text-[14px] font-semibold tracking-tight text-foreground">
            ShuntRail
          </span>
        </div>

        <nav
          aria-label="主导航"
          className="inline-flex h-8.5 items-center gap-0.5 rounded-xl bg-surface-subtle p-0.5 ring-1 ring-inset ring-border"
        >
          {navItems.map((item) => {
            const Icon = item.icon;
            const active = activeView === item.id;

            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setActiveView(item.id)}
                className={cn(
                  "relative inline-flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-[12px] font-medium transition-all duration-150 cursor-pointer whitespace-nowrap",
                  active
                    ? "bg-card text-foreground shadow-2xs ring-1 ring-border"
                    : "text-muted-foreground hover:text-foreground hover:bg-card/50",
                )}
              >
                <Icon
                  className={cn(
                    "h-3.5 w-3.5 shrink-0",
                    active ? "text-primary" : "opacity-75",
                  )}
                />
                <span>{item.label}</span>

                {item.id === "tasks" ? (
                  unresolvedIntentCount > 0 ? (
                    <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-rose-500 px-1 font-mono text-[10px] font-semibold text-white tabular-nums">
                      {unresolvedIntentCount}
                    </span>
                  ) : lockedCount > 0 ? (
                    <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-amber-500 px-1 font-mono text-[10px] font-semibold text-white tabular-nums">
                      {lockedCount}
                    </span>
                  ) : monitoringCount > 0 ? (
                    <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-1 font-mono text-[10px] font-semibold text-white tabular-nums">
                      {monitoringCount}
                    </span>
                  ) : null
                ) : null}

                {item.id === "autopay" ? (
                  paySession?.phase === "TakenOver" ? (
                    <span
                      className="h-2 w-2 rounded-full bg-rose-500 animate-pulse"
                      title="需人工接管支付"
                    />
                  ) : autoPaySettings?.enabled ? (
                    <span
                      className="h-2 w-2 rounded-full bg-emerald-500"
                      title="本机自动支付已启用"
                    />
                  ) : null
                ) : null}

                {item.id === "settings" &&
                cdnStatus?.enabled &&
                cdnStatus.prewarmed_count > 0 ? (
                  <span
                    className="h-2 w-2 rounded-full bg-emerald-500"
                    title={`查票加速已启用（已预热 ${cdnStatus.prewarmed_count} 节点）`}
                  />
                ) : null}
              </button>
            );
          })}
        </nav>
      </div>

      {/* Right Zone: Stop All + Minimal Auto Clock + 12306 Account + Utilities */}
      <div className="flex items-center gap-2 shrink-0">
        {monitoringCount > 0 ? (
          <Button
            variant="destructive"
            size="xs"
            onClick={() => void stopAllTasks()}
            disabled={!isTauri || taskMutationId !== null}
            title={`立即停止全部 ${monitoringCount} 个正在监控的任务`}
            className="h-7 px-2.5 shadow-2xs"
          >
            {stoppingAll ? (
              <Loader2 className="h-3 w-3 animate-spin" />
            ) : (
              <OctagonX className="h-3 w-3" />
            )}
            <span>一键停止</span>
            <span className="rounded bg-white/20 px-1 py-0 text-[10px] font-mono tabular-nums">
              {monitoringCount}
            </span>
          </Button>
        ) : null}

        {/* Minimal Auto-Synced Clock Pill (Click to refresh silently) */}
        <button
          type="button"
          onClick={() => void syncClock()}
          disabled={!isTauri || clockSyncing}
          title={clockTooltipParts.join("\n")}
          className={cn(
            "inline-flex h-7 items-center gap-1.5 rounded-lg border border-border bg-surface-subtle/90 px-2.5 text-xs transition-colors cursor-pointer",
            "hover:bg-muted/70 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
            "disabled:opacity-60 disabled:cursor-default",
          )}
        >
          <span className="relative flex h-2 w-2 shrink-0 items-center justify-center">
            {clockSynced ? (
              <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-emerald-400 opacity-50" />
            ) : null}
            <span
              className={cn(
                "relative inline-flex h-1.5 w-1.5 rounded-full",
                clockSynced
                  ? "bg-emerald-500"
                  : "bg-slate-400 dark:bg-slate-500",
              )}
            />
          </span>
          <Clock className="h-3 w-3 text-muted-foreground shrink-0" />
          <span className="font-mono text-[12px] font-semibold tabular-nums tracking-tight text-foreground">
            {serverNowStr}
          </span>
        </button>

        {appStatus?.maintenance_notice ? (
          <span
            title={appStatus.maintenance_notice}
            className="inline-flex h-7 items-center gap-1 rounded-lg border border-amber-500/35 bg-amber-500/12 px-2 text-[11px] font-medium text-amber-800 dark:border-amber-400/35 dark:bg-amber-400/14 dark:text-amber-200 whitespace-nowrap"
          >
            <span className="h-1.5 w-1.5 rounded-full bg-amber-500 shrink-0" />
            <span>12306 维护中</span>
          </span>
        ) : null}

        {/* Zero-Friction 12306 Account Control */}
        {loggedIn ? (
          <div className="inline-flex h-7 items-center gap-1 rounded-lg border border-emerald-500/30 bg-emerald-500/10 pl-2.5 pr-1 dark:bg-emerald-500/14">
            <span
              className="flex items-center gap-1.5 text-[11.5px] font-medium text-emerald-700 dark:text-emerald-300 whitespace-nowrap"
              title={
                session
                  ? `12306 已登录（${session.cookie_count} 个 Cookie，${session.http_only_count} 个 HttpOnly${
                      typeof session.last_checked_ms === "number"
                        ? ` · 最近保活 ${formatClockHMS(session.last_checked_ms)}`
                        : ""
                    }）`
                  : "12306 已登录"
              }
            >
              <span className="h-1.5 w-1.5 rounded-full bg-emerald-500 shrink-0" />
              <span>已登录</span>
            </span>
            <Button
              variant="ghost"
              size="xs"
              onClick={() => void logoutSession()}
              disabled={!isTauri || sessionBusy}
              title="退出 12306 账号"
              className="h-5.5 px-1.5 text-[10.5px] text-emerald-800/80 hover:bg-rose-500/15 hover:text-rose-700 dark:text-emerald-200/80 dark:hover:text-rose-300"
            >
              <LogOut className="h-3 w-3" />
              <span>退出</span>
            </Button>
          </div>
        ) : (
          <Button
            variant="outline"
            size="xs"
            onClick={() => void openLoginWindow()}
            disabled={!isTauri || sessionBusy}
            className="h-7 px-2.5"
            title={
              loginWaitingSinceMs !== null
                ? "点击重新打开或置顶 12306 登录窗口"
                : "打开 12306 登录窗口（登录成功后将自动同步并关闭窗口）"
            }
          >
            {sessionBusy || loginWaitingSinceMs !== null ? (
              <Loader2 className="h-3 w-3 animate-spin text-primary" />
            ) : (
              <LogIn className="h-3 w-3 text-primary" />
            )}
            <span>
              {loginWaitingSinceMs !== null ? "等待登录..." : "登录 12306"}
            </span>
          </Button>
        )}

        <UpdateEntryButton />

        <div className="h-4 w-px bg-border" />

        {/* Log Dock & Theme Toggles */}
        <div className="flex items-center gap-0.5">
          <Button
            variant="ghost"
            size="icon"
            onClick={() => setLogDockOpen(!logDockOpen)}
            title={logDockOpen ? "收起右侧日志流" : "展开右侧日志流"}
            aria-label={logDockOpen ? "收起右侧日志流" : "展开右侧日志流"}
            className={cn(
              "h-7.5 w-7.5",
              logDockOpen
                ? "bg-muted/80 text-foreground"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            {logDockOpen ? (
              <PanelRightClose className="h-3.5 w-3.5" />
            ) : (
              <PanelRightOpen className="h-3.5 w-3.5" />
            )}
          </Button>

          <Button
            variant="ghost"
            size="icon"
            onClick={toggleTheme}
            title={theme === "dark" ? "切换至浅色外观" : "切换至深色外观"}
            aria-label={theme === "dark" ? "切换至浅色外观" : "切换至深色外观"}
            className="h-7.5 w-7.5 text-muted-foreground hover:text-foreground"
          >
            {theme === "dark" ? (
              <Sun className="h-3.5 w-3.5 text-amber-400" />
            ) : (
              <Moon className="h-3.5 w-3.5 text-slate-600" />
            )}
          </Button>
        </div>
      </div>
    </header>
  );
}
