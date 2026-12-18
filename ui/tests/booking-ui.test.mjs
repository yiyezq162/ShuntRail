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
    async invoke(cmd, args) {
      calls.push([cmd, args]);
      if (!(cmd in handlers)) throw new Error("Unexpected IPC: " + cmd);
      return handlers[cmd](args);
    },
  };
}

let server, root, store, App, addDaysFromTodayCst, ipc, createRoot;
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
  ({ addDaysFromTodayCst } = await server.ssrLoadModule("/src/lib/utils.ts"));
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
