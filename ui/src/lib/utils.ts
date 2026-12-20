import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import type {
  CdnNodeHealth,
  CdnNodeSource,
  OrderIntentStatus,
  PayFlowPhase,
  SeatType,
  TaskRecord_Serialize,
  TaskState,
  TrainTicket,
  WaitlistState,
} from "../bindings";
import { getSeatAvailability, getSeatLabelZh, isSeatWaitlist } from "./seatMap";

export function cn(...inputs: ClassValue[]): string {
  return twMerge(clsx(inputs));
}

function formatUtcDateYMD(date: Date): string {
  const year = date.getUTCFullYear();
  const month = String(date.getUTCMonth() + 1).padStart(2, "0");
  const day = String(date.getUTCDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

const CST_OFFSET_MS = 8 * 60 * 60 * 1000;
const DAY_MS = 24 * 60 * 60 * 1000;

export function todayCstDate(): string {
  return formatUtcDateYMD(new Date(Date.now() + CST_OFFSET_MS));
}

export function addDaysFromTodayCst(days: number): string {
  return formatUtcDateYMD(
    new Date(Date.now() + CST_OFFSET_MS + days * DAY_MS),
  );
}

export function maxPresaleCstDate(): string {
  return addDaysFromTodayCst(14);
}

export function isBeyondPresaleWindow(dateStr: string): boolean {
  return /^\d{4}-\d{2}-\d{2}$/.test(dateStr) && dateStr > maxPresaleCstDate();
}

export function getTodayDateString(): string {
  return todayCstDate();
}

export function getTomorrowDateString(): string {
  return addDaysFromTodayCst(1);
}

export function clampDateToCstToday(dateStr: string): string {
  const today = todayCstDate();
  if (!/^\d{4}-\d{2}-\d{2}$/.test(dateStr)) {
    return today;
  }
  return dateStr < today ? today : dateStr;
}

export function shiftDateString(dateStr: string, deltaDays: number): string {
  const parts = dateStr.split("-").map((v) => Number.parseInt(v, 10));
  const year = parts[0];
  const month = parts[1];
  const day = parts[2];
  if (
    year === undefined ||
    month === undefined ||
    day === undefined ||
    Number.isNaN(year) ||
    Number.isNaN(month) ||
    Number.isNaN(day)
  ) {
    return getTomorrowDateString();
  }
  const shiftedMs = Date.UTC(year, month - 1, day) + deltaDays * DAY_MS;
  return clampDateToCstToday(formatUtcDateYMD(new Date(shiftedMs)));
}

export function getRelativeDateTag(dateStr: string): string | null {
  const todayStr = todayCstDate();
  const tParts = todayStr.split("-").map((v) => Number.parseInt(v, 10));
  const parts = dateStr.split("-").map((v) => Number.parseInt(v, 10));
  const ty = tParts[0];
  const tm = tParts[1];
  const td = tParts[2];
  const year = parts[0];
  const month = parts[1];
  const day = parts[2];
  if (
    ty === undefined ||
    tm === undefined ||
    td === undefined ||
    year === undefined ||
    month === undefined ||
    day === undefined ||
    Number.isNaN(year) ||
    Number.isNaN(month) ||
    Number.isNaN(day)
  ) {
    return null;
  }
  const baseMs = Date.UTC(ty, tm - 1, td);
  const targetMs = Date.UTC(year, month - 1, day);
  const diffDays = Math.round((targetMs - baseMs) / DAY_MS);
  if (diffDays === 0) return "今天";
  if (diffDays === 1) return "明天";
  if (diffDays === 2) return "后天";
  if (diffDays === -1) return "昨天";
  if (diffDays >= 15) return "未开售";
  const weekdays = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];
  return weekdays[new Date(targetMs).getUTCDay()] ?? null;
}

export function formatClockHMS(ms: number): string {
  const d = new Date(ms);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const ss = String(d.getSeconds()).padStart(2, "0");
  return `${hh}:${mm}:${ss}`;
}

export function formatLogTimestamp(tsMs: number): string {
  const d = new Date(tsMs);
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const ss = String(d.getSeconds()).padStart(2, "0");
  const mmm = String(d.getMilliseconds()).padStart(3, "0");
  return `${hh}:${mm}:${ss}.${mmm}`;
}

export type TrainTypeCategory = "G" | "D" | "C" | "Z" | "T" | "K" | "OTHER";

export interface TrainTypeOption {
  id: TrainTypeCategory;
  label: string;
  dotClass: string;
  barClass: string;
  textClass: string;
}

export const TRAIN_TYPE_OPTIONS: ReadonlyArray<TrainTypeOption> = [
  {
    id: "G",
    label: "G 高铁",
    dotClass: "bg-blue-500",
    barClass: "bg-blue-500",
    textClass: "text-blue-600 dark:text-blue-400",
  },
  {
    id: "D",
    label: "D 动车",
    dotClass: "bg-teal-500",
    barClass: "bg-teal-500",
    textClass: "text-teal-600 dark:text-teal-400",
  },
  {
    id: "C",
    label: "C 城际",
    dotClass: "bg-indigo-500",
    barClass: "bg-indigo-500",
    textClass: "text-indigo-600 dark:text-indigo-400",
  },
  {
    id: "Z",
    label: "Z 直达",
    dotClass: "bg-violet-500",
    barClass: "bg-violet-500",
    textClass: "text-violet-600 dark:text-violet-400",
  },
  {
    id: "T",
    label: "T 特快",
    dotClass: "bg-amber-500",
    barClass: "bg-amber-500",
    textClass: "text-amber-600 dark:text-amber-400",
  },
  {
    id: "K",
    label: "K 快速",
    dotClass: "bg-orange-500",
    barClass: "bg-orange-500",
    textClass: "text-orange-600 dark:text-orange-400",
  },
  {
    id: "OTHER",
    label: "其他",
    dotClass: "bg-slate-400",
    barClass: "bg-slate-400",
    textClass: "text-slate-600 dark:text-slate-400",
  },
];

export const TRAIN_TYPE_STYLE_MAP: Record<TrainTypeCategory, TrainTypeOption> =
  Object.fromEntries(TRAIN_TYPE_OPTIONS.map((opt) => [opt.id, opt])) as Record<
    TrainTypeCategory,
    TrainTypeOption
  >;

export function classifyTrainType(trainCode: string): TrainTypeCategory {
  const prefix = trainCode.trim().charAt(0).toUpperCase();
  if (
    prefix === "G" ||
    prefix === "D" ||
    prefix === "C" ||
    prefix === "Z" ||
    prefix === "T" ||
    prefix === "K"
  ) {
    return prefix;
  }
  return "OTHER";
}

export type TimeWindowFilter = "ALL" | "00-06" | "06-12" | "12-18" | "18-24";

export const TIME_WINDOW_OPTIONS: ReadonlyArray<{
  id: TimeWindowFilter;
  label: string;
}> = [
  { id: "ALL", label: "全天" },
  { id: "00-06", label: "00-06" },
  { id: "06-12", label: "06-12" },
  { id: "12-18", label: "12-18" },
  { id: "18-24", label: "18-24" },
];

export function matchesTimeWindow(
  startTime: string,
  windowFilter: TimeWindowFilter,
): boolean {
  if (windowFilter === "ALL") return true;
  const [hourStr, minStr] = startTime.split(":");
  const hour = Number.parseInt(hourStr ?? "", 10);
  const minute = Number.parseInt(minStr ?? "0", 10);
  if (Number.isNaN(hour)) return true;
  const totalMinutes = hour * 60 + (Number.isNaN(minute) ? 0 : minute);

  switch (windowFilter) {
    case "00-06":
      return totalMinutes >= 0 && totalMinutes < 360;
    case "06-12":
      return totalMinutes >= 360 && totalMinutes < 720;
    case "12-18":
      return totalMinutes >= 720 && totalMinutes < 1080;
    case "18-24":
      return totalMinutes >= 1080 && totalMinutes <= 1440;
  }
}

export function matchesStations(train: TrainTicket, from: string, to: string): boolean {
  return train.from_station_code === from && train.to_station_code === to;
}

export function trainRouteLabel(train: TrainTicket): string {
  return `${train.train_code} ${train.from_station_name} → ${train.to_station_name}`;
}

export function getTrainSelectionKey(train: TrainTicket): string {
  return `${train.train_no}::${train.train_code}::${train.from_station_code}::${train.to_station_code}::${train.query_date}`;
}

export interface TaskStateMeta {
  label: string;
  dotClass: string;
  className: string;
  pulse?: boolean;
  unknown?: boolean;
}

const KNOWN_TASK_STATES = new Set<string>([
  "Idle",
  "Monitoring",
  "Paused",
  "LockedPendingPay",
  "WaitlistActive",
  "NeedsTakeover",
  "UnknownResult",
  "Completed",
]);

export function isKnownTaskState(state: unknown): state is TaskState {
  return typeof state === "string" && KNOWN_TASK_STATES.has(state);
}

export function getTaskStateMeta(state: TaskState | string): TaskStateMeta {
  switch (state) {
    case "Idle":
      return {
        label: "空闲就绪",
        dotClass: "bg-slate-400 dark:bg-slate-500",
        className:
          "bg-muted/70 text-muted-foreground ring-1 ring-inset ring-border",
      };
    case "Monitoring":
      return {
        label: "余票监控中",
        dotClass: "bg-blue-500",
        pulse: true,
        className:
          "bg-blue-500/10 text-blue-700 ring-1 ring-inset ring-blue-500/25 dark:bg-blue-400/15 dark:text-blue-300 dark:ring-blue-400/30",
      };
    case "Paused":
      return {
        label: "已暂停",
        dotClass: "bg-amber-500",
        className:
          "bg-amber-500/10 text-amber-800 ring-1 ring-inset ring-amber-500/25 dark:bg-amber-400/12 dark:text-amber-200 dark:ring-amber-400/25",
      };
    case "LockedPendingPay":
      return {
        label: "已锁单待支付",
        dotClass: "bg-amber-500",
        pulse: true,
        className:
          "bg-amber-500/12 text-amber-700 ring-1 ring-inset ring-amber-500/30 dark:bg-amber-400/15 dark:text-amber-300 dark:ring-amber-400/30",
      };
    case "WaitlistActive":
      return {
        label: "候补监控中",
        dotClass: "bg-sky-500",
        pulse: true,
        className:
          "bg-sky-500/10 text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:bg-sky-400/15 dark:text-sky-300 dark:ring-sky-400/30",
      };
    case "NeedsTakeover":
      return {
        label: "需人工接管",
        dotClass: "bg-rose-500",
        pulse: true,
        className:
          "bg-rose-500/12 text-rose-700 ring-1 ring-inset ring-rose-500/30 dark:bg-rose-400/15 dark:text-rose-300 dark:ring-rose-400/30",
      };
    case "UnknownResult":
      return {
        label: "结果待核验",
        dotClass: "bg-orange-500",
        className:
          "bg-orange-500/12 text-orange-700 ring-1 ring-inset ring-orange-500/30 dark:bg-orange-400/15 dark:text-orange-300 dark:ring-orange-400/30",
      };
    case "Completed":
      return {
        label: "任务已完成",
        dotClass: "bg-emerald-500",
        className:
          "bg-emerald-500/12 text-emerald-700 ring-1 ring-inset ring-emerald-500/25 dark:bg-emerald-400/15 dark:text-emerald-300 dark:ring-emerald-400/30",
      };
    default:
      return {
        label: "未知状态（待核验）",
        dotClass: "bg-orange-500",
        pulse: true,
        unknown: true,
        className:
          "bg-orange-500/12 text-orange-700 ring-1 ring-inset ring-orange-500/35 dark:bg-orange-400/15 dark:text-orange-300 dark:ring-orange-400/35",
      };
  }
}

const TASK_STATE_PRIORITY: Record<TaskState, number> = {
  UnknownResult: 7,
  NeedsTakeover: 6,
  LockedPendingPay: 5,
  Monitoring: 4,
  WaitlistActive: 3,
  Paused: 2,
  Completed: 1,
  Idle: 0,
};

export function computeAggregateTaskState(
  tasks: ReadonlyArray<TaskRecord_Serialize>,
  fallbackState: TaskState = "Idle",
): TaskState {
  if (tasks.length === 0) {
    return fallbackState;
  }
  let highest: TaskState = "Idle";
  for (const task of tasks) {
    const normalized: TaskState = isKnownTaskState(task?.state)
      ? task.state
      : "UnknownResult";
    if (TASK_STATE_PRIORITY[normalized] > TASK_STATE_PRIORITY[highest]) {
      highest = normalized;
    }
  }
  return highest;
}

export interface OrderIntentStatusMeta {
  label: string;
  badgeClass: string;
  unknown?: boolean;
}

const KNOWN_ORDER_INTENT_STATUSES = new Set<string>([
  "ConfirmSent",
  "Queued",
  "ConfirmedOrder",
  "FailedTerminal",
  "UnknownResult",
  "ReconciledNoOrder",
]);

export function isKnownOrderIntentStatus(
  status: unknown,
): status is OrderIntentStatus {
  return typeof status === "string" && KNOWN_ORDER_INTENT_STATUSES.has(status);
}

export function getOrderIntentStatusMeta(
  status: OrderIntentStatus | string,
): OrderIntentStatusMeta {
  switch (status) {
    case "ConfirmSent":
      return {
        label: "提交中",
        badgeClass:
          "bg-sky-500/10 text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:bg-sky-400/12 dark:text-sky-300 dark:ring-sky-400/25",
      };
    case "Queued":
      return {
        label: "排队中",
        badgeClass:
          "bg-blue-500/10 text-blue-700 ring-1 ring-inset ring-blue-500/25 dark:bg-blue-400/12 dark:text-blue-300 dark:ring-blue-400/25",
      };
    case "ConfirmedOrder":
      return {
        label: "已锁票",
        badgeClass:
          "bg-emerald-500/12 text-emerald-700 ring-1 ring-inset ring-emerald-500/25 dark:bg-emerald-400/15 dark:text-emerald-300 dark:ring-emerald-400/25",
      };
    case "FailedTerminal":
      return {
        label: "明确失败",
        badgeClass:
          "bg-muted/80 text-muted-foreground ring-1 ring-inset ring-border",
      };
    case "UnknownResult":
      return {
        label: "出单结果待确认",
        badgeClass:
          "bg-rose-500/14 text-rose-700 ring-1 ring-inset ring-rose-500/35 dark:bg-rose-400/18 dark:text-rose-300 dark:ring-rose-400/35",
      };
    case "ReconciledNoOrder":
      return {
        label: "已确认未出单",
        badgeClass:
          "bg-amber-500/12 text-amber-700 ring-1 ring-inset ring-amber-500/25 dark:bg-amber-400/14 dark:text-amber-300 dark:ring-amber-400/25",
      };
    default:
      return {
        label: "未知订单状态（待核对）",
        unknown: true,
        badgeClass:
          "bg-rose-500/14 text-rose-700 ring-1 ring-inset ring-rose-500/35 dark:bg-rose-400/18 dark:text-rose-300 dark:ring-rose-400/35",
      };
  }
}

export function formatPostPayStatusZh(status: string): string {
  switch (status) {
    case "paid_confirmed":
    case "confirmed_paid":
      return "已支付成功";
    case "still_unpaid":
      return "待支付";
    case "cancelled_on_12306":
      return "已在 12306 取消";
    case "absent_from_unpaid_needs_verify":
      return "未查到待支付记录（可能已取消）";
    case "needs_review":
      return "结果未知（请人工核对）";
    case "mixed_ticket_states_needs_verify":
    case "partial_refund_needs_verify":
    case "partially_refunded":
    case "manual_verify_required":
      return "订单含部分退票或混合状态（请人工核对）";
    default:
      return "状态未知（请人工核对）";
  }
}

export function formatShortDateTime(ms: number): string {
  const d = new Date(ms);
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  const ss = String(d.getSeconds()).padStart(2, "0");
  return `${month}-${day} ${hh}:${mm}:${ss}`;
}

export function formatMonthDayTime(ms: number): string {
  const d = new Date(ms);
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mm = String(d.getMinutes()).padStart(2, "0");
  return `${month}-${day} ${hh}:${mm}`;
}

export function formatBeijingShortDateTime(ms: number): string {
  const d = new Date(ms + CST_OFFSET_MS);
  const month = String(d.getUTCMonth() + 1).padStart(2, "0");
  const day = String(d.getUTCDate()).padStart(2, "0");
  const hh = String(d.getUTCHours()).padStart(2, "0");
  const mm = String(d.getUTCMinutes()).padStart(2, "0");
  const ss = String(d.getUTCSeconds()).padStart(2, "0");
  return `${month}-${day} ${hh}:${mm}:${ss}`;
}

export interface WaitlistStateMeta {
  label: string;
  badgeClass: string;
  unknown?: boolean;
}

const KNOWN_WAITLIST_STATES = new Set<string>([
  "None",
  "Preparing",
  "SubmittedPendingPrepay",
  "PrepayUnknown",
  "Active",
  "Fulfilled",
  "Cancelled",
  "Failed",
]);

export function isKnownWaitlistState(state: unknown): state is WaitlistState {
  return typeof state === "string" && KNOWN_WAITLIST_STATES.has(state);
}

export function getWaitlistStateMeta(
  state: WaitlistState | string,
): WaitlistStateMeta | null {
  switch (state) {
    case "None":
      return null;
    case "Preparing":
      return {
        label: "候补准备",
        badgeClass:
          "bg-sky-500/10 text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:text-sky-300",
      };
    case "SubmittedPendingPrepay":
      return {
        label: "候补待预付",
        badgeClass:
          "bg-amber-500/12 text-amber-700 ring-1 ring-inset ring-amber-500/30 dark:text-amber-300",
      };
    case "PrepayUnknown":
      return {
        label: "候补预付未知",
        badgeClass:
          "bg-rose-500/14 text-rose-700 ring-1 ring-inset ring-rose-500/35 dark:text-rose-300",
      };
    case "Active":
      return {
        label: "候补已生效",
        badgeClass:
          "bg-indigo-500/12 text-indigo-700 ring-1 ring-inset ring-indigo-500/30 dark:text-indigo-300",
      };
    case "Fulfilled":
      return {
        label: "候补兑现成功",
        badgeClass:
          "bg-emerald-500/12 text-emerald-700 ring-1 ring-inset ring-emerald-500/30 dark:text-emerald-300",
      };
    case "Cancelled":
      return {
        label: "候补已取消",
        badgeClass:
          "bg-muted/80 text-muted-foreground ring-1 ring-inset ring-border",
      };
    case "Failed":
      return {
        label: "候补失败",
        badgeClass:
          "bg-rose-500/10 text-rose-700 ring-1 ring-inset ring-rose-500/25 dark:text-rose-300",
      };
    default:
      return {
        label: "候补状态未知（待核对）",
        unknown: true,
        badgeClass:
          "bg-rose-500/14 text-rose-700 ring-1 ring-inset ring-rose-500/35 dark:text-rose-300",
      };
  }
}

const KNOWN_PAY_PHASES = new Set<string>([
  "Idle",
  "Authorizing",
  "HandingOffSession",
  "Stage1Account",
  "Stage2Cashier",
  "Stage2Submitted",
  "PostPayVerifying",
  "PaidConfirmed",
  "TakenOver",
  "Blocked",
  "Failed",
]);

export function isKnownPayPhase(phase: unknown): phase is PayFlowPhase {
  return typeof phase === "string" && KNOWN_PAY_PHASES.has(phase);
}

export function isPayPhaseTerminal(phase: PayFlowPhase | string): boolean {
  return (
    phase === "PaidConfirmed" ||
    phase === "TakenOver" ||
    phase === "Blocked" ||
    phase === "Failed"
  );
}

export function isPayPhaseActive(phase: PayFlowPhase | string): boolean {
  return (
    phase === "Authorizing" ||
    phase === "HandingOffSession" ||
    phase === "Stage1Account" ||
    phase === "Stage2Cashier" ||
    phase === "Stage2Submitted" ||
    phase === "PostPayVerifying"
  );
}

export interface PayPhaseMeta {
  label: string;
  badgeClass: string;
  pulse?: boolean;
  unknown?: boolean;
}

export function getPayPhaseMeta(phase: PayFlowPhase | string): PayPhaseMeta {
  switch (phase) {
    case "Idle":
      return {
        label: "待命",
        badgeClass:
          "bg-muted/80 text-muted-foreground ring-1 ring-inset ring-border",
      };
    case "Authorizing":
      return {
        label: "策略授权校验中",
        pulse: true,
        badgeClass:
          "bg-sky-500/10 text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:text-sky-300",
      };
    case "HandingOffSession":
      return {
        label: "交接登录态",
        pulse: true,
        badgeClass:
          "bg-sky-500/10 text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:text-sky-300",
      };
    case "Stage1Account":
      return {
        label: "Stage1 · 填充账号",
        pulse: true,
        badgeClass:
          "bg-blue-500/12 text-blue-700 ring-1 ring-inset ring-blue-500/25 dark:text-blue-300",
      };
    case "Stage2Cashier":
      return {
        label: "Stage2 · 收银台核验",
        pulse: true,
        badgeClass:
          "bg-indigo-500/12 text-indigo-700 ring-1 ring-inset ring-indigo-500/25 dark:text-indigo-300",
      };
    case "Stage2Submitted":
      return {
        label: "已点确认 · 持续盯控风控",
        pulse: true,
        badgeClass:
          "bg-amber-500/14 text-amber-700 ring-1 ring-inset ring-amber-500/30 dark:text-amber-300",
      };
    case "PostPayVerifying":
      return {
        label: "回查 12306 支付结果中",
        pulse: true,
        badgeClass:
          "bg-sky-500/12 text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:text-sky-300",
      };
    case "PaidConfirmed":
      return {
        label: "12306 已确认支付",
        badgeClass:
          "bg-emerald-500/12 text-emerald-700 ring-1 ring-inset ring-emerald-500/30 dark:text-emerald-300",
      };
    case "TakenOver":
      return {
        label: "需人工接管",
        pulse: true,
        badgeClass:
          "bg-rose-500/14 text-rose-700 ring-1 ring-inset ring-rose-500/35 dark:text-rose-300",
      };
    case "Blocked":
      return {
        label: "策略拦截",
        badgeClass:
          "bg-amber-500/12 text-amber-700 ring-1 ring-inset ring-amber-500/30 dark:text-amber-300",
      };
    case "Failed":
      return {
        label: "自动支付失败",
        badgeClass:
          "bg-rose-500/12 text-rose-700 ring-1 ring-inset ring-rose-500/30 dark:text-rose-300",
      };
    default:
      return {
        label: "未知支付状态（请人工核对）",
        pulse: true,
        unknown: true,
        badgeClass:
          "bg-rose-500/14 text-rose-700 ring-1 ring-inset ring-rose-500/35 dark:text-rose-300",
      };
  }
}

export interface CdnNodeHealthMeta {
  label: string;
  badgeClass: string;
}

export function getCdnNodeHealthMeta(
  health: CdnNodeHealth | string,
): CdnNodeHealthMeta {
  switch (health) {
    case "Prewarmed":
      return {
        label: "预热就绪",
        badgeClass:
          "bg-emerald-500/14 text-emerald-700 ring-1 ring-inset ring-emerald-500/30 dark:bg-emerald-400/16 dark:text-emerald-300 dark:ring-emerald-400/30",
      };
    case "Healthy":
      return {
        label: "健康",
        badgeClass:
          "bg-green-500/12 text-green-700 ring-1 ring-inset ring-green-500/25 dark:bg-green-400/14 dark:text-green-300 dark:ring-green-400/25",
      };
    case "CoolingDown":
      return {
        label: "熔断冷却中",
        badgeClass:
          "bg-amber-500/14 text-amber-700 ring-1 ring-inset ring-amber-500/30 dark:bg-amber-400/16 dark:text-amber-300 dark:ring-amber-400/30",
      };
    case "Unhealthy":
      return {
        label: "异常",
        badgeClass:
          "bg-rose-500/12 text-rose-700 ring-1 ring-inset ring-rose-500/30 dark:bg-rose-400/14 dark:text-rose-300 dark:ring-rose-400/30",
      };
    case "Untested":
      return {
        label: "未测",
        badgeClass:
          "bg-muted/80 text-muted-foreground ring-1 ring-inset ring-border",
      };
    default:
      return {
        label: "未知",
        badgeClass:
          "bg-orange-500/12 text-orange-700 ring-1 ring-inset ring-orange-500/30 dark:bg-orange-400/15 dark:text-orange-300 dark:ring-orange-400/30",
      };
  }
}

export function getCdnNodeSourceLabel(source: CdnNodeSource | string): string {
  switch (source) {
    case "Ecs":
      return "ECS";
    case "SystemDns":
      return "系统DNS";
    case "Seed":
      return "种子";
    case "History":
      return "历史";
    default:
      return typeof source === "string" && source.trim() ? source : "未知";
  }
}

export interface StrictNumericResult {
  ok: boolean;
  value: number | null;
  error?: string;
}

const STRICT_INT_RE = /^\d+$/;
const STRICT_DECIMAL_RE = /^\d+(?:\.\d{1,2})?$/;

export function parseStrictOptionalInt(
  raw: string,
  options: { min?: number; max?: number; label: string },
): StrictNumericResult {
  const { min = 0, max = 1_000_000, label } = options;
  if (typeof raw !== "string") {
    return { ok: false, value: null, error: `${label}格式无效` };
  }
  if (raw === "") {
    return { ok: true, value: null };
  }
  if (/^\s+$/.test(raw)) {
    return { ok: false, value: null, error: `${label}不能仅包含空白字符` };
  }
  if (raw !== raw.trim()) {
    return { ok: false, value: null, error: `${label}不能包含前后空白字符` };
  }
  if (raw.startsWith("-")) {
    return { ok: false, value: null, error: `${label}不能为负数` };
  }
  if (!STRICT_INT_RE.test(raw)) {
    return { ok: false, value: null, error: `${label}必须为非负整数` };
  }
  if (raw.length > 15) {
    return {
      ok: false,
      value: null,
      error: `${label}数值过大（最大允许 ${max}）`,
    };
  }
  const value = Number(raw);
  if (!Number.isSafeInteger(value) || value < min || value > max) {
    return {
      ok: false,
      value: null,
      error: `${label}需在 ${min}–${max} 之间`,
    };
  }
  return { ok: true, value };
}

export function parseStrictRequiredInt(
  raw: string,
  options: { min?: number; max?: number; label: string },
): StrictNumericResult {
  const { label } = options;
  if (typeof raw !== "string" || raw === "" || /^\s+$/.test(raw)) {
    return { ok: false, value: null, error: `请输入有效的${label}` };
  }
  return parseStrictOptionalInt(raw, options);
}

export function parseStrictOptionalDecimal(
  raw: string,
  options: { min?: number; max?: number; label: string },
): StrictNumericResult {
  const { min = 0, max = 1_000_000, label } = options;
  if (typeof raw !== "string") {
    return { ok: false, value: null, error: `${label}格式无效` };
  }
  if (raw === "") {
    return { ok: true, value: null };
  }
  if (/^\s+$/.test(raw)) {
    return { ok: false, value: null, error: `${label}不能仅包含空白字符` };
  }
  if (raw !== raw.trim()) {
    return { ok: false, value: null, error: `${label}不能包含前后空白字符` };
  }
  if (raw.startsWith("-")) {
    return { ok: false, value: null, error: `${label}不能为负数` };
  }
  if (!STRICT_DECIMAL_RE.test(raw)) {
    return {
      ok: false,
      value: null,
      error: `${label}必须为合法数字（最多保留两位小数）`,
    };
  }
  const intPart = raw.split(".")[0] ?? "";
  if (intPart.length > 12) {
    return {
      ok: false,
      value: null,
      error: `${label}数值过大（最大允许 ${max}）`,
    };
  }
  const value = Number(raw);
  if (!Number.isFinite(value) || value < min || value > max) {
    return {
      ok: false,
      value: null,
      error: `${label}需在 ${min}–${max} 之间`,
    };
  }
  return { ok: true, value };
}

export interface WaitlistSelectionDiagnosis {
  eligibleCount: number;
  totalChecked: number;
  blockers: string[];
}

export function diagnoseWaitlistSelection(
  trains: ReadonlyArray<TrainTicket>,
  selectedSeats: ReadonlyArray<SeatType>,
  options: { rejectNoSeat: boolean; isReferenceData?: boolean },
): WaitlistSelectionDiagnosis {
  if (options.isReferenceData || trains.length === 0) {
    return { eligibleCount: 0, totalChecked: 0, blockers: [] };
  }
  const effectiveSeats = options.rejectNoSeat
    ? selectedSeats.filter((seat) => seat !== "NoSeat")
    : [...selectedSeats];
  if (effectiveSeats.length === 0) {
    return {
      eligibleCount: 0,
      totalChecked: trains.length,
      blockers: ["当前开启了「无座不提交」且未选择其他席别，无法生成候补候选"],
    };
  }

  let eligibleCount = 0;
  const blockers: string[] = [];
  for (const train of trains) {
    if (train.not_on_sale === true) {
      blockers.push(`${train.train_code} 尚未开售，开售前无法候补`);
      continue;
    }
    if (train.waitlist_eligible !== true) {
      blockers.push(`${train.train_code} 当前 12306 未开放候补资格`);
      continue;
    }
    const blocked = Array.isArray(train.waitlist_blocked_seats)
      ? train.waitlist_blocked_seats
      : [];
    const supported = Array.isArray(train.supported_seats)
      ? train.supported_seats
      : [];
    const matchingSeats = effectiveSeats.filter((seat) => {
      const avail = getSeatAvailability(train.seats, seat);
      if (avail === "NotOnSale") return false;
      if (blocked.includes(seat)) return false;
      return supported.includes(seat) || isSeatWaitlist(avail);
    });
    if (matchingSeats.length > 0) {
      eligibleCount += 1;
      continue;
    }
    const allBlocked = effectiveSeats.every((seat) => blocked.includes(seat));
    if (allBlocked) {
      blockers.push(
        `${train.train_code} 所选席别（${effectiveSeats.map(getSeatLabelZh).join("、")}）候补名额已满或被 12306 禁止`,
      );
    } else {
      blockers.push(
        `${train.train_code} 不支持所选席别（${effectiveSeats.map(getSeatLabelZh).join("、")}）候补`,
      );
    }
  }
  return {
    eligibleCount,
    totalChecked: trains.length,
    blockers,
  };
}
