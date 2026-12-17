use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewWindow};
use url::Url;

use crate::platform::{
    cookie::{eval_json, is_domain_match},
    focus::{bring_window_to_front_takeover, play_takeover_alert_sound},
};

pub fn is_allowed_pay_url(url: &Url, local_probe_port: u16) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    if !url.username().is_empty() || url.password().is_some() {
        return false;
    }

    match url.scheme() {
        "http" => host == "127.0.0.1" && url.port_or_known_default() == Some(local_probe_port),
        "https" if url.port().is_none() => ["12306.cn", "alipay.com", "alipayobjects.com"]
            .iter()
            .any(|root| is_domain_match(host, root)),
        _ => false,
    }
}

pub fn initialization_script(local_probe_port: u16) -> String {
    include_str!("risk_observer.js")
        .replace("__PROBE_PORT__", &local_probe_port.to_string())
        .replace("__RISK_DETECTOR__", include_str!("risk_detection.js"))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PayMonitorStatus {
    Idle,
    Monitoring,
    TakenOver { reason: String },
}

#[derive(Serialize)]
pub struct PayMonitorSnapshot {
    generation: u64,
    #[serde(flatten)]
    status: PayMonitorStatus,
}

pub struct PayMonitorState {
    generation: u64,
    status: PayMonitorStatus,
    stop: Arc<AtomicBool>,
}

impl Default for PayMonitorState {
    fn default() -> Self {
        Self {
            generation: 0,
            status: PayMonitorStatus::Idle,
            stop: Arc::new(AtomicBool::new(true)),
        }
    }
}

impl PayMonitorState {
    pub fn snapshot(&self) -> PayMonitorSnapshot {
        PayMonitorSnapshot {
            generation: self.generation,
            status: self.status.clone(),
        }
    }

    pub fn start(&mut self) -> Option<(u64, Arc<AtomicBool>)> {
        if self.status != PayMonitorStatus::Idle {
            return None;
        }
        self.generation += 1;
        self.stop = Arc::new(AtomicBool::new(false));
        self.status = PayMonitorStatus::Monitoring;
        Some((self.generation, self.stop.clone()))
    }

    pub fn stop(&mut self) {
        if self.status == PayMonitorStatus::Monitoring {
            self.stop.store(true, Ordering::Release);
            self.generation += 1;
            self.status = PayMonitorStatus::Idle;
        }
    }

    fn take_over(&mut self, generation: u64, reason: RiskReason) -> bool {
        if self.status != PayMonitorStatus::Monitoring || self.generation != generation {
            return false;
        }

        self.stop.store(true, Ordering::Release);
        self.generation += 1;
        self.status = PayMonitorStatus::TakenOver {
            reason: reason.label().to_owned(),
        };
        true
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RiskReason {
    Sms,
    Captcha,
    Qr,
    Unknown,
}

impl RiskReason {
    fn label(self) -> &'static str {
        match self {
            Self::Sms => "SMS verification",
            Self::Captcha => "Captcha or slider",
            Self::Qr => "QR verification challenge",
            Self::Unknown => "Unrecognized cashier step",
        }
    }
}

#[derive(Deserialize)]
struct RiskSnapshot {
    reason: RiskReason,
}

pub async fn poll_for_takeover(
    app: AppHandle,
    pay: WebviewWindow,
    state: Arc<Mutex<PayMonitorState>>,
    windows: Arc<tokio::sync::Mutex<()>>,
    generation: u64,
    stop: Arc<AtomicBool>,
) {
    while !stop.load(Ordering::Acquire) {
        if app.get_webview_window("pay").is_none() {
            let mut monitor = state.lock().expect("pay monitor lock");
            if monitor.generation == generation {
                monitor.stop();
            }
            return;
        }

        let risk = {
            let _windows = windows.lock().await;
            if stop.load(Ordering::Acquire) {
                return;
            }
            eval_json::<Option<RiskSnapshot>>(
                pay.clone(),
                "window.__shuntrail_read_risk?.() ?? null",
            )
            .await
            .ok()
            .flatten()
        };

        if let Some(risk) = risk {
            let _windows = windows.lock().await;
            let accepted = state
                .lock()
                .expect("pay monitor lock")
                .take_over(generation, risk.reason);
            if accepted {
                let kill_queued = pay.eval("window.__shuntrail_kill?.()").is_ok();
                let focus_requested = bring_window_to_front_takeover(&app, &pay);
                play_takeover_alert_sound();
                tracing::info!(
                    generation,
                    reason = risk.reason.label(),
                    kill_queued,
                    focus_requested,
                    "Pay monitoring handed control to the user"
                );
            }
            return;
        }

        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pay_navigation_limits_schemes_hosts_and_ports() {
        for url in [
            "http://127.0.0.1:18421/risk-demo",
            core_12306::ORDERS_PAGE,
            "https://12306.cn/",
            "https://alipay.com/",
            "https://cashier.alipay.com/",
            "https://a.b.alipayobjects.com/",
        ] {
            assert!(
                is_allowed_pay_url(&Url::parse(url).unwrap(), 18421),
                "{url}"
            );
        }
        for url in [
            "http://127.0.0.1:18422/",
            "http://localhost:18421/",
            "https://127.0.0.1:18421/",
            "http://kyfw.12306.cn/",
            "https://kyfw.12306.cn:8443/",
            "https://evil12306.cn/",
            "https://alipay.com.evil.test/",
            "https://alipayobjects.com.evil.test/",
            "https://kyfw.12306.cn@evil.test/",
            "https://user@kyfw.12306.cn/",
            "file:///tmp/cashier",
            "javascript:alert(1)",
        ] {
            assert!(
                !is_allowed_pay_url(&Url::parse(url).unwrap(), 18421),
                "{url}"
            );
        }
    }

    #[test]
    fn stale_generations_cannot_take_over_and_takeover_is_terminal() {
        let mut state = PayMonitorState::default();
        let (first, first_stop) = state.start().unwrap();
        assert!(state.start().is_none());
        state.stop();
        let (second, second_stop) = state.start().unwrap();
        assert!(second > first);
        assert!(first_stop.load(Ordering::Acquire));
        assert!(!state.take_over(first, RiskReason::Sms));
        assert_eq!(state.status, PayMonitorStatus::Monitoring);

        assert!(state.take_over(second, RiskReason::Captcha));
        assert!(second_stop.load(Ordering::Acquire));
        assert!(state.generation > second);
        assert!(!state.take_over(second, RiskReason::Sms));
        assert!(!state.take_over(state.generation, RiskReason::Qr));
        state.stop();
        assert!(state.start().is_none());
        assert_eq!(
            state.status,
            PayMonitorStatus::TakenOver {
                reason: "Captcha or slider".to_owned()
            }
        );
    }
}
