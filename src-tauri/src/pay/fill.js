(() => {
    "use strict";
    const request = __PAY_REQUEST__;
    if (window !== window.top || location.origin !== request.origin) return false;
    const account = __PAY_ACCOUNT__;
    const password = __PAY_PASSWORD__;
    const bridge = window.__shuntrail_pay_bridge;
    const controls = bridge?.prepare(request);
    if (!controls || !bridge.live()) return false;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
    function fill(node, value) {
        if (!node || !node.isConnected || !bridge.live()) return false;
        node.focus();
        node.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true }));
        if (!node.isConnected || !bridge.revalidate(request, controls)) return false;
        bridge.track(node);
        setter.call(node, value);
        node.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText" }));
        node.dispatchEvent(new Event("change", { bubbles: true }));
        node.dispatchEvent(new KeyboardEvent("keyup", { bubbles: true }));
        return node.isConnected && bridge.live();
    }
    if (account !== null && !fill(controls.account, account)) return false;
    if (password !== null) {
        if (!/^\d{6}$/.test(password)) return false;
        const fields = controls.passwords;
        if (fields?.length === 1) {
            if (!fill(fields[0], password)) return false;
        } else if (fields?.length === 6) {
            for (let index = 0; index < 6; index++) {
                if (!fill(fields[index], password[index])) return false;
            }
        } else {
            return false;
        }
    }
    if (!controls.next.isConnected || !bridge.revalidate(request, controls)) return false;
    controls.next.click();
    return true;
})()
