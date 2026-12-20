import { create } from "zustand";
import type {
  AlternativeGroup,
  AppStatusSnapshot_Serialize,
  AutoPaySettings_Deserialize,
  AutoPaySettings_Serialize,
  CdnDiscoveryReport,
  CdnPoolStatus_Serialize,
  CdnProbeReport,
  EnvDiagnostics_Serialize,
  KeychainReport,
  LogEntry,
  MultiStationStrategy_Serialize,
  NotifyDispatchReport_Serialize,
  NotifySecretsStatus,
  NotifySettings_Deserialize,
  NotifySettings_Serialize,
  OrderIntent_Serialize,
  PartialSubmitPolicy_Serialize,
  Passenger,
  PayCredentialsStatus_Serialize,
  PayEnvCheckReport,
  PayOrderTarget_Deserialize,
  PaySessionSnapshot_Serialize,
  PayWarmupStatus_Serialize,
  PostPayCheckOutcome,
  PurposeCode,
  ReconcileOutcome_Serialize,
  SeatInventory,
  SeatType,
  Station,
  StationExtensionCandidate_Serialize,
  TaskConfig_Deserialize,
  TaskRecord_Serialize,
  TrainTicket,
  UnpaidOrder_Serialize,
  WaitlistConfig_Serialize,
} from "../bindings";
import {
  formatIpcError,
  ipcCheckPayEnvironment,
  ipcClearNotifySecret,
  ipcCreateAlternativeGroup,
  ipcCreateTask,
  ipcDeleteAlternativeGroup,
  ipcDeletePayCredentials,
  ipcDeleteTask,
  ipcDismissCancelledOrder,
  ipcDismissPayTakeover,
  ipcDiscoverCdnNodes,
  ipcExportDiagnosticLogs,
  ipcFetchPassengers,
  ipcFocusPayWindow,
  ipcGetAppStatus,
  ipcGetAutoPaySettings,
  ipcGetCachedPassengers,
  ipcGetCdnStatus,
  ipcGetEnvDiagnostics,
  ipcGetNotifySecretsStatus,
  ipcGetNotifySettings,
  ipcGetPayCredentialsStatus,
  ipcGetPaySessionSnapshot,
  ipcGetPayWarmupStatus,
  ipcListAlternativeGroups,
  ipcListOrderIntents,
  ipcListTasks,
  ipcLoadSampleTickets,
  ipcLoadStations,
  ipcLogoutSession,
  ipcOpenLoginWindow,
  ipcOpenPayWarmupWindow,
  ipcOpenPayWindow,
  ipcProbeCdnNodes,
  ipcQueryTickets,
  ipcQueryUnpaidOrders,
  ipcReconcileUnknownOrders,
  ipcRefreshCdnPool,
  ipcResetCdnBreakers,
  ipcRunMockCashierPayTest,
  ipcRunOfflineRehearsal,
  ipcSaveAutoPaySettings,
  ipcSaveNotifySettings,
  ipcSavePayCredentials,
  ipcSetCdnEnabled,
  ipcStartAutoPayForOrder,
  ipcStartTask,
  ipcStopAllTasks,
  ipcStopTask,
  ipcSubscribeLogs,
  ipcSyncLoginSession,
  ipcSyncServerClock,
  ipcTestKeychainRoundtrip,
  ipcTestNotifyChannels,
  ipcTriggerManualPayTakeover,
  ipcUpdateTask,
  ipcVerifyPostPayOrder,
  isTauriRuntime,
} from "../lib/ipc";
import type { LogLevelFilter } from "../lib/logMap";
import {
  addDaysFromTodayCst,
  clampDateToCstToday,
  getTomorrowDateString,
  getTrainSelectionKey,
  isBeyondPresaleWindow,
  isKnownOrderIntentStatus,
  isKnownTaskState,
  isPayPhaseTerminal,
  matchesStations,
  shiftDateString,
  type TimeWindowFilter,
  type TrainTypeCategory,
} from "../lib/utils";
import {
  ipcCheckAppUpdate,
  ipcDownloadAndInstallUpdate,
  type AppUpdateInfo,
  type AppUpdateProgress,
} from "../lib/updater";

const MAX_LOG_ENTRIES = 500;
const MAX_TOAST_QUEUE = 12;
const THEME_STORAGE_KEY = "shuntrail-theme";

export type ThemeMode = "light" | "dark";
export type PrimaryViewId = "tickets" | "tasks" | "autopay" | "settings";
export type ToastTone = "error" | "warn" | "success" | "info";

export interface ToastItem {
  id: string;
  tone: ToastTone;
  message: string;
  createdAt: number;
}

let toastSeq = 0;
let ticketQuerySeq = 0;
let statusReadSeq = 0;
let tasksReadSeq = 0;
let intentsReadSeq = 0;
let taskStateSeq = 0;
let payStateSeq = 0;
let paySessionReadSeq = 0;
let payWarmupSeq = 0;
let cdnStateSeq = 0;
let notifySettingsSeq = 0;
let notifySecretsSeq = 0;
let autoPaySettingsSeq = 0;
let payCredentialsSeq = 0;
let groupsSeq = 0;
let unpaidOrdersSeq = 0;
let updateCheckSeq = 0;
let keepaliveInFlight = false;

function shouldApplyPaySession(
  current: PaySessionSnapshot_Serialize | null,
  next: PaySessionSnapshot_Serialize,
): boolean {
  if (!current) return true;
  if (next.generation > current.generation) return true;
  if (next.generation < current.generation) return false;
  if (next.updated_at_ms > current.updated_at_ms) return true;
  if (next.updated_at_ms < current.updated_at_ms) return false;
  if (isPayPhaseTerminal(current.phase) && !isPayPhaseTerminal(next.phase)) {
    return false;
  }
  return true;
}

function shouldApplyPayWarmup(
  current: PayWarmupStatus_Serialize | null,
  next: PayWarmupStatus_Serialize,
): boolean {
  if (!current) return true;
  if (
    typeof current.updated_at_ms === "number" &&
    typeof next.updated_at_ms === "number" &&
    next.updated_at_ms < current.updated_at_ms
  ) {
    return false;
  }
  if (
    current.completed === true &&
    next.completed !== true &&
    next.window_open !== true &&
    (current.updated_at_ms === null ||
      next.updated_at_ms === null ||
      next.updated_at_ms <= current.updated_at_ms)
  ) {
    return false;
  }
  return true;
}

const LOGIN_WINDOW_GRACE_MS = 2500;
const LOGIN_WAIT_TIMEOUT_MS = 3 * 60 * 1000;

function shouldClearLoginWaiting(
  waitingSince: number | null,
  session: { logged_in: boolean; login_window_open: boolean },
): boolean {
  if (waitingSince === null) return false;
  if (session.logged_in) return true;
  const elapsedMs = Date.now() - waitingSince;
  if (elapsedMs > LOGIN_WAIT_TIMEOUT_MS) return true;
  return elapsedMs > LOGIN_WINDOW_GRACE_MS && !session.login_window_open;
}
function makeToast(tone: ToastTone, message: string): ToastItem {
  toastSeq += 1;
  return {
    id: `toast-${Date.now()}-${toastSeq}`,
    tone,
    message,
    createdAt: Date.now(),
  };
}

function appendToastBounded(existing: ToastItem[], next: ToastItem): ToastItem[] {
  const deduped = existing.filter(
    (item) => !(item.tone === next.tone && item.message === next.message),
  );
  const combined = [...deduped, next];
  if (combined.length <= MAX_TOAST_QUEUE) return combined;
  return combined.slice(combined.length - MAX_TOAST_QUEUE);
}

export type SeatColumnId =
  | "second_class"
  | "first_class"
  | "no_seat"
  | "business_premier"
  | "soft_first_sleeper"
  | "hard_second_sleeper"
  | "hard_seat"
  | "soft_seat"
  | "deluxe_soft_sleeper";

export interface SeatColumnSpec {
  id: SeatColumnId;
  fields: ReadonlyArray<keyof SeatInventory>;
  seatTypes: ReadonlyArray<SeatType>;
}

export const SEAT_COLUMN_SPECS: ReadonlyArray<SeatColumnSpec> = [
  { id: "second_class", fields: ["second_class"], seatTypes: ["SecondClass"] },
  { id: "first_class", fields: ["first_class"], seatTypes: ["FirstClass"] },
  { id: "no_seat", fields: ["no_seat"], seatTypes: ["NoSeat"] },
  {
    id: "business_premier",
    fields: ["business_class", "premier_class"],
    seatTypes: ["BusinessClass", "PremierClass"],
  },
  {
    id: "soft_first_sleeper",
    fields: ["soft_sleeper", "first_class_sleeper"],
    seatTypes: ["SoftSleeper", "FirstClassSleeper"],
  },
  {
    id: "hard_second_sleeper",
    fields: ["hard_sleeper", "second_class_sleeper"],
    seatTypes: ["HardSleeper", "SecondClassSleeper"],
  },
  { id: "hard_seat", fields: ["hard_seat"], seatTypes: ["HardSeat"] },
  { id: "soft_seat", fields: ["soft_seat"], seatTypes: ["SoftSeat"] },
  {
    id: "deluxe_soft_sleeper",
    fields: ["deluxe_soft_sleeper"],
    seatTypes: ["DeluxeSoftSleeper"],
  },
];

const CORE_SEAT_COLUMN_IDS: ReadonlyArray<SeatColumnId> = [
  "second_class",
  "first_class",
  "no_seat",
  "business_premier",
];

export function getVisibleSeatColumnIds(
  trains: ReadonlyArray<TrainTicket>,
  showAllSeatColumns: boolean,
): SeatColumnId[] {
  if (showAllSeatColumns || trains.length === 0) {
    return SEAT_COLUMN_SPECS.map((spec) => spec.id);
  }
  const visible = SEAT_COLUMN_SPECS.filter((spec) =>
    trains.some(
      (train) =>
        spec.fields.some((field) => train.seats[field] !== "None") ||
        spec.seatTypes.some((seatType) =>
          train.supported_seats.includes(seatType),
        ),
    ),
  ).map((spec) => spec.id);

  return visible.length > 0 ? visible : [...CORE_SEAT_COLUMN_IDS];
}

const DEFAULT_FROM_STATION: Station = {
  name: "北京",
  telecode: "BJP",
  phonetic_full: "beijing",
  phonetic_initials: "bj",
  code: "BJP",
};

const DEFAULT_TO_STATION: Station = {
  name: "上海",
  telecode: "SHH",
  phonetic_full: "shanghai",
  phonetic_initials: "sh",
  code: "SHH",
};

function getInitialTheme(): ThemeMode {
  if (typeof document === "undefined") return "light";
  return document.documentElement.classList.contains("dark") ? "dark" : "light";
}

function applyThemeToDom(theme: ThemeMode): void {
  if (typeof document === "undefined") return;
  document.documentElement.classList.toggle("dark", theme === "dark");
  try {
    localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Ignore storage quota or sandbox errors
  }
}

function mergeLogsBounded(existing: LogEntry[], incoming: LogEntry[]): LogEntry[] {
  if (incoming.length === 0) return existing;
  const seen = new Set<number>();
  for (const item of existing) {
    seen.add(item.id);
  }
  const appended: LogEntry[] = [];
  for (const item of incoming) {
    if (!seen.has(item.id)) {
      seen.add(item.id);
      appended.push(item);
    }
  }
  if (appended.length === 0) return existing;
  const combined = [...existing, ...appended];
  if (combined.length <= MAX_LOG_ENTRIES) {
    return combined;
  }
  return combined.slice(combined.length - MAX_LOG_ENTRIES);
}

// Batched log ingestion buffer decoupled from React render frequency
let pendingLogs: LogEntry[] = [];
let flushRafId: number | null = null;
let flushTimerId: number | null = null;

function scheduleLogFlush(flushFn: () => void): void {
  if (flushRafId !== null || flushTimerId !== null) return;
  if (
    typeof window !== "undefined" &&
    typeof window.requestAnimationFrame === "function"
  ) {
    flushRafId = window.requestAnimationFrame(() => {
      flushRafId = null;
      if (flushTimerId !== null) {
        window.clearTimeout(flushTimerId);
        flushTimerId = null;
      }
      flushFn();
    });
    // Fallback if window is hidden/throttled so RAF pauses
    flushTimerId = window.setTimeout(() => {
      flushTimerId = null;
      if (flushRafId !== null) {
        window.cancelAnimationFrame(flushRafId);
        flushRafId = null;
      }
      flushFn();
    }, 64);
  } else {
    flushTimerId = setTimeout(() => {
      flushTimerId = null;
      flushFn();
    }, 50) as unknown as number;
  }
}

export interface AppStoreState {
  theme: ThemeMode;
  isTauri: boolean;
  initialized: boolean;
  toasts: ToastItem[];

  appStatus: AppStatusSnapshot_Serialize | null;
  sessionEpoch: number;
  clockSyncing: boolean;
  sessionBusy: boolean;
  stationsLoading: boolean;

  fromStation: Station;
  toStation: Station;
  trainDate: string;
  purposeCode: PurposeCode;

  queryLoading: boolean;
  sampleLoading: boolean;
  trains: TrainTicket[];
  referenceSourceDate: string | null;
  lastQueryPath: string | null;
  lastElapsedMs: number | null;
  lastIsSample: boolean;
  lastServerTimeMs: number | null;

  trainTypes: TrainTypeCategory[];
  trainCodeFilter: string;
  timeWindow: TimeWindowFilter;
  onlyAvailable: boolean;
  onlyWaitlist: boolean;
  exactStationsOnly: boolean;
  showAllSeatColumns: boolean;

  selectedTrains: Record<string, TrainTicket>;
  selectedSeats: SeatType[];

  // Phase 2: Passengers, Tasks, Order Intents & Reconciliation
  passengers: Passenger[];
  passengersLoading: boolean;
  tasks: TaskRecord_Serialize[];
  tasksLoading: boolean;
  taskMutationId: string | null;
  orderIntents: OrderIntent_Serialize[];
  intentsLoading: boolean;
  reconciling: boolean;
  lastReconcileOutcome: ReconcileOutcome_Serialize | null;
  unpaidOrders: UnpaidOrder_Serialize[];
  unpaidOrdersLoading: boolean;
  unpaidOrdersQueried: boolean;

  // Phase 3: Alternative Groups, Waitlist/Multi-Station Defaults, Partial Submit & Multi-Channel Notify
  alternativeGroups: AlternativeGroup[];
  groupsLoading: boolean;
  groupMutationBusy: boolean;
  defaultWaitlistConfig: WaitlistConfig_Serialize;
  defaultMultiStation: MultiStationStrategy_Serialize;
  defaultPartialSubmit: PartialSubmitPolicy_Serialize;
  notifySettings: NotifySettings_Serialize | null;
  notifySecretsStatus: NotifySecretsStatus | null;
  notifySecretClearing: string | null;
  notifyLoading: boolean;
  notifySaving: boolean;
  notifyTesting: boolean;
  lastNotifyReport: NotifyDispatchReport_Serialize | null;

  // Phase 4: Auto-Pay, Keyring Credentials & Takeover Flow
  autoPaySettings: AutoPaySettings_Serialize | null;
  autoPaySaving: boolean;
  payCredentialsStatus: PayCredentialsStatus_Serialize | null;
  payCredentialsBusy: boolean;
  payEnvCheckReport: PayEnvCheckReport | null;
  payEnvChecking: boolean;
  paySession: PaySessionSnapshot_Serialize | null;
  payWarmupStatus: PayWarmupStatus_Serialize | null;
  payActionBusy: boolean;
  lastPostPayOutcome: PostPayCheckOutcome | null;
  postPayChecking: boolean;

  // Phase 5: CDN Shunt Pool
  cdnStatus: CdnPoolStatus_Serialize | null;
  cdnBusy: boolean;
  lastCdnDiscovery: CdnDiscoveryReport | null;
  lastCdnProbe: CdnProbeReport | null;

  // In-app Updater
  updateInfo: AppUpdateInfo | null;
  updateChecking: boolean;
  updateProgress: AppUpdateProgress | null;
  updateError: string | null;

  activeView: PrimaryViewId;
  createTaskModalOpen: boolean;
  loginWaitingSinceMs: number | null;
  logDockOpen: boolean;

  envDiagnostics: EnvDiagnostics_Serialize | null;
  keychainReport: KeychainReport | null;
  diagnosticsBusy: boolean;

  logs: LogEntry[];
  logLevelFilter: LogLevelFilter;
  logAutoScroll: boolean;

  toggleTheme: () => void;
  pushToast: (tone: ToastTone, message: string) => void;
  dismissToast: (id: string) => void;

  initializeApp: () => Promise<void>;
  refreshAppStatus: (quiet?: boolean) => Promise<void>;
  pollStartupAndLoginStatus: () => Promise<void>;
  keepaliveSession: () => Promise<void>;
  clearLoginWaiting: () => void;
  syncClock: () => Promise<void>;
  openLoginWindow: () => Promise<void>;
  syncLoginSession: () => Promise<void>;
  logoutSession: () => Promise<void>;
  loadStations: (forceRefresh: boolean) => Promise<void>;
  checkAppUpdate: (options?: { silent?: boolean }) => Promise<AppUpdateInfo | null>;
  installAppUpdate: () => Promise<void>;
  clearUpdateError: () => void;

  setFromStation: (station: Station) => void;
  setToStation: (station: Station) => void;
  swapStations: () => void;
  setTrainDate: (date: string) => void;
  stepTrainDate: (deltaDays: number) => void;
  setPurposeCode: (code: PurposeCode) => void;

  queryTickets: () => Promise<void>;
  queryReferenceTickets: () => Promise<void>;
  loadSampleTickets: (count?: number) => Promise<void>;

  toggleTrainType: (cat: TrainTypeCategory) => void;
  setTrainCodeFilter: (value: string) => void;
  setTimeWindow: (windowFilter: TimeWindowFilter) => void;
  setOnlyAvailable: (value: boolean) => void;
  setOnlyWaitlist: (value: boolean) => void;
  setExactStationsOnly: (value: boolean) => void;
  toggleShowAllSeatColumns: () => void;
  resetFilters: () => void;

  toggleTrainSelection: (train: TrainTicket) => void;
  setTrainsSelected: (trains: TrainTicket[], selected: boolean) => void;
  removeTrainSelection: (key: string) => void;
  clearTrainSelection: () => void;
  toggleSeat: (seat: SeatType) => void;

  fetchPassengers: () => Promise<void>;
  loadCachedPassengers: () => Promise<void>;
  refreshTasks: (quiet?: boolean) => Promise<boolean>;
  refreshOrderIntents: (limit?: number, quiet?: boolean) => Promise<boolean>;
  refreshPhase2State: (intentLimit?: number) => Promise<void>;
  pollMonitoringState: () => Promise<void>;
  createTask: (
    config: TaskConfig_Deserialize,
  ) => Promise<{ task: TaskRecord_Serialize | null; error: string | null }>;
  updateTask: (
    taskId: string,
    config: TaskConfig_Deserialize,
  ) => Promise<TaskRecord_Serialize | null>;
  deleteTask: (taskId: string) => Promise<void>;
  startTask: (taskId: string) => Promise<string | null>;
  stopTask: (taskId: string) => Promise<void>;
  stopAllTasks: () => Promise<void>;
  reconcileUnknownOrders: (accountId?: string | null) => Promise<void>;
  queryUnpaidOrders: () => Promise<void>;
  dismissReconcileOutcome: () => void;

  refreshAlternativeGroups: () => Promise<void>;
  createAlternativeGroup: (
    name: string,
    stopSiblingsOnLock: boolean,
    stopSiblingsOnWaitlist: boolean,
  ) => Promise<AlternativeGroup | null>;
  deleteAlternativeGroup: (groupId: string) => Promise<void>;

  setDefaultWaitlistConfig: (patch: Partial<WaitlistConfig_Serialize>) => void;
  setDefaultMultiStation: (patch: Partial<MultiStationStrategy_Serialize>) => void;
  addStationExtension: (candidate: StationExtensionCandidate_Serialize) => void;
  removeStationExtension: (index: number) => void;
  setDefaultPartialSubmit: (patch: Partial<PartialSubmitPolicy_Serialize>) => void;

  loadNotifySettings: () => Promise<void>;
  saveNotifySettings: (settings: NotifySettings_Deserialize) => Promise<boolean>;
  refreshNotifySecretsStatus: () => Promise<void>;
  clearNotifySecret: (channel: string) => Promise<void>;
  testNotifyChannels: (settings: NotifySettings_Deserialize) => Promise<void>;
  clearNotifyReport: () => void;

  refreshCdnStatus: () => Promise<void>;
  refreshCdnPool: () => Promise<void>;
  setCdnEnabled: (enabled: boolean) => Promise<void>;
  discoverCdnNodes: () => Promise<void>;
  probeCdnNodes: () => Promise<void>;
  resetCdnBreakers: () => Promise<void>;

  loadAutoPaySettings: () => Promise<void>;
  saveAutoPaySettings: (settings: AutoPaySettings_Deserialize) => Promise<void>;
  refreshPayCredentialsStatus: () => Promise<void>;
  savePayCredentials: (alipayAccount: string, payPassword: string) => Promise<boolean>;
  deletePayCredentials: () => Promise<void>;
  checkPayEnvironment: () => Promise<void>;
  refreshPaySessionSnapshot: () => Promise<void>;
  refreshPayWarmupStatus: () => Promise<void>;
  startAutoPayForOrder: (target: PayOrderTarget_Deserialize) => Promise<void>;
  runMockCashierPayTest: (simulateRisk: string | null) => Promise<void>;
  runOfflineRehearsal: (scenario?: "full_flow" | "sms_takeover") => Promise<void>;
  openPayWarmupWindow: () => Promise<void>;
  triggerManualPayTakeover: (reason: string | null) => Promise<void>;
  dismissPayTakeover: () => Promise<void>;
  focusPayWindow: () => Promise<void>;
  verifyPostPayOrder: (orderNo: string) => Promise<void>;
  dismissCancelledOrder: (taskId: string, orderNo: string) => Promise<void>;
  dismissPostPayOutcome: () => void;

  setActiveView: (view: PrimaryViewId) => void;
  openCreateTaskModal: () => void;
  closeCreateTaskModal: () => void;
  setLogDockOpen: (open: boolean) => void;

  fetchEnvDiagnostics: () => Promise<void>;
  runKeychainRoundtrip: () => Promise<void>;
  openPayDemoWindow: (mode?: string) => Promise<void>;

  enqueueLog: (entry: LogEntry) => void;
  clearLogs: () => void;
  exportDiagnosticLogs: () => Promise<string | null>;
  setLogLevelFilter: (filter: LogLevelFilter) => void;
  setLogAutoScroll: (enabled: boolean) => void;
}

function activeAccount(snapshot: AppStatusSnapshot_Serialize | null) {
  return snapshot?.session?.logged_in === true
    ? snapshot.session.account_id
    : null;
}

// Change ownership atomically. An epoch also distinguishes logout and re-login
// to the same account, including in-flight IPC calls and the modal's local state.
function applyStatus(snapshot: AppStatusSnapshot_Serialize) {
  const state = useAppStore.getState();
  const account = activeAccount(snapshot);
  const changed = account !== activeAccount(state.appStatus);
  const clearWaiting = shouldClearLoginWaiting(state.loginWaitingSinceMs, snapshot.session);
  if (changed) {
    taskStateSeq += 1;
    tasksReadSeq += 1;
    intentsReadSeq += 1;
    unpaidOrdersSeq += 1;
    payStateSeq += 1;
    paySessionReadSeq += 1;
  }
  useAppStore.setState({
    appStatus: snapshot,
    lastQueryPath: snapshot.query_path ?? state.lastQueryPath,
    ...(clearWaiting || changed ? { loginWaitingSinceMs: null } : {}),
    ...(changed && {
      sessionEpoch: state.sessionEpoch + 1,
      ...(state.appStatus?.session.logged_in && { toasts: [] }),
      ...invalidateTickets(),
      selectedSeats: useAppStore.getInitialState().selectedSeats,
      passengers: [],
      passengersLoading: false,
      tasks: [],
      tasksLoading: false,
      orderIntents: [],
      intentsLoading: false,
      taskMutationId: null,
      lastReconcileOutcome: null,
      reconciling: false,
      unpaidOrders: [],
      unpaidOrdersLoading: false,
      unpaidOrdersQueried: false,
      lastPostPayOutcome: null,
      postPayChecking: false,
      ...(state.paySession && !state.paySession.is_mock_test
        ? { paySession: null }
        : {}),
    }),
  });
  if (changed && account) {
    void state.refreshPhase2State();
    void state.loadCachedPassengers();
    if (!snapshot.maintenance_notice) void state.fetchPassengers();
    if (state.appStatus) void state.refreshPayCredentialsStatus();
  }
}

function invalidateTickets() {
  ticketQuerySeq += 1;
  return {
    trains: [],
    selectedTrains: {},
    referenceSourceDate: null,
    queryLoading: false,
    sampleLoading: false,
    lastElapsedMs: null,
    lastIsSample: false,
    lastServerTimeMs: null,
    createTaskModalOpen: false,
  };
}

function exactStationFilter(state: AppStoreState) {
  const selectedTrains = Object.fromEntries(
    Object.entries(state.selectedTrains).filter(([, train]) =>
      matchesStations(train, state.fromStation.telecode, state.toStation.telecode),
    ),
  );
  const removed = Object.keys(state.selectedTrains).length - Object.keys(selectedTrains).length;
  return {
    exactStationsOnly: true,
    selectedTrains,
    ...(removed > 0 && {
      toasts: appendToastBounded(state.toasts, makeToast("info", `已移除 ${removed} 个与查询车站不符的选择`)),
    }),
  };
}

function refreshedSelection(
  state: AppStoreState,
  trains: TrainTicket[],
  referenceDate: string | null,
  isSample: boolean,
) {
  if (referenceDate !== state.referenceSourceDate || isSample !== state.lastIsSample) {
    return {};
  }
  // Preserve order and refresh inventory and release times on a repeat query.
  const current = new Map(trains.map((train) => [getTrainSelectionKey(train), train]));
  const selected: Record<string, TrainTicket> = {};
  for (const key of Object.keys(state.selectedTrains)) {
    const train = current.get(key);
    if (train) selected[key] = train;
  }
  return selected;
}

export const useAppStore = create<AppStoreState>((set, get) => ({
  theme: getInitialTheme(),
  isTauri: isTauriRuntime(),
  initialized: false,
  toasts: [],

  appStatus: null,
  sessionEpoch: 0,
  clockSyncing: false,
  sessionBusy: false,
  stationsLoading: false,

  fromStation: DEFAULT_FROM_STATION,
  toStation: DEFAULT_TO_STATION,
  trainDate: getTomorrowDateString(),
  purposeCode: "Adult",

  queryLoading: false,
  sampleLoading: false,
  trains: [],
  referenceSourceDate: null,
  lastQueryPath: null,
  lastElapsedMs: null,
  lastIsSample: false,
  lastServerTimeMs: null,

  trainTypes: [],
  trainCodeFilter: "",
  timeWindow: "ALL",
  onlyAvailable: false,
  onlyWaitlist: false,
  exactStationsOnly: true,
  showAllSeatColumns: false,

  selectedTrains: {},
  selectedSeats: ["SecondClass", "FirstClass"],

  passengers: [],
  passengersLoading: false,
  tasks: [],
  tasksLoading: false,
  taskMutationId: null,
  orderIntents: [],
  intentsLoading: false,
  reconciling: false,
  lastReconcileOutcome: null,
  unpaidOrders: [],
  unpaidOrdersLoading: false,
  unpaidOrdersQueried: false,

  alternativeGroups: [],
  groupsLoading: false,
  groupMutationBusy: false,
  defaultWaitlistConfig: {
    enabled: false,
    coordination: "NormalFirstFallbackWaitlist",
    max_prepay_yuan: null,
    deadline_minutes_before_departure: 120,
    accept_new_train: false,
  },
  defaultMultiStation: {
    enabled: false,
    max_extra_cost_yuan: 80,
    extensions: [],
  },
  defaultPartialSubmit: {
    enabled: false,
    min_passengers: 1,
  },
  notifySettings: null,
  notifySecretsStatus: null,
  notifySecretClearing: null,
  notifyLoading: false,
  notifySaving: false,
  notifyTesting: false,
  lastNotifyReport: null,

  autoPaySettings: null,
  autoPaySaving: false,
  payCredentialsStatus: null,
  payCredentialsBusy: false,
  payEnvCheckReport: null,
  payEnvChecking: false,
  paySession: null,
  payWarmupStatus: null,
  payActionBusy: false,
  lastPostPayOutcome: null,
  postPayChecking: false,

  cdnStatus: null,
  cdnBusy: false,
  lastCdnDiscovery: null,
  lastCdnProbe: null,

  updateInfo: null,
  updateChecking: false,
  updateProgress: null,
  updateError: null,

  activeView: "tickets",
  createTaskModalOpen: false,
  loginWaitingSinceMs: null,
  logDockOpen: true,

  envDiagnostics: null,
  keychainReport: null,
  diagnosticsBusy: false,

  logs: [],
  logLevelFilter: "ALL",
  logAutoScroll: true,

  toggleTheme: () => {
    const next: ThemeMode = get().theme === "dark" ? "light" : "dark";
    applyThemeToDom(next);
    set({ theme: next });
  },

  pushToast: (tone, message) =>
    set((state) => ({
      toasts: appendToastBounded(state.toasts, makeToast(tone, message)),
    })),
  dismissToast: (id) =>
    set((state) => ({
      toasts: state.toasts.filter((item) => item.id !== id),
    })),

  initializeApp: async () => {
    if (get().initialized) return;
    set({ initialized: true });

    if (!isTauriRuntime()) {
      set({ isTauri: false });
      get().pushToast(
        "error",
        "当前处于浏览器静态预览模式（未检测到 Tauri 运行时），实时 IPC 指令不可用。",
      );
      return;
    }

    set({ isTauri: true });

    try {
      const initialLogs = await ipcSubscribeLogs((entry) => {
        get().enqueueLog(entry);
      });
      set((state) => ({
        logs: mergeLogsBounded(state.logs, initialLogs),
      }));
    } catch (error) {
      get().pushToast("error", `日志流订阅失败: ${formatIpcError(error)}`);
    }

    // Applying the initial session loads its own tasks, intents and passengers.
    await get().refreshAppStatus();
    await Promise.allSettled([
      get().refreshAlternativeGroups(),
      get().loadNotifySettings(),
      get().loadAutoPaySettings(),
      get().refreshPayCredentialsStatus(),
      get().refreshPaySessionSnapshot(),
      get().refreshPayWarmupStatus(),
      get().refreshCdnStatus(),
    ]);

    set({ stationsLoading: true });
    try {
      const count = await ipcLoadStations(false);
      set((state) => ({
        appStatus: state.appStatus
          ? { ...state.appStatus, station_count: count }
          : state.appStatus,
      }));
    } catch (error) {
      get().pushToast("error", `加载站点库失败: ${formatIpcError(error)}`);
    } finally {
      set({ stationsLoading: false });
    }

    // Non-blocking background update check; never blocks normal app usage when offline.
    void get().checkAppUpdate({ silent: true });
  },

  refreshAppStatus: async (quiet = false) => {
    const seq = ++statusReadSeq;
    try {
      const snapshot = await ipcGetAppStatus();
      if (seq === statusReadSeq) applyStatus(snapshot);
    } catch (error) {
      if (seq === statusReadSeq && !quiet) {
        get().pushToast("error", `刷新状态失败: ${formatIpcError(error)}`);
      }
    }
  },

  pollStartupAndLoginStatus: async () => {
    if (!isTauriRuntime()) return;
    const cdnSeq = ++cdnStateSeq;
    const [, cdnRes] = await Promise.allSettled([
      get().refreshAppStatus(true),
      ipcGetCdnStatus(),
    ]);
    if (cdnRes.status === "fulfilled" && cdnSeq === cdnStateSeq) {
      set({ cdnStatus: cdnRes.value });
    }
  },

  keepaliveSession: async () => {
    if (!isTauriRuntime() || keepaliveInFlight) return;
    const state = get();
    const snapshot = state.appStatus;
    if (
      !snapshot ||
      snapshot.session.logged_in !== true ||
      snapshot.session.login_window_open === true ||
      state.sessionBusy ||
      state.loginWaitingSinceMs !== null ||
      Boolean(snapshot.maintenance_notice)
    ) {
      return;
    }
    keepaliveInFlight = true;
    const epoch = state.sessionEpoch;
    const seq = ++statusReadSeq;
    try {
      const session = await ipcSyncLoginSession();
      if (epoch !== get().sessionEpoch || seq !== statusReadSeq) return;
      const latestSnapshot = get().appStatus;
      if (!latestSnapshot) return;
      const expired =
        latestSnapshot.session.logged_in === true && session.logged_in !== true;
      applyStatus({
        ...latestSnapshot,
        session,
        task_state:
          session.logged_in === true &&
          session.account_id === activeAccount(latestSnapshot)
            ? latestSnapshot.task_state
            : "Idle",
      });
      if (expired) {
        get().pushToast(
          "warn",
          "检测到 12306 登录态已失效，请重新登录后再拉取乘车人或创建任务",
        );
      }
    } catch {
      // Quietly ignore transient keepalive errors so background checks do not disturb the user.
    } finally {
      keepaliveInFlight = false;
    }
  },

  checkAppUpdate: async (options = {}) => {
    const { silent = false } = options;
    if (get().updateChecking) return get().updateInfo;
    const seq = ++updateCheckSeq;
    set({ updateChecking: true, ...(silent ? {} : { updateError: null }) });
    try {
      const info = await ipcCheckAppUpdate(get().appStatus?.platform ?? null);
      if (seq !== updateCheckSeq) return null;
      set({ updateInfo: info, updateError: null });
      return info;
    } catch (error) {
      if (seq !== updateCheckSeq) return null;
      if (!silent) {
        const message = `检查更新失败: ${formatIpcError(error)}`;
        set({ updateError: message });
        get().pushToast("warn", message);
      }
      return null;
    } finally {
      if (seq === updateCheckSeq) {
        set({ updateChecking: false });
      }
    }
  },

  installAppUpdate: async () => {
    const currentProgress = get().updateProgress;
    if (
      currentProgress &&
      (currentProgress.stage === "downloading" ||
        currentProgress.stage === "installing" ||
        currentProgress.stage === "restarting")
    ) {
      return;
    }
    set({
      updateError: null,
      updateProgress: {
        stage: "downloading",
        downloaded_bytes: 0,
        total_bytes: null,
        percent: null,
        message: "正在准备下载更新…",
      },
    });
    try {
      await ipcDownloadAndInstallUpdate((progress) => {
        set({ updateProgress: progress });
      });
      set((state) => ({
        updateProgress: state.updateProgress
          ? {
              ...state.updateProgress,
              stage:
                state.updateProgress.stage === "restarting"
                  ? "restarting"
                  : "done",
              percent: 100,
              message:
                state.updateProgress.stage === "restarting"
                  ? state.updateProgress.message
                  : "更新已准备就绪，正在完成安装与重启…",
            }
          : {
              stage: "done",
              downloaded_bytes: 0,
              total_bytes: null,
              percent: 100,
              message: "更新已完成",
            },
      }));
    } catch (error) {
      const message = `自动更新失败: ${formatIpcError(error)}（可使用下方手动下载链接更新）`;
      set({
        updateError: message,
        updateProgress: {
          stage: "error",
          downloaded_bytes: 0,
          total_bytes: null,
          percent: null,
          message,
        },
      });
      get().pushToast("error", message);
    }
  },

  clearUpdateError: () => set({ updateError: null }),

  clearLoginWaiting: () => set({ loginWaitingSinceMs: null }),

  syncClock: async () => {
    if (get().clockSyncing) return;
    set({ clockSyncing: true });
    try {
      const clock = await ipcSyncServerClock();
      set((state) => ({
        appStatus: state.appStatus ? { ...state.appStatus, clock } : state.appStatus,
      }));
    } catch (error) {
      get().pushToast("error", `12306 校时失败: ${formatIpcError(error)}`);
    } finally {
      set({ clockSyncing: false });
    }
  },

  openLoginWindow: async () => {
    set({ sessionBusy: true });
    try {
      await ipcOpenLoginWindow();
      set({ loginWaitingSinceMs: Date.now() });
    } catch (error) {
      get().pushToast("error", `打开登录窗口失败: ${formatIpcError(error)}`);
    } finally {
      set({ sessionBusy: false });
    }
  },

  syncLoginSession: async () => {
    if (get().sessionBusy) return;
    statusReadSeq += 1;
    set({ sessionBusy: true });
    const epoch = get().sessionEpoch;
    try {
      const session = await ipcSyncLoginSession();
      if (epoch !== get().sessionEpoch) return;
      statusReadSeq += 1;
      const snapshot = get().appStatus;
      if (snapshot) {
        applyStatus({
          ...snapshot,
          session,
          task_state: session.logged_in && session.account_id === activeAccount(snapshot)
            ? snapshot.task_state
            : "Idle",
        });
      } else {
        await get().refreshAppStatus();
      }
    } catch (error) {
      get().pushToast("error", `同步登录态失败: ${formatIpcError(error)}`);
    } finally {
      set({ sessionBusy: false });
    }
  },

  logoutSession: async () => {
    if (get().sessionBusy) return;
    statusReadSeq += 1;
    set({ sessionBusy: true });
    try {
      const session = await ipcLogoutSession();
      statusReadSeq += 1;
      const snapshot = get().appStatus;
      if (snapshot) applyStatus({ ...snapshot, session, task_state: "Idle" });
    } catch (error) {
      get().pushToast("error", `退出会话失败: ${formatIpcError(error)}`);
    } finally {
      set({ sessionBusy: false });
    }
  },

  loadStations: async (forceRefresh: boolean) => {
    if (get().stationsLoading) return;
    set({ stationsLoading: true });
    try {
      const count = await ipcLoadStations(forceRefresh);
      set((state) => ({
        appStatus: state.appStatus
          ? { ...state.appStatus, station_count: count }
          : state.appStatus,
      }));
    } catch (error) {
      get().pushToast("error", `刷新站点库失败: ${formatIpcError(error)}`);
    } finally {
      set({ stationsLoading: false });
    }
  },

  setFromStation: (station) => {
    if (station.telecode !== get().fromStation.telecode) {
      set({ ...invalidateTickets(), fromStation: station });
    }
  },
  setToStation: (station) => {
    if (station.telecode !== get().toStation.telecode) {
      set({ ...invalidateTickets(), toStation: station });
    }
  },
  swapStations: () =>
    set((state) => ({
      ...invalidateTickets(),
      fromStation: state.toStation,
      toStation: state.fromStation,
    })),
  setTrainDate: (value) => {
    const trainDate = clampDateToCstToday(value);
    if (trainDate !== get().trainDate) set({ ...invalidateTickets(), trainDate });
  },
  stepTrainDate: (deltaDays) =>
    get().setTrainDate(shiftDateString(get().trainDate, deltaDays)),
  setPurposeCode: (purposeCode) => {
    if (purposeCode !== get().purposeCode) set({ ...invalidateTickets(), purposeCode });
  },

  queryTickets: async () => {
    if (get().queryLoading) return;
    const { fromStation, toStation, trainDate, purposeCode } = get();
    if (isBeyondPresaleWindow(trainDate)) {
      set(invalidateTickets());
      return;
    }
    const seq = ++ticketQuerySeq;
    set({ queryLoading: true, sampleLoading: false });
    try {
      const result = await ipcQueryTickets({
        train_date: trainDate,
        from_station: fromStation.telecode,
        to_station: toStation.telecode,
        purpose_code: purposeCode,
      });
      if (seq !== ticketQuerySeq) return;
      set((state) => ({
        trains: result.trains,
        selectedTrains: refreshedSelection(state, result.trains, null, result.is_sample),
        referenceSourceDate: null,
        lastQueryPath: result.query_path,
        lastElapsedMs: result.elapsed_ms,
        lastIsSample: result.is_sample,
        lastServerTimeMs: result.server_time_ms,
        appStatus: state.appStatus
          ? { ...state.appStatus, query_path: result.query_path }
          : state.appStatus,
      }));
    } catch (error) {
      if (seq !== ticketQuerySeq) return;
      get().pushToast("error", `余票查询失败: ${formatIpcError(error)}`);
    } finally {
      if (seq === ticketQuerySeq) {
        set({ queryLoading: false });
      }
    }
  },

  queryReferenceTickets: async () => {
    if (get().queryLoading) return;
    const seq = ++ticketQuerySeq;
    const { fromStation, toStation, purposeCode } = get();
    const day15 = addDaysFromTodayCst(14);
    const day14 = addDaysFromTodayCst(13);
    set({ queryLoading: true, sampleLoading: false });
    try {
      let refDate = day15;
      let result = await ipcQueryTickets({
        train_date: day15,
        from_station: fromStation.telecode,
        to_station: toStation.telecode,
        purpose_code: purposeCode,
      });
      if (seq !== ticketQuerySeq) return;

      if (
        result.trains.length === 0 ||
        result.trains.every((t) => t.not_on_sale)
      ) {
        const fallbackResult = await ipcQueryTickets({
          train_date: day14,
          from_station: fromStation.telecode,
          to_station: toStation.telecode,
          purpose_code: purposeCode,
        });
        if (seq !== ticketQuerySeq) return;
        if (fallbackResult.trains.length > 0) {
          refDate = day14;
          result = fallbackResult;
        }
      }

      set((state) => ({
        trains: result.trains,
        selectedTrains: refreshedSelection(state, result.trains, refDate, result.is_sample),
        referenceSourceDate: refDate,
        lastQueryPath: result.query_path,
        lastElapsedMs: result.elapsed_ms,
        lastIsSample: result.is_sample,
        lastServerTimeMs: result.server_time_ms,
        appStatus: state.appStatus
          ? { ...state.appStatus, query_path: result.query_path }
          : state.appStatus,
      }));
      get().pushToast(
        "info",
        `已加载 ${refDate} 参考车次，可勾选后创建预约任务`,
      );
    } catch (error) {
      if (seq !== ticketQuerySeq) return;
      get().pushToast("error", `加载参考车次失败: ${formatIpcError(error)}`);
    } finally {
      if (seq === ticketQuerySeq) {
        set({ queryLoading: false });
      }
    }
  },

  loadSampleTickets: async (count = 120) => {
    if (get().sampleLoading) return;
    const seq = ++ticketQuerySeq;
    const { trainDate } = get();
    set({ sampleLoading: true, queryLoading: false });
    try {
      const result = await ipcLoadSampleTickets(trainDate, count);
      if (seq !== ticketQuerySeq) return;
      set((state) => ({
        trains: result.trains,
        selectedTrains: refreshedSelection(state, result.trains, null, result.is_sample),
        referenceSourceDate: null,
        lastQueryPath: result.query_path,
        lastElapsedMs: result.elapsed_ms,
        lastIsSample: result.is_sample,
        lastServerTimeMs: result.server_time_ms,
      }));
    } catch (error) {
      if (seq !== ticketQuerySeq) return;
      get().pushToast("error", `加载离线样本失败: ${formatIpcError(error)}`);
    } finally {
      if (seq === ticketQuerySeq) {
        set({ sampleLoading: false });
      }
    }
  },

  toggleTrainType: (cat) =>
    set((state) => {
      const exists = state.trainTypes.includes(cat);
      return {
        trainTypes: exists
          ? state.trainTypes.filter((item) => item !== cat)
          : [...state.trainTypes, cat],
      };
    }),
  setTrainCodeFilter: (trainCodeFilter) => set({ trainCodeFilter }),
  setTimeWindow: (timeWindow) => set({ timeWindow }),
  setOnlyAvailable: (onlyAvailable) => set({ onlyAvailable }),
  setOnlyWaitlist: (onlyWaitlist) => set({ onlyWaitlist }),
  setExactStationsOnly: (enabled) =>
    set(enabled ? exactStationFilter : { exactStationsOnly: false }),
  toggleShowAllSeatColumns: () =>
    set((state) => ({ showAllSeatColumns: !state.showAllSeatColumns })),
  resetFilters: () =>
    set((state) => ({
      trainTypes: [],
      trainCodeFilter: "",
      timeWindow: "ALL",
      onlyAvailable: false,
      onlyWaitlist: false,
      ...exactStationFilter(state),
    })),

  toggleTrainSelection: (train) =>
    set((state) => {
      const key = getTrainSelectionKey(train);
      const next = { ...state.selectedTrains };
      if (next[key]) {
        delete next[key];
      } else {
        next[key] = train;
      }
      return { selectedTrains: next };
    }),

  setTrainsSelected: (trains, selected) =>
    set((state) => {
      const next = { ...state.selectedTrains };
      for (const train of trains) {
        const key = getTrainSelectionKey(train);
        if (selected) {
          next[key] = train;
        } else {
          delete next[key];
        }
      }
      return { selectedTrains: next };
    }),

  removeTrainSelection: (key) =>
    set((state) => {
      const next = { ...state.selectedTrains };
      delete next[key];
      return { selectedTrains: next };
    }),

  clearTrainSelection: () => set({ selectedTrains: {} }),

  toggleSeat: (seat) =>
    set((state) => {
      const exists = state.selectedSeats.includes(seat);
      return {
        selectedSeats: exists
          ? state.selectedSeats.filter((item) => item !== seat)
          : [...state.selectedSeats, seat],
      };
    }),

  fetchPassengers: async () => {
    const { sessionEpoch, passengersLoading, appStatus } = get();
    if (passengersLoading || !activeAccount(appStatus)) return;
    set({ passengersLoading: true });
    try {
      const passengers = await ipcFetchPassengers();
      if (sessionEpoch === get().sessionEpoch) set({ passengers });
    } catch (error) {
      if (sessionEpoch !== get().sessionEpoch) return;
      get().pushToast("error", `拉取乘车人失败: ${formatIpcError(error)}`);
    } finally {
      if (sessionEpoch === get().sessionEpoch) set({ passengersLoading: false });
    }
  },

  loadCachedPassengers: async () => {
    const { sessionEpoch, appStatus, passengers } = get();
    if (!isTauriRuntime() || !activeAccount(appStatus) || passengers.length > 0) return;
    try {
      const cached = await ipcGetCachedPassengers();
      if (sessionEpoch === get().sessionEpoch && cached.length && !get().passengers.length) {
        set({ passengers: cached });
      }
    } catch {
      // Quietly ignore empty/unavailable cached passenger store
    }
  },

  refreshTasks: async (quiet = false) => {
    const account = activeAccount(get().appStatus);
    if (!account) return false;
    const seq = ++tasksReadSeq;
    const version = taskStateSeq;
    if (!quiet) set({ tasksLoading: true });
    try {
      const tasks = await ipcListTasks();
      if (seq !== tasksReadSeq || version !== taskStateSeq) return false;
      set({
        tasks: Array.isArray(tasks)
          ? tasks.filter((task) => task?.config?.account_id === account)
          : [],
      });
      return true;
    } catch (error) {
      if (!quiet && seq === tasksReadSeq && version === taskStateSeq) {
        get().pushToast("error", `获取任务列表失败: ${formatIpcError(error)}`);
      }
      return false;
    } finally {
      if (seq === tasksReadSeq && get().tasksLoading) set({ tasksLoading: false });
    }
  },

  refreshOrderIntents: async (limit = 30, quiet = false) => {
    const account = activeAccount(get().appStatus);
    if (!account) return false;
    const seq = ++intentsReadSeq;
    const version = taskStateSeq;
    if (!quiet) set({ intentsLoading: true });
    try {
      const orderIntents = await ipcListOrderIntents(limit);
      if (seq !== intentsReadSeq || version !== taskStateSeq) return false;
      set({
        orderIntents: Array.isArray(orderIntents)
          ? orderIntents.filter((intent) => intent?.account_id === account)
          : [],
      });
      return true;
    } catch (error) {
      if (!quiet && seq === intentsReadSeq && version === taskStateSeq) {
        get().pushToast("error", `获取下单记录失败: ${formatIpcError(error)}`);
      }
      return false;
    } finally {
      if (seq === intentsReadSeq && get().intentsLoading) set({ intentsLoading: false });
    }
  },

  refreshPhase2State: async (intentLimit = 20) => {
    await Promise.all([get().refreshTasks(), get().refreshOrderIntents(intentLimit)]);
  },

  pollMonitoringState: async () => {
    if (!isTauriRuntime()) return;
    await Promise.all([
      get().refreshAppStatus(true),
      get().refreshTasks(true),
      get().refreshOrderIntents(20, true),
    ]);
  },

  createTask: async (config) => {
    if (get().taskMutationId !== null) {
      return { task: null, error: "当前有其他任务操作正在进行，请稍候重试" };
    }
    taskStateSeq += 1;
    set({ taskMutationId: "__create__" });
    const epoch = get().sessionEpoch;
    try {
      const created = await ipcCreateTask(config);
      if (epoch !== get().sessionEpoch) return { task: null, error: "登录账号已切换" };
      await Promise.allSettled([get().refreshPhase2State(20), get().refreshAppStatus()]);
      if (epoch !== get().sessionEpoch) return { task: null, error: "登录账号已切换" };
      get().pushToast("success", `已创建任务「${created.config.name}」`);
      return { task: created, error: null };
    } catch (error) {
      if (epoch !== get().sessionEpoch) return { task: null, error: "登录账号已切换" };
      const message = `创建任务失败: ${formatIpcError(error)}`;
      return { task: null, error: message };
    } finally {
      if (epoch === get().sessionEpoch) set({ taskMutationId: null });
    }
  },

  updateTask: async (taskId, config) => {
    if (get().taskMutationId !== null) return null;
    taskStateSeq += 1;
    set({ taskMutationId: taskId });
    const epoch = get().sessionEpoch;
    try {
      const updated = await ipcUpdateTask(taskId, config);
      if (epoch !== get().sessionEpoch) return null;
      await get().refreshTasks();
      return epoch === get().sessionEpoch ? updated : null;
    } catch (error) {
      if (epoch !== get().sessionEpoch) return null;
      get().pushToast("error", `更新任务失败: ${formatIpcError(error)}`);
      return null;
    } finally {
      if (epoch === get().sessionEpoch) set({ taskMutationId: null });
    }
  },

  deleteTask: async (taskId) => {
    if (get().taskMutationId !== null) return;
    taskStateSeq += 1;
    set({ taskMutationId: taskId });
    const epoch = get().sessionEpoch;
    try {
      await ipcDeleteTask(taskId);
      if (epoch !== get().sessionEpoch) return;
      await Promise.allSettled([get().refreshPhase2State(20), get().refreshAppStatus()]);
    } catch (error) {
      if (epoch !== get().sessionEpoch) return;
      get().pushToast("error", `删除任务失败: ${formatIpcError(error)}`);
    } finally {
      if (epoch === get().sessionEpoch) set({ taskMutationId: null });
    }
  },

  startTask: async (taskId) => {
    if (get().taskMutationId !== null) {
      return "当前有其他任务操作正在进行，请稍候重试";
    }
    taskStateSeq += 1;
    set({ taskMutationId: taskId });
    const epoch = get().sessionEpoch;
    try {
      await ipcStartTask(taskId);
      if (epoch !== get().sessionEpoch) return "登录账号已切换";
      await Promise.allSettled([get().refreshPhase2State(20), get().refreshAppStatus()]);
      return null;
    } catch (error) {
      if (epoch !== get().sessionEpoch) return "登录账号已切换";
      const message = `启动任务失败: ${formatIpcError(error)}`;
      get().pushToast("error", message);
      return message;
    } finally {
      if (epoch === get().sessionEpoch) set({ taskMutationId: null });
    }
  },

  stopTask: async (taskId) => {
    if (get().taskMutationId !== null) return;
    taskStateSeq += 1;
    set({ taskMutationId: taskId });
    const epoch = get().sessionEpoch;
    try {
      await ipcStopTask(taskId);
      if (epoch !== get().sessionEpoch) return;
      await Promise.allSettled([get().refreshPhase2State(20), get().refreshAppStatus()]);
    } catch (error) {
      if (epoch !== get().sessionEpoch) return;
      get().pushToast("error", `停止任务失败: ${formatIpcError(error)}`);
    } finally {
      if (epoch === get().sessionEpoch) set({ taskMutationId: null });
    }
  },

  stopAllTasks: async () => {
    if (get().taskMutationId !== null) return;
    taskStateSeq += 1;
    set({ taskMutationId: "__stop_all__" });
    const epoch = get().sessionEpoch;
    try {
      const stoppedCount = await ipcStopAllTasks();
      if (epoch !== get().sessionEpoch) return;
      await Promise.allSettled([get().refreshPhase2State(20), get().refreshAppStatus()]);
      if (epoch !== get().sessionEpoch) return;
      get().pushToast(
        "info",
        stoppedCount > 0
          ? `已一键停止 ${stoppedCount} 个运行中的抢票任务`
          : "当前无运行中的监控任务",
      );
    } catch (error) {
      if (epoch !== get().sessionEpoch) return;
      get().pushToast("error", `一键停止失败: ${formatIpcError(error)}`);
    } finally {
      if (epoch === get().sessionEpoch) set({ taskMutationId: null });
    }
  },

  reconcileUnknownOrders: async (accountId = null) => {
    if (get().reconciling) return;
    taskStateSeq += 1;
    set({ reconciling: true });
    const epoch = get().sessionEpoch;
    try {
      const outcome = await ipcReconcileUnknownOrders(accountId);
      if (epoch !== get().sessionEpoch) return;
      set((state) => ({
        lastReconcileOutcome: outcome,
        unpaidOrders:
          outcome.resolved_orders.length > 0
            ? outcome.resolved_orders
            : state.unpaidOrders,
        unpaidOrdersQueried:
          outcome.resolved_orders.length > 0 ? true : state.unpaidOrdersQueried,
      }));
      get().pushToast(
        "info",
        outcome.resolved_orders.length > 0
          ? `已刷新订单状态：发现 ${outcome.resolved_orders.length} 笔待支付订单`
          : "订单状态已刷新：当前无待确认订单",
      );
      await Promise.allSettled([get().refreshPhase2State(30), get().refreshAppStatus()]);
    } catch (error) {
      if (epoch !== get().sessionEpoch) return;
      get().pushToast("error", `刷新 12306 订单状态失败: ${formatIpcError(error)}`);
    } finally {
      if (epoch === get().sessionEpoch) set({ reconciling: false });
    }
  },

  queryUnpaidOrders: async () => {
    if (get().unpaidOrdersLoading) return;
    const seq = ++unpaidOrdersSeq;
    set({ unpaidOrdersLoading: true });
    const epoch = get().sessionEpoch;
    try {
      const unpaidOrders = await ipcQueryUnpaidOrders();
      if (epoch !== get().sessionEpoch || seq !== unpaidOrdersSeq) return;
      set({
        unpaidOrders,
        unpaidOrdersQueried: true,
      });
      get().pushToast(
        "info",
        unpaidOrders.length > 0
          ? `查询到 ${unpaidOrders.length} 笔 12306 未完成订单，请及时前往支付`
          : "当前没有 12306 未完成订单",
      );
    } catch (error) {
      if (epoch !== get().sessionEpoch || seq !== unpaidOrdersSeq) return;
      get().pushToast("error", `查询未完成订单失败: ${formatIpcError(error)}`);
    } finally {
      if (epoch === get().sessionEpoch && seq === unpaidOrdersSeq) {
        set({ unpaidOrdersLoading: false });
      }
    }
  },

  dismissReconcileOutcome: () => set({ lastReconcileOutcome: null }),

  refreshAlternativeGroups: async () => {
    const seq = ++groupsSeq;
    set({ groupsLoading: true });
    try {
      const alternativeGroups = await ipcListAlternativeGroups();
      if (seq !== groupsSeq) return;
      set({ alternativeGroups });
    } catch (error) {
      if (seq === groupsSeq) {
        get().pushToast("error", `加载替代组失败: ${formatIpcError(error)}`);
      }
    } finally {
      if (seq === groupsSeq) set({ groupsLoading: false });
    }
  },

  createAlternativeGroup: async (
    name,
    stopSiblingsOnLock,
    stopSiblingsOnWaitlist,
  ) => {
    if (get().groupMutationBusy) return null;
    const trimmed = name.trim();
    if (!trimmed) return null;
    set({ groupMutationBusy: true });
    try {
      const created = await ipcCreateAlternativeGroup(
        trimmed,
        stopSiblingsOnLock,
        stopSiblingsOnWaitlist,
      );
      await get().refreshAlternativeGroups();
      get().pushToast("success", `已创建替代组「${created.name}」`);
      return created;
    } catch (error) {
      get().pushToast("error", `创建替代组失败: ${formatIpcError(error)}`);
      return null;
    } finally {
      set({ groupMutationBusy: false });
    }
  },

  deleteAlternativeGroup: async (groupId) => {
    if (get().groupMutationBusy) return;
    set({ groupMutationBusy: true });
    try {
      await ipcDeleteAlternativeGroup(groupId);
      await Promise.allSettled([
        get().refreshAlternativeGroups(),
        get().refreshTasks(),
      ]);
    } catch (error) {
      get().pushToast("error", `删除替代组失败: ${formatIpcError(error)}`);
    } finally {
      set({ groupMutationBusy: false });
    }
  },

  setDefaultWaitlistConfig: (patch) =>
    set((state) => ({
      defaultWaitlistConfig: { ...state.defaultWaitlistConfig, ...patch },
    })),

  setDefaultMultiStation: (patch) =>
    set((state) => ({
      defaultMultiStation: { ...state.defaultMultiStation, ...patch },
    })),

  addStationExtension: (candidate) =>
    set((state) => ({
      defaultMultiStation: {
        ...state.defaultMultiStation,
        extensions: [...state.defaultMultiStation.extensions, candidate],
      },
    })),

  removeStationExtension: (index) =>
    set((state) => ({
      defaultMultiStation: {
        ...state.defaultMultiStation,
        extensions: state.defaultMultiStation.extensions.filter(
          (_, idx) => idx !== index,
        ),
      },
    })),

  setDefaultPartialSubmit: (patch) =>
    set((state) => ({
      defaultPartialSubmit: { ...state.defaultPartialSubmit, ...patch },
    })),

  loadNotifySettings: async () => {
    const seq = ++notifySettingsSeq;
    set({ notifyLoading: true });
    try {
      const notifySettings = await ipcGetNotifySettings();
      if (seq !== notifySettingsSeq) return;
      set({ notifySettings });
    } catch (error) {
      if (seq === notifySettingsSeq) {
        get().pushToast("error", `加载通知配置失败: ${formatIpcError(error)}`);
      }
    } finally {
      if (seq === notifySettingsSeq) set({ notifyLoading: false });
    }
  },

  saveNotifySettings: async (settings) => {
    if (get().notifySaving) return false;
    const seq = ++notifySettingsSeq;
    set({ notifySaving: true });
    try {
      const saved = await ipcSaveNotifySettings(settings);
      notifySettingsSeq += 1;
      set({ notifySettings: saved });
      get().pushToast("success", "已保存多渠道通知配置");
      await get().refreshNotifySecretsStatus();
      return true;
    } catch (error) {
      if (seq <= notifySettingsSeq) {
        get().pushToast("error", `保存通知配置失败: ${formatIpcError(error)}`);
      }
      return false;
    } finally {
      set({ notifySaving: false });
    }
  },

  refreshNotifySecretsStatus: async () => {
    const seq = ++notifySecretsSeq;
    try {
      const notifySecretsStatus = await ipcGetNotifySecretsStatus();
      if (seq !== notifySecretsSeq) return;
      set({ notifySecretsStatus });
    } catch (error) {
      if (seq === notifySecretsSeq) {
        get().pushToast("error", `获取通知密钥状态失败: ${formatIpcError(error)}`);
      }
    }
  },

  clearNotifySecret: async (channel) => {
    if (get().notifySecretClearing !== null) return;
    notifySecretsSeq += 1;
    set({ notifySecretClearing: channel });
    try {
      const notifySecretsStatus = await ipcClearNotifySecret(channel);
      notifySecretsSeq += 1;
      set({ notifySecretsStatus });
      get().pushToast("success", `已从系统钥匙串清除 ${channel} 凭据`);
    } catch (error) {
      get().pushToast("error", `清除通知凭据失败: ${formatIpcError(error)}`);
    } finally {
      set({ notifySecretClearing: null });
    }
  },

  testNotifyChannels: async (settings) => {
    if (get().notifyTesting) return;
    set({ notifyTesting: true });
    try {
      const report = await ipcTestNotifyChannels(settings);
      set({ lastNotifyReport: report });
      const okCount = report.results.filter((r) => r.ok).length;
      get().pushToast(
        okCount === report.results.length ? "success" : "info",
        `通知测试完成：${okCount}/${report.results.length} 个通道成功`,
      );
    } catch (error) {
      get().pushToast("error", `测试通知通道失败: ${formatIpcError(error)}`);
    } finally {
      set({ notifyTesting: false });
    }
  },

  clearNotifyReport: () => set({ lastNotifyReport: null }),

  loadAutoPaySettings: async () => {
    const seq = ++autoPaySettingsSeq;
    try {
      const autoPaySettings = await ipcGetAutoPaySettings();
      if (seq !== autoPaySettingsSeq) return;
      set({ autoPaySettings });
    } catch (error) {
      if (seq === autoPaySettingsSeq) {
        get().pushToast("error", `加载自动支付策略失败: ${formatIpcError(error)}`);
      }
    }
  },

  saveAutoPaySettings: async (settings) => {
    if (get().autoPaySaving) return;
    autoPaySettingsSeq += 1;
    set({ autoPaySaving: true });
    try {
      const saved = await ipcSaveAutoPaySettings(settings);
      autoPaySettingsSeq += 1;
      set({ autoPaySettings: saved });
      get().pushToast("success", "已保存本机自动支付策略");
    } catch (error) {
      get().pushToast("error", `保存自动支付策略失败: ${formatIpcError(error)}`);
    } finally {
      set({ autoPaySaving: false });
    }
  },

  refreshPayCredentialsStatus: async () => {
    const seq = ++payCredentialsSeq;
    try {
      const payCredentialsStatus = await ipcGetPayCredentialsStatus();
      if (seq !== payCredentialsSeq) return;
      set({ payCredentialsStatus });
    } catch (error) {
      if (seq === payCredentialsSeq) {
        get().pushToast("error", `获取支付凭据状态失败: ${formatIpcError(error)}`);
      }
    }
  },

  savePayCredentials: async (alipayAccount, payPassword) => {
    if (get().payCredentialsBusy) return false;
    payCredentialsSeq += 1;
    set({ payCredentialsBusy: true });
    try {
      const payCredentialsStatus = await ipcSavePayCredentials(
        alipayAccount,
        payPassword,
      );
      payCredentialsSeq += 1;
      set({ payCredentialsStatus });
      get().pushToast("success", "已将脱敏标识与支付凭据写入系统钥匙串");
      return true;
    } catch (error) {
      get().pushToast("error", `写入支付凭据失败: ${formatIpcError(error)}`);
      return false;
    } finally {
      set({ payCredentialsBusy: false });
    }
  },

  deletePayCredentials: async () => {
    if (get().payCredentialsBusy) return;
    payCredentialsSeq += 1;
    set({ payCredentialsBusy: true });
    try {
      const payCredentialsStatus = await ipcDeletePayCredentials();
      payCredentialsSeq += 1;
      set({ payCredentialsStatus });
      get().pushToast("info", "已从系统钥匙串清除支付凭据");
    } catch (error) {
      get().pushToast("error", `清除支付凭据失败: ${formatIpcError(error)}`);
    } finally {
      set({ payCredentialsBusy: false });
    }
  },

  checkPayEnvironment: async () => {
    if (get().payEnvChecking) return;
    set({ payEnvChecking: true });
    try {
      const payEnvCheckReport = await ipcCheckPayEnvironment();
      set({ payEnvCheckReport });
    } catch (error) {
      get().pushToast("error", `支付环境检查失败: ${formatIpcError(error)}`);
    } finally {
      set({ payEnvChecking: false });
    }
  },

  refreshPaySessionSnapshot: async () => {
    if (!isTauriRuntime()) return;
    const stateSeq = payStateSeq;
    const readSeq = ++paySessionReadSeq;
    try {
      const paySession = await ipcGetPaySessionSnapshot();
      if (stateSeq !== payStateSeq || readSeq !== paySessionReadSeq) return;
      set((state) =>
        shouldApplyPaySession(state.paySession, paySession)
          ? { paySession }
          : {},
      );
    } catch {
      // Quietly ignore transient background snapshot poll failures
    }
  },

  refreshPayWarmupStatus: async () => {
    if (!isTauriRuntime()) return;
    const seq = ++payWarmupSeq;
    try {
      const payWarmupStatus = await ipcGetPayWarmupStatus();
      if (seq !== payWarmupSeq) return;
      const prev = get().payWarmupStatus;
      if (!shouldApplyPayWarmup(prev, payWarmupStatus)) return;
      set({ payWarmupStatus });
      if (prev && prev.completed !== true && payWarmupStatus.completed === true) {
        get().pushToast("success", "支付宝本机设备信任预热已完成");
      }
    } catch {
      // Quietly ignore transient warmup status poll failures
    }
  },

  startAutoPayForOrder: async (target) => {
    if (get().payActionBusy) return;
    payStateSeq += 1;
    paySessionReadSeq += 1;
    set({ payActionBusy: true, lastPostPayOutcome: null });
    try {
      const paySession = await ipcStartAutoPayForOrder(target);
      paySessionReadSeq += 1;
      set({
        paySession,
        activeView: "autopay",
      });
      get().pushToast("info", `已为订单 ${target.order_no} 启动本机自动支付流程`);
    } catch (error) {
      get().pushToast("error", `启动自动支付失败: ${formatIpcError(error)}`);
    } finally {
      set({ payActionBusy: false });
    }
  },

  runMockCashierPayTest: async (simulateRisk) => {
    if (get().payActionBusy) return;
    payStateSeq += 1;
    paySessionReadSeq += 1;
    set({ payActionBusy: true, lastPostPayOutcome: null });
    try {
      const paySession = await ipcRunMockCashierPayTest(simulateRisk);
      paySessionReadSeq += 1;
      set({ paySession });
    } catch (error) {
      get().pushToast("error", `模拟收银台测试失败: ${formatIpcError(error)}`);
    } finally {
      set({ payActionBusy: false });
    }
  },

  runOfflineRehearsal: async (scenario = "full_flow") => {
    if (get().payActionBusy) return;
    payStateSeq += 1;
    paySessionReadSeq += 1;
    set({ payActionBusy: true, lastPostPayOutcome: null });
    try {
      const paySession = await ipcRunOfflineRehearsal(scenario);
      paySessionReadSeq += 1;
      set({ paySession });
      get().pushToast(
        "info",
        scenario === "sms_takeover"
          ? "已启动风控弹窗人工接管演练（全离线本地演示）"
          : "已启动全链路自动付款演练（含跳过买保险，免登录不扣钱）",
      );
    } catch (error) {
      get().pushToast("error", `启动离线全链路演练失败: ${formatIpcError(error)}`);
    } finally {
      set({ payActionBusy: false });
    }
  },

  openPayWarmupWindow: async () => {
    if (get().payActionBusy) return;
    payWarmupSeq += 1;
    set({ payActionBusy: true });
    try {
      await ipcOpenPayWarmupWindow();
      get().pushToast(
        "info",
        "已在持久支付环境中打开支付宝预热窗口，请手动登录并完成本机设备验证",
      );
      void get().refreshPayWarmupStatus();
    } catch (error) {
      get().pushToast("error", `打开预热窗口失败: ${formatIpcError(error)}`);
    } finally {
      set({ payActionBusy: false });
    }
  },

  triggerManualPayTakeover: async (reason) => {
    if (get().payActionBusy) return;
    payStateSeq += 1;
    paySessionReadSeq += 1;
    set({ payActionBusy: true });
    try {
      const paySession = await ipcTriggerManualPayTakeover(reason);
      paySessionReadSeq += 1;
      set({ paySession });
    } catch (error) {
      get().pushToast("error", `触发人工接管失败: ${formatIpcError(error)}`);
    } finally {
      set({ payActionBusy: false });
    }
  },

  dismissPayTakeover: async () => {
    if (get().payActionBusy) return;
    payStateSeq += 1;
    paySessionReadSeq += 1;
    set({ payActionBusy: true });
    try {
      const paySession = await ipcDismissPayTakeover();
      paySessionReadSeq += 1;
      set({ paySession });
      get().pushToast("info", "已关闭人工接管提示");
    } catch (error) {
      get().pushToast("error", `关闭人工接管提示失败: ${formatIpcError(error)}`);
    } finally {
      set({ payActionBusy: false });
    }
  },

  focusPayWindow: async () => {
    try {
      await ipcFocusPayWindow();
    } catch (error) {
      get().pushToast("error", `置顶支付窗口失败: ${formatIpcError(error)}`);
    }
  },

  verifyPostPayOrder: async (orderNo) => {
    if (get().postPayChecking) return;
    payStateSeq += 1;
    paySessionReadSeq += 1;
    set({ postPayChecking: true });
    const epoch = get().sessionEpoch;
    try {
      const outcome = await ipcVerifyPostPayOrder(orderNo);
      if (epoch !== get().sessionEpoch) return;
      if (outcome.confirmed_paid === true) {
        set({ lastPostPayOutcome: null });
        get().pushToast(
          "success",
          `12306 已确认支付（订单号 ${outcome.order_no}），任务已完成`,
        );
      } else if (outcome.status === "cancelled_on_12306") {
        set({ lastPostPayOutcome: null });
        get().pushToast(
          "info",
          "已确认订单在 12306 取消，锁单已自动解除",
        );
      } else if (outcome.still_unpaid === true) {
        set({ lastPostPayOutcome: outcome });
        get().pushToast(
          "warn",
          `12306 显示订单 ${outcome.order_no} 仍待支付`,
        );
      } else if (outcome.status === "absent_from_unpaid_needs_verify") {
        set({ lastPostPayOutcome: outcome });
        get().pushToast(
          "info",
          `订单 ${outcome.order_no} 已不在未支付列表中，若已取消可点击「我已取消订单」`,
        );
      } else {
        set({ lastPostPayOutcome: outcome });
        get().pushToast(
          "warn",
          outcome.message || "订单状态存在部分退票或未知状态，请前往 12306 人工核对",
        );
      }
      await Promise.allSettled([
        get().refreshPaySessionSnapshot(),
        get().refreshPhase2State(20),
        get().refreshAppStatus(),
      ]);
      if (epoch === get().sessionEpoch && get().unpaidOrdersQueried) {
        await get().queryUnpaidOrders();
      }
    } catch (error) {
      if (epoch !== get().sessionEpoch) return;
      get().pushToast("error", `回查 12306 支付结果失败: ${formatIpcError(error)}`);
    } finally {
      if (epoch === get().sessionEpoch) set({ postPayChecking: false });
    }
  },

  dismissCancelledOrder: async (taskId, orderNo) => {
    if (get().taskMutationId !== null) return;
    taskStateSeq += 1;
    payStateSeq += 1;
    paySessionReadSeq += 1;
    set({ taskMutationId: taskId });
    const epoch = get().sessionEpoch;
    try {
      // Rust may commit a verified payment before rejecting the cancellation.
      const [dismissal] = await Promise.allSettled([
        ipcDismissCancelledOrder(taskId, orderNo),
      ]);
      if (epoch !== get().sessionEpoch) return;
      const [tasksRefreshed, intentsRefreshed] = await Promise.all([
        get().refreshTasks(true),
        get().refreshOrderIntents(20, true),
        get().refreshPaySessionSnapshot(),
        get().refreshAppStatus(true),
      ]);
      if (epoch !== get().sessionEpoch) return;

      const freshTasks = tasksRefreshed ? get().tasks : [];
      const targetTask = freshTasks.find((task) => task.id === taskId) ?? null;
      const paid =
        tasksRefreshed &&
        targetTask !== null &&
        targetTask.last_order_no === orderNo &&
        targetTask.state === "Completed";

      if (paid) {
        if (get().lastPostPayOutcome?.order_no === orderNo) {
          set({ lastPostPayOutcome: null });
        }
        get().pushToast("success", "订单已支付，任务已完成");
        return;
      }

      if (dismissal.status === "rejected") {
        get().pushToast("error", `解除锁单失败: ${formatIpcError(dismissal.reason)}`);
        return;
      }

      const taskConfirmedUnlocked =
        tasksRefreshed &&
        targetTask !== null &&
        isKnownTaskState(targetTask.state) &&
        targetTask.state !== "LockedPendingPay" &&
        targetTask.state !== "UnknownResult" &&
        targetTask.last_order_no !== orderNo;

      const matchingIntents = intentsRefreshed
        ? get().orderIntents.filter(
            (intent) =>
              intent.order_no === orderNo &&
              (!intent.task_id || intent.task_id === taskId),
          )
        : [];
      const intentConfirmedUnlocked =
        intentsRefreshed &&
        matchingIntents.every(
          (intent) =>
            isKnownOrderIntentStatus(intent.status) &&
            intent.status !== "ConfirmedOrder" &&
            intent.status !== "UnknownResult" &&
            intent.status !== "ConfirmSent" &&
            intent.status !== "Queued",
        );

      if (taskConfirmedUnlocked && intentConfirmedUnlocked) {
        if (get().lastPostPayOutcome?.order_no === orderNo) {
          set({ lastPostPayOutcome: null });
        }
        get().pushToast(
          "success",
          "已确认订单取消，锁单已解除，现在可删除或重新监控",
        );
        return;
      }

      get().pushToast(
        "warn",
        "已提交解除锁单请求，但最新任务或订单状态刷新失败/未确认，当前状态待核对，请点击「刷新订单状态」确认",
      );
    } finally {
      if (epoch === get().sessionEpoch) set({ taskMutationId: null });
    }
  },

  dismissPostPayOutcome: () => set({ lastPostPayOutcome: null }),

  refreshCdnStatus: async () => {
    const seq = ++cdnStateSeq;
    try {
      const cdnStatus = await ipcGetCdnStatus();
      if (seq !== cdnStateSeq) return;
      set({ cdnStatus });
    } catch (error) {
      if (seq === cdnStateSeq) {
        get().pushToast("error", `获取 CDN 分流池状态失败: ${formatIpcError(error)}`);
      }
    }
  },

  refreshCdnPool: async () => {
    if (get().cdnBusy) return;
    cdnStateSeq += 1;
    set({ cdnBusy: true });
    try {
      const cdnStatus = await ipcRefreshCdnPool();
      cdnStateSeq += 1;
      set({ cdnStatus });
      get().pushToast(
        "success",
        `测速完成：已预热 ${cdnStatus.prewarmed_count} 个高速节点（候选 ${cdnStatus.total_candidates} 个）`,
      );
    } catch (error) {
      get().pushToast("error", `网络加速测速失败: ${formatIpcError(error)}`);
    } finally {
      set({ cdnBusy: false });
    }
  },

  setCdnEnabled: async (enabled) => {
    if (get().cdnBusy) return;
    cdnStateSeq += 1;
    set({ cdnBusy: true });
    try {
      const cdnStatus = await ipcSetCdnEnabled(enabled);
      cdnStateSeq += 1;
      set({ cdnStatus });
      get().pushToast(
        "info",
        enabled
          ? "已启用查票 CDN 分流（下单与登录保持直连粘性）"
          : "已关闭查票 CDN 分流，全部请求使用直连",
      );
    } catch (error) {
      get().pushToast("error", `切换 CDN 分流失败: ${formatIpcError(error)}`);
    } finally {
      set({ cdnBusy: false });
    }
  },

  discoverCdnNodes: async () => {
    if (get().cdnBusy) return;
    cdnStateSeq += 1;
    set({ cdnBusy: true });
    try {
      const report = await ipcDiscoverCdnNodes();
      set({ lastCdnDiscovery: report });
      get().pushToast(
        "success",
        `节点发现完成：共 ${report.total_unique} 个去重 IP（ECS ${report.ecs_discovered} / 系统DNS ${report.system_dns_discovered} / 种子 ${report.seed_count}）`,
      );
      await get().refreshCdnStatus();
    } catch (error) {
      get().pushToast("error", `ECS 发现节点失败: ${formatIpcError(error)}`);
    } finally {
      set({ cdnBusy: false });
    }
  },

  probeCdnNodes: async () => {
    if (get().cdnBusy) return;
    cdnStateSeq += 1;
    set({ cdnBusy: true });
    try {
      const report = await ipcProbeCdnNodes();
      set({ lastCdnProbe: report });
      get().pushToast(
        "success",
        `业务级测速完成：探测 ${report.probed} 个，健康 ${report.healthy}，连接预热 ${report.prewarmed}（耗时 ${report.elapsed_ms} ms）`,
      );
      await get().refreshCdnStatus();
    } catch (error) {
      get().pushToast("error", `CDN 测速与预热失败: ${formatIpcError(error)}`);
    } finally {
      set({ cdnBusy: false });
    }
  },

  resetCdnBreakers: async () => {
    if (get().cdnBusy) return;
    cdnStateSeq += 1;
    set({ cdnBusy: true });
    try {
      const cdnStatus = await ipcResetCdnBreakers();
      cdnStateSeq += 1;
      set({ cdnStatus });
      get().pushToast("info", "已重置全部 CDN 节点熔断冷却状态");
    } catch (error) {
      get().pushToast("error", `重置熔断失败: ${formatIpcError(error)}`);
    } finally {
      set({ cdnBusy: false });
    }
  },

  setActiveView: (activeView) => set({ activeView }),
  openCreateTaskModal: () => set({ createTaskModalOpen: true }),
  closeCreateTaskModal: () => set({ createTaskModalOpen: false }),
  setLogDockOpen: (logDockOpen) => set({ logDockOpen }),

  fetchEnvDiagnostics: async () => {
    set({ diagnosticsBusy: true });
    try {
      const envDiagnostics = await ipcGetEnvDiagnostics();
      set({ envDiagnostics });
    } catch (error) {
      get().pushToast("error", `获取环境诊断失败: ${formatIpcError(error)}`);
    } finally {
      set({ diagnosticsBusy: false });
    }
  },

  runKeychainRoundtrip: async () => {
    set({ diagnosticsBusy: true });
    try {
      const keychainReport = await ipcTestKeychainRoundtrip();
      set({ keychainReport });
    } catch (error) {
      get().pushToast("error", `钥匙串测试失败: ${formatIpcError(error)}`);
    } finally {
      set({ diagnosticsBusy: false });
    }
  },

  openPayDemoWindow: async (mode = "risk_demo") => {
    set({ diagnosticsBusy: true });
    try {
      await ipcOpenPayWindow(mode);
    } catch (error) {
      get().pushToast("error", `打开支付窗口失败: ${formatIpcError(error)}`);
    } finally {
      set({ diagnosticsBusy: false });
    }
  },

  enqueueLog: (entry) => {
    pendingLogs.push(entry);
    scheduleLogFlush(() => {
      if (pendingLogs.length === 0) return;
      const batch = pendingLogs;
      pendingLogs = [];
      set((state) => ({
        logs: mergeLogsBounded(state.logs, batch),
      }));
    });
  },

  clearLogs: () => {
    pendingLogs = [];
    set({ logs: [] });
  },
  exportDiagnosticLogs: async () => {
    try {
      const exportedPath = await ipcExportDiagnosticLogs();
      get().pushToast("success", `日志已导出至：${exportedPath}`);
      return exportedPath;
    } catch (error) {
      get().pushToast("error", `导出诊断日志失败: ${formatIpcError(error)}`);
      return null;
    }
  },
  setLogLevelFilter: (logLevelFilter) => set({ logLevelFilter }),
  setLogAutoScroll: (logAutoScroll) => set({ logAutoScroll }),
}));
