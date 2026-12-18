// Public 12306 web UI only. Click the page's own controls, without calling payment endpoints.
const railway = (order) => {
    const path = location.pathname;
    const railwayHost = location.origin === "https://kyfw.12306.cn";
    const gateway = location.origin === "https://epay.12306.cn"
        || (mock && path === "/mock-cashier/rehearsal/epay");
    const orderList = (railwayHost && path === "/otn/view/train_order.html")
        || (mock && path === "/mock-cashier/rehearsal/order-list");
    const payConfirm = (railwayHost && path.startsWith("/otn/payOrder/"))
        || (mock && path === "/mock-cashier/rehearsal/pay-confirm");
    if (!orderList && !payConfirm && !gateway) return null;
    const usable = node => visible(node)
        && !node.classList.contains("btn-disabled") && !node.classList.contains("disabled");
    if (orderList) {
        const payLabel = /^(网上支付|去支付)$/;
        const buttons = [...document.querySelectorAll("a[data-sequence][data-payflag]")]
            .filter(button => usable(button) && button.dataset.sequence === order
                && button.dataset.payflag.toLowerCase() === "n"
                && /^(网上支付|去支付)/.test(label(button)));
        if (buttons.length) return { stage: "order_list", next: unique(buttons) };

        if (typeof order === "string" && /^[A-Za-z0-9-]{3,64}$/.test(order)) {
            const exactOrder = new RegExp("(?:^|[^A-Za-z0-9-])" + order + "(?![A-Za-z0-9-])");
            const groups = visibleNodes(".order-item,.order-panel,tbody,tr,.order-info-box,section,div")
                .flatMap(node => {
                    const text = node.innerText || node.textContent || "";
                    if (text.length > 4096 || !exactOrder.test(text)
                        || (text.match(/\b[A-Z]{1,3}\d{6,}\b/gi) || []).some(id => id !== order)
                        || [...node.querySelectorAll("[data-sequence]")].some(item => item.dataset.sequence !== order)) return [];
                    const controls = visibleNodes("a,button,input[type=button],input[type=submit]", node)
                        .filter(button => usable(button) && payLabel.test(label(button))
                            && (!button.hasAttribute("data-payflag") || button.dataset.payflag.toLowerCase() === "n"));
                    return controls.length ? [{ node, controls }] : [];
                });
            const narrowest = groups.filter(group =>
                !groups.some(other => other !== group && group.node.contains(other.node)));
            if (narrowest.length) {
                return { stage: "order_list", next: unique([...new Set(narrowest.flatMap(group => group.controls))]) };
            }
        }
        const orderNavigation = '[role=tablist],.order-nav,.order-tabs,.order-tab,.order-menu,#orderTabs';
        const activeTab = '[aria-selected=true],[aria-current=page],[aria-current=true],.active,.current,.selected,.on';
        const tabs = visibleNodes('[role=tab],a,button').filter(tab => usable(tab)
            && label(tab) === "未完成订单"
            && tab.closest(orderNavigation)
            && !tab.matches(activeTab)
            && !tab.closest("li")?.matches(activeTab));
        if (tabs.length === 1) return { stage: "order_list_tab", next: tabs[0] };
        return { stage: "order_list", next: null };
    }
    const modals = '[role=dialog],[aria-modal=true],dialog,.modal,.dialog,.ui-dialog,.layui-layer,.dhtmlx_window_active,.pop-box';
    if (payConfirm) {
        // Re-read explicit order evidence on every inspection, including prepare.
        // Bare transaction IDs can belong to the payment provider.
        const text = document.body?.innerText || "";
        const labels = text.matchAll(/订单(?:号码?|编号)\s*[:：]?\s*([A-Za-z0-9-]+)/g);
        if ([...labels].some(([, id]) => id !== order)
            || [...document.querySelectorAll("[data-sequence]")].some(node => node.dataset.sequence !== order)) {
            return { stage: "railway_confirm", next: null };
        }
        const dialogs = visibleNodes(modals).filter(node => {
            const text = node.innerText || node.textContent || "";
            return /乘意险|铁路保险|意外险|添加保障|是否购买.*保险|购买.*保障/.test(text)
                && !/支付完成前|支付验证窗口|支付遇到问题/.test(text);
        });
        if (dialogs.length) {
            const dialog = unique(dialogs.filter(node =>
                !dialogs.some(other => other !== node && node.contains(other))));
            const decline = /^(暂不购买|不购买|不用了|暂不投保|放弃保障|跳过|取消|不购买，直接支付|不购买直接支付|直接支付|继续支付)$/;
            const buttons = dialog ? visibleNodes("a,button,input[type=button],input[type=submit],[role=button]", dialog)
                .filter(button => usable(button)
                    && decline.test((button.matches("input") ? button.value : button.innerText || button.textContent || "").trim())
                    && (!button.getAttribute("aria-label") || decline.test(label(button)))) : [];
            return { stage: "railway_insurance", next: unique(buttons) };
        }
    }

    const controls = 'a,button,input[type=submit],input[type=button],input[type=radio],label,[role=button],[role=radio],[onclick],[tabindex="0"]';
    const brands = visibleNodes('img[alt*="支付宝"],img[title*="支付宝"],img[src*="alipay" i],img[src*="zfb" i]');
    const channels = [...new Set([
        ...visibleNodes(controls).filter(node =>
            /^(支付宝|支付宝支付)$/.test(label(node)) || /支付宝/.test(node.title)
                || node.matches('input[value*="ALIPAY" i]')),
        ...brands.map(node => node.closest(controls)).filter(Boolean),
    ].map(node => usable(node.control) ? node.control : node)
        .filter(usable))];
    // Keep an innermost control when both a container and its button match the same brand.
    const buttons = channels.filter(node => !channels.some(other => other !== node && node.contains(other)));
    if (gateway || buttons.length) return { stage: "railway_checkout", next: unique(buttons) };

    const payment = visibleNodes(controls).filter(node => usable(node)
        && label(node) === "网上支付"
        && !node.closest(modals));
    return { stage: "railway_confirm", next: unique(payment) };
};
