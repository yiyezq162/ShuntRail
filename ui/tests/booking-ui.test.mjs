// Run from ui with pnpm test:booking. No Tauri or network.
import assert from "node:assert/strict";
import { after, before, beforeEach, test } from "node:test";
import { JSDOM } from "jsdom";
import { createServer } from "vite";
import { act, createElement } from "react";

const passenger = { id_key: "fixture", name: "测试乘客", id_no_masked: "***" };
const accountStatus = (account_id) => ({
  session: { logged_in: Boolean(account_id), account_id, login_window_open: false },
  clock: { synced: true },
});
const status = accountStatus("account-A");
function tickets(date) {
  const exact = {
    train_no: "001", train_code: "G1", query_date: date,
    from_station_code: "BJP", from_station_name: "北京",
    to_station_code: "SHH", to_station_name: "上海",
    start_time: "08:00", arrive_time: "12:00", duration: "04:00",
    supported_seats: ["SecondClass"], seats: { second_class: "Many" },
    can_buy: true, button_text: "预订", waitlist_blocked_seats: [],
  };
  const other = {
    ...exact, from_station_code: "VNP", from_station_name: "北京南",
    to_station_code: "AOH", to_station_name: "上海虹桥",
  };
  return { trains: [exact, other, { ...exact, train_no: "002", train_code: "D2" }],
    elapsed_ms: 5, is_sample: false };
}

function mockRailway() {
  const calls = [];
  let saved;
  const handlers = {
    query_tickets: ({ params }) => tickets(params.train_date),
    get_cached_passengers: () => [],
    fetch_passengers: () => [],
    get_app_status: () => status,
    logout_session: () => accountStatus(null).session,
    get_cdn_status: () => ({ total_candidates: 1 }),
    get_pay_credentials_status: () => ({ has_account: false }),
    list_tasks: () => saved ? [saved] : [],
    list_order_intents: () => [],
    create_task: ({ config }) => saved = {
      id: "saved-1", config, state: "Idle", waitlist_state: "None", attempts: 0,
    },
    update_task: ({ config }) => saved = { ...saved, config },
    start_task() { throw new Error("模拟启动失败"); },
  };
  return {
    handlers,
    calls,
    transformCallback(cb) {
      return cb;
    },
    async invoke(cmd, args) {
      calls.push([cmd, args]);
      if (!(cmd in handlers)) throw new Error("Unexpected IPC: " + cmd);
      return handlers[cmd](args);
    },
  };
}

let server, root, store, App, addDaysFromTodayCst, utils, updater, ipc, createRoot;
const state = () => store.getState();
const byLabel = (label) => document.querySelector(`[aria-label="${label}"]`);
const button = (text) => [...document.querySelectorAll("button")].find(
  (el) => el.textContent.includes(text),
);
async function click(el) {
  assert.ok(el && !el.disabled, "expected an enabled control");
  await act(async () => el.click());
}
async function input(el, text) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value").set.call(el, text);
    el.dispatchEvent(new window.Event("input", { bubbles: true }));
  });
}

before(async () => {
  const dom = new JSDOM('<div id="root"></div>', { pretendToBeVisual: true });
  Object.assign(globalThis, {
    window: dom.window, document: dom.window.document, isTauri: true,
    IS_REACT_ACT_ENVIRONMENT: true,
  });
  // The virtualizer reads viewport dimensions before mounting rows.
  Object.defineProperties(window.HTMLElement.prototype, {
    clientHeight: { get: () => 480 }, clientWidth: { get: () => 1200 },
  });
  ({ createRoot } = await import("react-dom/client"));
  server = await createServer({
    configFile: false, esbuild: { jsx: "automatic" },
    server: { middlewareMode: true, hmr: false, watch: null },
    optimizeDeps: { noDiscovery: true },
  });
  ({ App } = await server.ssrLoadModule("/src/App.tsx"));
  ({ useAppStore: store } = await server.ssrLoadModule("/src/store/useAppStore.ts"));
  utils = await server.ssrLoadModule("/src/lib/utils.ts");
  ({ addDaysFromTodayCst } = utils);
  updater = await server.ssrLoadModule("/src/lib/updater.ts");
});

beforeEach(async () => {
  if (root) await act(async () => root.unmount());
  window.__TAURI_INTERNALS__ = ipc = mockRailway();
  store.setState({
    ...store.getInitialState(), initializeApp: async () => {},
    appStatus: status, passengers: [passenger], logDockOpen: false,
  }, true);
  root = createRoot(document.getElementById("root"));
  await act(async () => root.render(createElement(App)));
});
after(async () => {
  if (root) await act(async () => root.unmount());
  await server?.close();
  window.close();
});

const exact = "G1 北京 → 上海";
const other = "G1 北京南 → 上海虹桥";
test("exact by default, visible filtered selections, reset and switch stations", async () => {
  await click(button("查询余票"));
  assert.equal(byLabel("选择车次 " + other), null);
  await click(byLabel("选择车次 " + exact));
  await click(button("仅看所选车站"));
  await click(byLabel("选择车次 " + other));
  await input(byLabel("筛选车次"), "D2");
  assert.match(document.body.textContent, /含筛选外 2 趟/);
  assert.ok(byLabel("移除车次 " + other));
  await click(button("重置"));
  assert.equal(byLabel("移除车次 " + other), null);
  assert.ok(byLabel("移除车次 " + exact));
  await click(byLabel("互换出发站与到达站"));
  assert.equal(state().trains.length, 0);
  assert.deepEqual(state().selectedTrains, {});
  assert.equal(state().lastElapsedMs, null);
});

test("reference fallback, refresh, date, purpose and late responses", async () => {
  await act(async () => state().setTrainDate(addDaysFromTodayCst(21)));
  const ref = addDaysFromTodayCst(13);
  ipc.handlers.query_tickets = ({ params }) =>
    params.train_date === ref ? tickets(ref) : { trains: [] };
  await click(button("加载参考车次"));
  assert.equal(state().referenceSourceDate, ref);
  await click(byLabel("选择车次 " + exact));
  await click(button("一键创建抢票任务"));
  assert.match(document.querySelector('[role="dialog"]').textContent, new RegExp(ref));
  await click(byLabel("关闭弹窗"));
  await click(button("学生"));
  assert.equal(state().referenceSourceDate, null);
  assert.deepEqual(state().selectedTrains, {});
  assert.equal(state().trains.length, 0);
  await click(button("加载参考车次"));
  await click(byLabel("选择车次 " + exact));
  await click(byLabel("前一天"));
  assert.equal(state().referenceSourceDate, null);
  assert.deepEqual(state().selectedTrains, {});
  let resolveQuery, loading;
  ipc.handlers.query_tickets = () => new Promise((resolve) => { resolveQuery = resolve; });
  await act(async () => { loading = state().queryReferenceTickets(); });
  await act(async () => state().setTrainDate(addDaysFromTodayCst(1)));
  await act(async () => { resolveQuery(tickets(ref)); await loading; });
  assert.equal(state().trains.length, 0);
  assert.equal(state().queryLoading, false);
  ipc.handlers.query_tickets = ({ params }) => tickets(params.train_date);
  await click(button("查询余票"));
  await click(byLabel("选择车次 " + exact));
  ipc.handlers.query_tickets = () => ({ ...tickets(ref), trains: [] });
  await click(button("查询余票"));
  assert.deepEqual(state().selectedTrains, {});
});

test("same code across two pairs, save before retry, update errors block start", async () => {
  await click(button("查询余票"));
  await click(button("仅看所选车站"));
  await click(byLabel("选择车次 " + exact));
  await click(byLabel("选择车次 " + other));
  await click(button("一键创建抢票任务"));
  const dialog = document.querySelector('[role="dialog"]');
  assert.ok(dialog.textContent.includes(other));
  await click(button("测试乘客"));
  await click(button("创建并立即开抢"));
  const mutations = () => ipc.calls.filter(([cmd]) => /^(create|start|update)_task$/.test(cmd));
  const initial = mutations()[0][1].config;
  assert.match(initial.name, /2 个乘车区间/);
  assert.deepEqual(initial.train_codes, ["G1"]);
  assert.deepEqual(initial.train_routes, [
    { train_code: "G1", from_station: "BJP", from_station_name: "北京", to_station: "SHH", to_station_name: "上海" },
    { train_code: "G1", from_station: "VNP", from_station_name: "北京南", to_station: "AOH", to_station_name: "上海虹桥" },
  ]);
  assert.match(dialog.textContent, /任务已保存/);
  await input(dialog.querySelector("input"), "修改后");
  await click(dialog.querySelector(`[aria-label="移除车次 ${exact}"]`));
  const update = ipc.handlers.update_task;
  ipc.handlers.update_task = () => { throw new Error("模拟更新失败"); };
  await click(button("保存并重试启动"));
  assert.match(dialog.textContent, /未能保存修改/);
  ipc.handlers.update_task = update;
  ipc.handlers.start_task = () => null;
  await click(button("保存并重试启动"));
  assert.deepEqual(mutations().map(([cmd]) => cmd),
    ["create_task", "start_task", "update_task", "update_task", "start_task"]);
  assert.ok(mutations().slice(1).every(([, args]) => args.taskId === "saved-1"));
  assert.equal(mutations()[3][1].config.name, "修改后");
  assert.deepEqual(mutations()[3][1].config.train_routes, [initial.train_routes[1]]);
  assert.equal(state().activeView, "tasks");
  assert.ok(document.body.textContent.includes(other));
  assert.ok(!document.body.textContent.includes(exact));
});

test("unrestricted save after start failure updates the same task without starting", async () => {
  await click(button("创建不限车次任务"));
  await click(button("测试乘客"));
  await click(button("创建并立即开抢"));
  await click(button("保存修改"));
  const mutations = ipc.calls.filter(([cmd]) => /^(create|start|update)_task$/.test(cmd));
  assert.deepEqual(mutations.map(([cmd]) => cmd), ["create_task", "start_task", "update_task"]);
  assert.deepEqual(mutations[2][1].config.train_routes, []);
  assert.equal(mutations[2][1].taskId, "saved-1");
  assert.ok(document.body.textContent.includes("不限车次 北京 → 上海"));
});

test("empty passengers and IPC failure do not cause an automatic retry loop", async () => {
  await act(async () => store.setState({ passengers: [] }));
  const requests = [];
  ipc.handlers.fetch_passengers = () => {
    const request = Promise.withResolvers();
    requests.push(request);
    return request.promise;
  };
  await click(button("创建不限车次任务"));
  assert.equal(state().passengersLoading, true);
  await act(async () => requests[0].resolve([]));
  assert.equal(requests.length, 1);
  await click(button("刷新乘车人"));
  await act(async () => requests[1].reject(new Error("模拟拉取失败")));
  assert.equal(requests.length, 2);
  await click(button("立即拉取"));
  await act(async () => requests[2].resolve([passenger]));
  assert.equal(requests.length, 3);
  assert.ok(button("测试乘客"));
});

test("only explicit extensions are saved, using the actual selected pair for stop lookup", async () => {
  ipc.handlers.query_tickets = ({ params }) => {
    const result = tickets(params.train_date);
    return { ...result, trains: [result.trains[1]] };
  };
  const stop = (station_code, station_name, station_no) =>
    ({ station_code, station_name, station_no, boarding_date_offset_days: 0 });
  ipc.handlers.query_train_stops = () => [
    stop("BJP", "北京", 1), stop("VNP", "北京南", 2),
    stop("AOH", "上海虹桥", 3), stop("SHH", "上海", 4),
  ];
  await click(button("查询余票"));
  await click(button("查看其他车站的车次"));
  await click(byLabel("选择车次 " + other));
  await click(button("一键创建抢票任务"));
  await click(button("测试乘客"));
  const dialog = document.querySelector('[role="dialog"]');
  await click(dialog.querySelector("summary"));
  const multi = [...dialog.querySelectorAll("label")].find(el => el.textContent.includes("启用买长乘短"));
  await click(multi.querySelector("button"));
  await click(button("查经停站"));
  const lookup = ipc.calls.find(([cmd]) => cmd === "query_train_stops")[1];
  assert.equal(lookup.fromStation, "VNP");
  assert.equal(lookup.toStation, "AOH");
  await click(button("后延 1 站"));
  await click(button("创建并保存任务"));
  const config = ipc.calls.find(([cmd]) => cmd === "create_task")[1].config;
  assert.match(config.name, /北京南→上海虹桥/);
  assert.deepEqual(config.multi_station.extensions.map(ext => [ext.from_station, ext.to_station]), [["VNP", "SHH"]]);
  assert.deepEqual(config.train_routes.map(route => [route.from_station, route.to_station]), [["VNP", "AOH"]]);
});

test("reference tickets authorize actual pairs on target date, with query pair for other trains", async () => {
  const date = addDaysFromTodayCst(21);
  await act(async () => state().setTrainDate(date));
  await click(button("加载参考车次"));
  await click(button("仅看所选车站"));
  await click(byLabel("选择车次 " + other));
  await click(button("一键创建抢票任务"));
  const toggle = (label) => click([...document.querySelectorAll('[role="dialog"] label')]
    .find(el => el.textContent.includes(label)).querySelector("button"));
  await toggle("指定车次无票");
  await toggle("监控增开列车");
  await toggle("定时起售");
  await click(button("测试乘客"));
  await click(button("创建并保存任务"));
  const config = ipc.calls.find(([cmd]) => cmd === "create_task")[1].config;
  assert.deepEqual(config.train_dates, [date]);
  assert.equal(config.fallback_to_time_window, true);
  assert.equal(config.auto_enroll_new_trains, true);
  assert.deepEqual([config.from_station, config.to_station], ["BJP", "SHH"]);
  assert.deepEqual(config.train_routes.map(r => [r.from_station, r.to_station]), [["VNP", "AOH"]]);
  await click(button("我的任务"));
  assert.ok(document.body.textContent.includes("兜底匹配 北京 → 上海"));
  assert.ok(document.body.textContent.includes("新临客 北京 → 上海"));
  assert.ok(document.body.textContent.includes(other));
});

// Hold IPC responses until the test explicitly releases them in the desired order.
function deferCommand(command) {
  const response = Promise.withResolvers();
  ipc.handlers[command] = () => response.promise;
  return response;
}
function taskRow(account_id, id) {
  return { id, state: "Idle", config: { account_id } };
}
function intentRow(account_id, id) {
  return { id, account_id, status: "Queued" };
}
function serveAccount(account, label) {
  ipc.handlers.get_app_status = () => accountStatus(account);
  ipc.handlers.fetch_passengers = () => [{ ...passenger, name: label }];
  ipc.handlers.get_cached_passengers = () => [];
  ipc.handlers.list_tasks = () => [taskRow(account, label)];
  ipc.handlers.list_order_intents = () => [intentRow(account, label)];
}
function assertAccount(account, label) {
  assert.equal(state().appStatus.session.account_id, account);
  assert.deepEqual(state().passengers.map(p => p.name), [label]);
  assert.deepEqual(state().tasks.map(t => t.id), [label]);
  assert.deepEqual(state().orderIntents.map(i => i.id), [label]);
}
function assertCleared() {
  assert.deepEqual(state().passengers, []);
  assert.deepEqual(state().tasks, []);
  assert.deepEqual(state().orderIntents, []);
  assert.deepEqual(state().selectedTrains, {});
  assert.equal(state().createTaskModalOpen, false);
  assert.equal(document.querySelector('[role="dialog"]'), null);
}

test("logout discards old monitoring, status, cached and online passengers even after same-account login", async () => {
  const oldStatus = deferCommand("get_app_status");
  const oldTasks = deferCommand("list_tasks");
  const oldIntents = deferCommand("list_order_intents");
  const oldCache = deferCommand("get_cached_passengers");
  const oldFetch = deferCommand("fetch_passengers");
  let pending;
  await act(async () => {
    store.setState({ passengers: [] });
    pending = Promise.all([
      state().pollMonitoringState(), state().loadCachedPassengers(), state().fetchPassengers(),
    ]);
  });
  await click(button("退出"));
  assertCleared();
  assert.equal(state().passengersLoading, false);
  assert.equal(state().appStatus.session.logged_in, false);
  serveAccount("account-A", "重新登录");
  const currentFetch = deferCommand("fetch_passengers");
  await act(async () => state().pollStartupAndLoginStatus());
  assert.equal(state().passengersLoading, true);
  await act(async () => {
    oldStatus.resolve({ ...status, query_path: "stale" });
    oldTasks.resolve([taskRow("account-A", "old")]);
    oldIntents.resolve([intentRow("account-A", "old")]);
    oldCache.resolve([passenger]);
    oldFetch.resolve([passenger]);
    await pending;
  });
  assert.equal(state().passengersLoading, true);
  assert.deepEqual(state().passengers, []);
  assert.notEqual(state().appStatus.query_path, "stale");
  await act(async () => currentFetch.resolve([{ ...passenger, name: "重新登录" }]));
  assertAccount("account-A", "重新登录");
});

test("direct account switch clears saved retry, names and selected passenger even for reused passenger IDs", async () => {
  await click(button("查询余票"));
  await click(byLabel("选择车次 " + exact));
  await click(button("一键创建抢票任务"));
  await click(button("测试乘客"));
  await input(document.querySelector('[role="dialog"] input'), "旧任务名");
  await click(button("创建并立即开抢"));
  assert.ok(button("保存并重试启动"));
  assert.equal(state().tasks.length, 1);
  const oldStatus = deferCommand("get_app_status");
  let pending;
  await act(async () => { pending = state().pollStartupAndLoginStatus(); });
  serveAccount("account-B", "新乘客");
  await act(async () => { window.dispatchEvent(new window.Event("focus")); });
  await act(async () => { oldStatus.resolve(status); await pending; });
  assertAccount("account-B", "新乘客");
  assert.ok(!document.body.textContent.includes("旧任务名"));
  assert.deepEqual(state().selectedTrains, {});
  assert.equal(state().createTaskModalOpen, false);
  await click(button("创建不限车次任务"));
  assert.equal(button("创建并立即开抢").disabled, true);
  assert.notEqual(document.querySelector('[role="dialog"] input').value, "旧任务名");
  assert.equal(button("保存并重试启动"), undefined);
  await click(button("新乘客"));
  await click(button("创建并保存任务"));
  const created = ipc.calls.filter(([cmd]) => cmd === "create_task");
  assert.deepEqual(created.map(([, args]) => args.config.account_id), ["account-A", "account-B"]);
});

test("expiry via monitoring clears the open form and ignores old data, then explicit session sync reloads", async () => {
  serveAccount("account-A", "旧乘客");
  await act(async () => state().refreshPhase2State());
  await click(button("查询余票"));
  await click(byLabel("选择车次 " + exact));
  await click(button("一键创建抢票任务"));
  await click(button("测试乘客"));
  ipc.handlers.get_app_status = () => accountStatus(null);
  await act(async () => state().pollMonitoringState());
  assertCleared();
  assert.equal(state().appStatus.session.logged_in, false);
  serveAccount("account-B", "新乘客");
  ipc.handlers.sync_login_session = () => accountStatus("account-B").session;
  await act(async () => state().syncLoginSession());
  assertAccount("account-B", "新乘客");
});

test("late task creation cannot start the old task or close a new account's modal", async () => {
  const old = deferCommand("create_task");
  await click(button("创建不限车次任务"));
  await click(button("测试乘客"));
  await click(button("创建并立即开抢"));
  serveAccount("account-B", "新乘客");
  await act(async () => state().refreshAppStatus());
  await click(button("创建不限车次任务"));
  await act(async () => old.resolve(taskRow("account-A", "old")));
  assertAccount("account-B", "新乘客");
  assert.ok(document.querySelector('[role="dialog"]'));
  assert.ok(!ipc.calls.some(([cmd]) => cmd === "start_task"));
});

test("older monitoring and combined reads cannot overwrite newer same-account snapshots", async () => {
  for (const [older, newer] of [
    ["pollMonitoringState", "refreshPhase2State"],
    ["refreshPhase2State", "pollMonitoringState"],
    ["pollMonitoringState", "pollMonitoringState"],
  ]) {
    const tasks = deferCommand("list_tasks");
    const intents = deferCommand("list_order_intents");
    let pending;
    await act(async () => { pending = state()[older](); });
    serveAccount("account-A", "new");
    await act(async () => state()[newer]());
    await act(async () => {
      tasks.resolve([taskRow("account-A", "old")]);
      intents.resolve([intentRow("account-A", "old")]);
      await pending;
    });
    assert.deepEqual(state().tasks.map(t => t.id), ["new"]);
    assert.deepEqual(state().orderIntents.map(i => i.id), ["new"]);
    assert.equal(state().tasksLoading || state().intentsLoading, false);
  }
});

test("independent task and intent refreshes supersede only their own list", async () => {
  const oldTasks = deferCommand("list_tasks");
  const firstIntents = deferCommand("list_order_intents");
  let first, second;
  await act(async () => { first = state().refreshPhase2State(); });
  const newTasks = deferCommand("list_tasks");
  await act(async () => { second = state().refreshTasks(); });
  await act(async () => {
    oldTasks.resolve([taskRow("account-A", "old")]);
    firstIntents.resolve([intentRow("account-A", "first")]);
    await first;
  });
  assert.equal(state().tasksLoading, true);
  assert.equal(state().intentsLoading, false);
  assert.equal(state().orderIntents[0].id, "first");
  await act(async () => { newTasks.resolve([taskRow("account-A", "new")]); await second; });
  assert.equal(state().tasks[0].id, "new");
  const oldIntents = deferCommand("list_order_intents");
  await act(async () => { first = state().refreshOrderIntents(); });
  ipc.handlers.list_order_intents = () => [intentRow("account-A", "new")];
  await act(async () => state().refreshOrderIntents());
  await act(async () => { oldIntents.resolve([]); await first; });
  assert.equal(state().orderIntents[0].id, "new");
});

async function lockedOrder() {
  const orderNo = "fixture-order";
  const task = {
    id: "locked-task", state: "LockedPendingPay", last_order_no: orderNo,
    config: { account_id: "account-A", name: "待核对任务", seat_priorities: ["SecondClass"] },
  };
  const intent = {
    ...intentRow("account-A", "locked-intent"), task_id: task.id,
    order_no: orderNo, status: "ConfirmedOrder", updated_at_ms: 1,
  };
  const outcome = {
    order_no: orderNo, status: "absent_from_unpaid_needs_verify",
    confirmed_paid: false, still_unpaid: false, message: "待核对",
  };
  const persisted = { task, intent };
  ipc.handlers.list_tasks = () => [persisted.task];
  ipc.handlers.list_order_intents = () => [persisted.intent];
  ipc.handlers.get_pay_session_snapshot = () => ({ generation: 1, phase: "Idle", updated_at_ms: 1 });
  await act(async () => store.setState({
    tasks: [task], orderIntents: [intent], lastPostPayOutcome: outcome,
  }));
  return persisted;
}

test("dismissal rejected after paid commit refreshes both lists and removes the payment prompt", async () => {
  const db = await lockedOrder();
  ipc.handlers.dismiss_cancelled_order = () => {
    db.task = { ...db.task, state: "Completed" };
    db.intent = { ...db.intent, updated_at_ms: 2 };
    throw new Error("fixture rejection");
  };
  await click(button("我已取消订单"));
  assert.equal(state().tasks[0].state, "Completed");
  assert.equal(state().orderIntents[0].updated_at_ms, 2);
  assert.equal(state().lastPostPayOutcome, null);
  assert.equal(button("我已取消订单"), undefined);
  assert.ok(state().toasts.some(t => t.message.includes("已支付")));
  assert.ok(!state().toasts.some(t => t.message.includes("取消")));
  assert.equal(state().taskMutationId, null);
});

test("dismissal network failure refreshes both lists and leaves the lock and review hint intact", async () => {
  await lockedOrder();
  const outcome = state().lastPostPayOutcome;
  ipc.handlers.dismiss_cancelled_order = () => { throw new Error("fixture rejection"); };
  await click(button("我已取消订单"));
  for (const name of ["list_tasks", "list_order_intents"]) {
    assert.ok(ipc.calls.some(([cmd]) => cmd === name), name);
  }
  assert.equal(state().tasks[0].state, "LockedPendingPay");
  assert.equal(state().orderIntents[0].status, "ConfirmedOrder");
  assert.equal(state().lastPostPayOutcome, outcome);
  assert.equal(button("我已取消订单").disabled, false);
  assert.ok(state().toasts.some(t => t.tone === "error"));
  assert.ok(!state().toasts.some(t => t.tone === "success"));
});

test("confirmed cancellation releases the lock, updates the intent and reports cancellation", async () => {
  const db = await lockedOrder();
  ipc.handlers.dismiss_cancelled_order = () => {
    db.task = { ...db.task, state: "Idle", last_order_no: null };
    db.intent = { ...db.intent, status: "FailedTerminal" };
    return db.task;
  };
  await click(button("我已取消订单"));
  assert.equal(state().tasks[0].state, "Idle");
  assert.equal(state().tasks[0].last_order_no, null);
  assert.equal(state().orderIntents[0].status, "FailedTerminal");
  assert.equal(state().lastPostPayOutcome, null);
  assert.equal(button("我已取消订单"), undefined);
  assert.ok(state().toasts.some(t => t.tone === "success" && t.message.includes("取消")));
});

test("dismissal refresh failure preserves the lock even when another task is completed", async () => {
  const db = await lockedOrder();
  const outcome = state().lastPostPayOutcome;
  await act(async () => store.setState({
    tasks: [db.task, { ...db.task, id: "other-task", state: "Completed" }],
  }));
  ipc.handlers.dismiss_cancelled_order = () => { throw new Error("fixture rejection"); };
  ipc.handlers.list_tasks = () => { throw new Error("snapshot unavailable"); };
  await click(button("我已取消订单"));
  assert.equal(state().tasks[0].state, "LockedPendingPay");
  assert.equal(state().lastPostPayOutcome, outcome);
  assert.ok(!state().toasts.some(t => t.tone === "success"));
});

test("dismissal paid refresh leaves a different order's post-payment outcome alone", async () => {
  const db = await lockedOrder();
  const otherOutcome = { ...state().lastPostPayOutcome, order_no: "other-order" };
  await act(async () => store.setState({ lastPostPayOutcome: otherOutcome }));
  ipc.handlers.dismiss_cancelled_order = () => {
    db.task = { ...db.task, state: "Completed" };
    throw new Error("fixture rejection");
  };
  await click(button("我已取消订单"));
  assert.equal(state().tasks[0].state, "Completed");
  assert.equal(state().lastPostPayOutcome, otherOutcome);
});

// #15: DateTimePickerPopover editable time input
test("issue #15: scheduled sale time inputs allow free editing and format on blur/confirm", async () => {
  await click(button("创建不限车次任务"));
  const toggleSale = [...document.querySelectorAll('[role="dialog"] label')]
    .find((el) => el.textContent.includes("定时起售")).querySelector("button");
  await click(toggleSale);

  const pickerTrigger = [...document.querySelectorAll('[role="dialog"] button')]
    .find((el) => el.textContent.includes("点击选择起售日期"));
  await click(pickerTrigger);

  const hourInput = byLabel("小时");
  const minuteInput = byLabel("分钟");
  const secondInput = byLabel("秒");
  assert.ok(hourInput && minuteInput && secondInput);

  // Clearing and typing single digit must not immediately force "00" or "01"
  await input(hourInput, "");
  assert.equal(hourInput.value, "");
  await input(hourInput, "1");
  assert.equal(hourInput.value, "1");
  await input(hourInput, "14");
  assert.equal(hourInput.value, "14");

  // Out-of-range value clamps on blur (React listens to focusout / blur)
  await input(minuteInput, "75");
  await act(async () => {
    minuteInput.focus();
    minuteInput.blur();
  });
  assert.equal(minuteInput.value, "59");

  await input(minuteInput, "35");
  await input(secondInput, "9");
  await click(button("确定"));

  const updatedTriggerText = [...document.querySelectorAll('[role="dialog"] button')]
    .map((el) => el.textContent)
    .join(" ");
  assert.match(updatedTriggerText, /14:35:09/);
});

// #16: Idle session keepalive
test("issue #16: idle keepalive is single-flight, handles expiry, and triggers on stale focus", async () => {
  const firstKeepalive = deferCommand("sync_login_session");
  let p1, p2;
  await act(async () => {
    p1 = state().keepaliveSession();
    p2 = state().keepaliveSession();
  });
  const syncCalls = () => ipc.calls.filter(([cmd]) => cmd === "sync_login_session");
  assert.equal(syncCalls().length, 1);

  await act(async () => {
    firstKeepalive.resolve({
      ...status.session,
      logged_in: true,
      last_checked_ms: Date.now(),
    });
    await Promise.all([p1, p2]);
  });
  assert.equal(state().appStatus.session.logged_in, true);

  // Stale focus (>4 min) triggers keepalive automatically
  await act(async () => {
    store.setState({
      appStatus: {
        ...status,
        session: {
          ...status.session,
          last_checked_ms: Date.now() - 5 * 60 * 1000,
        },
      },
    });
  });
  ipc.handlers.sync_login_session = () => ({
    ...status.session,
    logged_in: false,
    account_id: null,
  });
  await act(async () => {
    window.dispatchEvent(new window.Event("focus"));
  });
  assert.equal(syncCalls().length, 2);
  assert.equal(state().appStatus.session.logged_in, false);
  assert.ok(state().toasts.some((t) => t.tone === "warn" && t.message.includes("登录态已失效")));
});

// #17: Waitlist eligibility diagnostics in CreateTaskModal and TasksView
test("issue #17: waitlist diagnosis explains why selected train/seat cannot switch to waitlist", async () => {
  ipc.handlers.query_tickets = ({ params }) => {
    const res = tickets(params.train_date);
    return {
      ...res,
      trains: [
        {
          ...res.trains[0],
          waitlist_eligible: false,
          seats: { second_class: "None" },
        },
      ],
    };
  };
  await click(button("查询余票"));
  await click(byLabel("选择车次 " + exact));
  await click(button("一键创建抢票任务"));
  const toggleWaitlist = [...document.querySelectorAll('[role="dialog"] label')]
    .find((el) => el.textContent.includes("无票时自动转候补")).querySelector("button");
  await click(toggleWaitlist);
  assert.match(
    document.querySelector('[role="dialog"]').textContent,
    /G1 当前 12306 未开放候补资格/,
  );

  // Also test TasksView diagnostic display when Monitoring + waitlist enabled + waitlist_state None
  await click(byLabel("关闭弹窗"));
  await act(async () => {
    store.setState({
      activeView: "tasks",
      tasks: [
        {
          id: "wl-diag-1",
          state: "Monitoring",
          waitlist_state: "None",
          attempts: 3,
          last_message: "候补候选为空：G1 二等座被限流",
          config: {
            account_id: "account-A",
            name: "候补诊断测试",
            train_dates: [addDaysFromTodayCst(1)],
            from_station: "BJP",
            from_station_name: "北京",
            to_station: "SHH",
            to_station_name: "上海",
            train_codes: ["G1"],
            train_routes: [],
            train_types: [],
            seat_priorities: ["SecondClass"],
            passengers: [passenger],
            sale_start_at_ms: null,
            waitlist: { enabled: true },
            partial_submit: { enabled: false, min_passengers: 1 },
            multi_station: { enabled: false, extensions: [] },
          },
        },
      ],
    });
  });
  assert.match(document.body.textContent, /待转候补（余票监控中）/);
  assert.match(document.body.textContent, /候补候选为空：G1 二等座被限流/);
});

// #19: Unified in-app update entry & semver check
test("issue #19: single unified update entry across all views, silent when up-to-date/offline, shows progress and error fallback", async () => {
  assert.equal(updater.compareSemver("0.1.0", "0.2.0"), 1);
  assert.equal(updater.compareSemver("0.1.0", "v0.1.0"), 0);
  assert.equal(updater.compareSemver("0.2.0", "0.1.9"), -1);
  assert.equal(updater.compareSemver("0.2.0-rc.1", "0.2.0"), 1);

  // Up-to-date: no prominent update entry
  await act(async () => {
    store.setState({
      updateInfo: {
        current_version: "0.1.0",
        latest_version: "0.1.0",
        has_update: false,
        release_url: updater.GITHUB_RELEASES_PAGE_URL,
        download_url: null,
        asset_name: null,
        release_notes: null,
        published_at: null,
      },
    });
  });
  assert.equal(document.querySelectorAll('[aria-label^="应用更新"]').length, 0);

  // Offline / check failure on silent check does not block or toast
  ipc.handlers.check_app_update = () => { throw new Error("network offline"); };
  await act(async () => {
    await state().checkAppUpdate({ silent: true });
  });
  assert.equal(state().toasts.length, 0);
  assert.equal(document.querySelectorAll('[aria-label^="应用更新"]').length, 0);

  // New release available: exactly 1 entry across every view
  ipc.handlers.check_app_update = () => ({
    current_version: "0.1.0",
    latest_version: "0.2.0",
    has_update: true,
    release_url: "https://github.com/yiyezq162/ShuntRail/releases/tag/v0.2.0",
    download_url: "https://github.com/yiyezq162/ShuntRail/releases/download/v0.2.0/ShuntRail.dmg",
    asset_name: "ShuntRail.dmg",
    release_notes: "修复多项问题并新增内置更新",
    published_at: "2026-12-20T00:00:00Z",
    supports_in_app_install: true,
  });
  await act(async () => {
    await state().checkAppUpdate({ silent: true });
  });
  for (const navLabel of ["查票", "我的任务", "自动支付", "通知与加速"]) {
    await click(button(navLabel));
    assert.equal(
      document.querySelectorAll('[aria-label="应用更新 v0.2.0"]').length,
      1,
      `expected exactly one update entry on ${navLabel}`,
    );
  }

  // Click opens popover with manual fallback & one-click install; failure shows explicit error
  await click(byLabel("应用更新 v0.2.0"));
  const dialog = byLabel("应用更新");
  assert.ok(dialog);
  assert.match(dialog.textContent, /当前 v0\.1\.0 → 最新 v0\.2\.0/);
  assert.match(dialog.textContent, /修复多项问题/);
  assert.ok(dialog.querySelector('a[href*="ShuntRail.dmg"]'));

  ipc.handlers.download_and_install_update = () => { throw new Error("校验和验证失败"); };
  await click(button("立即更新"));
  assert.match(dialog.textContent, /自动更新失败.*校验和验证失败/);
  assert.ok(button("重试更新"));
});

  // #33: Single-flight polling does not pile up concurrent IPC calls when monitoring IPC is slow
test("issue #33: slow monitoring IPC keeps at most 1 in-flight poll", async () => {
  const realSetTimeout = window.setTimeout;
  const realClearTimeout = window.clearTimeout;
  const scheduled = [];
  let nextId = 1;
  window.setTimeout = (fn, ms) => {
    const id = nextId++;
    scheduled.push({ id, fn, ms, cleared: false });
    return id;
  };
  window.clearTimeout = (id) => {
    const entry = scheduled.find((item) => item.id === id);
    if (entry) entry.cleared = true;
  };
  try {
    const monitoringTask = {
      id: "mon-1",
      state: "Monitoring",
      waitlist_state: "None",
      attempts: 1,
      config: {
        account_id: "account-A",
        name: "慢 IPC 单飞测试",
        train_dates: [addDaysFromTodayCst(1)],
        from_station: "BJP",
        from_station_name: "北京",
        to_station: "SHH",
        to_station_name: "上海",
        train_codes: ["G1"],
        train_routes: [],
        train_types: [],
        seat_priorities: ["SecondClass"],
        passengers: [passenger],
        sale_start_at_ms: null,
        waitlist: { enabled: false },
        partial_submit: { enabled: false, min_passengers: 1 },
        multi_station: { enabled: false, extensions: [] },
      },
    };
    const slowTasks = deferCommand("list_tasks");
    await act(async () => {
      store.setState({ tasks: [monitoringTask] });
    });

    const monitoringTimers = () =>
      scheduled.filter((item) => !item.cleared && item.ms === 1500);
    assert.equal(monitoringTimers().length, 1);

    // Fire the first 1500ms tick; list_tasks is still pending (slow IPC)
    await act(async () => {
      monitoringTimers()[0].fn();
    });
    assert.equal(ipc.calls.filter(([cmd]) => cmd === "list_tasks").length, 1);
    // No second 1500ms timer is scheduled while the first poll is still in flight!
    assert.equal(monitoringTimers().length, 1);

    // Resolve slow IPC with task still monitoring; only now should the next tick be scheduled
    await act(async () => {
      slowTasks.resolve([monitoringTask]);
      await Promise.resolve();
      await Promise.resolve();
    });
    assert.equal(monitoringTimers().length, 2);
  } finally {
    window.setTimeout = realSetTimeout;
    window.clearTimeout = realClearTimeout;
  }
});

// #33: Out-of-order warmup & CDN responses, trusted dismissal evidence, draft preservation
test("issue #33: out-of-order warmup and CDN reads cannot revert newer state", async () => {
  const warmup1 = deferCommand("get_pay_warmup_status");
  let w1;
  await act(async () => { w1 = state().refreshPayWarmupStatus(); });
  ipc.handlers.get_pay_warmup_status = () => ({
    window_open: false,
    completed: true,
    updated_at_ms: 200,
  });
  await act(async () => { await state().refreshPayWarmupStatus(); });
  assert.equal(state().payWarmupStatus.completed, true);

  await act(async () => {
    warmup1.resolve({ window_open: false, completed: false, updated_at_ms: 100 });
    await w1;
  });
  assert.equal(state().payWarmupStatus.completed, true);

  // Startup CDN query delayed while user disables CDN
  const oldCdn = deferCommand("get_cdn_status");
  let startupPoll;
  await act(async () => { startupPoll = state().pollStartupAndLoginStatus(); });
  ipc.handlers.set_cdn_enabled = () => ({
    enabled: false,
    total_candidates: 5,
    healthy_count: 5,
    prewarmed_count: 2,
    cooling_down_count: 0,
    active_top_n: 2,
    write_route_policy: "direct",
    nodes: [],
  });
  await act(async () => { await state().setCdnEnabled(false); });
  assert.equal(state().cdnStatus.enabled, false);
  await act(async () => {
    oldCdn.resolve({
      enabled: true,
      total_candidates: 5,
      healthy_count: 5,
      prewarmed_count: 2,
      cooling_down_count: 0,
      active_top_n: 2,
      write_route_policy: "direct",
      nodes: [],
    });
    await startupPoll;
  });
  assert.equal(state().cdnStatus.enabled, false);
});

test("issue #33: dismissal success with failed refresh reports needs-review and does not claim unlocked", async () => {
  const db = await lockedOrder();
  const outcome = state().lastPostPayOutcome;
  ipc.handlers.dismiss_cancelled_order = () => ({ ...db.task, state: "Idle", last_order_no: null });
  ipc.handlers.list_tasks = () => { throw new Error("sqlite busy"); };
  await click(button("我已取消订单"));
  assert.equal(state().lastPostPayOutcome, outcome);
  assert.ok(!state().toasts.some((t) => t.tone === "success"));
  assert.ok(!state().toasts.some((t) => t.message.includes("锁单已解除")));
  assert.ok(state().toasts.some((t) => t.tone === "warn" && t.message.includes("待核对")));
});

test("issue #33: background settings refresh does not overwrite dirty AutoPay or Notify drafts", async () => {
  const baseAutoPay = {
    enabled: false,
    reject_no_seat_pay: true,
    max_single_amount_yuan: 1500,
    max_task_total_yuan: 3000,
    allowed_payment_methods: ["余额宝", "余额"],
    selector_timeout_secs: 15,
    auto_trigger_on_lock: false,
  };
  await act(async () => {
    store.setState({ autoPaySettings: baseAutoPay, activeView: "autopay" });
  });
  const singleCapInput = byLabel("单笔上限 (元)");
  await input(singleCapInput, "888");
  assert.equal(singleCapInput.value, "888");

  // External refresh arrives with server value 2000
  ipc.handlers.get_auto_pay_settings = () => ({
    ...baseAutoPay,
    max_single_amount_yuan: 2000,
  });
  await act(async () => { await state().loadAutoPaySettings(); });
  assert.equal(byLabel("单笔上限 (元)").value, "888");

  // NotifySettingsTab draft preservation
  const baseNotify = {
    sound_enabled: true,
    os_native_enabled: true,
    dedup_window_secs: 30,
    timeout_secs: 5,
    bark: { enabled: false, server_url: "https://api.day.app", device_key: "", group: "ShuntRail", sound: null },
    webhook: { enabled: false, provider: "WeCom", url: "" },
    wechat_push: { enabled: false, provider: "ServerChan", token: "" },
    smtp: { enabled: false, host: "", port: 465, username: "", password: "", from: "", to: "", use_tls: true },
  };
  ipc.handlers.get_notify_secrets_status = () => ({
    bark_key_saved: false, webhook_url_saved: false, wechat_token_saved: false, smtp_password_saved: false,
  });
  await act(async () => {
    store.setState({ notifySettings: baseNotify, activeView: "settings" });
  });
  await input(byLabel("Bark Device Key"), "my-unsaved-secret");
  await input(byLabel("通知去重窗口秒数"), "99");
  ipc.handlers.get_notify_settings = () => ({
    ...baseNotify,
    dedup_window_secs: 45,
  });
  await act(async () => { await state().loadNotifySettings(); });
  assert.equal(byLabel("Bark Device Key").value, "my-unsaved-secret");
  assert.equal(byLabel("通知去重窗口秒数").value, "99");
});

// #35: Unknown enums, missing/non-boolean fields, and full numeric validation
test("issue #35: unknown enums and malformed fixtures do not crash and disable dangerous actions", async () => {
  await act(async () => {
    store.setState({
      activeView: "tasks",
      logDockOpen: true,
      tasks: [
        {
          id: "weird-task",
          state: "NewUnknownState",
          waitlist_state: "MysteryWaitlist",
          attempts: 1,
          last_order_no: "ORD999",
          config: {
            account_id: "account-A",
            name: "异常枚举任务",
            seat_priorities: ["AlienSeat"],
            waitlist: { enabled: "yes" },
          },
        },
      ],
      orderIntents: [
        {
          id: "weird-intent",
          account_id: "account-A",
          status: "AlienIntentStatus",
          train_code: "G9",
          train_date: addDaysFromTodayCst(1),
          seat_type: "AlienSeat",
          passenger_names: ["测试乘客"],
          updated_at_ms: Date.now(),
        },
      ],
      paySession: {
        generation: 1,
        phase: "FutureUnknownPhase",
        updated_at_ms: Date.now(),
        order_no: "ORD999",
        is_mock_test: false,
        observed_amount_yuan: null,
        banner_dismissed: "yes",
      },
      logs: [
        {
          id: 99,
          ts_ms: Date.now(),
          level: "FatalAlien",
          source: "unknown_mod",
          message: "未知日志级别安全降级测试",
        },
      ],
    });
  });

  // No crash; unknown labels rendered; unknown protection alert active
  assert.match(document.body.textContent, /未知状态（待核验）/);
  assert.match(document.body.textContent, /候补状态未知（待核对）/);
  assert.match(document.body.textContent, /未知订单状态（待核对）/);
  assert.match(document.body.textContent, /出单结果待确认（防重购保护中）/);

  // Dangerous actions (start & delete) disabled for unknown-state task
  assert.equal(button("启动").disabled, true);
  assert.equal(document.querySelector('[title="任务状态未知，暂不可删除"]').disabled, true);

  // AutoPayView renders unknown pay phase safely and disables trigger buttons
  await click(button("自动支付"));
  assert.match(document.body.textContent, /未知支付状态（请人工核对）/);
  assert.equal(button("一键演练自动付款").disabled, true);

  // Non-boolean confirmed_paid or mixed refund status must never be treated as paid/cancelled
  ipc.handlers.verify_post_pay_order = () => ({
    order_no: "ORD999",
    status: "mixed_ticket_states_needs_verify",
    confirmed_paid: "true",
    still_unpaid: false,
    message: "部分票已退票，请人工核对",
  });
  await act(async () => { await state().verifyPostPayOrder("ORD999"); });
  assert.ok(state().lastPostPayOutcome !== null);
  assert.ok(!state().toasts.some((t) => t.tone === "success"));
  assert.match(utils.formatPostPayStatusZh("mixed_ticket_states_needs_verify"), /人工核对/);
  assert.match(utils.formatPostPayStatusZh("needs_review"), /人工核对/);
});

test("issue #35: strict numeric validation rejects 12abc, whitespace, negative, and overflow", async () => {
  for (const bad of ["12abc", "   ", "-5", "99999999999999999999", "12.5", "+10"]) {
    const res = utils.parseStrictOptionalInt(bad, { min: 0, max: 100_000, label: "预付款上限" });
    assert.equal(res.ok, false, `expected reject for ${JSON.stringify(bad)}`);
  }
  assert.deepEqual(
    utils.parseStrictOptionalInt("", { min: 0, max: 100_000, label: "预付款上限" }),
    { ok: true, value: null },
  );
  assert.deepEqual(
    utils.parseStrictOptionalInt("120", { min: 0, max: 100_000, label: "预付款上限" }),
    { ok: true, value: 120 },
  );

  // End-to-end CreateTaskModal rejects "12abc" in waitlist max prepay and blocks create_task IPC
  await click(button("创建不限车次任务"));
  await click(button("测试乘客"));
  const toggleWaitlist = [...document.querySelectorAll('[role="dialog"] label')]
    .find((el) => el.textContent.includes("无票时自动转候补")).querySelector("button");
  await click(toggleWaitlist);

  for (const bad of ["12abc", "   ", "-1", "999999999999"]) {
    await input(byLabel("候补预付款上限"), bad);
    await click(button("创建并保存任务"));
    assert.equal(ipc.calls.filter(([cmd]) => cmd === "create_task").length, 0);
    assert.ok(document.querySelector('[role="dialog"] [role="alert"]'));
  }

  // Also reject "12abc" in multi-station extra cost add button
  const dialog = document.querySelector('[role="dialog"]');
  await click(dialog.querySelector("summary"));
  const multi = [...dialog.querySelectorAll("label")]
    .find((el) => el.textContent.includes("启用买长乘短"));
  await click(multi.querySelector("button"));
  await input(byLabel("买长乘短加价"), "12abc");
  await click(button("添加候选"));
  assert.match(dialog.querySelector('[role="alert"]').textContent, /买长乘短加价/);
});

// #20: Enabling local AutoPay must never implicitly enable auto_trigger_on_lock
test("issue #20: enabling AutoPay keeps auto_trigger_on_lock independent and shows explicit notice", async () => {
  const baseAutoPay = {
    enabled: false,
    reject_no_seat_pay: true,
    max_single_amount_yuan: 1500,
    max_task_total_yuan: 3000,
    allowed_payment_methods: ["余额宝", "余额"],
    selector_timeout_secs: 15,
    auto_trigger_on_lock: false,
  };
  let savedPayload = null;
  ipc.handlers.save_auto_pay_settings = ({ settings }) => {
    savedPayload = settings;
    return settings;
  };
  await act(async () => {
    store.setState({ autoPaySettings: baseAutoPay, activeView: "autopay" });
  });

  const switchByLabel = (text) =>
    [...document.querySelectorAll("label")]
      .find((el) => el.textContent.includes(text))
      ?.querySelector('button[role="switch"]');

  const enableSwitch = switchByLabel("启用本机自动支付");
  const lockTriggerSwitch = switchByLabel("锁单自动触发");
  assert.ok(enableSwitch && lockTriggerSwitch);
  assert.equal(enableSwitch.getAttribute("aria-checked"), "false");
  assert.equal(lockTriggerSwitch.getAttribute("aria-checked"), "false");

  // Turning on local AutoPay MUST NOT implicitly flip auto_trigger_on_lock to true
  await click(enableSwitch);
  assert.equal(enableSwitch.getAttribute("aria-checked"), "true");
  assert.equal(lockTriggerSwitch.getAttribute("aria-checked"), "false");
  assert.match(
    document.body.textContent,
    /已开启自动支付，但「锁单自动触发」处于关闭状态/,
  );

  // Saving persists enabled=true with auto_trigger_on_lock still false
  await click(button("保存支付策略"));
  assert.equal(savedPayload?.enabled, true);
  assert.equal(savedPayload?.auto_trigger_on_lock, false);

  // Explicitly toggling auto_trigger_on_lock works independently
  await click(lockTriggerSwitch);
  assert.equal(lockTriggerSwitch.getAttribute("aria-checked"), "true");
  await click(button("保存支付策略"));
  assert.equal(savedPayload?.enabled, true);
  assert.equal(savedPayload?.auto_trigger_on_lock, true);
});

// #30: Reject unsupported custom payment methods before saving and restrict to cashier presets
test("issue #30: AutoPay restricts payment methods to cashier presets and rejects unsupported legacy entries", async () => {
  const legacySettings = {
    enabled: false,
    reject_no_seat_pay: true,
    max_single_amount_yuan: 1500,
    max_task_total_yuan: 3000,
    allowed_payment_methods: ["招行信用卡", "余额宝"],
    selector_timeout_secs: 15,
    auto_trigger_on_lock: false,
  };
  let savedPayload = null;
  ipc.handlers.save_auto_pay_settings = ({ settings }) => {
    savedPayload = settings;
    return settings;
  };
  await act(async () => {
    store.setState({ autoPaySettings: legacySettings, activeView: "autopay" });
  });

  // No arbitrary custom method input box should exist
  assert.equal(
    document.querySelector('input[placeholder*="自定义方式"]'),
    null,
  );
  // Legacy unsupported entry is clearly marked and blocks save
  assert.match(document.body.textContent, /收银台不支持/);
  await click(button("保存支付策略"));
  assert.equal(savedPayload, null);
  assert.match(
    document.querySelector('[role="alert"]').textContent,
    /包含收银台不支持的付款方式：招行信用卡/,
  );

  // Removing the unsupported entry allows saving only supported cashier methods
  await click(byLabel("移除 招行信用卡"));
  await click(button("保存支付策略"));
  assert.deepEqual(savedPayload?.allowed_payment_methods, ["余额宝"]);
});
