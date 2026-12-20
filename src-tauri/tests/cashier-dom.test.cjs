// Run from the repository root with pnpm --dir ui test:cashier.
const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const { createRequire } = require("node:module");
const { join } = require("node:path");
const { test } = require("node:test");
const requireFromUi = createRequire(join(__dirname, "../../ui/package.json"));
const { JSDOM } = requireFromUi("jsdom");

const fixture = readFileSync(join(__dirname, "fixtures/alipay-desktop-cashier.html"), "utf8");
const rail = readFileSync(join(__dirname, "../../crates/core-12306/src/rail_payment_page.js"), "utf8");
const risk = readFileSync(join(__dirname, "../src/pay/risk_detection.js"), "utf8");
const script = readFileSync(join(__dirname, "../src/pay/cashier.js"), "utf8")
    .replace("__PROBE_PORT__", "18421")
    .replace("__RISK_DETECTOR__", () => risk)
    .replace("__RAIL_PAGE_ADAPTER__", () => rail);

// Synthetic IDs keep the order parser’s letter and digit format.
const syntheticOrder = "TST0000001";
const otherOrder = "TST0000002";

function paymentPage(t, html, url) {
    const { window } = new JSDOM(html, { url, runScripts: "outside-only" });
    t.after(() => {
        window.__shuntrail_pay_kill?.();
        window.close();
    });
    // jsdom models the DOM and selectors but does not perform layout.
    Object.defineProperty(window.HTMLElement.prototype, "innerText", {
        get() { return this.textContent; },
    });
    window.HTMLElement.prototype.getClientRects = function () {
        return this.closest('[hidden],input[type=hidden]') ? [] : [{ width: 100, height: 24 }];
    };
    window.eval(script);
    const bridge = window.__shuntrail_pay_bridge;
    const poll = (order = syntheticOrder) => bridge.poll("1", order);
    const prepare = (page, args = {}) => bridge.prepare({
        generation: "1", document_id: page.document_id, origin: page.origin, pathname: page.pathname, stage: page.stage,
        action: "next", ...args,
    });
    return { window, poll, prepare };
}

const alipay = "https://cashier.alipay.com/cashier/pay.htm?fixture=private#fragment";

test("desktop cashier recognizes the populated existing Alipay session", t => {
    const { poll, prepare } = paymentPage(t, fixture, alipay);
    const page = poll();
    assert.equal(page.stage, "stage2_cashier");
    assert.equal(page.amount, 9);
    assert.deepEqual(Array.from(page.methods), ["花呗"]);
    assert.equal(page.selected, "花呗");
    assert.equal(page.risk, null);
    assert.equal(page.ready, true);
    assert.equal(page.pathname, "/cashier/pay.htm");
    const action = prepare(page, { action: "submit", amount: 9, method: "花呗" });
    assert.equal(action.passwords[0].id, "payPassword_rsainput");
    assert.equal(action.next.tagName, "A");
});

test("disagreeing visible amounts inside the target form prevent either payment amount from being authorized", t => {
    const changed = fixture.replace(
        '<span class="money">支付 9.00 元</span>',
        '<span class="pay-amount">9.00 元</span><span class="money">支付 19.00 元</span>',
    );
    const { poll, prepare } = paymentPage(t, changed, alipay);
    const page = poll();
    assert.equal(page.stage, "stage2_cashier");
    assert.equal(page.amount, null);
    for (const amount of [9, 19, null]) {
        assert.equal(prepare(page, { action: "submit", amount, method: "花呗" }), null);
    }
});

test("grouped amounts inside target form must be readable and unanimous", t => {
    const disagreementHtml = fixture.replace(
        '<span class="money">支付 9.00 元</span>',
        '<span class="pay-amount">¥9.00</span><span class="money">1,019.00</span>',
    );
    assert.equal(paymentPage(t, disagreementHtml, alipay).poll().amount, null);
    const agreementHtml = fixture.replace(
        '<span class="money">支付 9.00 元</span>',
        '<span class="pay-amount">¥1,019.00</span><span class="money">支付 1,019.00 元</span>',
    );
    assert.equal(paymentPage(t, agreementHtml, alipay).poll().amount, 1019);
    const invalid = paymentPage(t, fixture.replace("支付 9.00 元", "正在计算"), alipay);
    assert.equal(invalid.poll().amount, null);
    const badGroup = paymentPage(t, fixture.replace("支付 9.00 元", "1,23.00"), alipay);
    assert.equal(badGroup.poll().amount, null);
});

test("target form amount 553 ignores unrelated order summary and other form amounts", t => {
    const summaryConflict = fixture.replace("支付 9.00 元", "支付 553.00 元");
    const summaryPage = paymentPage(t, summaryConflict, alipay);
    const page = summaryPage.poll();
    assert.equal(page.stage, "stage2_cashier");
    assert.equal(page.amount, 553);
    assert.equal(summaryPage.prepare(page, { action: "submit", amount: 9, method: "花呗" }), null);
    const action = summaryPage.prepare(page, { action: "submit", amount: 553, method: "花呗" });
    assert.ok(action);
    assert.equal(action.next.tagName, "A");

    const multiFormHtml =
        '<form action="/cashier/summary"><span class="pay-amount">¥9.00</span><button>查看详情</button></form>'
        + '<aside class="order-summary"><span class="money">9.00 元</span></aside>'
        + summaryConflict;
    const multiFormPage = paymentPage(t, multiFormHtml, alipay);
    const multiSnap = multiFormPage.poll();
    assert.equal(multiSnap.stage, "stage2_cashier");
    assert.equal(multiSnap.amount, 553);
    assert.ok(multiFormPage.prepare(multiSnap, { action: "submit", amount: 553, method: "花呗" }));
});

test("hidden amount nodes inside target form do not trigger false mismatch", t => {
    const hiddenNodes =
        '<span class="pay-amount" hidden>¥9.00</span>'
        + '<span class="money" style="display: none">9.00 元</span>'
        + '<span class="order-real-amount" style="visibility: hidden">¥19.00</span>'
        + '<div style="display: none"><span class="money">29.00 元</span></div>'
        + '<span class="money" aria-hidden="true">39.00 元</span>'
        + '<span class="money">支付 553.00 元</span>';
    const html = fixture.replace('<span class="money">支付 9.00 元</span>', hiddenNodes);
    const { poll, prepare } = paymentPage(t, html, alipay);
    const page = poll();
    assert.equal(page.stage, "stage2_cashier");
    assert.equal(page.amount, 553);
    assert.ok(prepare(page, { action: "submit", amount: 553, method: "花呗" }));
});

test("thousands separator and currency formats are parsed strictly inside target form", t => {
    for (const [text, expected] of [
        ["¥1,553.50", 1553.5],
        ["￥ 1,553.5", 1553.5],
        ["RMB 1,553.50", 1553.5],
        ["CNY 1,553.50", 1553.5],
        ["实付 ¥1,553.50 元", 1553.5],
        ["应付 2,000 元", 2000],
    ]) {
        const html = fixture.replace("支付 9.00 元", text);
        const { poll } = paymentPage(t, html, alipay);
        assert.equal(poll().amount, expected, text);
    }
});

test("order-associated region fallback applies only when target form has no amount and matches orderNo", t => {
    const noFormAmount = fixture
        .replace('<span id="J_orderAmount">9.00 元</span>', "")
        .replace('<span class="money">支付 9.00 元</span>', "");

    // Unassociated summary outside form must NOT be trusted.
    const unassociated = noFormAmount.replace(
        "<h1>支付宝 我的收银台</h1>",
        '<h1>支付宝 我的收银台</h1><span id="J_orderAmount">9.00 元</span>',
    );
    const unassocPage = paymentPage(t, unassociated, alipay).poll();
    assert.equal(unassocPage.stage, null);
    assert.equal(unassocPage.amount, null);

    // Order-associated summary outside form is used, ignoring another order's summary.
    const associated = noFormAmount.replace(
        "<form",
        `<section data-order-no="${otherOrder}"><span class="money">¥9.00</span></section>`
        + `<section data-order-no="${syntheticOrder}"><span id="J_orderAmount">¥553.00</span></section><form`,
    );
    const assocClient = paymentPage(t, associated, alipay);
    const assocPage = assocClient.poll(syntheticOrder);
    assert.equal(assocPage.stage, "stage2_cashier");
    assert.equal(assocPage.amount, 553);
    assert.ok(assocClient.prepare(assocPage, { action: "submit", amount: 553, method: "花呗" }));

    // Disagreeing amounts inside the matched order-associated region still return null for manual takeover.
    const conflictingAssoc = associated.replace(
        `<span id="J_orderAmount">¥553.00</span>`,
        `<span id="J_orderAmount">¥553.00</span><span class="money">¥9.00</span>`,
    );
    const conflictPage = paymentPage(t, conflictingAssoc, alipay).poll(syntheticOrder);
    assert.equal(conflictPage.stage, "stage2_cashier");
    assert.equal(conflictPage.amount, null);
});

test("real verification controls override the no-SMS message in both observers", t => {
    for (const [control, reason] of [
        ['<input id="smsCode">', "sms"],
        ['<input placeholder="验证码">', "sms"],
        ['<iframe src="/captcha/widget"></iframe>', "captcha"],
    ]) {
        const html = fixture.replace("无需短信校验。", "无需短信验证。" + control);
        const { window, poll } = paymentPage(t, html, alipay);
        assert.equal(poll().risk, reason);
        const probeScript = readFileSync(join(__dirname, "../src/pay/risk_observer.js"), "utf8")
            .replace("__PROBE_PORT__", "18421").replace("__RISK_DETECTOR__", () => risk);
        window.eval(probeScript);
        assert.equal(window.__shuntrail_read_risk().reason, reason);
    }
});

test("cashier action is rejected after a same-origin route or stage change", t => {
    const { window, poll, prepare } = paymentPage(t, fixture, alipay);
    const page = poll();
    window.history.replaceState({}, "", "/cashier/other");
    assert.equal(prepare(page, { action: "submit", amount: 9, method: "花呗" }), null);
    window.history.replaceState({}, "", page.pathname + "?fixture=different");
    assert.equal(prepare(page, { action: "submit", amount: 9, method: "花呗" }), null);
    assert.notEqual(poll().document_id, page.document_id);
    const sameRoute = poll();
    window.document.querySelector("form").remove();
    assert.equal(prepare(sameRoute, { action: "submit", amount: 9, method: "花呗" }), null);
});

test("a positive SMS challenge still takes precedence over a no-SMS notice", t => {
    const changed = fixture.replace("无需短信校验。", "无需短信验证。<span>请输入手机短信校验码</span>");
    const { poll } = paymentPage(t, changed, alipay);
    assert.equal(poll().risk, "sms");
});

test("six password cells remain supported and 余额宝 is distinct from 余额", t => {
    const cells = '<input type="password" maxlength="1">'.repeat(6);
    const html = fixture
        .replace('<input type="password" name="payPassword_rsainput" id="payPassword_rsainput">', cells)
        .replace("花呗 推荐", "余额宝 推荐");
    const { poll, prepare } = paymentPage(t, html, alipay);
    const page = poll();
    assert.deepEqual(Array.from(page.methods), ["余额宝"]);
    assert.equal(page.selected, "余额宝");
    const action = prepare(page, { action: "submit", amount: 9, method: "余额宝" });
    assert.equal(action.passwords.length, 6);
});

test("loopback fixtures keep their existing account and cashier controls", t => {
    const password = '<input type="password" maxlength="6" data-pay-password>';
    const stage1 = paymentPage(t,
        '<form><input data-pay-account>' + password + '<button>下一步</button></form>',
        "http://127.0.0.1:18421/mock-cashier/stage1");
    assert.equal(stage1.poll().stage, "stage1_account");
    assert.equal(stage1.poll().ready, true);

    const stage2 = paymentPage(t,
        '<form><span data-pay-amount>¥553.00</span><label><input type="radio" checked>余额</label>'
        + password + '<button>确认付款</button></form>',
        "http://127.0.0.1:18421/mock-cashier/stage2");
    const cashier = stage2.poll();
    assert.equal(cashier.stage, "stage2_cashier");
    assert.equal(cashier.amount, 553);
    assert.equal(cashier.selected, "余额");
});

test("allowlisted POST forms inheriting a base target stay in the same payment window", t => {
    const { window } = paymentPage(t, '<base target="_blank"><form method="post" action="https://epay.12306.cn/pay/payGateway"><input name="merchant" value="opaque-fixture"></form>',
        "https://kyfw.12306.cn/otn/payOrder/init");
    let submission;
    window.HTMLFormElement.prototype.submit = function () {
        submission = [this.target, this.method, this.elements[0].value];
    };
    const redirect = readFileSync(join(__dirname, "../src/pay/same_window.js"), "utf8")
        .replace("__PROBE_PORT__", "18421");
    window.eval(redirect);
    window.document.querySelector("form").submit();
    assert.deepEqual(submission, ["_self", "post", "opaque-fixture"]);
});

const orderList = "https://kyfw.12306.cn/otn/view/train_order.html";

test("order fallback selects only the exact order container", t => {
    const html = `<section><div class="order-item">${syntheticOrder}0 <button id="other">去支付</button></div>`
        + `<div class="order-item"><span>订单号 ${syntheticOrder}</span><button id="wanted">去支付</button></div></section>`;
    const { poll, prepare } = paymentPage(t, html, orderList);
    const page = poll();
    assert.equal(page.stage, "order_list");
    assert.equal(prepare(page).next.id, "wanted");
    const unavailable = paymentPage(t, html.replace('id="wanted"', 'id="wanted" disabled'), orderList);
    assert.equal(unavailable.poll().ready, false);
});

test("order list still accepts the direct link while ignoring another order", t => {
    const html = `<a data-sequence="${otherOrder}" data-payflag="n" href="#">网上支付</a>`
        + `<a id="wanted" data-sequence="${syntheticOrder}" data-payflag="n" href="#">去支付 款项</a>`;
    const { poll, prepare } = paymentPage(t, html, orderList);
    assert.equal(prepare(poll()).next.id, "wanted");
});

test("tab activation is restricted to an inactive order tab and is one-shot", t => {
    const html = '<a href="#" id="unrelated">未完成订单</a>'
        + '<nav role="tablist"><a role="tab" aria-selected="false" href="#" id="wanted">未完成订单</a></nav>';
    const { poll, prepare, window } = paymentPage(t, html, orderList);
    const page = poll();
    assert.equal(page.stage, "order_list_tab");
    assert.equal(prepare(page).next.id, "wanted");
    assert.equal(prepare(page), null);
    window.document.getElementById("wanted").setAttribute("aria-selected", "true");
    assert.equal(poll().ready, false);
});

test("gateway identifies image and input brands without choosing another bank", t => {
    const url = "https://epay.12306.cn/pay/payGateway";
    for (const brand of [
        '<button id="wanted"><img src="/img/ZFB.png"></button>',
        '<button id="wanted"><img src="/img/alipay.png"></button>',
        '<input type="submit" id="wanted" value="ALIPAY_WAP">',
    ]) {
        const { poll, prepare } = paymentPage(t, '<button>银行卡</button>' + brand, url);
        assert.equal(poll().stage, "railway_checkout");
        assert.equal(prepare(poll()).next.id, "wanted");
    }
});

const payConfirmUrl = "https://kyfw.12306.cn/otn/payOrder/init";

const orderInfo = id => `<div class="order-info-box">订单号 ${id}</div>`;
const payButton = id => `<button data-sequence="${id}">网上支付</button>`;
for (const [reason, html] of [
    ["wrong order", orderInfo(otherOrder) + payButton(otherOrder)],
    ["label alone", orderInfo(otherOrder) + "<button>网上支付</button>"],
    ["sequence alone", payButton(otherOrder)],
    ["conflicting labels", orderInfo(syntheticOrder) + orderInfo(otherOrder) + payButton(syntheticOrder)],
    ["conflicting sequence", orderInfo(syntheticOrder) + payButton(otherOrder)],
    ["multiple sequences", `<div data-sequence="${otherOrder}"></div>` + payButton(syntheticOrder)],
    ["insurance", orderInfo(otherOrder) + '<section role="dialog">铁路保险<button>暂不购买</button></section>'],
    ["channel selection", orderInfo(otherOrder) + "<button>支付宝</button>"],
]) {
    test(`railway confirmation blocks ${reason}`, t => {
        const { poll, prepare } = paymentPage(t, html, payConfirmUrl);
        const page = poll();
        assert.equal(page.ready, false);
        assert.equal(prepare(page), null);
    });
}

test("railway confirmation accepts matching identifiers and ignores unrelated transaction IDs", t => {
    const html = orderInfo(syntheticOrder) + `<p>支付宝交易流水 ${otherOrder}</p>` + payButton(syntheticOrder);
    const { poll, prepare } = paymentPage(t, html, payConfirmUrl);
    assert.equal(prepare(poll()).next.dataset.sequence, syntheticOrder);
    const bare = paymentPage(t, `<p>${otherOrder}</p><button>网上支付</button>`, payConfirmUrl);
    assert.equal(bare.prepare(bare.poll()).next.textContent, "网上支付");
});

test("railway confirmation rechecks both order sources at prepare", t => {
    const { window, poll, prepare } = paymentPage(t, orderInfo(syntheticOrder) + payButton(syntheticOrder), payConfirmUrl);
    const page = poll();
    assert.equal(page.ready, true);
    const button = window.document.querySelector("button");
    button.dataset.sequence = otherOrder;
    assert.equal(prepare(page), null);
    button.dataset.sequence = syntheticOrder;
    window.document.querySelector(".order-info-box").textContent = "订单号：" + otherOrder;
    assert.equal(prepare(page), null);
});

test("railway insurance detector offers only the unique decline control", t => {
    const html = '<button>网上支付</button><section role="dialog"><h2>是否购买铁路乘意险</h2>'
        + '<button id="buy" value="取消">购买乘意险 3元</button>'
        + '<button id="decline">暂不购买</button></section>';
    const { poll, prepare } = paymentPage(t, html, payConfirmUrl);
    const page = poll();
    assert.equal(page.stage, "railway_insurance");
    assert.equal(prepare(page).next.id, "decline");
    assert.equal(prepare(page), null);

    const ambiguous = paymentPage(t, html.replace('</section>', '<button>取消</button></section>'), payConfirmUrl);
    assert.equal(ambiguous.poll().stage, "railway_insurance");
    assert.equal(ambiguous.poll().ready, false);
});

test("payment-in-progress notice is never an insurance upsell", t => {
    const html = '<section class="pop-box" role="dialog">'
        + '<h2>网上支付提示</h2><p>支付完成前，请不要关闭此支付验证窗口</p>'
        + '<p>此前未选择铁路保险</p><button>取消</button><button>网上支付</button></section>';
    const { poll, prepare } = paymentPage(t, html, payConfirmUrl);
    const page = poll();
    assert.notEqual(page.stage, "railway_insurance");
    assert.equal(page.ready, false);
    assert.equal(prepare(page), null);
});

const local = "http://127.0.0.1:18421";
const rehearsalOrder = "MOCK20261202";
const readFixture = name => readFileSync(join(__dirname, "../src/fixtures", name + ".html"), "utf8");
const fillScript = readFileSync(join(__dirname, "../src/pay/fill.js"), "utf8");
const sameWindow = readFileSync(join(__dirname, "../src/pay/same_window.js"), "utf8")
    .replace("__PROBE_PORT__", "18421");

function clickPaymentControl(window, page, { action = "next", password = null, method = null } = {}) {
    const request = {
        generation: "1", document_id: page.document_id, origin: page.origin,
        pathname: page.pathname, stage: page.stage, action, amount: page.amount, method,
    };
    return window.eval(fillScript
        .replace("__PAY_REQUEST__", () => JSON.stringify(request))
        .replace("__PAY_ACCOUNT__", "null")
        .replace("__PAY_PASSWORD__", () => JSON.stringify(password)));
}

function runFixtureScript(window) {
    const navigations = [];
    // jsdom cannot navigate between documents. Keep the fixture handlers and capture their targets.
    window.rehearsalNavigate = destination => navigations.push(new URL(destination, window.location.href));
    for (const node of window.document.querySelectorAll("script")) {
        window.eval(node.textContent.replaceAll("location.assign(", "rehearsalNavigate("));
    }
    return navigations;
}

function recordFormSubmission(window) {
    const requests = [];
    window.document.addEventListener("submit", event => {
        event.preventDefault();
        const form = event.target;
        const fields = new URLSearchParams(new window.FormData(form));
        requests.push({ action: new URL(form.action), target: form.target, method: form.method, fields });
    });
    return requests;
}

function reachRehearsalCashier(t, sms) {
    const suffix = sms ? "?risk=sms" : "";
    const orderListHtml = readFixture("rehearsal-order-list").replace("__SCENARIO_QUERY__", suffix);
    const order = paymentPage(t, orderListHtml, local + "/mock-cashier/rehearsal/order-list" + suffix);
    assert.equal(order.poll(rehearsalOrder).stage, "order_list");
    const confirmUrl = order.prepare(order.poll(rehearsalOrder)).next.href;

    const confirmHtml = readFixture("rehearsal-pay-confirm").replace("__SCENARIO_QUERY__", suffix);
    const confirm = paymentPage(t, confirmHtml, confirmUrl);
    confirm.window.eval(sameWindow);
    runFixtureScript(confirm.window);
    const sent = recordFormSubmission(confirm.window);
    let page = confirm.poll(rehearsalOrder);
    assert.equal(page.stage, "railway_confirm");
    assert.equal(clickPaymentControl(confirm.window, page), true);
    page = confirm.poll(rehearsalOrder);
    assert.equal(page.stage, "railway_insurance");
    assert.equal(clickPaymentControl(confirm.window, page), true);
    assert.equal(clickPaymentControl(confirm.window, page), false);
    assert.equal(sent.length, 1);
    assert.equal(sent[0].target, "_self");
    assert.equal(sent[0].method, "post");
    assert.equal(sent[0].fields.toString(), "order=MOCK20261202");
    assert.equal(sent[0].action.pathname, "/mock-cashier/rehearsal/epay");
    assert.equal(sent[0].action.search, suffix);

    const gatewayHtml = readFixture("rehearsal-epay").replace("__SCENARIO_INPUT__",
        sms ? '<input type="hidden" name="risk" value="sms">' : "");
    const gateway = paymentPage(t, gatewayHtml, sent[0].action.href);
    const next = recordFormSubmission(gateway.window);
    page = gateway.poll(rehearsalOrder);
    assert.equal(page.stage, "railway_checkout");
    assert.equal(clickPaymentControl(gateway.window, page), true);
    assert.equal(next.length, 1);
    assert.equal(next[0].method, "get");
    next[0].action.search = next[0].fields.toString();
    const cashierHtml = readFixture("mock-cashier").replace("__CASHIER_CONTENT__", readFixture("rehearsal-cashier"));
    return paymentPage(t, cashierHtml, next[0].action.href);
}

test("full rehearsal preserves the same-window POST and pays only in the local fixture", t => {
    const cashier = reachRehearsalCashier(t, false);
    const navigations = runFixtureScript(cashier.window);
    const page = cashier.poll(rehearsalOrder);
    assert.equal(page.stage, "stage2_cashier");
    assert.equal(page.amount, 9);
    assert.equal(page.selected, "花呗");
    assert.equal(page.risk, null);
    assert.equal(clickPaymentControl(cashier.window, page, { action: "submit", password: "123456", method: "花呗" }), true);
    assert.equal(navigations.length, 1);
    assert.equal(navigations[0].href, local + "/mock-cashier/done");
    const doneHtml = readFixture("mock-cashier").replace("__CASHIER_CONTENT__", '<h2 data-pay-done>模拟支付成功</h2>');
    const done = paymentPage(t, doneHtml, navigations[0].href);
    assert.equal(done.poll(rehearsalOrder).stage, "paid_done");
});

test("SMS rehearsal follows the same POST and keeps the payment password blank after takeover", t => {
    const cashier = reachRehearsalCashier(t, true);
    const navigations = runFixtureScript(cashier.window);
    const page = cashier.poll(rehearsalOrder);
    assert.equal(page.risk, "sms");
    assert.equal(page.ready, false);
    cashier.window.__shuntrail_pay_kill();
    assert.equal(clickPaymentControl(cashier.window, page, { action: "submit", password: "123456", method: "花呗" }), false);
    assert.equal(cashier.window.document.getElementById("payPassword_rsainput").value, "");
    assert.deepEqual(navigations, []);
});
