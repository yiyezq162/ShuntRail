(() => {
  try {
    const localOrigin = 'http://127.0.0.1:__PROBE_PORT__';
    const url = new URL(location.href);
    const roots = ['12306.cn', 'alipay.com', 'alipayobjects.com'];
    const allowedRemote = url.origin === location.origin
      && url.protocol === 'https:' && !url.port && !url.username && !url.password
      && roots.some(root => url.hostname === root || url.hostname.endsWith('.' + root));
    if (location.origin !== localOrigin && !allowedRemote) return;

    __RISK_DETECTOR__
    let stopped = false;
    let risk = null;
    const visibleNodes = selector => [...document.querySelectorAll(selector)].filter(node =>
      !node.disabled && node.getAttribute("aria-disabled") !== "true"
        && node.getClientRects().length && getComputedStyle(node).visibility !== "hidden");
    const scan = () => {
      if (stopped || risk) return;
      const fixture = location.origin === localOrigin
        && ["sms", "captcha", "qr", "unknown"].find(kind =>
          visibleNodes(`[data-shuntrail-risk="${kind}"]`).length);
      const reason = fixture || detectPaymentRisk(visibleNodes);
      if (reason) risk = Object.freeze({ reason });
    };
    let observer;
    Object.defineProperties(window, {
      __shuntrail_risk: { get: () => risk },
      __shuntrail_read_risk: { value: () => {
        if (!stopped && !observer) {
          observer = new MutationObserver(scan);
          observer.observe(document, {
            subtree: true, childList: true, characterData: true, attributes: true,
            attributeFilter: ['data-shuntrail-risk', 'id', 'src', 'autocomplete', 'placeholder', 'aria-label', 'title', 'hidden', 'style', 'class'],
          });
        }
        scan();
        return risk;
      }},
      __shuntrail_kill: { value: () => {
        stopped = true;
        observer?.disconnect();
        risk = null;
      }},
    });
  } catch (_) {
    // A page-side failure leaves the Rust monitor without a risk snapshot.
  }
})();
