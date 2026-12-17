use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};

use core_engine::Storage;
use core_model::{LogLevel, PayWarmupStatus, unix_time_ms};
use tauri::{AppHandle, Manager, WebviewWindow, WindowEvent};
use url::Url;

use crate::{
    commands::AppState,
    platform::cookie::{is_domain_match, read_cookies},
    probe::ProbeState,
};

const STATUS_KEY: &str = "pay_warmup_status";
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct PayWarmup(Mutex<Option<Arc<Watch>>>);

#[derive(Default)]
struct Watch {
    closing: AtomicBool,
    saved: AtomicBool,
}

impl PayWarmup {
    fn current(&self) -> Option<Arc<Watch>> {
        self.0.lock().expect("pay warmup lock").clone()
    }

    fn is_current(&self, watch: &Arc<Watch>) -> bool {
        self.current()
            .is_some_and(|current| Arc::ptr_eq(&current, watch))
    }

    pub(crate) fn is_open(&self) -> bool {
        self.current().is_some()
    }

    pub(crate) fn clear(&self) {
        *self.0.lock().expect("pay warmup lock") = None;
    }

    pub(crate) fn start(&self, app: AppHandle, window: WebviewWindow) {
        let watch = Arc::new(Watch::default());
        *self.0.lock().expect("pay warmup lock") = Some(watch.clone());
        tauri::async_runtime::spawn(async move {
            let probe = app.state::<ProbeState>();
            loop {
                if !probe.warmup.is_current(&watch) || watch.closing.load(Ordering::Acquire) {
                    return;
                }
                if login_observed(&window).await {
                    let _windows = probe.windows.lock().await;
                    if probe.warmup.is_current(&watch) && !watch.closing.load(Ordering::Acquire) {
                        record_completion(&app, &watch).await;
                    }
                    return;
                }
                tokio::time::sleep(Duration::from_millis(1200)).await;
            }
        });
    }
}

pub(crate) fn on_window_event(app: &AppHandle, event: &WindowEvent) {
    let probe = app.state::<ProbeState>();
    match event {
        WindowEvent::Destroyed => probe.warmup.clear(),
        WindowEvent::CloseRequested { api, .. } => {
            if let Some(watch) = probe.warmup.current()
                && !watch.saved.load(Ordering::Acquire)
                && let Some(window) = app.get_webview_window("pay")
            {
                api.prevent_close();
                if !watch.closing.swap(true, Ordering::AcqRel) {
                    tauri::async_runtime::spawn(capture_and_close(app.clone(), window, watch));
                }
            }
        }
        _ => {}
    }
}

async fn capture_and_close(app: AppHandle, window: WebviewWindow, watch: Arc<Watch>) {
    let probe = app.state::<ProbeState>();
    let _windows = probe.windows.lock().await;
    if !probe.warmup.is_current(&watch) {
        return;
    }
    // Read the WebView before destroying it, while its cookie store is still available.
    if login_observed(&window).await {
        record_completion(&app, &watch).await;
    }
    if window.destroy().is_err() {
        watch.closing.store(false, Ordering::Release);
    }
}

async fn login_observed(window: &WebviewWindow) -> bool {
    let Ok(url) = window.url() else { return false };
    if !is_alipay_portal(&url) {
        return false;
    }
    let Ok(Ok(cookies)) = tokio::time::timeout(CAPTURE_TIMEOUT, read_cookies(window.clone())).await
    else {
        return false;
    };
    window.url().is_ok_and(|current| {
        current.origin() == url.origin() && authenticated_portal(&current, &cookies)
    })
}

fn is_alipay_portal(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some("my.alipay.com" | "mrchportalweb.alipay.com")
        )
        && (url.path() == "/portal" || url.path().starts_with("/portal/"))
}

fn authenticated_portal(url: &Url, cookies: &[cookie::Cookie<'_>]) -> bool {
    is_alipay_portal(url) && has_session_cookie(cookies)
}

fn has_session_cookie(cookies: &[cookie::Cookie<'_>]) -> bool {
    cookies.iter().any(|cookie| {
        cookie
            .domain()
            .is_some_and(|domain| is_domain_match(domain, "alipay.com"))
            && ["LOGIN_USER_ID", "ctu"]
                .iter()
                .any(|name| cookie.name().eq_ignore_ascii_case(name))
            && !cookie.value().is_empty()
    })
}

async fn record_completion(app: &AppHandle, watch: &Watch) {
    let state = app.state::<AppState>();
    if state
        .database(|db| {
            let now = unix_time_ms(SystemTime::now());
            db.set_kv(
                STATUS_KEY,
                &serde_json::json!({"completed": true, "updated_at_ms": now}),
                now,
            )
        })
        .await
        .is_ok()
    {
        watch.saved.store(true, Ordering::Release);
    } else {
        state.record_pay_log(LogLevel::Warn, "未能保存支付宝设备预热状态");
    }
}

pub(crate) fn stored_status(db: &Storage) -> core_engine::Result<PayWarmupStatus> {
    match db.get_kv(STATUS_KEY)? {
        Some(value) => Ok(serde_json::from_value(value)?),
        None => Ok(PayWarmupStatus::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_markers_require_alipay_cookie_domain() {
        let cookie = |name, domain| {
            cookie::Cookie::build((name, "fixture"))
                .domain(domain)
                .build()
        };
        assert!(has_session_cookie(&[cookie(
            "LOGIN_USER_ID",
            ".alipay.com"
        )]));
        assert!(has_session_cookie(&[cookie("ctu", "auth.alipay.com")]));
        assert!(!has_session_cookie(&[cookie(
            "LOGIN_USER_ID",
            "evilalipay.com"
        )]));
        assert!(!has_session_cookie(&[cookie("other", "auth.alipay.com")]));
    }

    #[test]
    fn portal_entry_requires_authentication_before_completing_warmup() {
        let portal = Url::parse("https://my.alipay.com/portal/i.htm").unwrap();
        let login = Url::parse("https://auth.alipay.com/login/index.htm").unwrap();
        let cookie = |name| {
            cookie::Cookie::build((name, "fixture"))
                .domain(".alipay.com")
                .build()
        };
        assert!(!authenticated_portal(&portal, &[]));
        assert!(!authenticated_portal(
            &portal,
            &[cookie("ALIPAYJSESSIONID"), cookie("spanner")]
        ));
        assert!(!authenticated_portal(&login, &[cookie("LOGIN_USER_ID")]));
        assert!(authenticated_portal(&portal, &[cookie("LOGIN_USER_ID")]));
    }
    #[test]
    fn warmup_status_restores_only_persistent_fields() {
        let db = Storage::open(":memory:").unwrap();
        assert!(!stored_status(&db).unwrap().completed);
        db.set_kv(
            STATUS_KEY,
            &serde_json::json!({"completed": true, "updated_at_ms": 42}),
            42,
        )
        .unwrap();
        let status = stored_status(&db).unwrap();
        assert!(status.completed && !status.window_open);
        assert_eq!(status.updated_at_ms, Some(42));
    }
}
