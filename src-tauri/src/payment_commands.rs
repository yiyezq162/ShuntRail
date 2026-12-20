use core_model::{
    AutoPaySettings, LogLevel, PayCredentialsStatus, PayEnvCheckItem, PayEnvCheckReport,
    PayFlowPhase, PayOrderTarget, PaySessionSnapshot, PayWarmupStatus, PostPayCheckOutcome,
    TaskRecord,
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use url::Url;
use zeroize::Zeroizing;

use crate::{
    commands::AppState,
    local_probe_server::{REHEARSAL_ORDER, REHEARSAL_ORDER_LIST},
    pay::{
        controller::{self, PaymentRun},
        warmup,
    },
    platform::{
        cookie::replace_railway_cookies, profile::check_os_profile_support,
        secret::KeyringSecretStore,
    },
    probe::{ProbeState, create_pay_window, navigate_and_show},
};

async fn credential_worker<T: Send + 'static>(
    action: impl FnOnce() -> crate::Result<T> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(action)
        .await
        .map_err(|_| "系统凭据操作未完成".to_owned())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_auto_pay_settings(state: State<'_, AppState>) -> Result<AutoPaySettings, String> {
    state
        .engine
        .auto_pay_settings()
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn save_auto_pay_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: AutoPaySettings,
) -> Result<AutoPaySettings, String> {
    let _session = state.session_update.lock().await;
    require_no_live_payment(&app)?;
    state
        .engine
        .save_auto_pay_settings(&settings)
        .map_err(|error| error.to_string())?;
    if settings.enabled {
        spawn_payment_preflight(&app);
    }
    Ok(settings)
}

#[tauri::command]
#[specta::specta]
pub async fn get_pay_credentials_status() -> Result<PayCredentialsStatus, String> {
    credential_worker(|| KeyringSecretStore.credentials_status()).await
}

pub(crate) fn spawn_login_credentials_check(app: &AppHandle) {
    if cfg!(target_os = "macos") {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if get_pay_credentials_status().await.is_err() {
                app.state::<AppState>()
                    .record_pay_log(LogLevel::Warn, "登录后未能读取系统支付凭据");
            }
        });
    }
}

#[tauri::command]
#[specta::specta]
pub async fn save_pay_credentials(
    app: AppHandle,
    state: State<'_, AppState>,
    alipay_account: String,
    pay_password: String,
) -> Result<PayCredentialsStatus, String> {
    let account = Zeroizing::new(alipay_account);
    let password = Zeroizing::new(pay_password);
    let _session = state.session_update.lock().await;
    require_no_live_payment(&app)?;
    credential_worker(move || {
        KeyringSecretStore.save_pay_credentials(account, password)?;
        KeyringSecretStore.credentials_status()
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn delete_pay_credentials(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<PayCredentialsStatus, String> {
    let _session = state.session_update.lock().await;
    require_no_live_payment(&app)?;
    credential_worker(|| {
        KeyringSecretStore.delete_pay_credentials()?;
        KeyringSecretStore.credentials_status()
    })
    .await
}

fn require_no_live_payment(app: &AppHandle) -> Result<(), String> {
    let payment = &app.state::<ProbeState>().payment;
    if payment.is_running() && !payment.snapshot().is_mock_test {
        return Err("真实支付流程运行期间无法修改支付设置或凭据".into());
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn check_pay_environment(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<PayEnvCheckReport, String> {
    check_pay_environment_inner(&app, &state).await
}

pub(crate) fn spawn_payment_preflight(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let report = match check_pay_environment_inner(&app, &state).await {
            Ok(report) => report,
            Err(_) => {
                state.record_pay_log(
                    LogLevel::Warn,
                    "自动支付提醒：暂时无法确认支付环境，请留意锁单后的人工支付提示",
                );
                return;
            }
        };
        let reasons: Vec<_> = report
            .items
            .iter()
            .filter(|item| !item.passed)
            .map(|item| match item.key.as_str() {
                "credentials" => "尚未配置支付宝账号或 6 位支付密码，或系统凭据暂不可读",
                "railway_session" => "12306 尚未登录或登录态已失效，请先登录 12306",
                _ => item.detail.as_str(),
            })
            .collect();
        if !reasons.is_empty() {
            state.record_pay_log(
                LogLevel::Warn,
                &format!(
                    "自动支付提醒：{}。自动支付条件不满足时，请在锁单后手动支付。",
                    reasons.join("；")
                ),
            );
        }
    });
}

async fn check_pay_environment_inner(
    app: &AppHandle,
    state: &AppState,
) -> Result<PayEnvCheckReport, String> {
    let (profile, webview_version) =
        tokio::task::spawn_blocking(|| (check_os_profile_support(), tauri::webview_version().ok()))
            .await
            .map_err(|_| "无法检查系统支付环境".to_owned())?;
    let credentials = get_pay_credentials_status().await;
    let configured = credentials
        .as_ref()
        .is_ok_and(|status| status.has_account && status.has_pay_password);
    let settings = state
        .engine
        .auto_pay_settings()
        .map_err(|error| error.to_string())?;
    let methods_configured = !settings.allowed_payment_methods.is_empty();
    let synced = state.has_logged_in_session();
    let idle = !app.state::<ProbeState>().payment.blocks_probe();
    let items = [
        (
            "profile",
            "持久支付窗口",
            profile.supported,
            if profile.supported {
                "系统支持独立持久会话"
            } else {
                "系统不支持独立持久会话"
            }
            .into(),
        ),
        (
            "webview",
            "系统 WebView",
            webview_version.is_some(),
            webview_version.unwrap_or_else(|| "无法读取 WebView 版本".into()),
        ),
        (
            "railway_session",
            "铁路登录态",
            synced,
            if synced {
                "本机已同步铁路会话，发起支付时会重新查询订单"
            } else {
                "请先同步铁路登录态"
            }
            .into(),
        ),
        (
            "credentials",
            "系统支付凭据",
            configured,
            credentials.map_or_else(
                |_| "无法读取系统凭据".into(),
                |status| {
                    if configured {
                        format!("已在 {} 配置账号与支付密码", status.backend)
                    } else {
                        "请配置账号和六位支付密码".into()
                    }
                },
            ),
        ),
        (
            "methods",
            "允许的付款方式",
            methods_configured,
            if methods_configured {
                "已配置付款方式"
            } else {
                "请至少配置一种付款方式"
            }
            .into(),
        ),
        (
            "cashier_idle",
            "收银台",
            idle,
            if idle {
                "可以发起新流程"
            } else {
                "收银台已被占用或已切换人工接管"
            }
            .into(),
        ),
    ]
    .into_iter()
    .map(|(key, label, passed, detail)| PayEnvCheckItem {
        key: key.into(),
        label: label.into(),
        passed,
        detail,
    })
    .collect::<Vec<_>>();
    Ok(PayEnvCheckReport {
        ready: items.iter().all(|item| item.passed),
        items,
    })
}

#[tauri::command]
#[specta::specta]
pub fn get_pay_session_snapshot(
    app: AppHandle,
    app_state: State<'_, AppState>,
    probe: State<'_, ProbeState>,
) -> Result<PaySessionSnapshot, String> {
    let account = app_state.engine.active_account_id().ok();
    probe
        .payment
        .clear_if_account_changed(account.as_deref(), app.get_webview_window("pay").as_ref());
    Ok(probe.payment.snapshot())
}

async fn live_start(
    app: &AppHandle,
    mut target: PayOrderTarget,
    automatic: bool,
) -> Result<PaySessionSnapshot, String> {
    let probe = app.state::<ProbeState>();
    let state = app.state::<AppState>();
    let generation = {
        // Serialize only the begin/account snapshot. The railway and cookie
        // requests below must not hold the global session lock.
        let _session = state.session_update.lock().await;
        if target.account_id == "default" {
            target.account_id = state
                .engine
                .active_account_id()
                .map_err(|error| error.to_string())?;
        }
        probe.payment.begin_for_account(
            Some(target.order_no.clone()),
            false,
            Some(target.account_id.clone()),
        )?
    };
    probe.monitor().stop();

    let attempt = async {
        let cookies = state.payment_session_cookies();
        if cookies.is_empty() {
            return Err("请先同步铁路登录态".to_owned());
        }
        let ready = get_pay_credentials_status()
            .await
            .is_ok_and(|status| status.has_account && status.has_pay_password);
        let payment = state
            .engine
            .authorize_payment(target, ready, automatic)
            .await?;
        if !probe.payment.update(
            generation,
            PayFlowPhase::HandingOffSession,
            "正在移交铁路登录态",
        ) {
            return Err("支付流程已停止".into());
        }
        probe.warmup.clear();
        let window = {
            let _windows = probe.windows.lock().await;
            match app.get_webview_window("pay") {
                Some(window) => window,
                None => create_pay_window(app, &probe, probe.local_url("/pay-start"))
                    .map_err(|error| error.to_string())?,
            }
        };
        // Move off any previous railway document before changing its cookie store.
        probe
            .payment
            .navigate(generation, &window, probe.local_url("/pay-start"))?;
        replace_railway_cookies(window.clone(), cookies)
            .await
            .map_err(|error| error.to_string())?;
        {
            let _windows = probe.windows.lock().await;
            if !probe.payment.isolate(generation, false) {
                return Err("支付流程已停止".into());
            }
            let destination =
                Url::parse(core_12306::ORDERS_PAGE).expect("valid railway order page");
            probe.payment.navigate(generation, &window, destination)?;
        }
        controller::start(
            app.clone(),
            window,
            probe.payment.clone(),
            generation,
            probe.port,
            PaymentRun::Live(payment),
        );
        Ok::<(), String>(())
    }
    .await;
    if let Err(reason) = attempt
        && probe
            .payment
            .update(generation, PayFlowPhase::Blocked, &reason)
    {
        state.record_pay_log(LogLevel::Warn, &reason);
    }
    Ok(probe.payment.snapshot())
}

#[tauri::command]
#[specta::specta]
pub async fn start_auto_pay_for_order(
    app: AppHandle,
    target: PayOrderTarget,
) -> Result<PaySessionSnapshot, String> {
    live_start(&app, target, false).await
}

pub async fn auto_start_for_order(app: AppHandle, order_no: String) {
    let state = app.state::<AppState>();
    if !state
        .engine
        .auto_pay_settings()
        .is_ok_and(|settings| settings.enabled && settings.auto_trigger_on_lock)
    {
        return;
    }
    let _ = live_start(
        &app,
        PayOrderTarget {
            order_no,
            account_id: "default".into(),
            task_id: None,
            seat_type: None,
            seat_label: String::new(),
            amount_yuan: None,
            explicit_user_selected: false,
        },
        true,
    )
    .await;
}

#[tauri::command]
#[specta::specta]
pub async fn open_pay_warmup_window(
    app: AppHandle,
    probe: State<'_, ProbeState>,
) -> Result<(), String> {
    let _windows = probe.windows.lock().await;
    if probe.payment.blocks_probe() {
        return Err("支付窗口正在使用或等待人工接管，请先完成当前操作".into());
    }
    if probe.warmup.is_open() {
        return focus_pay_window(app);
    }
    probe.monitor().stop();
    let url = Url::parse("https://my.alipay.com/portal/i.htm").expect("valid Alipay portal URL");
    let window = if let Some(window) = app.get_webview_window("pay") {
        navigate_and_show(&window, url).map_err(|error| error.to_string())?;
        window
    } else {
        create_pay_window(&app, &probe, url).map_err(|error| error.to_string())?
    };
    probe.warmup.start(app, window);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn get_pay_warmup_status(
    probe: State<'_, ProbeState>,
    state: State<'_, AppState>,
) -> Result<PayWarmupStatus, String> {
    let mut status = state.database(|db| warmup::stored_status(db)).await?;
    status.window_open = probe.warmup.is_open();
    Ok(status)
}

#[tauri::command]
#[specta::specta]
pub async fn run_mock_cashier_pay_test(
    app: AppHandle,
    probe: State<'_, ProbeState>,
    simulate_risk: Option<String>,
) -> Result<PaySessionSnapshot, String> {
    let risk = simulate_risk.as_deref();
    if risk.is_some_and(|risk| {
        !matches!(
            risk,
            "sms"
                | "captcha"
                | "qr"
                | "unknown"
                | "method"
                | "amount"
                | "timeout"
                | "post_submit_sms"
                | "segmented"
        )
    }) {
        return Err("未知的本地收银台测试场景".into());
    }
    let mut destination = probe.local_url("/mock-cashier/stage1");
    if let Some(risk) = risk {
        destination.query_pairs_mut().append_pair("risk", risk);
    }
    start_mock_payment(app, &probe, destination, false).await
}

#[tauri::command]
#[specta::specta]
pub async fn run_offline_rehearsal(
    app: AppHandle,
    probe: State<'_, ProbeState>,
    scenario: Option<String>,
) -> Result<PaySessionSnapshot, String> {
    let mut destination = probe.local_url(REHEARSAL_ORDER_LIST);
    match scenario.as_deref() {
        None | Some("full_flow") => {}
        Some("sms_takeover") => {
            destination.query_pairs_mut().append_pair("risk", "sms");
        }
        Some(_) => return Err("未知的离线演练场景".into()),
    }
    start_mock_payment(app, &probe, destination, true).await
}

async fn start_mock_payment(
    app: AppHandle,
    probe: &ProbeState,
    destination: Url,
    rehearsal: bool,
) -> Result<PaySessionSnapshot, String> {
    let _windows = probe.windows.lock().await;
    let generation = probe
        .payment
        .begin(rehearsal.then(|| REHEARSAL_ORDER.to_owned()), true)?;
    probe.warmup.clear();
    probe.monitor().stop();
    probe.payment.isolate(generation, true);
    if rehearsal {
        probe.payment.update(
            generation,
            PayFlowPhase::HandingOffSession,
            "正在打开本地演练订单",
        );
    }
    let opened = match app.get_webview_window("pay") {
        Some(window) => probe
            .payment
            .navigate(generation, &window, destination)
            .map(|()| window),
        None => create_pay_window(&app, probe, destination).map_err(|_| "无法打开模拟收银台"),
    };
    match opened {
        Ok(window) => {
            let settings = AutoPaySettings {
                selector_timeout_secs: if rehearsal { 6 } else { 4 },
                ..AutoPaySettings::default()
            };
            controller::start(
                app,
                window,
                probe.payment.clone(),
                generation,
                probe.port,
                PaymentRun::Mock {
                    settings,
                    rehearsal,
                },
            );
        }
        Err(reason) => {
            probe
                .payment
                .update(generation, PayFlowPhase::Failed, reason);
        }
    }
    Ok(probe.payment.snapshot())
}

#[tauri::command]
#[specta::specta]
pub fn trigger_manual_pay_takeover(
    app: AppHandle,
    probe: State<'_, ProbeState>,
    reason: Option<String>,
) -> Result<PaySessionSnapshot, String> {
    let window = pay_window(&app)?;
    let reason = match reason.as_deref() {
        Some("amount") => "用户要求核对支付金额，已切换人工接管",
        Some("method") => "用户要求核对付款方式，已切换人工接管",
        _ => "用户请求人工接管支付",
    };
    probe.monitor().stop();
    Ok(probe.payment.takeover(&app, &window, None, reason))
}

fn pay_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    app.get_webview_window("pay")
        .ok_or_else(|| "支付窗口尚未打开".into())
}

#[tauri::command]
#[specta::specta]
pub async fn dismiss_pay_takeover(
    app: AppHandle,
    probe: State<'_, ProbeState>,
) -> Result<PaySessionSnapshot, String> {
    let _windows = probe.windows.lock().await;
    Ok(probe
        .payment
        .dismiss_takeover(app.get_webview_window("pay").as_ref()))
}

#[tauri::command]
#[specta::specta]
pub fn focus_pay_window(app: AppHandle) -> Result<(), String> {
    let window = pay_window(&app)?;
    #[cfg(target_os = "macos")]
    let _ = app.show();
    window
        .show()
        .and_then(|()| window.unminimize())
        .and_then(|()| window.set_focus())
        .map_err(|_| "无法聚焦支付窗口".into())
}

#[tauri::command]
#[specta::specta]
pub async fn verify_post_pay_order(
    app: AppHandle,
    state: State<'_, AppState>,
    order_no: String,
) -> Result<PostPayCheckOutcome, String> {
    let probe = app.state::<ProbeState>();
    {
        let _session = state.session_update.lock().await;
        if probe.payment.is_running() {
            return Err("支付流程仍在运行，请稍候再核对".into());
        }
    }
    if state.payment_session_cookies().is_empty() {
        return Err("请先同步铁路登录态".into());
    }
    let outcome = state.engine.verify_post_pay_order(&order_no).await?;
    if outcome.confirmed_paid {
        let _windows = probe.windows.lock().await;
        probe.payment.mark_paid_confirmed(
            &order_no,
            &outcome.message,
            app.get_webview_window("pay").as_ref(),
        );
    } else if outcome.status == "cancelled_on_12306" {
        let _windows = probe.windows.lock().await;
        probe.payment.clear_cancelled_order(
            &order_no,
            None,
            app.get_webview_window("pay").as_ref(),
        );
    }
    Ok(outcome)
}

#[tauri::command]
#[specta::specta]
pub async fn dismiss_cancelled_order(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: String,
    order_no: String,
) -> Result<TaskRecord, String> {
    let probe = app.state::<ProbeState>();
    {
        let _session = state.session_update.lock().await;
        if probe.payment.is_running() {
            return Err("支付流程仍在运行，请稍候再核对".into());
        }
        if state.payment_session_cookies().is_empty() {
            return Err("请先同步铁路登录态".into());
        }
    }
    let task = state
        .engine
        .dismiss_cancelled_order(&task_id, &order_no)
        .await
        .map_err(|error| error.to_string())?;
    let _windows = probe.windows.lock().await;
    probe
        .payment
        .clear_cancelled_order(&order_no, None, app.get_webview_window("pay").as_ref());
    Ok(task)
}
