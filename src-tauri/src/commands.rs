use std::{
    error::Error,
    fs::{self, File, OpenOptions},
    path::Path,
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant, SystemTime},
};

use core_12306::{
    Client12306, maintenance_window_notice, sample_tickets_with_count, validate_train_date,
};
use core_engine::{BookingEngine, EngineOptions, Storage};
use core_model::{
    AppStatusSnapshot, ClockStatus, EngineEvent, LogEntry, LogLevel, SessionStatus, Station,
    TaskState, TicketQueryParams, TicketQueryResult, unix_time_ms,
};
use tauri::{AppHandle, Manager, State, WebviewWindow, ipc::Channel};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    log_hub::LogHub,
    platform::{
        SHARED_USER_AGENT,
        cookie::{
            build_reqwest_client_from_cookies, filter_cookies_for_roots, read_cookies,
            read_real_user_agent,
        },
        profile::check_os_profile_support,
    },
    probe::{self, LoginWatch, ProbeState},
};

const STATION_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const SAMPLE_LIMIT: u32 = 10_000;

pub struct AppState {
    storage: Arc<Mutex<Storage>>,
    pub(crate) engine: Arc<BookingEngine>,
    pub(crate) notifier: core_notify::NotifyDispatcher,
    session: Mutex<SessionStatus>,
    pub(crate) session_update: AsyncMutex<()>,
    login_cookies: Mutex<Vec<cookie::Cookie<'static>>>,
    pending_login: Mutex<Option<PendingLogin>>,
    station_refresh: AsyncMutex<()>,
    profile_supported: bool,
    os_version: Option<String>,
    logs: Arc<LogHub>,
    _instance_lock: File,
}

#[derive(Debug, thiserror::Error)]
#[error("ShuntRail 已在运行，请勿同时打开多个实例")]
pub(crate) struct InstanceAlreadyRunning;

fn lock_instance(data_dir: &Path) -> Result<File, Box<dyn Error>> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join("shuntrail.instance.lock"))?;
    match lock.try_lock() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => Err(InstanceAlreadyRunning.into()),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

impl AppState {
    pub fn open(db_path: &Path, app: &AppHandle) -> Result<Self, Box<dyn Error>> {
        let data_dir = app.path().app_local_data_dir()?;
        fs::create_dir_all(&data_dir)?;
        let instance_lock = lock_instance(&data_dir)?;
        let support = check_os_profile_support();
        #[cfg(target_os = "windows")]
        let os_version = windows_version();
        #[cfg(not(target_os = "windows"))]
        let os_version = support.version;

        let storage = Arc::new(Mutex::new(Storage::open(db_path)?));
        let logs = Arc::new(LogHub::open(
            &app.path().app_local_data_dir()?.join("logs"),
        )?);
        let book_logs = logs.clone();
        let app = app.clone();
        let client = Client12306::new(build_reqwest_client_from_cookies(&[], SHARED_USER_AGENT)?);
        let secret_store = crate::platform::secret::KeyringSecretStore;
        if secret_store
            .migrate_notify_settings(&storage.lock().expect("storage lock"))
            .is_err()
        {
            logs.record(
                LogLevel::Warn,
                "notifications",
                "通知凭据迁移未完成，打开通知设置时将重试",
            );
        }
        let notifier = crate::platform::notify::dispatcher()?.with_secret_hydrator(
            move |secrets, settings| secret_store.hydrate_notify_secrets(secrets, settings),
        );
        let engine = Arc::new(
            BookingEngine::new(
                storage.clone(),
                client,
                EngineOptions::default(),
                move |update| {
                    book_logs.record(update.level, "booking", update.message);
                    if let Some(EngineEvent::OrderLocked { order_no, .. }) = update.event {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            crate::payment_commands::auto_start_for_order(app, order_no).await;
                        });
                    }
                },
            )
            .with_notify_dispatcher(notifier.clone())
            .with_cdn_automation(),
        );
        engine.recover_on_startup()?;
        engine.restore_cdn()?;
        let state = Self {
            storage,
            engine,
            notifier,
            logs,
            session: Mutex::new(SessionStatus::default()),
            session_update: AsyncMutex::new(()),
            login_cookies: Mutex::new(Vec::new()),
            pending_login: Mutex::new(None),
            station_refresh: AsyncMutex::new(()),
            profile_supported: support.supported,
            os_version,
            _instance_lock: instance_lock,
        };
        state
            .logs
            .record(LogLevel::Info, "app", "ShuntRail 后端已就绪");
        Ok(state)
    }

    pub fn start_background_tasks(&self) {
        let engine = Arc::downgrade(&self.engine);
        tauri::async_runtime::spawn(BookingEngine::maintain_cdn(engine.clone()));
        if self.engine.cdn_needs_warmup() {
            tauri::async_runtime::spawn(BookingEngine::warm_cdn_in_background(engine.clone()));
        }
        let logs = Arc::downgrade(&self.logs);
        tauri::async_runtime::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(15 * 60));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let (Some(engine), Some(logs)) = (engine.upgrade(), logs.upgrade()) else {
                    return;
                };
                match engine.sync_clock().await {
                    Ok(clock) => logs.record(
                        LogLevel::Info,
                        "clock",
                        format!(
                            "已自动校准 12306 服务器时间（偏移 {:+} ms，往返 {} ms）",
                            clock.offset_ms,
                            clock.rtt_ms.unwrap_or_default()
                        ),
                    ),
                    Err(_) => logs.record(
                        LogLevel::Debug,
                        "clock",
                        "暂时无法自动校准 12306 服务器时间，将稍后重试",
                    ),
                }
            }
        });
    }

    pub(crate) fn has_logged_in_session(&self) -> bool {
        let current = self.session.lock().expect("session lock");
        current.logged_in && !self.engine.session_expired()
    }

    pub fn clear_log_subscribers(&self) {
        self.logs.clear_subscribers();
    }

    pub(crate) fn record_login_warning(&self, message: &str) {
        self.logs.record(LogLevel::Warn, "session", message);
    }

    fn client(&self) -> Client12306 {
        self.engine.client()
    }

    pub(crate) async fn database<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Storage) -> core_engine::Result<T> + Send + 'static,
    ) -> Result<T, String> {
        let storage = self.storage.clone();
        tokio::task::spawn_blocking(move || operation(&mut storage.lock().expect("storage lock")))
            .await
            .map_err(|_| "Storage worker did not complete".to_owned())?
            .map_err(|error| error.to_string())
    }

    pub(crate) fn record_pay_log(&self, level: LogLevel, message: &str) {
        self.logs.record(level, "payment", message);
    }

    pub(crate) fn payment_session_cookies(&self) -> Vec<cookie::Cookie<'static>> {
        self.login_cookies
            .lock()
            .expect("login cookies lock")
            .clone()
    }

    pub(crate) fn retain_login_capture(
        &self,
        watch: Arc<LoginWatch>,
        captured: Arc<CapturedLogin>,
    ) {
        *self.pending_login.lock().expect("pending login lock") =
            Some(PendingLogin { watch, captured });
    }

    fn clear_login_capture(&self, watch: Option<&Arc<LoginWatch>>) {
        let mut pending = self.pending_login.lock().expect("pending login lock");
        if pending
            .as_ref()
            .is_some_and(|pending| watch.is_none_or(|watch| Arc::ptr_eq(watch, &pending.watch)))
        {
            *pending = None;
        }
    }

    fn replace_session(
        &self,
        client: Client12306,
        status: SessionStatus,
        cookies: Vec<cookie::Cookie<'static>>,
    ) -> Result<(), String> {
        let mut current = self.session.lock().expect("session lock");
        self.engine
            .replace_session(client, status.account_id.clone())
            .map_err(|error| error.to_string())?;
        *self.login_cookies.lock().expect("login cookies lock") = cookies;
        *current = status;
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn windows_version() -> Option<String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("cmd.exe")
        .args(["/C", "ver"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let version = String::from_utf8_lossy(&output.stdout);
    version.split_whitespace().find_map(|token| {
        let number = token.trim_matches(|ch: char| !ch.is_ascii_digit());
        (number.contains('.')
            && number
                .bytes()
                .all(|byte| byte.is_ascii_digit() || byte == b'.'))
        .then(|| number.to_owned())
    })
}

fn now_ms() -> i64 {
    unix_time_ms(SystemTime::now())
}

#[tauri::command]
#[specta::specta]
pub async fn get_app_status(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppStatusSnapshot, String> {
    let (client, mut session) = {
        let current = state.session.lock().expect("session lock");
        let mut session = current.clone();
        if state.engine.session_expired() {
            session.logged_in = false;
            session.account_id = None;
        }
        (state.client(), session)
    };
    let station_count = state.database(|storage| storage.station_count()).await?;
    let query_path = client.cached_query_path().await;
    let account = session.account_id.clone();
    let task_state = state
        .database(move |storage| {
            let tasks = storage.list_tasks()?;
            Ok([
                TaskState::UnknownResult,
                TaskState::LockedPendingPay,
                TaskState::NeedsTakeover,
                TaskState::Monitoring,
                TaskState::WaitlistActive,
                TaskState::Completed,
            ]
            .into_iter()
            .find(|state| {
                tasks.iter().any(|task| {
                    task.state == *state && account.as_deref() == Some(&task.config.account_id)
                })
            })
            .unwrap_or(TaskState::Idle))
        })
        .await?;
    session.login_window_open = app.get_webview_window("login").is_some();
    Ok(AppStatusSnapshot {
        platform: std::env::consts::OS.to_owned(),
        os_version: state.os_version.clone(),
        profile_supported: state.profile_supported,
        session,
        clock: state.engine.clock_status(),
        query_path,
        station_count,
        task_state,
        maintenance_notice: maintenance_window_notice(now_ms()).map(str::to_owned),
    })
}

#[tauri::command]
#[specta::specta]
pub async fn load_stations(state: State<'_, AppState>, force_refresh: bool) -> Result<u32, String> {
    let _refresh = state.station_refresh.lock().await;
    if !force_refresh {
        let (updated_at, count) = state
            .database(|storage| Ok((storage.stations_updated_at()?, storage.station_count()?)))
            .await?;
        if count > 0
            && updated_at
                .is_some_and(|time| (0..STATION_TTL_MS).contains(&now_ms().saturating_sub(time)))
        {
            state.logs.record(
                LogLevel::Debug,
                "stations",
                format!("已加载站点字典缓存（{count} 个站点）"),
            );
            return Ok(count);
        }
    }

    state
        .logs
        .record(LogLevel::Info, "stations", "正在刷新站点字典");
    let stations = state.client().fetch_stations().await.map_err(|error| {
        state
            .logs
            .record(LogLevel::Warn, "stations", "站点字典刷新失败");
        error.to_string()
    })?;
    let count = state
        .database(move |storage| {
            storage.save_stations(&stations, now_ms())?;
            storage.station_count()
        })
        .await?;
    state.logs.record(
        LogLevel::Success,
        "stations",
        format!("已加载站点字典并更新缓存（{count} 个站点）"),
    );
    Ok(count)
}

#[tauri::command]
#[specta::specta]
pub async fn search_stations(
    state: State<'_, AppState>,
    query: String,
    limit: u32,
) -> Result<Vec<Station>, String> {
    state
        .database(move |storage| storage.search_stations(&query, limit as usize))
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn query_tickets(
    state: State<'_, AppState>,
    params: TicketQueryParams,
) -> Result<TicketQueryResult, String> {
    state
        .logs
        .record(LogLevel::Info, "tickets", "正在查询 12306 余票");
    let result = state.engine.query_tickets(&params).await.map_err(|error| {
        state.logs.record(LogLevel::Warn, "tickets", "余票查询失败");
        error.to_string()
    })?;
    state.logs.record(
        LogLevel::Success,
        "tickets",
        format!(
            "余票查询完成，共 {} 趟列车，耗时 {} 毫秒",
            result.trains.len(),
            result.elapsed_ms
        ),
    );
    Ok((*result).clone())
}

#[tauri::command]
#[specta::specta]
pub async fn load_sample_tickets(
    state: State<'_, AppState>,
    train_date: String,
    count: u32,
) -> Result<TicketQueryResult, String> {
    validate_train_date(&train_date).map_err(|error| error.to_string())?;
    if count > SAMPLE_LIMIT {
        return Err(format!("Sample count must be at most {SAMPLE_LIMIT}"));
    }

    let started = Instant::now();
    let trains =
        tokio::task::spawn_blocking(move || sample_tickets_with_count(&train_date, count as usize))
            .await
            .map_err(|_| "Sample ticket worker did not complete".to_owned())?;
    state.logs.record(
        LogLevel::Info,
        "tickets",
        format!("已加载 {} 条离线车票样例", trains.len()),
    );
    Ok(TicketQueryResult {
        trains,
        query_path: "sample".to_owned(),
        elapsed_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
        server_time_ms: None,
        is_sample: true,
    })
}

#[tauri::command]
#[specta::specta]
pub async fn sync_server_clock(state: State<'_, AppState>) -> Result<ClockStatus, String> {
    let clock = state.engine.sync_clock().await.map_err(|error| {
        state.logs.record(LogLevel::Warn, "clock", "时钟校准失败");
        error.to_string()
    })?;
    state.logs.record(
        LogLevel::Success,
        "clock",
        "时钟校准完成，已对齐 12306 服务器时间",
    );
    Ok(clock)
}

#[tauri::command]
#[specta::specta]
pub async fn open_login_window(app: AppHandle, probe: State<'_, ProbeState>) -> Result<(), String> {
    probe::open_watched_login(&app, &probe)
        .await
        .map_err(|error| error.to_string())
}

#[derive(Clone)]
struct PendingLogin {
    watch: Arc<LoginWatch>,
    captured: Arc<CapturedLogin>,
}

pub(crate) struct CapturedLogin {
    cookies: Vec<cookie::Cookie<'static>>,
    user_agent: String,
}

pub(crate) async fn capture_login_session(window: WebviewWindow) -> Result<CapturedLogin, String> {
    let (cookies, user_agent) =
        tokio::join!(read_cookies(window.clone()), read_real_user_agent(window));
    Ok(CapturedLogin {
        cookies: filter_cookies_for_roots(
            cookies.map_err(|_| "无法读取 12306 登录窗口的会话")?,
            &["12306.cn"],
        ),
        // The persistent login window uses this exact UA if navigation interrupted the callback.
        user_agent: user_agent.unwrap_or_else(|_| SHARED_USER_AGENT.into()),
    })
}

pub(crate) async fn sync_login_session_from_window(
    app: &AppHandle,
    state: &AppState,
    window: WebviewWindow,
) -> Result<SessionStatus, String> {
    let watch = app.state::<ProbeState>().login_watch();
    let captured = capture_login_session(window).await?;
    sync_captured_login(app, state, &captured, watch.as_ref()).await
}

pub(crate) async fn sync_captured_login(
    app: &AppHandle,
    state: &AppState,
    captured: &CapturedLogin,
    watch: Option<&Arc<LoginWatch>>,
) -> Result<SessionStatus, String> {
    let _update = state.session_update.lock().await;
    let probe = app.state::<ProbeState>();
    let still_current = || watch.is_none_or(|watch| probe.is_current_login_watch(watch));
    if !still_current() {
        return Err("登录窗口已更换，请使用当前窗口".into());
    }
    if watch.is_some_and(|watch| watch.confirmed.load(Ordering::Acquire)) {
        state.clear_login_capture(watch);
        let mut status = state.session.lock().expect("session lock").clone();
        status.login_window_open = app.get_webview_window("login").is_some();
        return Ok(status);
    }
    if probe.payment.is_running() {
        return Err("支付流程运行期间无法切换登录态".into());
    }
    let CapturedLogin {
        cookies,
        user_agent,
    } = captured;
    if cookies.is_empty() {
        state.clear_login_capture(watch);
        return Ok(SessionStatus {
            login_window_open: app.get_webview_window("login").is_some(),
            last_checked_ms: Some(now_ms()),
            ..SessionStatus::default()
        });
    }
    let http = build_reqwest_client_from_cookies(cookies, user_agent)
        .map_err(|_| "无法建立 12306 会话")?;
    let client = state.client().with_http(http);
    let account = client.authenticated_account_id().await.map_err(|error| {
        tracing::warn!(error = %error, "12306 登录账号核对失败");
        "暂时无法确认 12306 登录账号，请稍后重试"
    })?;
    let status = SessionStatus {
        logged_in: account.is_some(),
        login_window_open: app.get_webview_window("login").is_some(),
        account_id: account.clone(),
        cookie_count: u32::try_from(cookies.len()).unwrap_or(u32::MAX),
        http_only_count: u32::try_from(
            cookies
                .iter()
                .filter(|cookie| cookie.http_only() == Some(true))
                .count(),
        )
        .unwrap_or(u32::MAX),
        last_checked_ms: Some(now_ms()),
    };
    if let Some(account) = account {
        // Keep the watcher identity stable while committing the newly authenticated session.
        let mut result = None;
        if !probe.commit_current_login(watch, || {
            let committed = state.replace_session(client, status.clone(), cookies.clone());
            if committed.is_ok()
                && let Some(watch) = watch
            {
                watch.confirmed.store(true, Ordering::Release);
            }
            result = Some(committed);
        }) {
            return Err("登录窗口已更换，请使用当前窗口".into());
        }
        result.expect("current login commit invoked")?;
        crate::payment_commands::spawn_login_credentials_check(app);
        let engine = state.engine.clone();
        let logs = state.logs.clone();
        tauri::async_runtime::spawn(async move {
            match engine.fetch_passengers(&account).await {
                Ok(passengers) => logs.record(
                    LogLevel::Success,
                    "session",
                    format!(
                        "12306 登录成功，已自动同步会话并预加载 {} 位乘车人",
                        passengers.len()
                    ),
                ),
                Err(_) => logs.record(
                    LogLevel::Info,
                    "session",
                    "12306 登录成功，已同步会话，乘车人将在启动任务时补拉",
                ),
            }
        });
    }
    state.clear_login_capture(watch);
    Ok(status)
}

#[tauri::command]
#[specta::specta]
pub async fn sync_login_session(
    app: AppHandle,
    state: State<'_, AppState>,
    probe: State<'_, ProbeState>,
) -> Result<SessionStatus, String> {
    if let Some(window) = app.get_webview_window("login") {
        let watch = probe.login_watch();
        let mut status = sync_login_session_from_window(&app, &state, window.clone()).await?;
        if status.logged_in {
            probe::close_confirmed_login(&app, &window, watch.as_ref());
        }
        status.login_window_open = app.get_webview_window("login").is_some();
        return Ok(status);
    }
    let pending = state
        .pending_login
        .lock()
        .expect("pending login lock")
        .clone();
    if let Some(pending) = pending {
        if probe.is_current_login_watch(&pending.watch) {
            return sync_captured_login(&app, &state, &pending.captured, Some(&pending.watch))
                .await;
        }
        state.clear_login_capture(Some(&pending.watch));
    }
    let _update = state.session_update.lock().await;
    let previous = state.session.lock().expect("session lock").clone();
    if !previous.logged_in && state.payment_session_cookies().is_empty() {
        return Err("请先点击「登录 12306」完成登录".into());
    }
    let client = state.client();
    let logged_in = client
        .check_user()
        .await
        .map_err(|_| "暂时无法确认 12306 登录态，请稍后重试")?;
    let mut status = SessionStatus {
        logged_in,
        login_window_open: app.get_webview_window("login").is_some(),
        last_checked_ms: Some(now_ms()),
        ..previous.clone()
    };
    let was_expired = state.engine.session_expired();
    if !logged_in && !probe.payment.is_running() {
        let http = build_reqwest_client_from_cookies(&[], SHARED_USER_AGENT)
            .map_err(|_| "无法清除已失效的 12306 会话")?;
        status.cookie_count = 0;
        status.http_only_count = 0;
        status.account_id = None;
        state.replace_session(client.with_http(http), status.clone(), Vec::new())?;
    } else if logged_in && was_expired && !probe.payment.is_running() {
        state.replace_session(client, status.clone(), state.payment_session_cookies())?;
    } else {
        *state.session.lock().expect("session lock") = status.clone();
    }
    if logged_in && (!previous.logged_in || was_expired) {
        crate::payment_commands::spawn_login_credentials_check(&app);
    }
    Ok(status)
}

#[tauri::command]
#[specta::specta]
pub async fn logout_session(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<SessionStatus, String> {
    let _update = state.session_update.lock().await;
    if app.state::<ProbeState>().payment.is_running() {
        return Err("支付流程运行期间无法退出登录".into());
    }
    let http = build_reqwest_client_from_cookies(&[], SHARED_USER_AGENT)
        .map_err(|error| error.to_string())?;
    app.state::<ProbeState>().clear_login_watch();
    state.clear_login_capture(None);
    let status = SessionStatus {
        login_window_open: app.get_webview_window("login").is_some(),
        ..SessionStatus::default()
    };
    state.replace_session(state.client().with_http(http), status.clone(), Vec::new())?;
    state
        .logs
        .record(LogLevel::Info, "session", "已清除本地登录态，恢复匿名会话");
    Ok(status)
}

#[tauri::command]
#[specta::specta]
pub fn subscribe_logs(
    state: State<'_, AppState>,
    on_log: Channel<LogEntry>,
) -> Result<Vec<LogEntry>, String> {
    Ok(state.logs.subscribe(on_log))
}

#[tauri::command]
#[specta::specta]
pub async fn export_diagnostic_logs(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let folder = app
        .path()
        .app_local_data_dir()
        .map_err(|_| "无法定位本机日志目录".to_owned())?
        .join("logs");
    let logs = state.logs.clone();
    tokio::task::spawn_blocking(move || logs.export(&folder))
        .await
        .map_err(|_| "日志导出未完成".to_owned())?
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|_| "无法导出本机诊断日志".to_owned())
}

#[cfg(test)]
mod instance_tests {
    use super::lock_instance;

    #[test]
    fn instance_lock_prevents_a_second_storage_owner() {
        let data = tempfile::tempdir().unwrap();
        let first = lock_instance(data.path()).unwrap();
        assert_eq!(
            lock_instance(data.path()).unwrap_err().to_string(),
            "ShuntRail 已在运行，请勿同时打开多个实例"
        );
        drop(first);
        assert!(lock_instance(data.path()).is_ok());
    }
}
