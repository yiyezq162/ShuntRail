import { useMemo } from "react";
import type { TaskRecord_Serialize } from "../bindings";
import {
  ChevronRight,
  CreditCard,
  ExternalLink,
  Layers,
  Loader2,
  OctagonX,
  Play,
  Plus,
  ReceiptText,
  RefreshCw,
  ShieldCheck,
  Square,
  Trash2,
  Unlock,
} from "lucide-react";
import { formatSeatListZh, getSeatLabelZh } from "../lib/seatMap";
import {
  cn,
  formatBeijingShortDateTime,
  formatShortDateTime,
  getOrderIntentStatusMeta,
  getTaskStateMeta,
  getWaitlistStateMeta,
  isBeyondPresaleWindow,
  isKnownOrderIntentStatus,
  isKnownPayPhase,
  isKnownTaskState,
  isKnownWaitlistState,
  isPayPhaseActive,
  parseStrictOptionalDecimal,
} from "../lib/utils";
import { useAppStore } from "../store/useAppStore";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";

export function TasksView() {
  const isTauri = useAppStore((s) => s.isTauri);
  const appStatus = useAppStore((s) => s.appStatus);
  const tasks = useAppStore((s) => s.tasks);
  const tasksLoading = useAppStore((s) => s.tasksLoading);
  const taskMutationId = useAppStore((s) => s.taskMutationId);
  const alternativeGroups = useAppStore((s) => s.alternativeGroups);
  const groupMutationBusy = useAppStore((s) => s.groupMutationBusy);

  const orderIntents = useAppStore((s) => s.orderIntents);
  const lastReconcileOutcome = useAppStore((s) => s.lastReconcileOutcome);
  const reconciling = useAppStore((s) => s.reconciling);
  const unpaidOrders = useAppStore((s) => s.unpaidOrders);
  const unpaidOrdersLoading = useAppStore((s) => s.unpaidOrdersLoading);
  const unpaidOrdersQueried = useAppStore((s) => s.unpaidOrdersQueried);

  const paySession = useAppStore((s) => s.paySession);
  const payActionBusy = useAppStore((s) => s.payActionBusy);
  const postPayChecking = useAppStore((s) => s.postPayChecking);

  const queryBusy = useAppStore((s) => s.queryLoading || s.sampleLoading);
  const openCreateTaskModal = useAppStore((s) => s.openCreateTaskModal);
  const refreshTasks = useAppStore((s) => s.refreshTasks);
  const startTask = useAppStore((s) => s.startTask);
  const stopTask = useAppStore((s) => s.stopTask);
  const stopAllTasks = useAppStore((s) => s.stopAllTasks);
  const deleteTask = useAppStore((s) => s.deleteTask);
  const deleteAlternativeGroup = useAppStore((s) => s.deleteAlternativeGroup);
  const reconcileUnknownOrders = useAppStore((s) => s.reconcileUnknownOrders);
  const queryUnpaidOrders = useAppStore((s) => s.queryUnpaidOrders);
  const openPayDemoWindow = useAppStore((s) => s.openPayDemoWindow);
  const startAutoPayForOrder = useAppStore((s) => s.startAutoPayForOrder);
  const verifyPostPayOrder = useAppStore((s) => s.verifyPostPayOrder);
  const dismissCancelledOrder = useAppStore((s) => s.dismissCancelledOrder);

  const monitoringCount = useMemo(
    () =>
      tasks.filter(
        (t) => t.state === "Monitoring" || t.state === "WaitlistActive",
      ).length,
    [tasks],
  );
  const lockedCount = useMemo(
    () => tasks.filter((t) => t.state === "LockedPendingPay").length,
    [tasks],
  );
  const completedCount = useMemo(
    () => tasks.filter((t) => t.state === "Completed").length,
    [tasks],
  );
  const unresolvedIntents = useMemo(
    () =>
      orderIntents.filter(
        (i) =>
          i.status === "UnknownResult" || !isKnownOrderIntentStatus(i.status),
      ),
    [orderIntents],
  );

  const payActive = Boolean(
    paySession &&
      (isPayPhaseActive(paySession.phase) || !isKnownPayPhase(paySession.phase)),
  );
  const showActiveOrdersSection =
    unpaidOrders.length > 0 ||
    unpaidOrdersQueried ||
    unresolvedIntents.length > 0 ||
    (lastReconcileOutcome?.resolved_waitlist_orders?.length ?? 0) > 0;

  return (
    <div className="flex-1 min-h-0 flex flex-col gap-3 overflow-y-auto pr-0.5">
      {/* Header Bar */}
      <div className="panel-surface shrink-0 px-4 py-3 flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <div className="flex items-center gap-2">
            <Layers className="h-4 w-4 text-primary" />
            <h1 className="text-[14px] font-semibold text-foreground">
              我的抢票任务
            </h1>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            <Badge variant={monitoringCount > 0 ? "default" : "secondary"}>
              运行中 {monitoringCount}
            </Badge>
            <Badge variant={lockedCount > 0 ? "warning" : "secondary"}>
              待支付 {lockedCount}
            </Badge>
            <Badge variant={completedCount > 0 ? "success" : "secondary"}>
              已完成 {completedCount}
            </Badge>
            {unresolvedIntents.length > 0 ? (
              <Badge variant="destructive">
                待确认 {unresolvedIntents.length}
              </Badge>
            ) : null}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            variant="default"
            size="sm"
            onClick={openCreateTaskModal}
            disabled={queryBusy}
          >
            <Plus className="h-3.5 w-3.5" />
            <span>新建抢票任务</span>
          </Button>

          <Button
            variant="outline"
            size="sm"
            onClick={() => void queryUnpaidOrders()}
            disabled={!isTauri || unpaidOrdersLoading}
          >
            {unpaidOrdersLoading ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <ReceiptText className="h-3.5 w-3.5 text-amber-600 dark:text-amber-400" />
            )}
            <span>查 12306 未完成订单</span>
          </Button>

          {monitoringCount > 0 ? (
            <Button
              variant="destructive"
              size="sm"
              onClick={() => void stopAllTasks()}
              disabled={!isTauri || taskMutationId !== null}
            >
              <OctagonX className="h-3.5 w-3.5" />
              <span>一键停止全部</span>
            </Button>
          ) : null}

          <Button
            variant="ghost"
            size="icon"
            onClick={() => void refreshTasks()}
            disabled={!isTauri || tasksLoading}
            title="刷新任务列表"
          >
            <RefreshCw
              className={cn("h-3.5 w-3.5", tasksLoading && "animate-spin")}
            />
          </Button>
        </div>
      </div>

      {/* Optional Mutex Groups Strip (shown only when groups exist) */}
      {alternativeGroups.length > 0 ? (
        <div className="panel-surface shrink-0 px-3.5 py-2 flex flex-wrap items-center gap-2 text-xs">
          <span className="text-[11px] font-medium text-muted-foreground">
            同行程互斥分组:
          </span>
          {alternativeGroups.map((group) => {
            const members = tasks.filter(
              (t) => (t.group_id ?? t.config.group_id) === group.id,
            );
            const hasRunning = members.some((t) => t.state === "Monitoring");
            return (
              <span
                key={group.id}
                className="inline-flex items-center gap-1.5 rounded-md bg-surface-subtle px-2 py-1 text-[11px] ring-1 ring-inset ring-border"
              >
                <span className="font-medium text-foreground">{group.name}</span>
                <span className="font-mono text-[10px] text-muted-foreground">
                  ({members.length} 个任务)
                </span>
                <button
                  type="button"
                  disabled={!isTauri || groupMutationBusy || hasRunning}
                  onClick={() => void deleteAlternativeGroup(group.id)}
                  title={
                    hasRunning ? "组内存在运行中任务，请先停止" : "删除互斥分组"
                  }
                  className="text-muted-foreground hover:text-destructive disabled:opacity-35 cursor-pointer"
                >
                  <Trash2 className="h-3 w-3" />
                </button>
              </span>
            );
          })}
        </div>
      ) : null}

      {/* Spacious Task Cards */}
      {tasks.length === 0 ? (
        <div className="panel-surface p-8 flex flex-col items-center justify-center gap-2.5 text-center">
          <div className="text-sm font-semibold text-foreground">
            暂无抢票任务
          </div>
          <p className="text-xs text-muted-foreground max-w-md">
            您可以在「查票」页面勾选心仪车次后一键生成任务，或直接点击下方按钮创建不限车次的自动监控任务。
          </p>
          <Button variant="default" size="sm" onClick={openCreateTaskModal}>
            <Plus className="h-3.5 w-3.5" />
            <span>新建抢票任务</span>
          </Button>
        </div>
      ) : (
        <div className="grid grid-cols-1 xl:grid-cols-2 gap-3">
          {tasks.map((task) => {
            const taskConfig = task.config ?? ({} as TaskRecord_Serialize["config"]);
            const seatPriorities = Array.isArray(taskConfig.seat_priorities)
              ? taskConfig.seat_priorities
              : [];
            const trainDates = Array.isArray(taskConfig.train_dates)
              ? taskConfig.train_dates
              : [];
            const trainRoutes = Array.isArray(taskConfig.train_routes)
              ? taskConfig.train_routes
              : [];
            const trainCodes = Array.isArray(taskConfig.train_codes)
              ? taskConfig.train_codes
              : [];
            const trainTypes = Array.isArray(taskConfig.train_types)
              ? taskConfig.train_types
              : [];
            const taskPassengers = Array.isArray(taskConfig.passengers)
              ? taskConfig.passengers
              : [];
            const waitlistEnabled = taskConfig.waitlist?.enabled === true;
            const partialSubmitEnabled =
              taskConfig.partial_submit?.enabled === true;
            const multiStationEnabled =
              taskConfig.multi_station?.enabled === true;
            const multiStationExtensions = Array.isArray(
              taskConfig.multi_station?.extensions,
            )
              ? taskConfig.multi_station.extensions
              : [];
            const watchNewTrains = taskConfig.watch_new_trains === true;
            const autoEnrollNewTrains =
              taskConfig.auto_enroll_new_trains === true;
            const fallbackToTimeWindow =
              taskConfig.fallback_to_time_window === true;

            const stateMeta = getTaskStateMeta(task.state);
            const waitlistMeta = getWaitlistStateMeta(task.waitlist_state);
            const hasUnknownEnum =
              !isKnownTaskState(task.state) ||
              !isKnownWaitlistState(task.waitlist_state);
            const taskGroupId = task.group_id ?? taskConfig.group_id ?? null;
            const groupName = taskGroupId
              ? (alternativeGroups.find((g) => g.id === taskGroupId)?.name ??
                `分组 ${taskGroupId.slice(0, 6)}`)
              : null;
            const isMonitoring = task.state === "Monitoring";
            const isBusy = taskMutationId === task.id;
            const hasActiveWaitlist =
              task.state === "WaitlistActive" ||
              task.waitlist_state === "SubmittedPendingPrepay" ||
              task.waitlist_state === "PrepayUnknown" ||
              task.waitlist_state === "Active" ||
              !isKnownWaitlistState(task.waitlist_state);
            const startDisabled =
              !isTauri ||
              taskMutationId !== null ||
              isMonitoring ||
              hasActiveWaitlist ||
              hasUnknownEnum ||
              task.state === "UnknownResult" ||
              task.state === "NeedsTakeover" ||
              task.state === "LockedPendingPay";
            const firstSeat = seatPriorities[0] ?? null;
            const seatLabel = firstSeat ? getSeatLabelZh(firstSeat) : "默认席别";
            const isConfirmingQueue =
              isMonitoring &&
              orderIntents.some(
                (i) =>
                  i.task_id === task.id &&
                  (i.status === "ConfirmSent" || i.status === "Queued"),
              );
            const saleStartAtMs =
              typeof taskConfig.sale_start_at_ms === "number" &&
              Number.isFinite(taskConfig.sale_start_at_ms)
                ? taskConfig.sale_start_at_ms
                : null;
            const isPrebooking =
              (saleStartAtMs !== null && saleStartAtMs > Date.now()) ||
              trainDates.some((d) => isBeyondPresaleWindow(d));
            const routes = trainRoutes;
            const queryPair = `${taskConfig.from_station_name ?? ""} → ${taskConfig.to_station_name ?? ""}`;
            const hasTimeWindow = Boolean(
              taskConfig.departure_time_start || taskConfig.departure_time_end,
            );
            const waitingForWaitlistFallback =
              isMonitoring && waitlistEnabled && task.waitlist_state === "None";

            return (
              <div
                key={task.id}
                className="panel-surface p-3.5 flex flex-col gap-2.5 select-text"
              >
                <div className="flex items-start justify-between gap-2">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <span className="text-[13.5px] font-semibold text-foreground truncate">
                        {taskConfig.name || task.id}
                      </span>
                      <span
                        className={cn(
                          "inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[10.5px] font-medium",
                          stateMeta.className,
                        )}
                      >
                        <span
                          className={cn(
                            "h-1.5 w-1.5 rounded-full",
                            stateMeta.dotClass,
                            stateMeta.pulse && "animate-pulse",
                          )}
                        />
                        {stateMeta.label}
                      </span>
                      {waitlistMeta ? (
                        <span
                          className={cn(
                            "inline-flex items-center rounded-md px-1.5 py-0.5 text-[10px] font-medium",
                            waitlistMeta.badgeClass,
                          )}
                        >
                          {waitlistMeta.label}
                        </span>
                      ) : waitlistEnabled ? (
                        <Badge variant="info" className="text-[10px]">
                          {waitingForWaitlistFallback
                            ? "待转候补（余票监控中）"
                            : "候补已开启"}
                        </Badge>
                      ) : null}
                      {task.last_waitlist_success_rate &&
                      task.last_waitlist_success_rate.trim().length > 0 ? (
                        <Badge variant="success" className="text-[10px] font-mono">
                          兑现率：{task.last_waitlist_success_rate}
                        </Badge>
                      ) : null}
                      {watchNewTrains ? (
                        <Badge variant="info" className="text-[10px]">
                          {autoEnrollNewTrains ? "自动抢临客" : "临客监控"}
                        </Badge>
                      ) : null}
                      {isPrebooking ? (
                        <Badge variant="info" className="text-[10px]">
                          预抢购
                        </Badge>
                      ) : null}
                      {groupName ? (
                        <Badge variant="outline" className="text-[10px]">
                          互斥组: {groupName}
                        </Badge>
                      ) : null}
                    </div>

                    <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-0.5 text-[11.5px] text-muted-foreground">
                      <span className="font-mono tabular-nums">
                        {trainDates.join(" / ")}
                      </span>
                      {routes.length > 0 ? (
                        routes.map((route) => (
                          <span
                            key={`${route.train_code}:${route.from_station}:${route.to_station}`}
                            className="font-semibold text-foreground"
                          >
                            {route.train_code} {route.from_station_name} → {route.to_station_name}
                          </span>
                        ))
                      ) : (
                        <span className="font-semibold text-foreground">
                          {trainCodes.join("、") || "不限车次"} {queryPair}
                        </span>
                      )}
                    </div>
                  </div>

                  <div className="flex items-center gap-1 shrink-0">
                    {!isMonitoring ? (
                      <Button
                        variant="outline"
                        size="xs"
                        onClick={() => void startTask(task.id)}
                        disabled={startDisabled}
                        title={
                          hasUnknownEnum
                            ? "任务状态未知，已禁用启动与删除，请先核验"
                            : hasActiveWaitlist
                              ? "存在进行中的候补单，暂不可重启或删除"
                              : undefined
                        }
                        className="h-7 px-2.5 text-emerald-700 dark:text-emerald-300"
                      >
                        {isBusy ? (
                          <Loader2 className="h-3 w-3 animate-spin" />
                        ) : (
                          <Play className="h-3 w-3" />
                        )}
                        <span>启动</span>
                      </Button>
                    ) : (
                      <Button
                        variant="outline"
                        size="xs"
                        onClick={() => void stopTask(task.id)}
                        disabled={!isTauri || taskMutationId !== null}
                        className="h-7 px-2.5 text-amber-700 dark:text-amber-300"
                      >
                        {isBusy ? (
                          <Loader2 className="h-3 w-3 animate-spin" />
                        ) : (
                          <Square className="h-3 w-3" />
                        )}
                        <span>停止</span>
                      </Button>
                    )}

                    <Button
                      variant="ghost"
                      size="icon"
                      onClick={() => void deleteTask(task.id)}
                      disabled={
                        !isTauri ||
                        isMonitoring ||
                        hasActiveWaitlist ||
                        hasUnknownEnum ||
                        task.state === "UnknownResult" ||
                        task.state === "LockedPendingPay" ||
                        taskMutationId !== null
                      }
                      title={
                        hasUnknownEnum
                          ? "任务状态未知，暂不可删除"
                          : isMonitoring
                            ? "请先停止任务后再删除"
                            : hasActiveWaitlist
                              ? "存在进行中的候补单，暂不可重启或删除"
                              : "删除任务"
                      }
                      className="h-7 w-7 text-muted-foreground hover:text-destructive"
                    >
                      <Trash2 className="h-3.5 w-3.5" />
                    </Button>
                  </div>
                </div>

                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg bg-surface-subtle/80 px-2.5 py-1.5 text-[11px] text-muted-foreground ring-1 ring-inset ring-border">
                  <span>席别：{formatSeatListZh(seatPriorities)}</span>
                  <span>
                    乘车人：{taskPassengers.map((p) => p.name).join("、") || "--"}
                  </span>
                  {hasTimeWindow ? (
                    <span className="font-mono text-foreground">
                      时段 {taskConfig.departure_time_start ?? "00:00"}–
                      {taskConfig.departure_time_end ?? "23:59"}
                    </span>
                  ) : null}
                  {trainTypes.length > 0 ? (
                    <span className="font-mono text-foreground">
                      车型 {trainTypes.join("/")}
                    </span>
                  ) : null}
                  {fallbackToTimeWindow ? (
                    <span className="rounded bg-sky-500/12 px-1.5 py-0.5 text-[10px] font-medium text-sky-700 dark:text-sky-300">
                      兜底匹配 {queryPair}
                    </span>
                  ) : null}
                  {watchNewTrains && autoEnrollNewTrains ? (
                    <span>新临客 {queryPair}</span>
                  ) : null}
                  {saleStartAtMs !== null ? (
                    <span className="font-mono text-primary">
                      定时起售 {formatBeijingShortDateTime(saleStartAtMs)} (北京时间)
                    </span>
                  ) : null}
                  {partialSubmitEnabled ? (
                    <span>
                      部分提交≥{taskConfig.partial_submit?.min_passengers ?? 1}人
                    </span>
                  ) : null}
                  {multiStationEnabled ? (
                    <span>
                      买长乘短候选{" "}
                      {multiStationExtensions
                        .map(
                          (ext) =>
                            `${ext.from_station_name} → ${ext.to_station_name}`,
                        )
                        .join("、") || "无"}
                    </span>
                  ) : null}
                </div>

                {waitingForWaitlistFallback && (task.attempts > 0 || task.last_message) ? (
                  <div className="rounded-md bg-sky-500/[0.06] px-2.5 py-1.5 text-[11px] leading-relaxed text-sky-900 ring-1 ring-inset ring-sky-500/20 dark:bg-sky-500/10 dark:text-sky-200">
                    {task.last_message && task.last_message.includes("候补")
                      ? task.last_message
                      : "已开启无票转候补，当前所选车次/席别暂未满足 12306 候补条件（未开放候补、席别未支持或候补名额已满），正持续余票监控并将在满足条件时自动转候补。"}
                  </div>
                ) : null}

                <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground">
                  <div className="flex flex-wrap items-center gap-2 min-w-0">
                    <span className="font-mono tabular-nums">
                      尝试 {task.attempts} 次
                    </span>
                    {task.last_order_no ? (
                      <Badge variant="success" className="font-mono">
                        订单号: {task.last_order_no}
                      </Badge>
                    ) : null}
                    {task.last_waitlist_no ? (
                      <Badge variant="info" className="font-mono">
                        候补单: {task.last_waitlist_no}
                      </Badge>
                    ) : null}
                    {isConfirmingQueue ? (
                      <span className="inline-flex items-center gap-1 rounded-md bg-sky-500/12 px-2 py-0.5 text-[10.5px] font-medium text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:text-sky-300">
                        <Loader2 className="h-2.5 w-2.5 animate-spin" />
                        <span>正在向 12306 提交排队中…</span>
                      </span>
                    ) : task.last_message ? (
                      <span className="truncate max-w-[320px]" title={task.last_message}>
                        {task.last_message}
                      </span>
                    ) : null}
                  </div>

                  {task.state === "LockedPendingPay" &&
                  !hasUnknownEnum &&
                  task.last_order_no ? (
                    <div className="flex items-center gap-1.5 shrink-0">
                      <Button
                        variant="outline"
                        size="xs"
                        onClick={() =>
                          void dismissCancelledOrder(
                            task.id,
                            task.last_order_no!,
                          )
                        }
                        disabled={!isTauri || taskMutationId !== null}
                        className="h-6.5 px-2 text-muted-foreground hover:text-foreground"
                        title="确认 12306 已无此待支付订单后，关闭待支付状态并允许删除任务"
                      >
                        <Unlock className="h-3 w-3" />
                        <span>我已取消订单</span>
                      </Button>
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
                        disabled={!isTauri || payActionBusy || payActive}
                        className="h-6.5 px-2"
                      >
                        <CreditCard className="h-3 w-3" />
                        <span>自动支付</span>
                      </Button>
                    </div>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* 12306 Unpaid Orders */}
      {showActiveOrdersSection ? (
        <section className="panel-surface p-3.5 flex flex-col gap-2.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <ShieldCheck className="h-4 w-4 text-amber-500" />
              <h2 className="text-[13px] font-semibold text-foreground">
                12306 未支付订单
              </h2>
            </div>

            <div className="flex flex-wrap items-center gap-1.5">
              <Button
                variant="outline"
                size="xs"
                onClick={() => void reconcileUnknownOrders(null)}
                disabled={!isTauri || reconciling}
              >
                {reconciling ? (
                  <Loader2 className="h-3 w-3 animate-spin" />
                ) : (
                  <ShieldCheck className="h-3 w-3 text-primary" />
                )}
                <span>刷新订单状态</span>
              </Button>
              <Button
                variant="outline"
                size="xs"
                onClick={() => void openPayDemoWindow("12306_order")}
                disabled={!isTauri}
              >
                <ExternalLink className="h-3 w-3" />
                <span>打开 12306 订单页</span>
              </Button>
            </div>
          </div>

          {unpaidOrders.length > 0 ? (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
              {unpaidOrders.map((order) => {
                const parsedAmount = order.total_price
                  ? parseStrictOptionalDecimal(order.total_price.trim(), {
                      min: 0,
                      max: 1_000_000,
                      label: "订单金额",
                    })
                  : { ok: true, value: null };
                const amountYuan = parsedAmount.ok ? parsedAmount.value : null;
                return (
                  <div
                    key={order.order_no}
                    className="rounded-lg bg-surface-subtle/80 p-2.5 ring-1 ring-inset ring-border flex flex-col gap-2 text-xs select-text"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="min-w-0">
                        <div className="flex items-center gap-2">
                          <span className="font-mono font-bold text-emerald-700 dark:text-emerald-300">
                            {order.order_no}
                          </span>
                          <span className="font-mono font-semibold text-foreground">
                            {order.train_code}
                          </span>
                          <span className="text-muted-foreground">
                            {order.from_station_name} → {order.to_station_name}
                          </span>
                        </div>
                        <div className="text-[11px] text-muted-foreground mt-0.5">
                          {order.train_date} · {order.seat_type_name} ·{" "}
                          {order.passenger_names.join("、")}
                        </div>
                      </div>
                      <div className="text-right shrink-0">
                        {order.total_price ? (
                          <div className="font-mono font-semibold text-amber-700 dark:text-amber-300">
                            ¥{order.total_price}
                          </div>
                        ) : null}
                        <div className="text-[10.5px] text-muted-foreground">
                          {order.status_text}
                        </div>
                      </div>
                    </div>

                    <div className="flex items-center justify-end gap-1.5 border-t border-border/60 pt-1.5">
                      <Button
                        variant="outline"
                        size="xs"
                        onClick={() => void verifyPostPayOrder(order.order_no)}
                        disabled={!isTauri || postPayChecking}
                      >
                        {postPayChecking ? (
                          <Loader2 className="h-3 w-3 animate-spin" />
                        ) : (
                          <RefreshCw className="h-3 w-3" />
                        )}
                        <span>回查支付结果</span>
                      </Button>
                      <Button
                        variant="default"
                        size="xs"
                        onClick={() =>
                          void startAutoPayForOrder({
                            order_no: order.order_no,
                            account_id:
                              appStatus?.session.account_id || "default",
                            task_id: null,
                            seat_type: null,
                            seat_label: order.seat_type_name,
                            amount_yuan: amountYuan,
                            explicit_user_selected: true,
                          })
                        }
                        disabled={!isTauri || payActionBusy || payActive}
                      >
                        <CreditCard className="h-3 w-3" />
                        <span>自动支付此订单</span>
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          ) : unpaidOrdersQueried ? (
            <div className="text-xs text-muted-foreground">
              当前 12306 账号暂无未完成订单。
            </div>
          ) : null}

          {lastReconcileOutcome &&
          lastReconcileOutcome.resolved_waitlist_orders.length > 0 ? (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-2">
              {lastReconcileOutcome.resolved_waitlist_orders.map((wl) => {
                const wlMeta = getWaitlistStateMeta(wl.state);
                return (
                  <div
                    key={wl.reserve_no}
                    className="rounded-lg bg-indigo-500/8 p-2.5 ring-1 ring-inset ring-indigo-500/30 flex items-center justify-between gap-2 text-xs select-text"
                  >
                    <div>
                      <div className="flex items-center gap-1.5">
                        <span className="font-mono font-bold text-indigo-700 dark:text-indigo-300">
                          {wl.reserve_no}
                        </span>
                        <span className="font-mono font-semibold">
                          {wl.train_code}
                        </span>
                        {wlMeta ? (
                          <span
                            className={cn(
                              "rounded px-1.5 py-0.5 text-[10px] font-medium",
                              wlMeta.badgeClass,
                            )}
                          >
                            {wlMeta.label}
                          </span>
                        ) : null}
                      </div>
                      <div className="text-[11px] text-muted-foreground mt-0.5">
                        {wl.train_date} · {wl.passenger_names.join("、")}
                      </div>
                    </div>
                    {wl.prepay_yuan !== null ? (
                      <div className="font-mono font-semibold text-amber-700 dark:text-amber-300">
                        预付 ¥{wl.prepay_yuan}
                      </div>
                    ) : null}
                  </div>
                );
              })}
            </div>
          ) : null}

          {unresolvedIntents.length > 0 ? (
            <div className="rounded-lg bg-rose-500/8 ring-1 ring-inset ring-rose-500/25 overflow-hidden">
              <table className="w-full border-collapse text-[11px] select-text">
                <thead className="bg-rose-500/10 text-[10.5px] text-rose-900 dark:text-rose-200 border-b border-rose-500/20">
                  <tr>
                    <th className="px-2.5 py-1.5 text-left font-medium">状态</th>
                    <th className="px-2.5 py-1.5 text-left font-medium">车次 / 日期</th>
                    <th className="px-2.5 py-1.5 text-left font-medium">席别</th>
                    <th className="px-2.5 py-1.5 text-left font-medium">乘车人</th>
                    <th className="px-2.5 py-1.5 text-left font-medium">说明</th>
                    <th className="px-2.5 py-1.5 text-right font-medium">更新时间</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-rose-500/15">
                  {unresolvedIntents.map((intent) => {
                    const meta = getOrderIntentStatusMeta(intent.status);
                    return (
                      <tr key={intent.id}>
                        <td className="px-2.5 py-1.5">
                          <span
                            className={cn(
                              "inline-flex items-center rounded px-1.5 py-0.5 text-[10px] font-medium",
                              meta.badgeClass,
                            )}
                          >
                            {meta.label}
                          </span>
                        </td>
                        <td className="px-2.5 py-1.5 font-mono">
                          {intent.train_code} {intent.train_date}
                        </td>
                        <td className="px-2.5 py-1.5">
                          {getSeatLabelZh(intent.seat_type)}
                        </td>
                        <td className="px-2.5 py-1.5">
                          {(Array.isArray(intent.passenger_names)
                            ? intent.passenger_names
                            : []
                          ).join("、")}
                        </td>
                        <td className="px-2.5 py-1.5 text-muted-foreground">
                          {intent.reason ?? "--"}
                        </td>
                        <td className="px-2.5 py-1.5 text-right font-mono text-[10px] text-muted-foreground">
                          {formatShortDateTime(intent.updated_at_ms)}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          ) : null}
        </section>
      ) : null}

      {/* Collapsed Disclosure for Historical Order Intents when nothing is unresolved */}
      {orderIntents.length > 0 && unresolvedIntents.length === 0 ? (
        <details className="group panel-surface px-3.5 py-2.5">
          <summary className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground hover:text-foreground cursor-pointer list-none">
            <ChevronRight className="h-3.5 w-3.5 transition-transform group-open:rotate-90" />
            <span>下单记录 ({orderIntents.length})</span>
          </summary>

          <div className="mt-2.5 rounded-lg bg-surface-subtle/70 ring-1 ring-inset ring-border overflow-hidden">
            <table className="w-full border-collapse text-[11px] select-text">
              <thead className="bg-muted/70 text-[10.5px] text-muted-foreground border-b border-border">
                <tr>
                  <th className="px-2.5 py-1 text-left font-medium">状态</th>
                  <th className="px-2.5 py-1 text-left font-medium">车次 / 日期</th>
                  <th className="px-2.5 py-1 text-left font-medium">席别</th>
                  <th className="px-2.5 py-1 text-left font-medium">乘车人</th>
                  <th className="px-2.5 py-1 text-left font-medium">订单号</th>
                  <th className="px-2.5 py-1 text-left font-medium">说明</th>
                  <th className="px-2.5 py-1 text-right font-medium">更新时间</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-border/60">
                {orderIntents.map((intent) => {
                  const meta = getOrderIntentStatusMeta(intent.status);
                  return (
                    <tr key={intent.id} className="hover:bg-muted/40">
                      <td className="px-2.5 py-1 whitespace-nowrap">
                        <span
                          className={cn(
                            "inline-flex items-center rounded px-1.5 py-0.5 text-[10px] font-medium",
                            meta.badgeClass,
                          )}
                        >
                          {meta.label}
                        </span>
                      </td>
                      <td className="px-2.5 py-1 font-mono whitespace-nowrap">
                        {intent.train_code} {intent.train_date}
                      </td>
                      <td className="px-2.5 py-1 whitespace-nowrap">
                        {getSeatLabelZh(intent.seat_type)}
                      </td>
                      <td className="px-2.5 py-1 max-w-[140px] truncate">
                        {(Array.isArray(intent.passenger_names)
                          ? intent.passenger_names
                          : []
                        ).join("、")}
                      </td>
                      <td className="px-2.5 py-1 font-mono whitespace-nowrap">
                        {intent.order_no ?? "--"}
                      </td>
                      <td className="px-2.5 py-1 text-muted-foreground truncate max-w-[220px]">
                        {intent.reason ?? "--"}
                      </td>
                      <td className="px-2.5 py-1 text-right font-mono text-[10px] text-muted-foreground whitespace-nowrap">
                        {formatShortDateTime(intent.updated_at_ms)}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </details>
      ) : null}
    </div>
  );
}
