import { useEffect, useMemo, useRef } from "react";
import {
  AppWindow,
  ArrowRight,
  CheckCircle2,
  CreditCard,
  ExternalLink,
  Loader2,
  Plus,
  RefreshCw,
  ShieldAlert,
  Trash2,
  Unlock,
  X,
} from "lucide-react";
import { AutoPayView } from "./components/AutoPayView";
import { CreateTaskModal } from "./components/CreateTaskModal";
import { LogDock } from "./components/LogDock";
import { NotifyAndSpeedView } from "./components/NotifyAndSpeedView";
import { QueryFilterToolbar } from "./components/QueryFilterToolbar";
import { TasksView } from "./components/TasksView";
import { TicketTable } from "./components/TicketTable";
import { TopStatusBar } from "./components/TopStatusBar";
import { Button } from "./components/ui/button";
import { ToastContainer } from "./components/ui/toast";
import { getSeatLabelZh, trainHasAvailableSeat, trainHasWaitlist } from "./lib/seatMap";
import {
  classifyTrainType,
  isKnownOrderIntentStatus,
  isKnownPayPhase,
  isKnownTaskState,
  isPayPhaseActive,
  matchesStations,
  matchesTimeWindow,
  trainRouteLabel,
} from "./lib/utils";
import { useAppStore } from "./store/useAppStore";

const IDLE_KEEPALIVE_INTERVAL_MS = 4 * 60 * 1000;

function useSingleFlightPoll(
  enabled: boolean,
  intervalMs: number,
  task: () => Promise<void>,
  maxTicks?: number,
) {
  const taskRef = useRef(task);
  taskRef.current = task;

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    let timerId: number | null = null;
    let ticks = 0;

    const schedule = () => {
      if (cancelled) return;
      if (maxTicks !== undefined && ticks >= maxTicks) return;
      timerId = window.setTimeout(() => {
        timerId = null;
        if (cancelled) return;
        ticks += 1;
        void Promise.resolve(taskRef.current()).finally(() => {
          schedule();
        });
      }, intervalMs);
    };

    schedule();
    return () => {
      cancelled = true;
      if (timerId !== null) {
        window.clearTimeout(timerId);
      }
    };
  }, [enabled, intervalMs, maxTicks]);
}

export function App() {
  const isTauri = useAppStore((s) => s.isTauri);
  const activeView = useAppStore((s) => s.activeView);
  const setActiveView = useAppStore((s) => s.setActiveView);
  const initializeApp = useAppStore((s) => s.initializeApp);
  const refreshAppStatus = useAppStore((s) => s.refreshAppStatus);
  const pollMonitoringState = useAppStore((s) => s.pollMonitoringState);
  const pollStartupAndLoginStatus = useAppStore(
    (s) => s.pollStartupAndLoginStatus,
  );
  const keepaliveSession = useAppStore((s) => s.keepaliveSession);

  const appStatus = useAppStore((s) => s.appStatus);
  const cdnStatus = useAppStore((s) => s.cdnStatus);
  const loginWaitingSinceMs = useAppStore((s) => s.loginWaitingSinceMs);

  const tasks = useAppStore((s) => s.tasks);
  const taskMutationId = useAppStore((s) => s.taskMutationId);
  const orderIntents = useAppStore((s) => s.orderIntents);
  const reconciling = useAppStore((s) => s.reconciling);
  const reconcileUnknownOrders = useAppStore((s) => s.reconcileUnknownOrders);
  const openPayDemoWindow = useAppStore((s) => s.openPayDemoWindow);

  const paySession = useAppStore((s) => s.paySession);
  const payWarmupStatus = useAppStore((s) => s.payWarmupStatus);
  const payActionBusy = useAppStore((s) => s.payActionBusy);
  const postPayChecking = useAppStore((s) => s.postPayChecking);
  const lastPostPayOutcome = useAppStore((s) => s.lastPostPayOutcome);
  const refreshPaySessionSnapshot = useAppStore(
    (s) => s.refreshPaySessionSnapshot,
  );
  const refreshPayWarmupStatus = useAppStore(
    (s) => s.refreshPayWarmupStatus,
  );
  const focusPayWindow = useAppStore((s) => s.focusPayWindow);
  const startAutoPayForOrder = useAppStore((s) => s.startAutoPayForOrder);
  const verifyPostPayOrder = useAppStore((s) => s.verifyPostPayOrder);
  const dismissPayTakeover = useAppStore((s) => s.dismissPayTakeover);
  const dismissCancelledOrder = useAppStore((s) => s.dismissCancelledOrder);

  const modalOpen = useAppStore((s) => s.createTaskModalOpen);
  const queryBusy = useAppStore((s) => s.queryLoading || s.sampleLoading);
  const taskFormKey = useAppStore((s) =>
    [s.sessionEpoch, s.fromStation.telecode, s.toStation.telecode, s.trainDate, s.purposeCode].join(":"),
  );
  const fromStation = useAppStore((s) => s.fromStation);
  const toStation = useAppStore((s) => s.toStation);
  const trains = useAppStore((s) => s.trains);
  const trainTypes = useAppStore((s) => s.trainTypes);
  const trainCodeFilter = useAppStore((s) => s.trainCodeFilter);
  const timeWindow = useAppStore((s) => s.timeWindow);
  const onlyAvailable = useAppStore((s) => s.onlyAvailable);
  const onlyWaitlist = useAppStore((s) => s.onlyWaitlist);
  const exactStationsOnly = useAppStore((s) => s.exactStationsOnly);

  const selectedTrains = useAppStore((s) => s.selectedTrains);
  const removeTrainSelection = useAppStore((s) => s.removeTrainSelection);
  const clearTrainSelection = useAppStore((s) => s.clearTrainSelection);
  const openCreateTaskModal = useAppStore((s) => s.openCreateTaskModal);

  useEffect(() => {
    void initializeApp();
  }, [initializeApp]);

  const hasMonitoringTask = useMemo(
    () =>
      tasks.some(
        (t) => t.state === "Monitoring" || t.state === "WaitlistActive",
      ),
    [tasks],
  );

  // Single-flight 1.5s status sync while any task is actively Monitoring
  useSingleFlightPoll(isTauri && hasMonitoringTask, 1500, pollMonitoringState);

  // The engine can expire the session even when there is no monitoring task.
  const loggedIn = appStatus?.session?.logged_in === true;
  const maintenanceActive = Boolean(appStatus?.maintenance_notice);

  useSingleFlightPoll(
    isTauri && loggedIn && !hasMonitoringTask,
    15000,
    () => refreshAppStatus(true),
  );

  // Periodic 4-minute 12306 session keepalive while logged in with no monitoring tasks (#16)
  useSingleFlightPoll(
    isTauri && loggedIn && !hasMonitoringTask && !maintenanceActive,
    IDLE_KEEPALIVE_INTERVAL_MS,
    keepaliveSession,
  );

  useEffect(() => {
    if (!isTauri || !loggedIn || hasMonitoringTask) return;
    const onFocus = () => {
      void refreshAppStatus(true);
      const lastCheckedMs =
        useAppStore.getState().appStatus?.session?.last_checked_ms;
      if (
        typeof lastCheckedMs === "number" &&
        Date.now() - lastCheckedMs >= IDLE_KEEPALIVE_INTERVAL_MS
      ) {
        void keepaliveSession();
      }
    };
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
    };
  }, [isTauri, loggedIn, hasMonitoringTask, refreshAppStatus, keepaliveSession]);

  const payPhaseActive = Boolean(
    paySession && isPayPhaseActive(paySession.phase),
  );
  const payPhaseUnknown = Boolean(
    paySession && !isKnownPayPhase(paySession.phase),
  );

  // Single-flight 800ms poll while AutoPay session is actively progressing
  useSingleFlightPoll(isTauri && payPhaseActive, 800, refreshPaySessionSnapshot);

  // Single-flight 1.2s poll while Pay Warmup WebView window is open
  const payWarmupOpen = payWarmupStatus?.window_open === true;
  useSingleFlightPoll(isTauri && payWarmupOpen, 1200, refreshPayWarmupStatus);

  // Single-flight 1.5s poll while waiting for login window auto-sync & auto-close (up to 3 min)
  const waitingForLogin =
    loginWaitingSinceMs !== null && appStatus?.session?.logged_in !== true;
  useSingleFlightPoll(
    isTauri && waitingForLogin,
    1500,
    pollStartupAndLoginStatus,
  );

  // Light single-flight 2.5s startup sync while background clock sync or CDN warmup hasn't finished yet (max 60s)
  const needsStartupSync =
    appStatus !== null &&
    (appStatus.clock?.synced !== true ||
      (cdnStatus !== null && cdnStatus.total_candidates === 0));

  useSingleFlightPoll(
    isTauri && needsStartupSync,
    2500,
    pollStartupAndLoginStatus,
    24,
  );

  const hasUnknownProtection = useMemo(() => {
    const taskUnknown = tasks.some(
      (t) => t.state === "UnknownResult" || !isKnownTaskState(t.state),
    );
    const intentUnknown = orderIntents.some(
      (intent) =>
        intent.status === "UnknownResult" ||
        !isKnownOrderIntentStatus(intent.status),
    );
    return taskUnknown || intentUnknown;
  }, [tasks, orderIntents]);

  const lockedOrderTasks = useMemo(
    () =>
      tasks.filter(
        (t) => t.state === "LockedPendingPay" && Boolean(t.last_order_no),
      ),
    [tasks],
  );

  const filteredTrains = useMemo(() => {
    const codeNeedle = trainCodeFilter.trim().toUpperCase();
    return trains.filter((train) => {
      if (trainTypes.length > 0) {
        const category = classifyTrainType(train.train_code);
        if (!trainTypes.includes(category)) {
          return false;
        }
      }

      if (codeNeedle && !train.train_code.toUpperCase().includes(codeNeedle)) {
        return false;
      }

      if (!matchesTimeWindow(train.start_time, timeWindow)) {
        return false;
      }

      if (onlyAvailable && !trainHasAvailableSeat(train)) {
        return false;
      }

      if (onlyWaitlist && !trainHasWaitlist(train)) {
        return false;
      }

      if (
        exactStationsOnly &&
        !matchesStations(train, fromStation.telecode, toStation.telecode)
      ) {
        return false;
      }

      return true;
    });
  }, [
    trains,
    trainTypes,
    trainCodeFilter,
    timeWindow,
    onlyAvailable,
    onlyWaitlist,
    exactStationsOnly,
    fromStation.telecode,
    toStation.telecode,
  ]);

  const selectedEntries = Object.entries(selectedTrains);
  const visibleTrains = useMemo(() => new Set(filteredTrains), [filteredTrains]);
  const hiddenCount = selectedEntries.filter(([, train]) => !visibleTrains.has(train)).length;

  return (
    <div className="h-screen overflow-hidden flex flex-col select-none bg-background text-foreground">
      <TopStatusBar />

      {/* Global Single Top Banner (Strict Max 1 Priority Slot) */}
      {paySession?.phase === "TakenOver" && paySession.banner_dismissed !== true ? (
        <div className="shrink-0 px-3 pt-2">
          <div
            role="alert"
            className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl bg-gradient-to-r from-rose-500/14 via-amber-500/12 to-rose-500/10 px-3.5 py-2 text-xs text-rose-900 ring-1 ring-inset ring-rose-500/45 shadow-xs dark:from-rose-500/20 dark:via-amber-500/15 dark:to-rose-500/15 dark:text-rose-100 dark:ring-rose-400/45"
          >
            <div className="flex items-center gap-2.5 min-w-0 flex-1 select-text">
              <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-rose-500/20 text-rose-700 dark:text-rose-300">
                <ShieldAlert className="h-4 w-4 animate-pulse" />
              </div>
              <div className="min-w-0">
                <div className="flex flex-wrap items-center gap-2 font-semibold text-rose-950 dark:text-rose-50">
                  <span>需人工接管支付（脚本已销毁）</span>
                  {paySession.order_no ? (
                    <span className="rounded bg-card/80 px-1.5 py-0.5 font-mono text-[10.5px] tabular-nums ring-1 ring-inset ring-rose-500/30">
                      订单号: {paySession.order_no}
                    </span>
                  ) : paySession.is_mock_test ? (
                    <span className="rounded bg-card/80 px-1.5 py-0.5 font-mono text-[10.5px] ring-1 ring-inset ring-amber-500/35">
                      本地模拟测试
                    </span>
                  ) : null}
                  {paySession.takeover_reason ? (
                    <span className="rounded bg-amber-500/15 px-1.5 py-0.5 text-[11px] font-medium text-amber-900 dark:text-amber-200">
                      原因：{paySession.takeover_reason}
                    </span>
                  ) : null}
                </div>
                <p className="text-[11.5px] text-rose-900/90 dark:text-rose-100/90 leading-snug mt-0.5">
                  自动脚本已彻底销毁，请立即在支付窗口完成短信/扫码验证（验证后持久环境将记住本设备）。
                </p>
              </div>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <Button
                variant="destructive"
                size="xs"
                onClick={() => void focusPayWindow()}
                disabled={!isTauri}
                className="h-7 px-2.5"
              >
                <AppWindow className="h-3.5 w-3.5" />
                <span>置顶支付窗口</span>
              </Button>
              {paySession.order_no && !paySession.is_mock_test ? (
                <Button
                  variant="outline"
                  size="xs"
                  onClick={() => void verifyPostPayOrder(paySession.order_no!)}
                  disabled={!isTauri || postPayChecking}
                  className="h-7 border-emerald-500/40 bg-card/90 text-emerald-800 hover:bg-emerald-500/10 dark:text-emerald-200"
                >
                  {postPayChecking ? (
                    <Loader2 className="h-3.5 w-3.5 animate-spin" />
                  ) : (
                    <CheckCircle2 className="h-3.5 w-3.5" />
                  )}
                  <span>我已完成支付 · 回查 12306 订单</span>
                </Button>
              ) : null}
              <button
                type="button"
                onClick={() => void dismissPayTakeover()}
                disabled={!isTauri || payActionBusy}
                title="已处理完毕，关闭此接管提示"
                aria-label="关闭人工接管提示"
                className="shrink-0 rounded-md p-1 text-rose-900/75 hover:bg-rose-500/20 hover:text-rose-950 dark:text-rose-200/80 dark:hover:text-rose-50 transition-colors cursor-pointer disabled:opacity-45"
              >
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </div>
      ) : hasUnknownProtection ? (
        <div className="shrink-0 px-3 pt-2">
          <div
            role="alert"
            className="flex flex-wrap items-center justify-between gap-2.5 rounded-xl bg-rose-500/12 px-3.5 py-2 text-xs text-rose-800 ring-1 ring-inset ring-rose-500/40 shadow-xs dark:bg-rose-500/16 dark:text-rose-200 dark:ring-rose-400/40"
          >
            <div className="flex items-center gap-2.5 min-w-0 flex-1">
              <div className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg bg-rose-500/20 text-rose-700 dark:text-rose-300">
                <ShieldAlert className="h-4 w-4" />
              </div>
              <div className="min-w-0">
                <div className="font-semibold text-rose-900 dark:text-rose-100">
                  出单结果待确认（防重购保护中）
                </div>
                <p className="text-[11.5px] text-rose-800/90 dark:text-rose-200/90 leading-snug">
                  刚才提交订单时网络未确认，为防止重复买票已暂停监控，请点右侧「刷新订单状态」确认是否已出单。
                </p>
              </div>
            </div>

            <div className="flex items-center gap-1.5 shrink-0">
              <Button
                variant="outline"
                size="xs"
                onClick={() => setActiveView("tasks")}
                className="h-7 border-rose-500/35 bg-card/90 text-rose-800 hover:bg-rose-500/10 dark:text-rose-200"
              >
                前往我的任务
              </Button>
              <Button
                variant="destructive"
                size="xs"
                onClick={() => void reconcileUnknownOrders(null)}
                disabled={!isTauri || reconciling}
                className="h-7 px-3"
              >
                {reconciling ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  <RefreshCw className="h-3.5 w-3.5" />
                )}
                <span>刷新订单状态</span>
              </Button>
            </div>
          </div>
        </div>
      ) : lockedOrderTasks.length > 0 ? (
        <div className="shrink-0 px-3 pt-2 flex flex-col gap-1.5">
          {lockedOrderTasks.map((task) => {
            const seatPriorities = Array.isArray(task.config?.seat_priorities)
              ? task.config.seat_priorities
              : [];
            const firstSeat = seatPriorities[0] ?? null;
            const seatLabel = firstSeat ? getSeatLabelZh(firstSeat) : "默认席别";
            const showAbsentHint =
              lastPostPayOutcome?.status ===
                "absent_from_unpaid_needs_verify" &&
              lastPostPayOutcome.order_no === task.last_order_no;
            return (
              <div
                key={task.id}
                className="flex flex-wrap items-center justify-between gap-2 rounded-xl bg-amber-500/12 px-3.5 py-2 text-xs text-amber-900 ring-1 ring-inset ring-amber-500/35 dark:bg-amber-500/15 dark:text-amber-100 dark:ring-amber-400/35"
              >
                <div className="flex items-center gap-2.5 min-w-0 flex-1 select-text">
                  <div className="flex h-6.5 w-6.5 shrink-0 items-center justify-center rounded-lg bg-emerald-500/20 text-emerald-700 dark:text-emerald-300">
                    <CheckCircle2 className="h-3.5 w-3.5" />
                  </div>
                  <div className="flex flex-wrap items-center gap-x-2.5 gap-y-0.5 min-w-0">
                    <span className="font-semibold">
                      任务「{task.config.name}」已成功锁票，等待支付！
                    </span>
                    <span className="rounded-md bg-emerald-500/15 px-2 py-0.5 font-mono text-[11px] font-bold tabular-nums text-emerald-800 ring-1 ring-inset ring-emerald-500/30 dark:text-emerald-200">
                      订单号: {task.last_order_no}
                    </span>
                    {showAbsentHint ? (
                      <span className="rounded bg-sky-500/15 px-1.5 py-0.5 text-[11px] font-medium text-sky-900 dark:text-sky-200">
                        未在 12306 待支付列表中找到（可能已取消）
                      </span>
                    ) : task.last_message ? (
                      <span className="text-[11px] opacity-85 truncate">
                        {task.last_message}
                      </span>
                    ) : null}
                  </div>
                </div>

                <div className="flex flex-wrap items-center gap-1.5 shrink-0">
                  <Button
                    variant="default"
                    size="xs"
                    onClick={() =>
                      void startAutoPayForOrder({
                        order_no: task.last_order_no!,
                        account_id:
                          task.config.account_id ||
                          appStatus?.session.account_id ||
                          "default",
                        task_id: task.id,
                        seat_type: firstSeat,
                        seat_label: seatLabel,
                        amount_yuan: null,
                        explicit_user_selected: true,
                      })
                    }
                    disabled={
                      !isTauri ||
                      payActionBusy ||
                      payPhaseActive ||
                      payPhaseUnknown
                    }
                    className="h-7"
                  >
                    <CreditCard className="h-3 w-3" />
                    <span>自动支付</span>
                  </Button>
                  <Button
                    variant="outline"
                    size="xs"
                    onClick={() => void verifyPostPayOrder(task.last_order_no!)}
                    disabled={!isTauri || postPayChecking}
                    className="h-7 border-emerald-500/35 bg-card/90 text-emerald-800 hover:bg-emerald-500/10 dark:text-emerald-200"
                  >
                    {postPayChecking ? (
                      <Loader2 className="h-3 w-3 animate-spin" />
                    ) : (
                      <RefreshCw className="h-3 w-3" />
                    )}
                    <span>回查支付结果</span>
                  </Button>
                  <Button
                    variant="outline"
                    size="xs"
                    onClick={() =>
                      void dismissCancelledOrder(task.id, task.last_order_no!)
                    }
                    disabled={!isTauri || taskMutationId !== null}
                    title="确认 12306 已无此待支付订单后，关闭待支付状态并允许删除任务"
                    className="h-7 border-amber-500/35 bg-card/85 text-amber-900 hover:bg-amber-500/10 dark:text-amber-100"
                  >
                    <Unlock className="h-3 w-3" />
                    <span>我已取消订单</span>
                  </Button>
                  <Button
                    variant="outline"
                    size="xs"
                    onClick={() => void openPayDemoWindow("12306_order")}
                    disabled={!isTauri}
                    className="h-7 border-amber-500/35 bg-card/90 text-amber-900 hover:bg-amber-500/10 dark:text-amber-100"
                  >
                    <ExternalLink className="h-3 w-3" />
                    <span>打开 12306 订单页</span>
                  </Button>
                </div>
              </div>
            );
          })}
        </div>
      ) : null}

      {/* Main Workspace Split */}
      <main inert={modalOpen} className="flex-1 min-h-0 flex gap-3 p-3 pt-2.5">
        <div className="flex-1 min-w-0 flex flex-col gap-2.5">
          {activeView === "tickets" ? (
            <>
              <QueryFilterToolbar
                filteredCount={filteredTrains.length}
                totalCount={trains.length}
              />
              <TicketTable
                filteredTrains={filteredTrains}
                totalCount={trains.length}
              />
              <div className="panel-surface min-h-12 shrink-0 px-3 py-2 flex flex-wrap items-center justify-between gap-2">
                {selectedEntries.length > 0 ? (
                  <>
                    <div className="flex flex-1 basis-72 items-center gap-2 min-w-0">
                      <span className="text-xs font-semibold text-foreground whitespace-nowrap">
                        已选{" "}
                        <span className="font-mono text-primary tabular-nums">
                          {selectedEntries.length}
                        </span>{" "}
                        趟车次
                        {hiddenCount > 0 && (
                          <span className="block text-[10px] text-amber-700 dark:text-amber-300">
                            含筛选外 {hiddenCount} 趟
                          </span>
                        )}
                      </span>

                      <div className="flex flex-wrap items-center gap-1.5 min-w-0 max-h-20 overflow-y-auto">
                        {selectedEntries.map(([key, train]) => (
                          <span
                            key={key}
                            className="inline-flex items-center gap-1 rounded-md bg-primary/10 px-2 py-0.5 font-mono text-[11px] font-semibold text-primary ring-1 ring-inset ring-primary/25 dark:text-blue-300 shrink-0"
                          >
                            <span>{trainRouteLabel(train)}</span>
                            {!visibleTrains.has(train) && <span>（筛选外）</span>}
                            <button
                              type="button"
                              onClick={() => removeTrainSelection(key)}
                              className="text-muted-foreground hover:text-destructive cursor-pointer"
                              aria-label={`移除车次 ${trainRouteLabel(train)}`}
                            >
                              <X className="h-3 w-3" />
                            </button>
                          </span>
                        ))}
                      </div>
                    </div>

                    <div className="flex flex-wrap items-center gap-2 ml-auto">
                      <Button
                        variant="ghost"
                        size="xs"
                        onClick={clearTrainSelection}
                        className="text-muted-foreground hover:text-destructive"
                      >
                        <Trash2 className="h-3 w-3" />
                        <span>清空选择</span>
                      </Button>
                      <Button
                        variant="default"
                        size="sm"
                        onClick={openCreateTaskModal}
                        disabled={queryBusy}
                        className="font-semibold px-3.5"
                      >
                        <span>一键创建抢票任务</span>
                        <ArrowRight className="h-3.5 w-3.5" />
                      </Button>
                    </div>
                  </>
                ) : (
                  <>
                    <span className="text-xs text-muted-foreground truncate">
                      勾选上方车次可快速创建抢票任务
                    </span>
                    <Button
                      variant="outline"
                      size="sm"
                      onClick={openCreateTaskModal}
                      disabled={queryBusy}
                      className="shrink-0"
                    >
                      <Plus className="h-3.5 w-3.5 text-primary" />
                      <span>创建不限车次任务</span>
                    </Button>
                  </>
                )}
              </div>
            </>
          ) : activeView === "tasks" ? (
            <TasksView />
          ) : activeView === "autopay" ? (
            <AutoPayView />
          ) : (
            <NotifyAndSpeedView />
          )}
        </div>

        <LogDock />
      </main>

      <CreateTaskModal key={taskFormKey} />
      <ToastContainer />
    </div>
  );
}

export default App;
