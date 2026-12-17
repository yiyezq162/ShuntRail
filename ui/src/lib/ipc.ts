import { Channel, isTauri } from "@tauri-apps/api/core";
import {
  commands,
  type AlternativeGroup,
  type AppStatusSnapshot_Serialize,
  type AutoPaySettings_Deserialize,
  type AutoPaySettings_Serialize,
  type CdnDiscoveryReport,
  type CdnPoolStatus_Serialize,
  type CdnProbeReport,
  type ClockStatus_Serialize,
  type EnvDiagnostics_Serialize,
  type KeychainReport,
  type LogEntry,
  type NotifyDispatchReport_Serialize,
  type NotifySecretsStatus,
  type NotifySettings_Deserialize,
  type NotifySettings_Serialize,
  type OrderIntent_Serialize,
  type Passenger,
  type PayCredentialsStatus_Serialize,
  type PayEnvCheckReport,
  type PayOrderTarget_Deserialize,
  type PaySessionSnapshot_Serialize,
  type PayWarmupStatus_Serialize,
  type PostPayCheckOutcome,
  type ReconcileOutcome_Serialize,
  type SessionStatus_Serialize,
  type Station,
  type TaskConfig_Deserialize,
  type TaskRecord_Serialize,
  type TicketQueryParams,
  type TicketQueryResult_Serialize,
  type TrainStop_Serialize,
  type UnpaidOrder_Serialize,
} from "../bindings";

export function isTauriRuntime(): boolean {
  return isTauri();
}

export function formatIpcError(error: unknown): string {
  if (error instanceof Error) {
    return error.message;
  }
  if (typeof error === "string") {
    return error;
  }
  try {
    return JSON.stringify(error);
  } catch {
    return "未知 IPC 调用错误";
  }
}

function assertTauriRuntime(actionLabel: string): void {
  if (!isTauriRuntime()) {
    throw new Error(
      `当前运行在浏览器预览环境，无法执行 Tauri 指令「${actionLabel}」。请通过 Tauri 桌面容器启动 ShuntRail。`,
    );
  }
}

export async function ipcGetAppStatus(): Promise<AppStatusSnapshot_Serialize> {
  assertTauriRuntime("getAppStatus");
  return commands.getAppStatus();
}

export async function ipcLoadStations(forceRefresh: boolean): Promise<number> {
  assertTauriRuntime("loadStations");
  return commands.loadStations(forceRefresh);
}

export async function ipcSearchStations(
  query: string,
  limit: number,
): Promise<Station[]> {
  assertTauriRuntime("searchStations");
  return commands.searchStations(query, limit);
}

export async function ipcQueryTickets(
  params: TicketQueryParams,
): Promise<TicketQueryResult_Serialize> {
  assertTauriRuntime("queryTickets");
  return commands.queryTickets(params);
}

export async function ipcLoadSampleTickets(
  trainDate: string,
  count: number,
): Promise<TicketQueryResult_Serialize> {
  assertTauriRuntime("loadSampleTickets");
  return commands.loadSampleTickets(trainDate, count);
}

export async function ipcQueryTrainStops(
  trainNo: string,
  fromStation: string,
  toStation: string,
  departDate: string,
): Promise<TrainStop_Serialize[]> {
  assertTauriRuntime("queryTrainStops");
  return commands.queryTrainStops(trainNo, fromStation, toStation, departDate);
}

export async function ipcSyncServerClock(): Promise<ClockStatus_Serialize> {
  assertTauriRuntime("syncServerClock");
  return commands.syncServerClock();
}

export async function ipcOpenLoginWindow(): Promise<null> {
  assertTauriRuntime("openLoginWindow");
  return commands.openLoginWindow();
}

export async function ipcSyncLoginSession(): Promise<SessionStatus_Serialize> {
  assertTauriRuntime("syncLoginSession");
  return commands.syncLoginSession();
}

export async function ipcLogoutSession(): Promise<SessionStatus_Serialize> {
  assertTauriRuntime("logoutSession");
  return commands.logoutSession();
}

export async function ipcSubscribeLogs(
  onLogEntry: (entry: LogEntry) => void,
): Promise<LogEntry[]> {
  assertTauriRuntime("subscribeLogs");
  const channel = new Channel<LogEntry>();
  channel.onmessage = onLogEntry;
  return commands.subscribeLogs(channel);
}

export async function ipcExportDiagnosticLogs(): Promise<string> {
  assertTauriRuntime("exportDiagnosticLogs");
  return commands.exportDiagnosticLogs();
}

export async function ipcGetEnvDiagnostics(): Promise<EnvDiagnostics_Serialize> {
  assertTauriRuntime("getEnvDiagnostics");
  return commands.getEnvDiagnostics();
}

export async function ipcTestKeychainRoundtrip(): Promise<KeychainReport> {
  assertTauriRuntime("testKeychainRoundtrip");
  return commands.testKeychainRoundtrip();
}

export async function ipcOpenPayWindow(mode: string): Promise<null> {
  assertTauriRuntime("openPayWindow");
  return commands.openPayWindow(mode);
}

export async function ipcFetchPassengers(): Promise<Passenger[]> {
  assertTauriRuntime("fetchPassengers");
  return commands.fetchPassengers();
}

export async function ipcGetCachedPassengers(): Promise<Passenger[]> {
  assertTauriRuntime("getCachedPassengers");
  return commands.getCachedPassengers();
}

export async function ipcListTasks(): Promise<TaskRecord_Serialize[]> {
  assertTauriRuntime("listTasks");
  return commands.listTasks();
}

export async function ipcCreateTask(
  config: TaskConfig_Deserialize,
): Promise<TaskRecord_Serialize> {
  assertTauriRuntime("createTask");
  return commands.createTask(config);
}

export async function ipcUpdateTask(
  taskId: string,
  config: TaskConfig_Deserialize,
): Promise<TaskRecord_Serialize> {
  assertTauriRuntime("updateTask");
  return commands.updateTask(taskId, config);
}

export async function ipcDeleteTask(taskId: string): Promise<null> {
  assertTauriRuntime("deleteTask");
  return commands.deleteTask(taskId);
}

export async function ipcStartTask(
  taskId: string,
): Promise<TaskRecord_Serialize> {
  assertTauriRuntime("startTask");
  return commands.startTask(taskId);
}

export async function ipcStopTask(
  taskId: string,
): Promise<TaskRecord_Serialize> {
  assertTauriRuntime("stopTask");
  return commands.stopTask(taskId);
}

export async function ipcStopAllTasks(): Promise<number> {
  assertTauriRuntime("stopAllTasks");
  return commands.stopAllTasks();
}

export async function ipcListOrderIntents(
  limit: number,
): Promise<OrderIntent_Serialize[]> {
  assertTauriRuntime("listOrderIntents");
  return commands.listOrderIntents(limit);
}

export async function ipcReconcileUnknownOrders(
  accountId: string | null,
): Promise<ReconcileOutcome_Serialize> {
  assertTauriRuntime("reconcileUnknownOrders");
  return commands.reconcileUnknownOrders(accountId);
}

export async function ipcQueryUnpaidOrders(): Promise<UnpaidOrder_Serialize[]> {
  assertTauriRuntime("queryUnpaidOrders");
  return commands.queryUnpaidOrders();
}

export async function ipcListAlternativeGroups(): Promise<AlternativeGroup[]> {
  assertTauriRuntime("listAlternativeGroups");
  return commands.listAlternativeGroups();
}

export async function ipcCreateAlternativeGroup(
  name: string,
  stopSiblingsOnLock: boolean,
  stopSiblingsOnWaitlist: boolean,
): Promise<AlternativeGroup> {
  assertTauriRuntime("createAlternativeGroup");
  return commands.createAlternativeGroup(
    name,
    stopSiblingsOnLock,
    stopSiblingsOnWaitlist,
  );
}

export async function ipcDeleteAlternativeGroup(
  groupId: string,
): Promise<null> {
  assertTauriRuntime("deleteAlternativeGroup");
  return commands.deleteAlternativeGroup(groupId);
}

export async function ipcGetNotifySettings(): Promise<NotifySettings_Serialize> {
  assertTauriRuntime("getNotifySettings");
  return commands.getNotifySettings();
}

export async function ipcSaveNotifySettings(
  settings: NotifySettings_Deserialize,
): Promise<NotifySettings_Serialize> {
  assertTauriRuntime("saveNotifySettings");
  return commands.saveNotifySettings(settings);
}

export async function ipcTestNotifyChannels(
  settings: NotifySettings_Deserialize,
): Promise<NotifyDispatchReport_Serialize> {
  assertTauriRuntime("testNotifyChannels");
  return commands.testNotifyChannels(settings);
}

export async function ipcGetAutoPaySettings(): Promise<AutoPaySettings_Serialize> {
  assertTauriRuntime("getAutoPaySettings");
  return commands.getAutoPaySettings();
}

export async function ipcSaveAutoPaySettings(
  settings: AutoPaySettings_Deserialize,
): Promise<AutoPaySettings_Serialize> {
  assertTauriRuntime("saveAutoPaySettings");
  return commands.saveAutoPaySettings(settings);
}

export async function ipcGetPayCredentialsStatus(): Promise<PayCredentialsStatus_Serialize> {
  assertTauriRuntime("getPayCredentialsStatus");
  return commands.getPayCredentialsStatus();
}

export async function ipcSavePayCredentials(
  alipayAccount: string,
  payPassword: string,
): Promise<PayCredentialsStatus_Serialize> {
  assertTauriRuntime("savePayCredentials");
  return commands.savePayCredentials(alipayAccount, payPassword);
}

export async function ipcDeletePayCredentials(): Promise<PayCredentialsStatus_Serialize> {
  assertTauriRuntime("deletePayCredentials");
  return commands.deletePayCredentials();
}

export async function ipcCheckPayEnvironment(): Promise<PayEnvCheckReport> {
  assertTauriRuntime("checkPayEnvironment");
  return commands.checkPayEnvironment();
}

export async function ipcGetPaySessionSnapshot(): Promise<PaySessionSnapshot_Serialize> {
  assertTauriRuntime("getPaySessionSnapshot");
  return commands.getPaySessionSnapshot();
}

export async function ipcStartAutoPayForOrder(
  target: PayOrderTarget_Deserialize,
): Promise<PaySessionSnapshot_Serialize> {
  assertTauriRuntime("startAutoPayForOrder");
  return commands.startAutoPayForOrder(target);
}

export async function ipcRunMockCashierPayTest(
  simulateRisk: string | null,
): Promise<PaySessionSnapshot_Serialize> {
  assertTauriRuntime("runMockCashierPayTest");
  return commands.runMockCashierPayTest(simulateRisk);
}

export async function ipcRunOfflineRehearsal(
  scenario: string | null,
): Promise<PaySessionSnapshot_Serialize> {
  assertTauriRuntime("runOfflineRehearsal");
  return commands.runOfflineRehearsal(scenario);
}

export async function ipcOpenPayWarmupWindow(): Promise<null> {
  assertTauriRuntime("openPayWarmupWindow");
  return commands.openPayWarmupWindow();
}

export async function ipcGetPayWarmupStatus(): Promise<PayWarmupStatus_Serialize> {
  assertTauriRuntime("getPayWarmupStatus");
  return commands.getPayWarmupStatus();
}

export async function ipcTriggerManualPayTakeover(
  reason: string | null,
): Promise<PaySessionSnapshot_Serialize> {
  assertTauriRuntime("triggerManualPayTakeover");
  return commands.triggerManualPayTakeover(reason);
}

export async function ipcDismissPayTakeover(): Promise<PaySessionSnapshot_Serialize> {
  assertTauriRuntime("dismissPayTakeover");
  return commands.dismissPayTakeover();
}

export async function ipcFocusPayWindow(): Promise<null> {
  assertTauriRuntime("focusPayWindow");
  return commands.focusPayWindow();
}

export async function ipcVerifyPostPayOrder(
  orderNo: string,
): Promise<PostPayCheckOutcome> {
  assertTauriRuntime("verifyPostPayOrder");
  return commands.verifyPostPayOrder(orderNo);
}

export async function ipcDismissCancelledOrder(
  taskId: string,
  orderNo: string,
): Promise<TaskRecord_Serialize> {
  assertTauriRuntime("dismissCancelledOrder");
  return commands.dismissCancelledOrder(taskId, orderNo);
}

export async function ipcGetCdnStatus(): Promise<CdnPoolStatus_Serialize> {
  assertTauriRuntime("getCdnStatus");
  return commands.getCdnStatus();
}

export async function ipcSetCdnEnabled(
  enabled: boolean,
): Promise<CdnPoolStatus_Serialize> {
  assertTauriRuntime("setCdnEnabled");
  return commands.setCdnEnabled(enabled);
}

export async function ipcDiscoverCdnNodes(): Promise<CdnDiscoveryReport> {
  assertTauriRuntime("discoverCdnNodes");
  return commands.discoverCdnNodes();
}

export async function ipcProbeCdnNodes(): Promise<CdnProbeReport> {
  assertTauriRuntime("probeCdnNodes");
  return commands.probeCdnNodes();
}

export async function ipcRefreshCdnPool(): Promise<CdnPoolStatus_Serialize> {
  assertTauriRuntime("refreshCdnPool");
  return commands.refreshCdnPool();
}

export async function ipcResetCdnBreakers(): Promise<CdnPoolStatus_Serialize> {
  assertTauriRuntime("resetCdnBreakers");
  return commands.resetCdnBreakers();
}

export async function ipcGetNotifySecretsStatus(): Promise<NotifySecretsStatus> {
  assertTauriRuntime("getNotifySecretsStatus");
  return commands.getNotifySecretsStatus();
}

export async function ipcClearNotifySecret(
  channel: string,
): Promise<NotifySecretsStatus> {
  assertTauriRuntime("clearNotifySecret");
  return commands.clearNotifySecret(channel);
}
