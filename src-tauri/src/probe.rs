use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use core_12306::{LOGIN_PAGE, ORDERS_PAGE};
use serde::Serialize;
use tauri::{
    AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
    webview::NewWindowResponse,
};
use tokio::sync::Mutex as AsyncMutex;
use url::Url;

use crate::{
    ProbeError, Result,
    commands::{self, AppState},
    local_probe_server::PREFERRED_PORT,
    pay::{
        controller::{self, PayController},
        probe::{self as pay_probe, PayMonitorSnapshot, PayMonitorState},
        warmup::{self, PayWarmup},
    },
    platform::{
        OsProfileSupport, ProfileKind, RedactedCookieSummary, SHARED_USER_AGENT, SecretStore,
        cookie::{
            CookieHandoffReport, build_reqwest_client_from_cookies, filter_cookies_for_roots,
            handoff_cookies, is_domain_match, read_cookies, read_real_user_agent, redact_cookies,
        },
        profile::{apply_persistent_profile, check_os_profile_support},
        secret::{KeychainReport, KeyringSecretStore, run_keychain_roundtrip_probe},
    },
};

pub struct ProbeState {
    pub(crate) port: u16,
    pub(crate) payment: Arc<PayController>,
    pub(crate) warmup: PayWarmup,
    pub(crate) windows: Arc<AsyncMutex<()>>,
    monitor: Arc<Mutex<PayMonitorState>>,
    login_watch: Mutex<Option<Arc<LoginWatch>>>,
}

impl ProbeState {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            payment: Arc::new(PayController::default()),
            warmup: PayWarmup::default(),
            windows: Arc::new(AsyncMutex::new(())),
            monitor: Arc::new(Mutex::new(PayMonitorState::default())),
            login_watch: Mutex::new(None),
        }
    }

    pub(crate) fn local_url(&self, path: &str) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}{path}", self.port)).expect("valid loopback URL")
    }

    pub(crate) fn monitor(&self) -> std::sync::MutexGuard<'_, PayMonitorState> {
        self.monitor.lock().expect("pay monitor lock")
    }
}

#[derive(Default)]
pub(crate) struct LoginWatch {
    closing: AtomicBool,
    allow_close: AtomicBool,
    closed: AtomicBool,
    pub(crate) confirmed: AtomicBool,
}

impl ProbeState {
    pub(crate) fn login_watch(&self) -> Option<Arc<LoginWatch>> {
        self.login_watch.lock().expect("login watcher lock").clone()
    }

    pub(crate) fn is_current_login_watch(&self, watch: &Arc<LoginWatch>) -> bool {
        self.login_watch()
            .is_some_and(|current| Arc::ptr_eq(&current, watch))
    }

    pub(crate) fn commit_current_login(
        &self,
        watch: Option<&Arc<LoginWatch>>,
        commit: impl FnOnce(),
    ) -> bool {
        let current = self.login_watch.lock().expect("login watcher lock");
        let matches = match (&*current, watch) {
            (Some(current), Some(watch)) => Arc::ptr_eq(current, watch),
            (None, None) => true,
            _ => false,
        };
        if matches {
            commit();
        }
        matches
    }

    pub(crate) fn clear_login_watch(&self) {
        *self.login_watch.lock().expect("login watcher lock") = None;
    }
}

#[derive(Serialize, specta::Type)]
pub struct EnvDiagnostics {
    profile_support: OsProfileSupport,
    webview_version: Option<String>,
    loopback_origin: String,
    stable_loopback_origin: bool,
    preferred_port: u16,
    shared_user_agent: &'static str,
    secret_backend: &'static str,
}

#[tauri::command]
#[specta::specta]
pub async fn get_env_diagnostics(state: State<'_, ProbeState>) -> Result<EnvDiagnostics> {
    let port = state.port;
    tokio::task::spawn_blocking(move || EnvDiagnostics {
        profile_support: check_os_profile_support(),
        webview_version: tauri::webview_version().ok(),
        loopback_origin: format!("http://127.0.0.1:{port}"),
        stable_loopback_origin: port == PREFERRED_PORT,
        preferred_port: PREFERRED_PORT,
        shared_user_agent: SHARED_USER_AGENT,
        secret_backend: KeyringSecretStore.backend_name(),
    })
    .await
    .map_err(|_| ProbeError("Environment diagnostics worker did not complete."))
}

#[tauri::command]
#[specta::specta]
pub async fn open_login_probe_window(
    app: AppHandle,
    state: State<'_, ProbeState>,
    mode: String,
) -> Result<()> {
    let url = match mode.as_str() {
        "12306" => Url::parse(LOGIN_PAGE).expect("valid login URL"),
        "local" => state.local_url("/login-mock"),
        _ => return Err(ProbeError("Unknown login mode.")),
    };
    open_login_page(&app, &state, url, false).await
}

pub(crate) async fn open_watched_login(app: &AppHandle, state: &ProbeState) -> Result<()> {
    let url = Url::parse(LOGIN_PAGE).expect("valid login URL");
    open_login_page(app, state, url, true).await
}

async fn open_login_page(
    app: &AppHandle,
    state: &ProbeState,
    url: Url,
    watched: bool,
) -> Result<()> {
    let _windows = state.windows.lock().await;
    let existing = app.get_webview_window("login");
    if let Some(window) = &existing
        && let Some(watch) = state.login_watch()
        && !watch.closed.load(Ordering::Acquire)
    {
        if watch.closing.load(Ordering::Acquire) {
            return Err(ProbeError("正在同步登录窗口，请稍候"));
        }
        if watched {
            return show_login(window);
        }
    }
    state.clear_login_watch();
    let window = if let Some(window) = existing {
        navigate_and_show(&window, url)?;
        window
    } else {
        let (width, height) = sized_centered_window_dims(app, 1240.0, 800.0);
        let allow_local = is_loopback_http_origin(&url);
        let builder = WebviewWindowBuilder::new(app, "login", WebviewUrl::External(url))
            .title("ShuntRail Login")
            .inner_size(width, height)
            .center()
            .on_navigation(move |candidate| allows_login_navigation(candidate, allow_local))
            .on_download(|_, _| false)
            .on_new_window(|_, _| NewWindowResponse::Deny);
        apply_persistent_profile(builder, app, ProfileKind::Login)?
            .build()
            .map_err(|_| ProbeError("Could not create the login WebView."))?
    };
    if watched {
        let watch = Arc::new(LoginWatch::default());
        *state.login_watch.lock().expect("login watcher lock") = Some(watch.clone());
        watch_login_window(app.clone(), window, watch);
    }
    Ok(())
}

fn show_login(window: &WebviewWindow) -> Result<()> {
    window
        .show()
        .and_then(|()| window.unminimize())
        .and_then(|()| window.set_focus())
        .map_err(|_| ProbeError("无法显示登录窗口"))
}

fn watch_login_window(app: AppHandle, window: WebviewWindow, watch: Arc<LoginWatch>) {
    let events_app = app.clone();
    let events_window = window.clone();
    let events_watch = watch.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Destroyed => {
            events_watch.closed.store(true, Ordering::Release);
        }
        WindowEvent::CloseRequested { api, .. }
            if events_app
                .state::<ProbeState>()
                .is_current_login_watch(&events_watch)
                && !events_watch.allow_close.load(Ordering::Acquire) =>
        {
            api.prevent_close();
            if !events_watch.closing.swap(true, Ordering::AcqRel) {
                tauri::async_runtime::spawn(capture_before_close(
                    events_app.clone(),
                    events_window.clone(),
                    events_watch.clone(),
                ));
            }
        }
        _ => {}
    });
    tauri::async_runtime::spawn(async move {
        let probe = app.state::<ProbeState>();
        let state = app.state::<AppState>();
        loop {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if watch.closing.load(Ordering::Acquire)
                || watch.closed.load(Ordering::Acquire)
                || !probe.is_current_login_watch(&watch)
            {
                return;
            }
            let Ok(url) = window.url() else { continue };
            if !is_railway_login_origin(&url) {
                continue;
            }
            let ready = is_railway_post_login_page(&url)
                || read_cookies(window.clone())
                    .await
                    .is_ok_and(|cookies| has_railway_login_hint(&cookies));
            if !ready
                || watch.closing.load(Ordering::Acquire)
                || !probe.is_current_login_watch(&watch)
            {
                continue;
            }
            if let Ok(captured) = commands::capture_login_session(window.clone()).await
                && commands::sync_captured_login(&app, &state, &captured, Some(&watch))
                    .await
                    .is_ok_and(|status| status.logged_in)
            {
                close_confirmed_login(&app, &window, Some(&watch));
                return;
            }
            // Stale profile cookies can still be present while the user is signing in.
            tokio::time::sleep(Duration::from_secs(4)).await;
        }
    });
}

async fn capture_before_close(app: AppHandle, window: WebviewWindow, watch: Arc<LoginWatch>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    if !watch.confirmed.load(Ordering::Acquire) {
        match tokio::time::timeout_at(deadline, commands::capture_login_session(window.clone()))
            .await
        {
            Ok(Ok(captured)) => {
                let captured = Arc::new(captured);
                let probe = app.state::<ProbeState>();
                if probe.commit_current_login(Some(&watch), || {
                    app.state::<AppState>()
                        .retain_login_capture(watch.clone(), captured.clone());
                }) {
                    let worker_app = app.clone();
                    let worker_watch = watch.clone();
                    let worker = tauri::async_runtime::spawn(async move {
                        let state = worker_app.state::<AppState>();
                        if let Err(error) = commands::sync_captured_login(
                            &worker_app,
                            &state,
                            &captured,
                            Some(&worker_watch),
                        )
                        .await
                            && worker_app
                                .state::<ProbeState>()
                                .is_current_login_watch(&worker_watch)
                        {
                            state.record_login_warning(&error);
                        }
                    });
                    // Verification can finish after closing. A transient error
                    // also leaves this capture available for a manual recheck.
                    let _ = tokio::time::timeout_at(deadline, worker).await;
                }
            }
            _ => app
                .state::<AppState>()
                .record_login_warning("关闭登录窗口前未能读取会话，请重新打开登录窗口"),
        }
    }
    if !watch.closed.load(Ordering::Acquire) {
        let _ = window.destroy();
    }
    focus_main(&app);
}

pub(crate) fn close_confirmed_login(
    app: &AppHandle,
    window: &WebviewWindow,
    watch: Option<&Arc<LoginWatch>>,
) {
    if let Some(watch) = watch {
        if !app.state::<ProbeState>().is_current_login_watch(watch)
            || watch.closed.load(Ordering::Acquire)
            || watch.closing.swap(true, Ordering::AcqRel)
        {
            return;
        }
        watch.allow_close.store(true, Ordering::Release);
    }
    let _ = window.close();
    focus_main(app);
}

fn focus_main(app: &AppHandle) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.set_focus();
    }
}

fn is_railway_login_origin(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| is_domain_match(host, "12306.cn"))
}

fn is_loopback_http_origin(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"))
}

fn allows_login_navigation(url: &Url, allow_local: bool) -> bool {
    is_railway_login_origin(url) || (allow_local && is_loopback_http_origin(url))
}

fn is_railway_post_login_page(url: &Url) -> bool {
    matches!(
        url.path(),
        "/otn/view/index.html"
            | "/otn/index/initMy12306"
            | "/otn/leftTicket/init"
            | "/otn/view/train_order.html"
    )
}

fn has_railway_login_hint(cookies: &[cookie::Cookie<'static>]) -> bool {
    cookies.iter().any(|cookie| {
        matches!(cookie.name(), "tk" | "uKey" | "RAIL_EXPIRATION")
            && !cookie.value().is_empty()
            && cookie
                .domain()
                .is_some_and(|domain| is_domain_match(domain, "12306.cn"))
    })
}

#[derive(Serialize, specta::Type)]
pub struct LoginCookieReport {
    cookies: Vec<RedactedCookieSummary>,
    http_only_count: usize,
    user_agent: String,
    user_agent_matches_profile: bool,
    check_user: Option<CheckUserReport>,
}

#[derive(Serialize, specta::Type)]
struct CheckUserReport {
    http_status: u16,
    authenticated: Option<bool>,
}

#[tauri::command]
#[specta::specta]
pub async fn extract_login_cookies(
    app: AppHandle,
    state: State<'_, ProbeState>,
    verify_12306_check_user: bool,
) -> Result<LoginCookieReport> {
    let (cookies, user_agent) = read_login_cookies_and_user_agent(&app, &state).await?;

    let report = redact_cookies(&cookies);
    let check_user = if verify_12306_check_user {
        let cookies = filter_cookies_for_roots(cookies, &["12306.cn"]);
        let client = build_reqwest_client_from_cookies(&cookies, &user_agent)?;
        let state = app.state::<crate::commands::AppState>();
        let (http_status, authenticated) = state
            .engine
            .client()
            .with_http(client)
            .check_user_diagnostics()
            .await
            .map_err(|_| ProbeError("The 12306 session check failed."))?;
        Some(CheckUserReport {
            http_status,
            authenticated,
        })
    } else {
        None
    };

    Ok(LoginCookieReport {
        http_only_count: report.iter().filter(|cookie| cookie.http_only).count(),
        cookies: report,
        user_agent_matches_profile: user_agent == SHARED_USER_AGENT,
        user_agent,
        check_user,
    })
}

pub async fn read_login_cookies_and_user_agent(
    app: &AppHandle,
    state: &ProbeState,
) -> Result<(Vec<cookie::Cookie<'static>>, String)> {
    let _windows = state.windows.lock().await;
    let window = app
        .get_webview_window("login")
        .ok_or(ProbeError("Open a login window first."))?;
    let user_agent = read_real_user_agent(window.clone()).await?;
    let cookies = read_cookies(window).await?;
    Ok((cookies, user_agent))
}

pub(crate) fn navigate_and_show(window: &WebviewWindow, url: Url) -> Result<()> {
    window
        .navigate(url)
        .and_then(|()| window.show())
        .and_then(|()| window.unminimize())
        .and_then(|()| window.set_focus())
        .map_err(|_| ProbeError("Could not navigate or show the probe window."))
}

fn sized_centered_window_dims(app: &AppHandle, target_w: f64, target_h: f64) -> (f64, f64) {
    let Ok(Some(monitor)) = app.primary_monitor() else {
        return (target_w, target_h);
    };
    let area = monitor
        .work_area()
        .size
        .to_logical::<f64>(monitor.scale_factor());
    (
        target_w.min(area.width - 48.0).max(860.0),
        target_h.min(area.height - 64.0).max(620.0),
    )
}

pub(crate) fn create_pay_window(
    app: &AppHandle,
    state: &ProbeState,
    url: Url,
) -> Result<WebviewWindow> {
    let port = state.port;
    let payment = state.payment.clone();
    let popup_payment = payment.clone();
    let popup_app = app.clone();
    let (width, height) = sized_centered_window_dims(app, 1240.0, 800.0);
    let builder = WebviewWindowBuilder::new(app, "pay", WebviewUrl::External(url))
        .title("ShuntRail Pay")
        .inner_size(width, height)
        .center()
        .on_navigation(move |url| payment.allows_navigation(url, port))
        .on_download(|_, _| false)
        .on_new_window(move |url, _| {
            if let Some(window) = popup_app.get_webview_window("pay") {
                let snapshot = popup_payment.snapshot();
                if popup_payment.is_running() {
                    popup_payment.takeover(
                        &popup_app,
                        &window,
                        Some(snapshot.generation),
                        "收银台请求打开未识别的支付弹窗，请在官方页面继续操作",
                    );
                } else if popup_payment.allows_navigation(&url, port)
                    && window.navigate(url).is_err()
                {
                    popup_app.state::<AppState>().record_pay_log(
                        core_model::LogLevel::Warn,
                        "无法打开支付跳转，请在官方页面继续操作",
                    );
                }
            }
            NewWindowResponse::Deny
        })
        .initialization_script(
            include_str!("pay/same_window.js").replace("__PROBE_PORT__", &port.to_string()),
        )
        .initialization_script(pay_probe::initialization_script(port))
        .initialization_script(controller::initialization_script(port));
    let window = apply_persistent_profile(builder, app, ProfileKind::Pay)?
        .build()
        .map_err(|_| ProbeError("Could not create the pay WebView."))?;
    state.payment.window_created();
    let monitor = state.monitor.clone();
    let payment = state.payment.clone();
    let handle = app.clone();
    window.on_window_event(move |event| {
        warmup::on_window_event(&handle, event);
        if matches!(event, WindowEvent::Destroyed) {
            monitor.lock().expect("pay monitor lock").stop();
            payment.destroyed(&handle);
        }
    });
    Ok(window)
}

#[tauri::command]
#[specta::specta]
pub async fn open_pay_window(
    app: AppHandle,
    state: State<'_, ProbeState>,
    mode: String,
) -> Result<()> {
    let url = match mode.as_str() {
        "profile_check" => state.local_url("/profile-check"),
        "risk_demo" => state.local_url("/risk-demo"),
        "12306_order" => Url::parse(ORDERS_PAGE).expect("valid order URL"),
        _ => return Err(ProbeError("Unknown pay mode.")),
    };

    let _windows = state.windows.lock().await;
    if state.payment.blocks_probe() {
        return Err(ProbeError("支付窗口正在使用或已切换人工接管"));
    }
    state.warmup.clear();
    state.monitor().stop();
    if let Some(window) = app.get_webview_window("pay") {
        navigate_and_show(&window, url)?;
    } else {
        create_pay_window(&app, &state, url)?;
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn handoff_login_to_pay(
    app: AppHandle,
    state: State<'_, ProbeState>,
    mode: String,
) -> Result<CookieHandoffReport> {
    let (root, destination) = match mode.as_str() {
        "local" => ("127.0.0.1", state.local_url("/profile-check")),
        "12306" => (
            "12306.cn",
            Url::parse(ORDERS_PAGE).expect("valid order URL"),
        ),
        _ => return Err(ProbeError("Unknown cookie handoff mode.")),
    };
    let local = mode == "local";

    let _windows = state.windows.lock().await;
    if state.payment.blocks_probe() {
        return Err(ProbeError("支付窗口正在使用或已切换人工接管"));
    }
    let login = app
        .get_webview_window("login")
        .ok_or(ProbeError("Open a login window first."))?;
    let cookies = filter_cookies_for_roots(read_cookies(login).await?, &[root]);
    if cookies.is_empty() {
        return Err(ProbeError(
            "The login profile has no cookies for this handoff.",
        ));
    }

    state.monitor().stop();
    state.warmup.clear();
    let pay = match app.get_webview_window("pay") {
        Some(window) => window,
        None => create_pay_window(
            &app,
            &state,
            state.local_url(if local {
                "/profile-check"
            } else {
                "/risk-demo"
            }),
        )?,
    };
    let report = handoff_cookies(pay.clone(), cookies, local).await?;
    if report.passed {
        navigate_and_show(&pay, destination)?;
    }
    Ok(report)
}

#[tauri::command]
#[specta::specta]
pub async fn start_pay_risk_monitor(
    app: AppHandle,
    state: State<'_, ProbeState>,
) -> Result<PayMonitorSnapshot> {
    let _windows = state.windows.lock().await;
    if state.payment.blocks_probe() {
        return Err(ProbeError("支付窗口正在使用或已切换人工接管"));
    }
    if state.warmup.is_open() {
        return Err(ProbeError("请先关闭支付宝预热窗口"));
    }
    let pay = app
        .get_webview_window("pay")
        .ok_or(ProbeError("Open a pay window first."))?;
    let mut monitor = state.monitor();
    if let Some((generation, stop)) = monitor.start() {
        tauri::async_runtime::spawn(pay_probe::poll_for_takeover(
            app,
            pay,
            state.monitor.clone(),
            state.windows.clone(),
            generation,
            stop,
        ));
    }
    Ok(monitor.snapshot())
}

#[tauri::command]
#[specta::specta]
pub fn stop_pay_risk_monitor(state: State<'_, ProbeState>) -> PayMonitorSnapshot {
    let mut monitor = state.monitor();
    monitor.stop();
    monitor.snapshot()
}

#[tauri::command]
#[specta::specta]
pub fn get_pay_monitor_status(state: State<'_, ProbeState>) -> PayMonitorSnapshot {
    state.monitor().snapshot()
}

#[tauri::command]
#[specta::specta]
pub async fn test_keychain_roundtrip() -> Result<KeychainReport> {
    tokio::task::spawn_blocking(run_keychain_roundtrip_probe)
        .await
        .map_err(|_| ProbeError("Credential store worker did not complete."))?
}

#[cfg(test)]
mod login_tests {
    use super::*;

    #[test]
    fn login_candidates_require_the_railway_origin_and_authenticated_page_or_cookie_hint() {
        for page in [
            "/otn/view/index.html",
            "/otn/index/initMy12306",
            "/otn/leftTicket/init",
            "/otn/view/train_order.html",
        ] {
            let url = Url::parse(&format!("https://kyfw.12306.cn{page}?test=1")).unwrap();
            assert!(is_railway_login_origin(&url));
            assert!(is_railway_post_login_page(&url));
        }
        let login = Url::parse(LOGIN_PAGE).unwrap();
        assert!(is_railway_login_origin(&login));
        assert!(!is_railway_post_login_page(&login));
        for bad in [
            "http://kyfw.12306.cn/otn/view/index.html",
            "https://12306.cn.other.test/otn/view/index.html",
            "https://user@kyfw.12306.cn/otn/view/index.html",
        ] {
            assert!(!is_railway_login_origin(&Url::parse(bad).unwrap()));
        }
        let cookie =
            |name, value, domain| cookie::Cookie::build((name, value)).domain(domain).build();
        assert!(has_railway_login_hint(&[cookie(
            "tk",
            "fixture",
            ".12306.cn"
        )]));
        assert!(!has_railway_login_hint(&[
            cookie("tk", "", "12306.cn"),
            cookie("uKey", "fixture", "evil12306.cn"),
            cookie("JSESSIONID", "fixture", "12306.cn"),
        ]));
    }

    #[test]
    fn replacing_the_watcher_revokes_older_login_commits() {
        let state = ProbeState::new(18421);
        let old = Arc::new(LoginWatch::default());
        *state.login_watch.lock().unwrap() = Some(old.clone());
        assert!(state.commit_current_login(Some(&old), || {}));
        state.clear_login_watch();
        let new = Arc::new(LoginWatch::default());
        *state.login_watch.lock().unwrap() = Some(new.clone());
        assert!(!state.commit_current_login(Some(&old), || panic!("stale session committed")));
        assert!(state.commit_current_login(Some(&new), || {}));
    }

    #[test]
    fn login_webview_navigation_is_restricted_to_railway_or_explicit_loopback() {
        let railway = Url::parse("https://kyfw.12306.cn/otn/login/init").unwrap();
        let subdomain = Url::parse("https://passport.12306.cn/passport/login").unwrap();
        let local = Url::parse("http://127.0.0.1:18421/login-mock").unwrap();
        let external = Url::parse("https://example.test/login").unwrap();
        assert!(allows_login_navigation(&railway, false));
        assert!(allows_login_navigation(&subdomain, false));
        assert!(!allows_login_navigation(&local, false));
        assert!(allows_login_navigation(&local, true));
        assert!(!allows_login_navigation(&external, true));
    }
}
