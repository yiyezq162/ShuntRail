(() => {
    "use strict";
    // Calibrate live Alipay DOM selectors here. Fixture markers are only used on loopback.
    const SELECTORS = {
        fixture: {
            risks: { sms: '[data-pay-risk="sms"]', captcha: '[data-pay-risk="captcha"]',
                qr: '[data-pay-risk="qr"]', unknown: '[data-pay-risk="unknown"]' },
            account: '[data-pay-account]',
            amount: '[data-pay-amount]',
            done: '[data-pay-done]',
        },
        done: 'h1,h2,[role=status]',
        forms: 'form',
        account: 'input[autocomplete=username],input[type=email],input[type=tel]',
        password: {
            single: 'input[type=password][maxlength="6"],input#payPassword_rsainput,input[name="payPassword_rsainput"],.sixDigitPassword input[type=password],#payPassword_container input[type=password]',
            cells: 'input[maxlength="1"]:is([type=password],[type=text],[type=tel],:not([type]))',
            groups: '[data-pay-password-group],fieldset,[role=group],.sixDigitPassword,.six-digit-password,#payPassword_container,[aria-labelledby],[aria-label]',
            item: '.ui-form-item,.fm-item,.pay-password,#payPassword_container,.sixDigitPassword,[data-pay-password-group],fieldset',
            captions: 'legend,label,span,p,h2,h3',
        },
        buttons: 'button,input[type=submit],input[type=button],a.ui-button,a[role=button]',
        amount: '[aria-label="付款金额"],[aria-label="支付金额"],.pay-amount,.amount-font,.order-real-amount,.payAmount-area strong,.ft-bar strong,#J_orderAmount,.amount-font-R16,.money',
        methods: 'input[type=radio]',
        methodRow: 'li,.channel-row,.row-basic,.ui-fm-item,tr',
    };
    __RISK_DETECTOR__
    const PAYMENT_PASSWORD_TEXT = /支付宝支付密码|支付密码|6位数字支付密码/;
    const CONFIRM_TEXT = /^(确认付款|确认支付|立即付款)$/;

    const mockOrigin = "http://127.0.0.1:__PROBE_PORT__";
    const mock = location.origin === mockOrigin;
    const fixtureCashier = mock && !(location.pathname === "/mock-cashier/stage2"
        && new URLSearchParams(location.search).get("rehearsal") === "1");
    const secure = location.protocol === "https:" && location.port === "";
    const isHost = (root) => location.hostname === root || location.hostname.endsWith("." + root);
    const alipay = secure && isHost("alipay.com");
    if (window !== window.top || !(mock || secure && ["12306.cn", "alipay.com", "alipayobjects.com"].some(isHost))) return;

    let killed = false;
    let observer;
    let generation;
    let orderNo;
    let snapshot = null;
    let documentId = crypto.randomUUID();
    let documentLocation = location.href;
    const invoked = new Set();
    const filled = [];
    const visible = (node) => {
        if (!node || !node.isConnected || node.disabled || node.getAttribute("aria-disabled") === "true") {
            return false;
        }
        if (node.getClientRects().length === 0) return false;
        for (let current = node; current && current.nodeType === 1; current = current.parentElement) {
            if (current.hidden || current.getAttribute("aria-hidden") === "true") return false;
            const style = getComputedStyle(current);
            if (style.display === "none" || style.visibility === "hidden") return false;
        }
        return true;
    };
    const label = (node) => (node.getAttribute("aria-label") || node.value || node.innerText || "").trim();
    const visibleNodes = (selector, root = document) => [...root.querySelectorAll(selector)].filter(visible);
    const unique = (nodes) => nodes.length === 1 ? nodes[0] : null;
    const methods = ["余额宝", "余额", "花呗", "储蓄卡", "信用卡"];
    __RAIL_PAGE_ADAPTER__

    const description = (node) => [
        node.getAttribute("aria-label"), node.getAttribute("placeholder"), node.getAttribute("title"),
        ...[...(node.labels || [])].map(item => item.innerText),
        ...(node.getAttribute("aria-labelledby") || "").split(/\s+/)
            .filter(Boolean).map(id => {
                const reference = document.getElementById(id);
                return visible(reference) ? reference.innerText : "";
            }),
        node.innerText,
    ].filter(Boolean).join(" ");

    function passwordFields(form) {
        const captionMatches = node => PAYMENT_PASSWORD_TEXT.test(description(node));
        const itemMatches = node => {
            const item = node.parentElement?.closest(SELECTORS.password.item);
            if (!item || !form.contains(item)) return false;
            const outer = item.parentElement?.closest(".ui-form-item,.fm-item,.pay-password");
            return captionMatches(item) || (outer && form.contains(outer) && captionMatches(outer));
        };
        const fields = [];
        for (const node of visibleNodes(SELECTORS.password.single, form)) {
            // Individual cells are considered together, even inside the desktop widget.
            if (!node.readOnly && !node.matches(SELECTORS.password.cells)
                && (fixtureCashier && node.hasAttribute("data-pay-password") || captionMatches(node) || itemMatches(node))) {
                fields.push([node]);
            }
        }
        for (const group of visibleNodes(SELECTORS.password.groups, form)) {
            const cells = visibleNodes(SELECTORS.password.cells, group).filter(node => !node.readOnly);
            const caption = visibleNodes(SELECTORS.password.captions, group).map(description).join(" ");
            if (cells.length === 6 && (PAYMENT_PASSWORD_TEXT.test(description(group) + " " + caption) || itemMatches(group))
                && !fields.some(existing => existing.length === cells.length && existing.every((node, index) => node === cells[index]))) {
                fields.push(cells);
            }
        }
        return unique(fields);
    }

    function agreedAmount(nodes) {
        const amounts = new Set();
        for (const node of nodes) {
            const text = node.textContent.trim();
            if (!text) continue;
            const match = /^(?:(?:支付|实付|应付)\s*)?(?:(?:¥|￥|RMB|CNY)\s*)?(\d{1,3}(?:,\d{3})+|\d+)(?:\.(\d{1,2}))?(?:\s*元)?$/i.exec(text);
            if (!match) return null;
            const fen = Number(match[1].replaceAll(",", "")) * 100 + Number((match[2] || "").padEnd(2, "0"));
            if (!Number.isSafeInteger(fen)) return null;
            amounts.add(fen);
        }
        return amounts.size === 1 ? [...amounts][0] / 100 : null;
    }

    const ORDER_CONTAINER_SELECTOR = '[data-order-no],[data-sequence],section,article,header,.order-area,.order-detail,.order-summary,.order-info,.order-box,tr,li';
    const ORDER_TOKEN_RE = /\b[A-Za-z]{1,4}\d{6,}\b/g;

    function containerMatchesOrder(container, targetOrder) {
        if (!container || !targetOrder) return false;
        const explicitOrder = (container.getAttribute("data-order-no") || container.getAttribute("data-sequence") || "").trim();
        if (explicitOrder) return explicitOrder === targetOrder;
        const text = (container.innerText || container.textContent || "").trim();
        if (!text) return false;
        const tokens = [...new Set(text.match(ORDER_TOKEN_RE) || [])];
        return tokens.length === 1 && tokens[0] === targetOrder;
    }

    function resolveCashierAmountNodes(form) {
        if (fixtureCashier) {
            return visibleNodes(SELECTORS.fixture.amount, form);
        }
        // Priority 1: strictly scope amount scanning to the target payment form.
        const formAmountNodes = visibleNodes(SELECTORS.amount, form);
        if (formAmountNodes.length > 0) {
            return formAmountNodes;
        }
        // Priority 2: only when target form has no visible amount node, allow an explicitly
        // order-associated region outside any form, never merging unrelated page amounts.
        const targetOrder = typeof orderNo === "string" ? orderNo.trim() : "";
        if (!targetOrder) return [];
        const associated = [];
        for (const node of visibleNodes(SELECTORS.amount)) {
            if (node.closest("form")) continue;
            const container = node.closest(ORDER_CONTAINER_SELECTOR);
            if (!container || container.querySelector("form")) continue;
            if (containerMatchesOrder(container, targetOrder)) {
                associated.push(node);
            }
        }
        return associated;
    }

    function radioMethod(node) {
        const text = [...(node.labels || [])].map(label).join(" ").trim();
        if (methods.includes(text)) return text;
        const methodLabel = node.closest("label");
        const row = node.closest(SELECTORS.methodRow) || methodLabel;
        const rowText = row ? description(row) : text;
        const names = methods.filter(name =>
            (name === "余额" ? rowText.replaceAll("余额宝", "") : rowText).includes(name));
        return unique(names);
    }

    function inspect() {
        const challenge = detectPaymentRisk(visibleNodes);
        if (challenge) return { risk: challenge };
        if (mock) {
            for (const [risk, selector] of Object.entries(SELECTORS.fixture.risks)) {
                if (visibleNodes(selector).length) return { risk };
            }
        }
        if (!alipay) {
            const railwayPage = railway(orderNo);
            if (railwayPage) return railwayPage;
            if (!mock) return {};
        }
        if (mock && !location.pathname.startsWith("/mock-cashier/")) return { risk: "unknown" };

        if (mock && visibleNodes(SELECTORS.fixture.done).length
            || alipay && visibleNodes(SELECTORS.done).some(node => label(node) === "支付成功")) {
            return { stage: "paid_done" };
        }
        const forms = visibleNodes(SELECTORS.forms);
        const candidates = [];
        for (const form of forms) {
            if (!fixtureCashier) {
                const destination = new URL(form.action, location.href);
                if (mock && destination.origin !== mockOrigin) continue;
                if (!mock && (destination.protocol !== "https:" || destination.port
                    || destination.username || destination.password
                    || !(destination.hostname === "alipay.com" || destination.hostname.endsWith(".alipay.com")))) continue;
            }
            const passwords = passwordFields(form);
            if (!passwords) continue;
            const buttons = visibleNodes(SELECTORS.buttons, form);
            const accountSelector = fixtureCashier ? SELECTORS.fixture.account : SELECTORS.account;
            const account = unique(visibleNodes(accountSelector, form).filter(node => !node.readOnly));
            const next = unique(buttons.filter(button => /^(下一步|下一步，去付款)$/.test(label(button))));
            if (account && next) {
                candidates.push({ stage: "stage1_account", form, account, passwords, next });
                continue;
            }
            const amountNodes = resolveCashierAmountNodes(form);
            const options = visibleNodes(SELECTORS.methods, form).flatMap(node => {
                const method = radioMethod(node);
                return method ? [[method, node]] : [];
            });
            const confirm = unique(buttons.filter(button => CONFIRM_TEXT.test(label(button))));
            if (confirm && (fixtureCashier ? amountNodes.length === 1 : amountNodes.length > 0)) {
                const amount = agreedAmount(amountNodes);
                candidates.push({ stage: "stage2_cashier", form, passwords, next: confirm, amount, options });
            }
        }
        return unique(candidates) || {};
    }

    function refresh() {
        if (killed) return;
        if (location.href !== documentLocation) {
            documentLocation = location.href;
            documentId = crypto.randomUUID();
        }
        const p = inspect();
        snapshot = Object.freeze({
            document_id: documentId,
            origin: location.origin,
            pathname: location.pathname,
            stage: p.stage ?? null,
            risk: p.risk ?? null,
            ready: Boolean(p.next),
            amount: p.amount ?? null,
            methods: Object.freeze((p.options || []).map(([method]) => method)),
            selected: (p.options || []).find(([, node]) => node.checked)?.[0] ?? null,
        });
    }

    function poll(ticket, order) {
        if (killed || generation !== undefined && generation !== ticket) return null;
        if (generation === undefined) {
            generation = ticket;
            orderNo = order;
            observer = new MutationObserver(refresh);
            observer.observe(document, { childList: true, subtree: true, attributes: true, characterData: true });
        }
        refresh();
        return snapshot;
    }

    function authorize(request) {
        if (killed || generation !== request.generation || documentId !== request.document_id
            || location.href !== documentLocation
            || location.origin !== request.origin || location.pathname !== request.pathname) return null;
        const p = inspect();
        if (p.risk || p.stage !== request.stage || !p.next) return null;
        if (p.stage === "stage2_cashier") {
            if (p.amount === null || p.amount !== request.amount) return null;
            const method = unique(p.options.filter(([name]) => name === request.method));
            if (!method) return null;
            if (request.action === "select") return { next: method[1] };
            if (!method[1].checked) return null;
        }
        return p;
    }

    function prepare(request) {
        const key = request.stage + ":" + request.action;
        if (invoked.has(key)) return null;
        const controls = authorize(request);
        if (controls) invoked.add(key);
        return controls;
    }

    function revalidate(request, controls) {
        const page = authorize(request);
        return page !== null && page.next === controls.next
            && page.account === controls.account
            && (page.passwords ?? []).length === (controls.passwords ?? []).length
            && (page.passwords ?? []).every((node, index) => node === controls.passwords[index]);
    }

    function kill() {
        killed = true;
        observer?.disconnect();
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
        for (const reference of filled.splice(0)) {
            const node = reference.deref();
            if (node?.isConnected) setter.call(node, "");
        }
        snapshot = null;
    }

    Object.defineProperties(window, {
        __shuntrail_pay_state: { get: () => snapshot },
        __shuntrail_pay_kill: { value: kill },
        __shuntrail_pay_bridge: { value: Object.freeze({ poll, prepare, revalidate, track: node => filled.push(new WeakRef(node)), live: () => !killed }) },
    });
})();
