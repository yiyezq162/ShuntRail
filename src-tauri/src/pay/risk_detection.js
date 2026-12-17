// These selectors are shared by the pay controller and the Phase 0 risk probe.
function detectPaymentRisk(visibleNodes) {
    const selectors = {
        sms: '#smsCode,input[placeholder*="验证码"],input[autocomplete="one-time-code"],input[aria-label*="短信验证码"],input[placeholder*="短信校验码"]',
        captcha: '#nc_1_wrapper,.nc-container,iframe[title*="验证码"],iframe[src*="captcha" i]',
        qr: '#qr-challenge,#qrChallenge,[aria-label="扫码验证"],img[alt*="扫码"]',
    };
    for (const [kind, selector] of Object.entries(selectors)) {
        if (visibleNodes(selector).length) return kind;
    }
    const description = node => [
        node.innerText, node.getAttribute("aria-label"), node.title, node.placeholder,
    ].filter(Boolean).join(" ");
    const prompts = visibleNodes('h1,h2,h3,[role=alert],[role=dialog],[aria-modal=true],.alipay-dialog,.ui-dialog');
    const smsText = visibleNodes('label,p,button,a,span,.dialog-title,.ui-dialog-title,[aria-label],[title],input[placeholder]');
    const smsRequired = node => /信息校验|手机短信校验码|没有收到校验码|短信验证|短信校验|手机验证码/
        .test(description(node).replace(/无需\s*短信\s*(?:校验|验证)/g, ""));
    if (prompts.some(smsRequired) || smsText.some(smsRequired)) return "sms";
    if (prompts.some(node => /滑块验证|图形验证码|安全验证/.test(description(node)))) return "captcha";
    if (prompts.some(node => /扫码验证|扫码登录|扫码支付/.test(description(node)))) return "qr";
    return null;
}
