(() => {
    "use strict";
    const local = "http://127.0.0.1:__PROBE_PORT__";
    const roots = ["12306.cn", "alipay.com", "alipayobjects.com"];
    function allowed(raw) {
        try {
            const url = new URL(raw, document.baseURI);
            if (url.username || url.password) return null;
            if (url.origin === local) return url;
            if (url.protocol === "https:" && !url.port
                && roots.some(root => url.hostname === root || url.hostname.endsWith("." + root))) {
                return url;
            }
        } catch {}
        return null;
    }
    if (window !== window.top || !allowed(location.href)) return;

    function retarget(form, submitter) {
        if (!(form instanceof HTMLFormElement)) return;
        const overridesTarget = submitter?.hasAttribute("formtarget");
        const target = (overridesTarget ? submitter.formTarget : form.target)
            || document.querySelector("base[target]")?.target;
        const action = submitter?.hasAttribute("formaction") ? submitter.formAction : form.action;
        if (target && target.toLowerCase() !== "_self" && allowed(action)) {
            if (overridesTarget) submitter.formTarget = "_self";
            else form.target = "_self";
        }
    }
    document.addEventListener("submit", event => retarget(event.target, event.submitter), true);
    const submit = HTMLFormElement.prototype.submit;
    HTMLFormElement.prototype.submit = function () {
        retarget(this, null);
        return submit.apply(this, arguments);
    };
    document.addEventListener("click", event => {
        const link = event.target.closest?.("a[target][href]");
        if (link?.target.toLowerCase() === "_blank" && allowed(link.href)) link.target = "_self";
    }, true);
    const open = window.open;
    window.open = function (raw) {
        const destination = raw != null && String(raw).trim() && allowed(raw);
        if (destination) {
            location.assign(destination.href);
            return window;
        }
        return open.apply(this, arguments);
    };
})();
