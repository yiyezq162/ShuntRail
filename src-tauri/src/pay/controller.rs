use std::{
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use core_engine::{AuthorizedPayment, minor_units};
use core_model::{
    AutoPaySettings, LogLevel, NotifyEvent, NotifyEventKind, NotifyPriority, PayFlowPhase,
    PaySessionSnapshot, unix_time_ms,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::sync::oneshot;
use url::Url;
use zeroize::Zeroizing;

use crate::{
    commands::AppState,
    local_probe_server::REHEARSAL_ORDER,
    platform::{
        cookie::is_domain_match,
        focus::{bring_window_to_front_takeover, play_takeover_alert_sound},
        secret::KeyringSecretStore,
    },
};

const OPEN: u8 = 0;
const MOCK: u8 = 1;
const LIVE: u8 = 2;
const REHEARSAL_STEP_DELAY: Duration = Duration::from_millis(600);
const TIMEOUT: &str = "收银台页面加载或选择器超时，已切换人工接管";
const AMOUNT_MISMATCH: &str = "收银台金额异常或超出单笔上限";
const NO_METHOD: &str = "收银台无允许的付款方式";
const TAKEOVER_TITLE: &str =
    "【需要操作】检测到风控或新设备校验，请在此窗口完成验证（完成后持久环境会记住本设备）";
const KILL: &str = "window.__shuntrail_pay_kill?.(); window.__shuntrail_kill?.();";

#[derive(Default)]
pub struct PayController {
    state: Mutex<PaySessionState>,
    navigation: AtomicU8,
    window_present: AtomicBool,
}

#[derive(Default)]
struct PaySessionState {
    snapshot: PaySessionSnapshot,
    stage1_submitted: bool,
    stage2_submitted: bool,
    account_id: Option<String>,
}

impl PaySessionState {
    fn reset_to_idle(&mut self) {
        *self = Self {
            snapshot: PaySessionSnapshot {
                generation: self.snapshot.generation + 1,
                updated_at_ms: now(),
                ..Default::default()
            },
            account_id: None,
            ..Default::default()
        };
    }
}

fn now() -> i64 {
    unix_time_ms(SystemTime::now())
}

fn is_running(phase: PayFlowPhase) -> bool {
    matches!(
        phase,
        PayFlowPhase::Authorizing
            | PayFlowPhase::HandingOffSession
            | PayFlowPhase::Stage1Account
            | PayFlowPhase::Stage2Cashier
            | PayFlowPhase::Stage2Submitted
            | PayFlowPhase::PostPayVerifying
    )
}

fn current(snapshot: &PaySessionSnapshot, generation: u64) -> bool {
    snapshot.generation == generation && is_running(snapshot.phase)
}

fn mark_takeover(snapshot: &mut PaySessionSnapshot, reason: &str) {
    snapshot.generation += 1;
    snapshot.phase = PayFlowPhase::TakenOver;
    snapshot.takeover_reason = Some(reason.to_owned());
    snapshot.stage_detail = Some(reason.to_owned());
    snapshot.updated_at_ms = now();
}

impl PayController {
    fn lock(&self) -> MutexGuard<'_, PaySessionState> {
        self.state.lock().expect("payment state lock")
    }

    pub fn snapshot(&self) -> PaySessionSnapshot {
        self.lock().snapshot.clone()
    }

    pub fn is_running(&self) -> bool {
        is_running(self.lock().snapshot.phase)
    }

    pub fn blocks_probe(&self) -> bool {
        let phase = self.lock().snapshot.phase;
        is_running(phase)
            || phase == PayFlowPhase::TakenOver && self.window_present.load(Ordering::Acquire)
    }

    pub fn allows_navigation(&self, url: &Url, port: u16) -> bool {
        if !super::probe::is_allowed_pay_url(url, port) {
            return false;
        }
        match self.navigation.load(Ordering::Acquire) {
            MOCK => url.scheme() == "http" && url.path().starts_with("/mock-cashier/"),
            LIVE => url.scheme() == "https",
            _ => true,
        }
    }

    pub fn begin(&self, order_no: Option<String>, mock: bool) -> Result<u64, String> {
        let mut state = self.lock();
        let snapshot = &mut state.snapshot;
        if is_running(snapshot.phase) {
            return Err("已有支付流程正在运行".into());
        }
        if snapshot.phase == PayFlowPhase::TakenOver && self.window_present.load(Ordering::Acquire)
        {
            return Err("收银台已切换人工接管，请关闭接管窗口后再发起新流程".into());
        }
        let generation = snapshot.generation + 1;
        *state = PaySessionState {
            snapshot: PaySessionSnapshot {
                generation,
                phase: PayFlowPhase::Authorizing,
                order_no,
                is_mock_test: mock,
                updated_at_ms: now(),
                ..Default::default()
            },
            account_id: None,
            ..Default::default()
        };
        Ok(generation)
    }

    pub fn begin_for_account(
        &self,
        order_no: Option<String>,
        mock: bool,
        account_id: Option<String>,
    ) -> Result<u64, String> {
        let generation = self.begin(order_no, mock)?;
        self.lock().account_id = account_id;
        Ok(generation)
    }

    pub fn clear_if_account_changed(
        &self,
        account_id: Option<&str>,
        window: Option<&WebviewWindow>,
    ) -> bool {
        let mut state = self.lock();
        if state.account_id.is_none() || state.account_id.as_deref() == account_id {
            return false;
        }
        if let Some(window) = window {
            let _ = window.eval(KILL);
        }
        state.reset_to_idle();
        self.navigation.store(OPEN, Ordering::Release);
        drop(state);
        if let Some(window) = window {
            let _ = window.destroy();
        }
        true
    }

    pub fn window_created(&self) {
        let mut state = self.lock();
        if !self.window_present.swap(true, Ordering::AcqRel)
            && state.snapshot.phase == PayFlowPhase::TakenOver
        {
            state.reset_to_idle();
        }
    }

    pub fn destroyed(&self, app: &AppHandle) {
        let mut state = self.lock();
        let snapshot = &mut state.snapshot;
        self.navigation.store(OPEN, Ordering::Release);
        self.window_present.store(false, Ordering::Release);
        if is_running(snapshot.phase) {
            mark_takeover(snapshot, "支付窗口已关闭，请核对订单结果");
            let result = snapshot.clone();
            drop(state);
            announce_takeover(app, &result);
        }
    }

    pub fn isolate(&self, generation: u64, mock: bool) -> bool {
        let state = self.lock();
        let snapshot = &state.snapshot;
        if !current(snapshot, generation) {
            return false;
        }
        self.navigation
            .store(if mock { MOCK } else { LIVE }, Ordering::Release);
        true
    }

    pub fn navigate(
        &self,
        generation: u64,
        window: &WebviewWindow,
        url: Url,
    ) -> Result<(), &'static str> {
        let state = self.lock();
        let snapshot = &state.snapshot;
        if !current(snapshot, generation) {
            return Err("支付流程已停止");
        }
        window
            .navigate(url)
            .and_then(|()| window.set_always_on_top(false))
            .and_then(|()| window.show())
            .map_err(|_| "无法打开支付页面")
    }

    pub fn update(&self, generation: u64, phase: PayFlowPhase, detail: &str) -> bool {
        let mut state = self.lock();
        let snapshot = &mut state.snapshot;
        if !current(snapshot, generation) {
            return false;
        }
        if !valid_transition(snapshot.phase, phase) {
            mark_takeover(snapshot, "支付状态转换异常，请人工核对");
            self.navigation.store(OPEN, Ordering::Release);
            return false;
        }
        snapshot.phase = phase;
        snapshot.stage_detail = Some(detail.to_owned());
        snapshot.updated_at_ms = now();
        if !is_running(phase) {
            self.navigation.store(OPEN, Ordering::Release);
        }
        true
    }

    fn disarm(&self, generation: u64, window: &WebviewWindow) {
        let state = self.lock();
        let snapshot = &state.snapshot;
        if current(snapshot, generation) {
            let _ = window.eval(KILL);
        }
    }

    pub(crate) fn mark_paid_confirmed(
        &self,
        order_no: &str,
        detail: &str,
        window: Option<&WebviewWindow>,
    ) -> bool {
        let mut state = self.lock();
        let snapshot = &mut state.snapshot;
        if snapshot.order_no.as_deref() != Some(order_no)
            || snapshot.phase == PayFlowPhase::PaidConfirmed
        {
            return false;
        }
        if let Some(window) = window {
            let _ = window.eval(KILL);
        }
        snapshot.generation += 1;
        snapshot.phase = PayFlowPhase::PaidConfirmed;
        snapshot.takeover_reason = None;
        snapshot.banner_dismissed = false;
        snapshot.stage_detail = Some(detail.to_owned());
        snapshot.updated_at_ms = now();
        self.navigation.store(OPEN, Ordering::Release);
        true
    }

    pub(crate) fn dismiss_takeover(&self, window: Option<&WebviewWindow>) -> PaySessionSnapshot {
        let mut state = self.lock();
        if state.snapshot.phase == PayFlowPhase::TakenOver {
            if window.is_some() || self.window_present.load(Ordering::Acquire) {
                state.snapshot.banner_dismissed = true;
                state.snapshot.updated_at_ms = now();
            } else {
                state.reset_to_idle();
                self.navigation.store(OPEN, Ordering::Release);
            }
        }
        state.snapshot.clone()
    }

    pub(crate) fn clear_cancelled_order(
        &self,
        order_no: &str,
        generation: Option<u64>,
        window: Option<&WebviewWindow>,
    ) -> bool {
        let mut state = self.lock();
        if state.snapshot.order_no.as_deref() != Some(order_no)
            || generation.is_some_and(|generation| !current(&state.snapshot, generation))
        {
            return false;
        }
        if let Some(window) = window {
            let _ = window.eval(KILL);
        }
        state.reset_to_idle();
        self.navigation.store(OPEN, Ordering::Release);
        drop(state);
        if let Some(window) = window {
            let _ = window.destroy();
        }
        true
    }

    fn latch_submission(&self, generation: u64, action: Action) -> bool {
        let mut state = self.lock();
        if !current(&state.snapshot, generation) {
            return false;
        }
        let submitted = match (action, state.snapshot.phase) {
            (Action::Account, PayFlowPhase::Stage1Account) => &mut state.stage1_submitted,
            (Action::Submit, PayFlowPhase::Stage2Cashier) => &mut state.stage2_submitted,
            _ => return false,
        };
        !std::mem::replace(submitted, true)
    }

    fn record_stage2_click(&self, generation: u64, acknowledged: bool) -> bool {
        let mut state = self.lock();
        if !current(&state.snapshot, generation)
            || state.snapshot.phase != PayFlowPhase::Stage2Cashier
            || !state.stage2_submitted
        {
            return false;
        }
        state.snapshot.phase = PayFlowPhase::Stage2Submitted;
        state.snapshot.stage_detail = Some(
            if acknowledged {
                "已提交确认付款，持续监控风控弹窗…"
            } else {
                "确认付款操作结果未返回，持续监控风控弹窗…"
            }
            .into(),
        );
        state.snapshot.updated_at_ms = now();
        true
    }

    fn record_cashier(&self, generation: u64, amount: f64, method: &str) -> bool {
        let mut state = self.lock();
        let snapshot = &mut state.snapshot;
        if !current(snapshot, generation) {
            return false;
        }
        snapshot.observed_amount_yuan = Some(amount);
        snapshot.selected_method = Some(method.to_owned());
        snapshot.updated_at_ms = now();
        true
    }

    pub fn takeover(
        &self,
        app: &AppHandle,
        window: &WebviewWindow,
        generation: Option<u64>,
        reason: &str,
    ) -> PaySessionSnapshot {
        let snapshot = {
            let mut state = self.lock();
            let snapshot = &mut state.snapshot;
            if snapshot.phase == PayFlowPhase::TakenOver
                || generation.is_some_and(|generation| !current(snapshot, generation))
            {
                return snapshot.clone();
            }
            mark_takeover(snapshot, reason);
            let _ = window.eval(KILL);
            // Manual navigation can continue within the mode's existing origin policy.
            snapshot.clone()
        };
        let _ = window.set_title(TAKEOVER_TITLE);
        let _ = bring_window_to_front_takeover(app, window);
        announce_takeover(app, &snapshot);
        snapshot
    }
}

fn valid_transition(from: PayFlowPhase, to: PayFlowPhase) -> bool {
    if from == to {
        return true;
    }
    match from {
        PayFlowPhase::Authorizing => {
            matches!(
                to,
                PayFlowPhase::HandingOffSession | PayFlowPhase::Blocked | PayFlowPhase::Failed
            )
        }
        PayFlowPhase::HandingOffSession => matches!(
            to,
            PayFlowPhase::Stage1Account
                | PayFlowPhase::HandingOffSession
                | PayFlowPhase::Blocked
                | PayFlowPhase::Failed
        ),
        PayFlowPhase::Stage1Account => {
            matches!(
                to,
                PayFlowPhase::Stage2Cashier | PayFlowPhase::Blocked | PayFlowPhase::Failed
            )
        }
        PayFlowPhase::Stage2Cashier => matches!(
            to,
            PayFlowPhase::Stage2Submitted | PayFlowPhase::Blocked | PayFlowPhase::Failed
        ),
        PayFlowPhase::Stage2Submitted => matches!(
            to,
            PayFlowPhase::PostPayVerifying | PayFlowPhase::Blocked | PayFlowPhase::Failed
        ),
        PayFlowPhase::PostPayVerifying => matches!(to, PayFlowPhase::PaidConfirmed),
        _ => false,
    }
}

fn announce_takeover(app: &AppHandle, snapshot: &PaySessionSnapshot) {
    play_takeover_alert_sound();
    let state = app.state::<AppState>();
    let reason = snapshot
        .takeover_reason
        .as_deref()
        .unwrap_or("请人工核对支付结果");
    state.record_pay_log(LogLevel::Warn, reason);
    if snapshot.is_mock_test {
        return;
    }
    let dispatcher = state.notifier.clone();
    let engine = state.engine.clone();
    let event = NotifyEvent {
        event_key: format!(
            "payment-takeover:{}:{}",
            snapshot.updated_at_ms, snapshot.generation
        ),
        kind: NotifyEventKind::NeedsTakeover,
        priority: NotifyPriority::Critical,
        title: "ShuntRail 支付需要人工接管".into(),
        body: reason.to_owned(),
        ts_ms: snapshot.updated_at_ms,
    };
    tauri::async_runtime::spawn(async move {
        if let Ok(mut settings) = engine.get_notify_settings() {
            settings.sound_enabled = false; // The immediate local alert already played.
            let _ = dispatcher.dispatch(&settings, event).await;
        }
    });
}

pub fn initialization_script(port: u16) -> String {
    include_str!("cashier.js")
        .replace("__RISK_DETECTOR__", include_str!("risk_detection.js"))
        .replace("__PROBE_PORT__", &port.to_string())
        .replace(
            "__RAIL_PAGE_ADAPTER__",
            core_12306::RAILWAY_PAYMENT_PAGE_SCRIPT,
        )
}

pub enum PaymentRun {
    Mock {
        settings: AutoPaySettings,
        rehearsal: bool,
    },
    Live(AuthorizedPayment),
}

impl PaymentRun {
    fn settings(&self) -> &AutoPaySettings {
        match self {
            Self::Mock { settings, .. } => settings,
            Self::Live(payment) => payment.settings(),
        }
    }

    fn order_no(&self) -> &str {
        match self {
            Self::Mock {
                rehearsal: true, ..
            } => REHEARSAL_ORDER,
            Self::Mock { .. } => "",
            Self::Live(payment) => &payment.order().order_no,
        }
    }

    fn amount(&self) -> Option<f64> {
        match self {
            Self::Mock {
                rehearsal: true, ..
            } => Some(9.0),
            Self::Mock { .. } => Some(553.0),
            Self::Live(payment) => payment.order().amount_yuan,
        }
    }

    fn is_mock(&self) -> bool {
        matches!(self, Self::Mock { .. })
    }

    fn is_rehearsal(&self) -> bool {
        matches!(
            self,
            Self::Mock {
                rehearsal: true,
                ..
            }
        )
    }

    fn initial_step(&self) -> Step {
        if self.is_mock() && !self.is_rehearsal() {
            Step::Account
        } else {
            Step::OrderList
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    OrderList,
    OrderListTab,
    RailwayConfirm,
    RailwayInsurance,
    RailwayCheckout,
    #[serde(rename = "stage1_account")]
    Account,
    #[serde(rename = "stage2_cashier")]
    Cashier,
    PaidDone,
}

impl Stage {
    fn diagnostic_name(self) -> &'static str {
        match self {
            Self::OrderList => "order_list",
            Self::OrderListTab => "order_list_tab",
            Self::RailwayConfirm => "railway_confirm",
            Self::RailwayInsurance => "railway_insurance",
            Self::RailwayCheckout => "railway_checkout",
            Self::Account => "stage1_account",
            Self::Cashier => "stage2_cashier",
            Self::PaidDone => "paid_done",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Risk {
    Sms,
    Captcha,
    Qr,
    Unknown,
}

impl Risk {
    fn message(&self) -> &'static str {
        match self {
            Self::Sms => "收银台要求短信验证，已切换人工接管",
            Self::Captcha => "收银台要求验证码或滑块验证，已切换人工接管",
            Self::Qr => "收银台要求扫码，已切换人工接管",
            Self::Unknown => "收银台页面无法识别，已切换人工接管",
        }
    }
}

#[derive(Deserialize)]
struct CashierPage {
    document_id: String,
    origin: String,
    pathname: Option<String>,
    stage: Option<Stage>,
    risk: Option<Risk>,
    ready: bool,
    amount: Option<f64>,
    methods: Vec<String>,
    selected: Option<String>,
}

fn diagnostic_location(origin: &Url, path: &str, port: u16) -> Option<String> {
    if !super::probe::is_allowed_pay_url(origin, port) {
        return None;
    }
    // Keep fixed route components and hide opaque path segments, which can carry identifiers.
    const ROUTE_COMPONENTS: &[&str] = &[
        "",
        "otn",
        "view",
        "train_order.html",
        "payOrder",
        "init",
        "pay",
        "payGateway",
        "cashier",
        "cashier.htm",
        "cashier.html",
        "cashierPay.htm",
        "cashierPay",
        "excashier",
        "exPay.htm",
        "exPay",
        "pay.htm",
        "checkout",
        "index.htm",
        "index.html",
        "standard",
        "web",
        "login",
        "login.htm",
        "gateway",
        "portal",
        "i.htm",
        "mock-cashier",
        "rehearsal",
        "order-list",
        "pay-confirm",
        "epay",
        "stage1",
        "stage2",
        "done",
        "pay-start",
    ];
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let path = path
        .split('/')
        .take(16)
        .map(|part| {
            if ROUTE_COMPONENTS.contains(&part) {
                part
            } else {
                "[已隐藏]"
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    let host = origin.host_str()?;
    let authority = origin
        .port()
        .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
    // Use a separate scheme field so the general log sanitizer still rejects raw URLs.
    Some(format!("{authority}{path}（{}）", origin.scheme()))
}

fn timeout_diagnostic(page: Option<&CashierPage>, window_url: Option<&Url>, port: u16) -> String {
    let location = page
        .and_then(|page| {
            diagnostic_location(
                &Url::parse(&page.origin).ok()?,
                page.pathname.as_deref()?,
                port,
            )
        })
        .or_else(|| window_url.and_then(|url| diagnostic_location(url, url.path(), port)))
        .unwrap_or_else(|| "未知".to_owned());
    let stage = page
        .and_then(|page| page.stage)
        .map_or("未识别", Stage::diagnostic_name);
    let ready = page.map_or("未知", |page| if page.ready { "是" } else { "否" });
    format!("支付等待超时：位置 {location}，识别阶段={stage}，可点击={ready}")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    OrderList,
    RailwayConfirm,
    RailwayCheckout,
    Account,
    Cashier,
    PaymentSubmitted,
}

impl Step {
    fn accepts(self, stage: Stage) -> bool {
        match stage {
            Stage::OrderList | Stage::OrderListTab => self == Self::OrderList,
            Stage::RailwayConfirm => self == Self::RailwayConfirm,
            Stage::RailwayInsurance => matches!(self, Self::RailwayConfirm | Self::RailwayCheckout),
            Stage::RailwayCheckout => matches!(self, Self::RailwayConfirm | Self::RailwayCheckout),
            Stage::Account => matches!(
                self,
                Self::RailwayConfirm | Self::RailwayCheckout | Self::Account
            ),
            Stage::Cashier => !matches!(self, Self::OrderList | Self::PaymentSubmitted),
            Stage::PaidDone => self == Self::PaymentSubmitted,
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Next,
    Account,
    Select,
    Submit,
}

impl Action {
    fn name(&self) -> &'static str {
        match self {
            Self::Next => "next",
            Self::Account => "account",
            Self::Select => "select",
            Self::Submit => "submit",
        }
    }
}

#[derive(Serialize)]
struct ActionRequest<'a> {
    generation: String,
    document_id: &'a str,
    origin: &'a str,
    pathname: &'a str,
    stage: Stage,
    action: &'static str,
    amount: Option<f64>,
    method: Option<&'a str>,
}

fn action_script(
    request: &ActionRequest<'_>,
    account: Option<&str>,
    password: Option<&str>,
) -> Result<Zeroizing<String>, &'static str> {
    let serialize_error = |_| "无法构建支付操作";
    let request = serde_json::to_string(request).map_err(serialize_error)?;
    let account = Zeroizing::new(serde_json::to_string(&account).map_err(serialize_error)?);
    let password = Zeroizing::new(serde_json::to_string(&password).map_err(serialize_error)?);
    let mut source = include_str!("fill.js");
    let mut script = Zeroizing::new(String::with_capacity(
        source.len() + request.len() + account.len() + password.len(),
    ));
    for (marker, value) in [
        ("__PAY_REQUEST__", request.as_str()),
        ("__PAY_ACCOUNT__", account.as_str()),
        ("__PAY_PASSWORD__", password.as_str()),
    ] {
        let (before, after) = source.split_once(marker).expect("action script argument");
        script.push_str(before);
        script.push_str(value);
        source = after;
    }
    script.push_str(source);
    Ok(script)
}

async fn evaluate<T: DeserializeOwned>(
    controller: Arc<PayController>,
    window: WebviewWindow,
    generation: u64,
    script: Zeroizing<String>,
    required_origin: Option<String>,
) -> Option<T> {
    let (sender, result) = oneshot::channel();
    let pay = window.clone();
    window
        .run_on_main_thread(move || {
            let state = controller.lock();
            if !current(&state.snapshot, generation)
                || required_origin.is_some_and(|origin| {
                    pay.url()
                        .ok()
                        .is_none_or(|url| url.origin().ascii_serialization() != origin)
                })
            {
                return;
            }
            let sender = Mutex::new(Some(sender));
            let _ = pay.eval_with_callback(script.as_str(), move |json| {
                if let Some(sender) = sender.lock().expect("payment callback lock").take() {
                    let _ = sender.send(json);
                }
            });
        })
        .ok()?;
    let json = tokio::time::timeout(Duration::from_secs(2), result)
        .await
        .ok()?
        .ok()?;
    serde_json::from_str(&json).ok()
}

struct Driver {
    app: AppHandle,
    window: WebviewWindow,
    controller: Arc<PayController>,
    generation: u64,
    port: u16,
    run: PaymentRun,
}

impl Driver {
    fn accepts_origin(&self, origin: &str, stage: Stage) -> bool {
        let Ok(url) = Url::parse(origin) else {
            return false;
        };
        if self.run.is_mock() {
            return url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1")
                && url.port() == Some(self.port);
        }
        url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && match stage {
                Stage::OrderList
                | Stage::OrderListTab
                | Stage::RailwayConfirm
                | Stage::RailwayInsurance => url.host_str() == Some("kyfw.12306.cn"),
                Stage::RailwayCheckout => {
                    matches!(url.host_str(), Some("kyfw.12306.cn" | "epay.12306.cn"))
                }
                _ => url
                    .host_str()
                    .is_some_and(|host| is_domain_match(host, "alipay.com")),
            }
    }

    fn takeover(&self, reason: &str) {
        self.controller
            .takeover(&self.app, &self.window, Some(self.generation), reason);
    }

    async fn action(
        &self,
        page: &CashierPage,
        stage: Stage,
        action: Action,
        method: Option<&str>,
    ) -> Result<(), &'static str> {
        if !self.accepts_origin(&page.origin, stage) {
            return Err("收银台来源异常，已切换人工接管");
        }
        let request = ActionRequest {
            generation: self.generation.to_string(),
            document_id: &page.document_id,
            origin: &page.origin,
            pathname: page.pathname.as_deref().ok_or("无法核对收银台页面路径")?,
            stage,
            action: action.name(),
            amount: page.amount,
            method,
        };
        if !current(&self.controller.lock().snapshot, self.generation) {
            return Err("支付流程已停止");
        }
        let (account, password) = if matches!(action, Action::Account | Action::Submit) {
            if !self.controller.latch_submission(self.generation, action) {
                return Err("已阻止重复提交或已停止的收银台操作");
            }
            let mock = self.run.is_mock();
            let needs_account = matches!(action, Action::Account);
            tokio::task::spawn_blocking(move || {
                if mock {
                    Ok((
                        needs_account.then(|| Zeroizing::new("mock@shuntrail.test".to_owned())),
                        Some(Zeroizing::new("123456".to_owned())),
                    ))
                } else if needs_account {
                    KeyringSecretStore
                        .load_pay_credentials()
                        .map(|(account, password)| (Some(account), Some(password)))
                } else {
                    KeyringSecretStore
                        .load_pay_password()
                        .map(|password| (None, Some(password)))
                }
            })
            .await
            .map_err(|_| "无法读取支付凭据")?
            .map_err(|_| "无法读取支付凭据")?
        } else {
            (None, None)
        };
        let script = action_script(
            &request,
            account.as_ref().map(|value| value.as_str()),
            password.as_ref().map(|value| value.as_str()),
        )?;
        drop(account);
        drop(password);
        if matches!(action, Action::Submit)
            && let PaymentRun::Live(payment) = &self.run
        {
            let state = self.controller.lock();
            if !current(&state.snapshot, self.generation) {
                return Err("支付流程已停止");
            }
            self.app
                .state::<AppState>()
                .engine
                .reserve_payment_submission(payment)
                .map_err(|_| "无法保留支付提交记录，请人工核对")?;
        }
        let accepted = evaluate::<bool>(
            self.controller.clone(),
            self.window.clone(),
            self.generation,
            script,
            Some(page.origin.clone()),
        )
        .await;
        if matches!(action, Action::Submit) && accepted != Some(false) {
            // An absent callback after dispatch leaves the click uncertain. Keep watching
            // for a challenge or success without ever retrying the payment.
            if !self
                .controller
                .record_stage2_click(self.generation, accepted == Some(true))
            {
                return Err("支付流程已停止");
            }
        } else if accepted != Some(true) {
            return Err("收银台操作结果未确认，请人工核对");
        }
        Ok(())
    }

    async fn drive(&self) -> Result<(), &'static str> {
        let mut step = self.run.initial_step();
        if self.run.is_rehearsal() {
            tokio::time::sleep(REHEARSAL_STEP_DELAY).await;
        }
        let order = serde_json::to_string(self.run.order_no()).map_err(|_| "无法读取订单编号")?;
        let poll = format!(
            "window.__shuntrail_pay_bridge?.poll(\"{}\", {order}) ?? null",
            self.generation
        );
        let timeout = Duration::from_secs(u64::from(self.run.settings().selector_timeout_secs));
        let mut deadline = Instant::now() + timeout;
        let mut selection_requested = false;
        let mut cashier_document = None;
        let mut order_tab_activated = false;
        let mut insurance_declined = false;
        let mut last_observed = None;
        while current(&self.controller.lock().snapshot, self.generation) {
            let mut delay = Duration::from_millis(200);
            if Instant::now() >= deadline {
                let window_url = self.window.url().ok();
                self.app.state::<AppState>().record_pay_log(
                    LogLevel::Warn,
                    &timeout_diagnostic(last_observed.as_ref(), window_url.as_ref(), self.port),
                );
                return Err(if step == Step::PaymentSubmitted {
                    "支付提交结果尚未确认，请人工核对"
                } else {
                    TIMEOUT
                });
            }
            if !self
                .app
                .get_webview_window("pay")
                .is_some_and(|window| window == self.window)
            {
                return Err("支付窗口已关闭，请核对订单结果");
            }
            let page = evaluate::<CashierPage>(
                self.controller.clone(),
                self.window.clone(),
                self.generation,
                Zeroizing::new(poll.clone()),
                None,
            )
            .await;
            if let Some(page) = page {
                if let Some(risk) = &page.risk {
                    return Err(risk.message());
                }
                if step == Step::OrderList
                    && matches!(
                        page.stage,
                        Some(
                            Stage::Account
                                | Stage::Cashier
                                | Stage::RailwayConfirm
                                | Stage::RailwayInsurance
                                | Stage::RailwayCheckout
                        )
                    )
                {
                    return Err("尚未核对并打开指定订单的支付入口，已切换人工接管");
                }
                if step == Step::Cashier
                    && cashier_document.as_ref().is_some_and(|id| {
                        id != &page.document_id
                            || page.stage.is_some_and(|stage| stage != Stage::Cashier)
                    })
                {
                    return Err("核对付款方式后收银台页面已变化，已切换人工接管");
                }
                let next = match page.stage.filter(|stage| step.accepts(*stage)) {
                    Some(Stage::OrderListTab) if page.ready && !order_tab_activated => {
                        self.action(&page, Stage::OrderListTab, Action::Next, None)
                            .await?;
                        order_tab_activated = true;
                        Some(Step::OrderList)
                    }
                    Some(Stage::OrderList) if page.ready => {
                        self.action(&page, Stage::OrderList, Action::Next, None)
                            .await?;
                        Some(Step::RailwayConfirm)
                    }
                    Some(Stage::RailwayConfirm) if page.ready => {
                        self.action(&page, Stage::RailwayConfirm, Action::Next, None)
                            .await?;
                        Some(Step::RailwayCheckout)
                    }
                    Some(Stage::RailwayInsurance) if page.ready && !insurance_declined => {
                        self.action(&page, Stage::RailwayInsurance, Action::Next, None)
                            .await?;
                        insurance_declined = true;
                        self.controller.update(
                            self.generation,
                            PayFlowPhase::HandingOffSession,
                            "已跳过铁路乘意险",
                        );
                        Some(step)
                    }
                    Some(Stage::RailwayCheckout) if page.ready => {
                        self.action(&page, Stage::RailwayCheckout, Action::Next, None)
                            .await?;
                        Some(Step::Account)
                    }
                    Some(Stage::Account) if page.ready => {
                        self.controller.update(
                            self.generation,
                            PayFlowPhase::Stage1Account,
                            "正在填写收银台账号和支付密码",
                        );
                        self.action(&page, Stage::Account, Action::Account, None)
                            .await?;
                        Some(Step::Cashier)
                    }
                    Some(Stage::Cashier) => {
                        cashier_document.get_or_insert_with(|| page.document_id.clone());
                        if !self.accepts_origin(&page.origin, Stage::Cashier) {
                            return Err("收银台来源异常，已切换人工接管");
                        }
                        self.controller.update(
                            self.generation,
                            PayFlowPhase::Stage2Cashier,
                            "正在核对金额和付款方式",
                        );
                        let amount = page
                            .amount
                            .filter(|amount| {
                                amount.is_finite()
                                    && *amount > 0.0
                                    && minor_units(*amount).is_some_and(|fen| {
                                        minor_units(self.run.settings().max_single_amount_yuan)
                                            .is_some_and(|cap| fen <= cap)
                                            && self.run.amount().and_then(minor_units) == Some(fen)
                                    })
                            })
                            .ok_or(AMOUNT_MISMATCH)?;
                        let method = self
                            .run
                            .settings()
                            .allowed_payment_methods
                            .iter()
                            .find(|method| page.methods.contains(method))
                            .ok_or(NO_METHOD)?;
                        self.controller
                            .record_cashier(self.generation, amount, method);
                        if page.selected.as_ref() == Some(method) {
                            self.action(&page, Stage::Cashier, Action::Submit, Some(method))
                                .await?;
                            Some(Step::PaymentSubmitted)
                        } else {
                            if !selection_requested {
                                self.action(&page, Stage::Cashier, Action::Select, Some(method))
                                    .await?;
                                selection_requested = true;
                            }
                            (step != Step::Cashier).then_some(Step::Cashier)
                        }
                    }
                    Some(stage @ Stage::PaidDone) if self.accepts_origin(&page.origin, stage) => {
                        return Ok(());
                    }
                    _ => None,
                };
                if let Some(next) = next {
                    step = next;
                    deadline = Instant::now() + timeout;
                    if self.run.is_rehearsal() {
                        delay = REHEARSAL_STEP_DELAY;
                    }
                }
                last_observed = Some(page);
            }
            tokio::time::sleep(delay).await;
        }
        Err("支付流程已停止")
    }

    async fn finish(self) {
        if let Err(reason) = self.drive().await {
            self.takeover(reason);
            return;
        }
        let generation = self.generation;
        self.controller.disarm(generation, &self.window);
        let controller = self.controller;
        if !controller.update(
            generation,
            PayFlowPhase::PostPayVerifying,
            "正在核对支付结果",
        ) {
            return;
        }
        let app = self.app;
        let window = self.window;
        let state = app.state::<AppState>();
        match self.run {
            PaymentRun::Mock { rehearsal, .. } => {
                let message = if rehearsal {
                    "离线全链路演练完成，模拟支付成功"
                } else {
                    "两阶段本地模拟支付成功"
                };
                if controller.update(generation, PayFlowPhase::PaidConfirmed, message) {
                    state.record_pay_log(LogLevel::Success, message);
                }
            }
            PaymentRun::Live(payment) => {
                let order_no = payment.order().order_no.clone();
                drop(payment); // Post-pay verification takes the same account lock.
                match state.engine.verify_post_pay_order(&order_no).await {
                    Ok(outcome) if outcome.confirmed_paid => {
                        if controller.update(
                            generation,
                            PayFlowPhase::PaidConfirmed,
                            &outcome.message,
                        ) {
                            state.record_pay_log(LogLevel::Success, &outcome.message);
                        }
                    }
                    Ok(outcome) if outcome.status == "cancelled_on_12306" => {
                        let probe = app.state::<crate::probe::ProbeState>();
                        let _windows = probe.windows.lock().await;
                        if controller.clear_cancelled_order(
                            &order_no,
                            Some(generation),
                            Some(&window),
                        ) {
                            state.record_pay_log(LogLevel::Info, &outcome.message);
                        }
                    }
                    Ok(outcome) => {
                        controller.takeover(&app, &window, Some(generation), &outcome.message);
                    }
                    Err(_) => {
                        controller.takeover(
                            &app,
                            &window,
                            Some(generation),
                            "未能确认铁路订单状态，请人工核对",
                        );
                    }
                }
            }
        }
    }
}

pub fn start(
    app: AppHandle,
    window: WebviewWindow,
    controller: Arc<PayController>,
    generation: u64,
    port: u16,
    run: PaymentRun,
) {
    tauri::async_runtime::spawn(
        Driver {
            app,
            window,
            controller,
            generation,
            port,
            run,
        }
        .finish(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ephemeral_script_json_escapes_account_and_password() {
        let request = ActionRequest {
            generation: "1".into(),
            document_id: "test-document",
            origin: "http://127.0.0.1:18421",
            pathname: "/mock-cashier/stage1",
            stage: Stage::Account,
            action: "account",
            amount: None,
            method: None,
        };
        let account = "fixture\"\n\\account";
        let script = action_script(&request, Some(account), Some("654321")).unwrap();
        let escaped = serde_json::to_string(account).unwrap();
        assert!(script.contains(&format!("const account = {escaped};")));
        assert!(!script.contains(account));
        assert!(!script.contains("__PAY_PASSWORD__"));
    }

    #[test]
    fn submissions_are_one_shot_and_late_sms_can_take_over() {
        let controller = PayController::default();
        let generation = controller.begin(None, true).unwrap();
        assert!(controller.update(generation, PayFlowPhase::HandingOffSession, "测试"));
        assert!(controller.update(generation, PayFlowPhase::Stage1Account, "测试"));
        assert!(controller.latch_submission(generation, Action::Account));
        assert!(!controller.latch_submission(generation, Action::Account));
        assert!(controller.update(generation, PayFlowPhase::Stage2Cashier, "测试"));
        assert!(controller.latch_submission(generation, Action::Submit));
        assert!(!controller.latch_submission(generation, Action::Submit));
        assert!(controller.record_stage2_click(generation, true));
        assert_eq!(controller.snapshot().phase, PayFlowPhase::Stage2Submitted);
        assert!(current(&controller.lock().snapshot, generation));
        mark_takeover(&mut controller.lock().snapshot, Risk::Sms.message());
        let snapshot = controller.snapshot();
        assert_eq!(snapshot.phase, PayFlowPhase::TakenOver);
        assert_eq!(
            snapshot.takeover_reason.as_deref(),
            Some(Risk::Sms.message())
        );
        assert!(!controller.latch_submission(generation, Action::Submit));
        let fresh = controller.begin(None, true).unwrap();
        assert!(controller.update(fresh, PayFlowPhase::HandingOffSession, "测试"));
        assert!(controller.update(fresh, PayFlowPhase::Stage1Account, "测试"));
        assert!(controller.latch_submission(fresh, Action::Account));
    }

    #[test]
    fn takeover_invalidates_the_generation_and_cannot_be_restarted_on_the_same_window() {
        let controller = PayController::default();
        let generation = controller.begin(None, true).unwrap();
        assert!(controller.update(generation, PayFlowPhase::HandingOffSession, "测试"));
        assert!(controller.update(generation, PayFlowPhase::Stage1Account, "测试"));
        assert!(current(&controller.lock().snapshot, generation));
        controller.window_created();
        mark_takeover(&mut controller.lock().snapshot, "测试接管");
        assert!(controller.snapshot().generation > generation);
        for rejected in [generation, controller.snapshot().generation] {
            assert!(!controller.update(rejected, PayFlowPhase::Stage2Cashier, "不应通过"));
            assert!(!controller.record_cashier(rejected, 553.0, "余额"));
            assert!(!controller.isolate(rejected, false));
        }
        assert!(controller.begin(None, true).is_err());
        assert_eq!(
            controller.snapshot().takeover_reason.as_deref(),
            Some("测试接管")
        );
    }

    #[test]
    fn matching_payment_confirmation_clears_takeover_and_invalidates_old_callbacks() {
        let controller = PayController::default();
        let generation = controller.begin(Some("E-FIXTURE".into()), false).unwrap();
        assert!(controller.isolate(generation, false));
        mark_takeover(&mut controller.lock().snapshot, "等待人工核对");
        let takeover_generation = controller.snapshot().generation;
        assert!(!controller.mark_paid_confirmed("E-OTHER", "已支付", None));
        assert_eq!(controller.snapshot().phase, PayFlowPhase::TakenOver);
        assert!(controller.mark_paid_confirmed("E-FIXTURE", "已核对付款", None));
        let snapshot = controller.snapshot();
        assert_eq!(snapshot.phase, PayFlowPhase::PaidConfirmed);
        assert_eq!(snapshot.stage_detail.as_deref(), Some("已核对付款"));
        assert!(snapshot.takeover_reason.is_none());
        assert!(snapshot.generation > takeover_generation);
        assert_eq!(controller.navigation.load(Ordering::Acquire), OPEN);
        assert!(!controller.mark_paid_confirmed("E-FIXTURE", "重复核对", None));
        assert!(!controller.update(generation, PayFlowPhase::Stage2Cashier, "stale"));
    }

    #[test]
    fn dismiss_takeover_resets_only_taken_over_sessions() {
        let controller = PayController::default();
        let generation = controller.begin(Some("E-FIXTURE".into()), true).unwrap();
        assert!(controller.isolate(generation, true));
        assert_eq!(
            controller.dismiss_takeover(None).phase,
            PayFlowPhase::Authorizing
        );
        assert_eq!(controller.snapshot().generation, generation);
        assert!(controller.record_cashier(generation, 9.0, "花呗"));
        mark_takeover(&mut controller.lock().snapshot, "等待人工核对");
        let takeover_generation = controller.snapshot().generation;
        let dismissed = controller.dismiss_takeover(None);
        assert_eq!(dismissed.phase, PayFlowPhase::Idle);
        assert!(dismissed.generation > takeover_generation);
        assert!(dismissed.order_no.is_none());
        assert!(dismissed.takeover_reason.is_none());
        assert!(dismissed.stage_detail.is_none());
        assert!(dismissed.selected_method.is_none());
        assert!(dismissed.observed_amount_yuan.is_none());
        assert!(!dismissed.is_mock_test);
        assert_eq!(controller.navigation.load(Ordering::Acquire), OPEN);
        assert_eq!(
            controller.dismiss_takeover(None).generation,
            dismissed.generation
        );
    }

    #[test]
    fn dismissing_the_banner_keeps_an_open_takeover_generation_protected() {
        let controller = PayController::default();
        let generation = controller.begin(Some("E-FIXTURE".into()), false).unwrap();
        controller.window_created();
        assert!(controller.isolate(generation, false));
        mark_takeover(&mut controller.lock().snapshot, "人工核对");
        let before = controller.snapshot();
        let dismissed = controller.dismiss_takeover(None);
        assert!(dismissed.banner_dismissed);
        assert_eq!(dismissed.phase, PayFlowPhase::TakenOver);
        assert_eq!(dismissed.order_no, before.order_no);
        assert_eq!(dismissed.generation, before.generation);
        assert_eq!(controller.navigation.load(Ordering::Acquire), LIVE);
        assert!(controller.begin(None, false).is_err());
        assert!(!controller.latch_submission(generation, Action::Submit));
    }

    #[test]
    fn timeout_diagnostics_keep_route_status_and_redact_opaque_details() {
        let page: CashierPage = serde_json::from_value(serde_json::json!({
            "document_id": "fixture",
            "origin": "https://cashier.alipay.com",
            "pathname": "/cashier/token-for-fixture/checkout?secret=fixture-query#fixture-fragment",
            "stage": "stage2_cashier",
            "ready": false,
            "methods": ["花呗"],
        }))
        .unwrap();
        let fallback = Url::parse(
            "https://kyfw.12306.cn/otn/payOrder/init?account=fixture-query#fixture-fragment",
        )
        .unwrap();
        let from_page = timeout_diagnostic(Some(&page), Some(&fallback), 18421);
        assert!(from_page.contains("cashier.alipay.com/cashier/[已隐藏]/checkout（https）"));
        assert!(from_page.contains("识别阶段=stage2_cashier，可点击=否"));
        let from_fallback = timeout_diagnostic(None, Some(&fallback), 18421);
        assert!(from_fallback.contains("kyfw.12306.cn/otn/payOrder/init（https）"));
        for output in [&from_page, &from_fallback] {
            assert!(!output.contains("fixture") && !output.contains('?') && !output.contains('#'));
        }
        let logs = crate::log_hub::LogHub::default();
        logs.record(LogLevel::Warn, "payment", &from_page);
        let replay = logs.subscribe(tauri::ipc::Channel::new(|_| Ok(())));
        assert_eq!(replay[0].message, from_page);
        let unapproved = Url::parse("https://alipay.com.evil.test/cashier").unwrap();
        assert!(timeout_diagnostic(None, Some(&unapproved), 18421).contains("位置 未知"));
    }

    #[test]
    fn navigation_modes_separate_fixture_and_real_cashiers() {
        let controller = PayController::default();
        let generation = controller.begin(None, true).unwrap();
        let local = Url::parse("http://127.0.0.1:18421/mock-cashier/stage1").unwrap();
        let other = Url::parse("http://127.0.0.1:18421/risk-demo").unwrap();
        let live = Url::parse("https://cashier.alipay.com/").unwrap();
        assert!(controller.isolate(generation, true));
        assert!(controller.allows_navigation(&local, 18421));
        assert!(!controller.allows_navigation(&other, 18421));
        assert!(!controller.allows_navigation(&live, 18421));
        assert!(controller.isolate(generation, false));
        assert!(!controller.allows_navigation(&local, 18421));
        assert!(controller.allows_navigation(&live, 18421));
    }

    #[test]
    fn railway_checkout_can_advance_directly_to_the_warmed_cashier() {
        for step in [
            Step::RailwayConfirm,
            Step::RailwayCheckout,
            Step::Account,
            Step::Cashier,
        ] {
            assert!(step.accepts(Stage::Cashier));
        }
        assert!(Step::OrderList.accepts(Stage::OrderList));
        for stage in [
            Stage::RailwayConfirm,
            Stage::RailwayInsurance,
            Stage::RailwayCheckout,
            Stage::Account,
            Stage::Cashier,
        ] {
            assert!(!Step::OrderList.accepts(stage));
        }
        assert!(!Step::RailwayCheckout.accepts(Stage::RailwayConfirm));
        assert!(!Step::PaymentSubmitted.accepts(Stage::Cashier));
        assert!(!Step::Account.accepts(Stage::PaidDone));
    }

    #[test]
    fn rehearsal_uses_the_order_scoped_flow_with_one_insurance_stage() {
        let run = PaymentRun::Mock {
            settings: AutoPaySettings::default(),
            rehearsal: true,
        };
        assert!(run.is_mock() && run.is_rehearsal());
        assert!(run.initial_step() == Step::OrderList);
        assert_eq!(run.order_no(), REHEARSAL_ORDER);
        assert_eq!(run.amount(), Some(9.0));
        assert!(!Step::OrderList.accepts(Stage::RailwayInsurance));
        assert!(Step::RailwayConfirm.accepts(Stage::RailwayInsurance));
        assert!(Step::RailwayCheckout.accepts(Stage::RailwayInsurance));
        assert!(!Step::Cashier.accepts(Stage::RailwayInsurance));
    }

    #[test]
    fn cancellation_clears_only_the_matching_order_and_invalidates_its_generation() {
        let controller = PayController::default();
        let generation = controller.begin(Some("E-FIXTURE".into()), false).unwrap();
        assert!(!controller.clear_cancelled_order("E-OTHER", None, None));
        assert!(!controller.clear_cancelled_order("E-FIXTURE", Some(generation + 1), None));
        assert!(controller.clear_cancelled_order("E-FIXTURE", Some(generation), None));
        let snapshot = controller.snapshot();
        assert_eq!(snapshot.phase, PayFlowPhase::Idle);
        assert!(snapshot.order_no.is_none());
        assert!(snapshot.generation > generation);
        assert!(!controller.update(generation, PayFlowPhase::Stage2Cashier, "stale"));
    }
}
