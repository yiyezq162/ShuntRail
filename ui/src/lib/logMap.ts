import type { LogLevel } from "../bindings";

export type LogLevelFilter = "ALL" | LogLevel;

export interface LogLevelMeta {
  zh: string;
  dotClass: string;
  badgeClass: string;
  textClass: string;
}

export const LOG_LEVEL_META: Record<LogLevel, LogLevelMeta> = {
  Info: {
    zh: "信息",
    dotClass: "bg-sky-500 dark:bg-sky-400",
    badgeClass:
      "bg-sky-500/10 text-sky-700 ring-1 ring-inset ring-sky-500/20 dark:bg-sky-400/12 dark:text-sky-300 dark:ring-sky-400/25",
    textClass: "text-foreground/90",
  },
  Success: {
    zh: "成功",
    dotClass: "bg-emerald-500 dark:bg-emerald-400",
    badgeClass:
      "bg-emerald-500/10 text-emerald-700 ring-1 ring-inset ring-emerald-500/20 dark:bg-emerald-400/12 dark:text-emerald-300 dark:ring-emerald-400/25",
    textClass: "text-emerald-700 dark:text-emerald-300",
  },
  Warn: {
    zh: "警告",
    dotClass: "bg-amber-500 dark:bg-amber-400",
    badgeClass:
      "bg-amber-500/12 text-amber-700 ring-1 ring-inset ring-amber-500/25 dark:bg-amber-400/14 dark:text-amber-300 dark:ring-amber-400/25",
    textClass: "text-amber-700 dark:text-amber-300",
  },
  Error: {
    zh: "错误",
    dotClass: "bg-rose-500 dark:bg-rose-400",
    badgeClass:
      "bg-rose-500/12 text-rose-700 ring-1 ring-inset ring-rose-500/25 dark:bg-rose-400/14 dark:text-rose-300 dark:ring-rose-400/25",
    textClass: "text-rose-700 dark:text-rose-300",
  },
  Debug: {
    zh: "调试",
    dotClass: "bg-slate-400 dark:bg-slate-500",
    badgeClass:
      "bg-slate-500/10 text-slate-600 ring-1 ring-inset ring-slate-500/20 dark:bg-slate-400/10 dark:text-slate-400 dark:ring-slate-400/20",
    textClass: "text-muted-foreground",
  },
};

export const LOG_FILTER_OPTIONS: ReadonlyArray<{
  value: LogLevelFilter;
  label: string;
}> = [
  { value: "ALL", label: "全部" },
  { value: "Info", label: "信息" },
  { value: "Success", label: "成功" },
  { value: "Warn", label: "警告" },
  { value: "Error", label: "错误" },
];

const LOG_SOURCE_LABELS: Record<string, string> = {
  query: "查票",
  ticket: "查票",
  tickets: "查票",
  session: "会话",
  auth: "会话",
  login: "登录",
  clock: "校时",
  time: "校时",
  stations: "站点",
  station: "站点",
  system: "系统",
  app: "系统",
  startup: "系统",
  pay: "支付",
  payment: "支付",
  risk: "风控",
  keychain: "钥匙串",
  diagnostics: "诊断",
  env: "环境",
  waitlist: "候补",
  cdn: "分流",
  cdn_pool: "CDN",
  ecs: "ECS",
  network: "网络",
  task: "任务",
  tasks: "任务",
  engine: "引擎",
  order: "下单",
  orders: "订单",
  intent: "下单记录",
  reconcile: "状态刷新",
  passenger: "乘车人",
  passengers: "乘车人",
  submit: "提交",
  queue: "排队",
  notify: "通知",
  group: "替代组",
  multi_station: "买长乘短",
  autopay: "自动支付",
  auto_pay: "自动支付",
  pay_flow: "支付流",
  cashier: "收银台",
  takeover: "人工接管",
  keyring: "钥匙串",
};

const UNKNOWN_LOG_LEVEL_META: LogLevelMeta = {
  zh: "未知",
  dotClass: "bg-orange-500",
  badgeClass:
    "bg-orange-500/12 text-orange-700 ring-1 ring-inset ring-orange-500/25 dark:bg-orange-400/14 dark:text-orange-300 dark:ring-orange-400/25",
  textClass: "text-foreground/90",
};

export function getLogLevelMeta(level: LogLevel | string): LogLevelMeta {
  if (typeof level !== "string") return UNKNOWN_LOG_LEVEL_META;
  return (
    (LOG_LEVEL_META as Record<string, LogLevelMeta | undefined>)[level] ??
    UNKNOWN_LOG_LEVEL_META
  );
}

export function getLogSourceLabel(source: string): string {
  if (typeof source !== "string") return "系统";
  const normalized = source.trim().toLowerCase();
  return LOG_SOURCE_LABELS[normalized] ?? (source.trim() || "系统");
}
