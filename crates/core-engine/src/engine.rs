mod cdn;
mod keepalive;
mod payment;
mod strategies;
pub use payment::AuthorizedPayment;
mod waitlist;

use std::{
    collections::{HashMap, HashSet},
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
    time::{Duration, Instant, SystemTime},
};

use core_12306::{
    Client12306, ConfirmQueueOutcome, WaitOrderOutcome, maintenance_ends_at_ms,
    maintenance_window_notice, validate_not_past_date,
};
use core_cdn::{CdnPool, PoolOptions};
use core_model::{
    ClockStatus, CoreError, EngineEvent, LogLevel, OrderIntent, OrderIntentStatus, Passenger,
    ReconcileOutcome, SeatAvailability, SeatType, TaskConfig, TaskRecord, TaskState,
    TicketQueryParams, TicketQueryResult, TrainStop, TrainTicket, UnpaidOrder, WaitlistState,
    unix_time_ms,
};
use core_notify::NotifyDispatcher;
use dashmap::DashMap;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{
    Result, Storage, StorageError,
    budget::{RequestBudget, jittered_delay},
    clock::MonotonicClock,
    storage::{ACCOUNT_PAUSED, BeginConfirm, WAITLIST_INTENT},
};

const CREDENTIAL_MAX_AGE_MS: i64 = 15 * 60 * 1000;
const WAITING_FOR_SALE: &str = "等待起售时间到达…";

pub struct EngineOptions {
    pub request_spacing: Duration,
    pub wait_attempts: usize,
    pub wait_interval: Duration,
    pub clock_samples: usize,
    pub keepalive_interval: Duration,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            request_spacing: Duration::from_millis(250),
            wait_attempts: 20,
            wait_interval: Duration::from_millis(1500),
            clock_samples: 5,
            keepalive_interval: Duration::from_secs(240),
        }
    }
}

pub struct EngineUpdate {
    pub level: LogLevel,
    pub message: String,
    pub event: Option<EngineEvent>,
}

#[derive(Clone)]
struct Session {
    revision: u64,
    expired: bool,
    account_id: Option<String>,
    fetched_at_ms: Option<i64>,
    client: Client12306,
}

impl Session {
    fn active_account(&self) -> Result<&str> {
        self.account_id
            .as_deref()
            .filter(|_| !self.expired)
            .ok_or(StorageError::Conflict("请先登录 12306 并同步铁路账号"))
    }

    fn require_account(&self, account: &str) -> Result<()> {
        if self.active_account()? == account {
            Ok(())
        } else {
            Err(StorageError::Conflict("该记录不属于当前登录的铁路账号"))
        }
    }

    fn require_task_account(&self, account: &str) -> Result<()> {
        // Loopback fixtures exercise independent worker lanes with a shared mock client.
        if !self.expired
            && self.client.is_loopback()
            && self.account_id.as_deref() == Some("default")
        {
            return Ok(());
        }
        self.require_account(account)
    }
}

enum NormalAttempt {
    Rejected,
    Defer,
    Stop,
}

struct RunningTask {
    generation: u64,
    cancel: CancellationToken,
}

pub struct BookingEngine {
    storage: Arc<Mutex<Storage>>,
    session: Mutex<Session>,
    clock: Mutex<MonotonicClock>,
    clock_changed: Notify,
    budget: Arc<RequestBudget>,
    cdn: Arc<CdnPool>,
    saved_cdn_version: AtomicU64,
    cdn_refresh: AsyncMutex<Option<Instant>>,
    cdn_automation: bool,
    account_locks: DashMap<String, Arc<AsyncMutex<()>>>,
    group_locks: DashMap<String, Arc<AsyncMutex<()>>>,
    notifier: Option<NotifyDispatcher>,
    running: Mutex<HashMap<String, RunningTask>>,
    passenger_refresh: AsyncMutex<()>,
    keepalive_started: AtomicBool,
    options: EngineOptions,
    emit: Box<dyn Fn(EngineUpdate) + Send + Sync>,
}

impl BookingEngine {
    pub fn new(
        storage: Arc<Mutex<Storage>>,
        client: Client12306,
        options: EngineOptions,
        emit: impl Fn(EngineUpdate) + Send + Sync + 'static,
    ) -> Self {
        let budget = Arc::new(RequestBudget::new(options.request_spacing));
        let cdn = Arc::new(CdnPool::new(PoolOptions::default()));
        Self {
            storage,
            session: Mutex::new(Session {
                revision: 0,
                expired: false,
                account_id: client.is_loopback().then(|| "default".to_owned()),
                fetched_at_ms: None,
                client: client
                    .with_request_gate(budget.clone())
                    .with_cdn_pool(cdn.clone()),
            }),
            clock: Mutex::new(MonotonicClock::default()),
            clock_changed: Notify::new(),
            budget,
            cdn,
            saved_cdn_version: AtomicU64::new(0),
            cdn_refresh: AsyncMutex::new(None),
            cdn_automation: false,
            account_locks: DashMap::new(),
            group_locks: DashMap::new(),
            notifier: None,
            running: Mutex::new(HashMap::new()),
            passenger_refresh: AsyncMutex::new(()),
            keepalive_started: AtomicBool::new(false),
            options,
            emit: Box::new(emit),
        }
    }

    pub fn replace_client(&self, client: Client12306) {
        let mut session = self.session.lock().expect("engine session lock");
        self.replace_session_client(&mut session, client);
    }

    pub fn replace_session(&self, client: Client12306, account_id: Option<String>) -> Result<()> {
        let stopped = {
            let mut session = self.session.lock().expect("engine session lock");
            let stopped = if session.account_id != account_id {
                if let Some(previous) = session.account_id.as_deref() {
                    self.stop_monitoring_tasks(Some("已切换或退出铁路账号"), Some(previous))?
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            session.account_id = account_id;
            self.replace_session_client(&mut session, client);
            stopped
        };
        self.report_stopped_tasks(&stopped, "已切换或退出铁路账号，已停止原账号的监控任务");
        Ok(())
    }

    fn replace_session_client(&self, session: &mut Session, client: Client12306) {
        session.revision += 1;
        session.expired = false;
        session.fetched_at_ms = None;
        session.client = client
            .with_request_gate(self.budget.clone())
            .with_cdn_pool(self.cdn.clone());
    }

    pub fn active_account_id(&self) -> Result<String> {
        let session = self.session.lock().expect("engine session lock");
        session.active_account().map(str::to_owned)
    }

    pub fn session_expired(&self) -> bool {
        self.session.lock().expect("engine session lock").expired
    }

    pub fn client(&self) -> Client12306 {
        self.session().client
    }

    fn session(&self) -> Session {
        self.session.lock().expect("engine session lock").clone()
    }

    pub fn clock_status(&self) -> ClockStatus {
        self.clock.lock().expect("engine clock lock").status()
    }

    pub async fn sync_clock(&self) -> std::result::Result<ClockStatus, CoreError> {
        let status = self
            .client()
            .sync_clock_multi_sample(self.options.clock_samples)
            .await?;
        self.clock.lock().expect("engine clock lock").update(status);
        self.clock_changed.notify_waiters();
        Ok(status)
    }

    pub async fn query_tickets(
        &self,
        params: &TicketQueryParams,
    ) -> std::result::Result<Arc<TicketQueryResult>, CoreError> {
        let session = self.session();
        self.budget
            .query(&session.client, session.revision, params)
            .await
    }

    pub async fn query_train_stops(
        &self,
        train_no: &str,
        from_station: &str,
        to_station: &str,
        depart_date: &str,
    ) -> Result<Vec<TrainStop>> {
        self.query_train_stops_with_client(
            &self.client(),
            train_no,
            from_station,
            to_station,
            depart_date,
        )
        .await
    }

    async fn query_train_stops_with_client(
        &self,
        client: &Client12306,
        train_no: &str,
        from_station: &str,
        to_station: &str,
        depart_date: &str,
    ) -> Result<Vec<TrainStop>> {
        let mut stops = client
            .query_train_stops(train_no, from_station, to_station, depart_date)
            .await?;
        if stops.iter().any(|stop| stop.station_code.is_none()) {
            let stations = self.storage.lock().expect("storage lock").load_stations()?;
            let mut codes = HashMap::new();
            for station in stations {
                codes
                    .entry(station.name)
                    .and_modify(|code| *code = None)
                    .or_insert(Some(station.telecode));
            }
            for stop in stops.iter_mut().filter(|stop| stop.station_code.is_none()) {
                stop.station_code = codes.get(&stop.station_name).cloned().flatten();
            }
        }
        Ok(stops)
    }

    pub fn recover_on_startup(&self) -> Result<u32> {
        let count = self
            .storage
            .lock()
            .expect("storage lock")
            .recover_on_startup()?;
        if count > 0 {
            self.report(
                LogLevel::Warn,
                format!("进程重启前存在 {count} 条待确认的下单记录，已进入防重保护态"),
                None,
            );
        }
        Ok(count)
    }

    pub fn list_tasks(&self) -> Result<Vec<TaskRecord>> {
        self.storage.lock().expect("storage lock").list_tasks()
    }

    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>> {
        self.storage.lock().expect("storage lock").get_task(id)
    }

    pub fn list_order_intents(&self, limit: u32) -> Result<Vec<OrderIntent>> {
        self.storage
            .lock()
            .expect("storage lock")
            .list_order_intents(limit)
    }

    pub fn list_account_order_intents(
        &self,
        account: &str,
        limit: u32,
    ) -> Result<Vec<OrderIntent>> {
        let session = self.session.lock().expect("engine session lock");
        session.require_account(account)?;
        self.storage
            .lock()
            .expect("storage lock")
            .list_account_order_intents(account, limit)
    }

    pub fn create_task(&self, mut config: TaskConfig) -> Result<TaskRecord> {
        let session = self.session.lock().expect("engine session lock");
        session.require_task_account(&config.account_id)?;
        validate_config(&config, &session.client.today_cst())?;
        config
            .train_types
            .iter_mut()
            .for_each(|kind| kind.make_ascii_uppercase());
        let at = now();
        let task = TaskRecord {
            id: Uuid::new_v4().to_string(),
            group_id: config.group_id.clone(),
            config,
            state: TaskState::Idle,
            generation: 0,
            last_order_no: None,
            waitlist_state: WaitlistState::None,
            last_waitlist_no: None,
            last_waitlist_success_rate: None,
            last_message: None,
            attempts: 0,
            created_at_ms: at,
            updated_at_ms: at,
        };
        self.storage
            .lock()
            .expect("storage lock")
            .save_task(&task)?;
        drop(session);
        self.task_event(&task, "已创建订票任务");
        Ok(task)
    }

    pub fn update_task(&self, id: &str, mut config: TaskConfig) -> Result<TaskRecord> {
        let session = self.session.lock().expect("engine session lock");
        session.require_task_account(&config.account_id)?;
        validate_config(&config, &session.client.today_cst())?;
        config
            .train_types
            .iter_mut()
            .for_each(|kind| kind.make_ascii_uppercase());
        let task = {
            let running = self.running.lock().expect("running tasks lock");
            let db = self.storage.lock().expect("storage lock");
            let mut task = required_task(&db, id)?;
            session.require_task_account(&task.config.account_id)?;
            if task.config.account_id != config.account_id {
                return Err(StorageError::Conflict("不能更改任务所属的铁路账号"));
            }
            ensure_editable(&db, &task)?;
            task.group_id.clone_from(&config.group_id);
            task.config = config;
            task.waitlist_state = WaitlistState::None;
            task.last_waitlist_success_rate = None;
            task.state = TaskState::Idle;
            task.generation += 1;
            task.last_message = None;
            task.updated_at_ms = now();
            db.save_task(&task)?;
            if let Some(worker) = running.get(id) {
                worker.cancel.cancel();
            }
            task
        };
        drop(session);
        self.task_event(&task, "已更新任务配置");
        Ok(task)
    }

    pub fn delete_task(&self, id: &str) -> Result<()> {
        let session = self.session.lock().expect("engine session lock");
        let running = self.running.lock().expect("running tasks lock");
        let db = self.storage.lock().expect("storage lock");
        let task = required_task(&db, id)?;
        session.require_task_account(&task.config.account_id)?;
        ensure_editable(&db, &task)?;
        db.delete_task(id)?;
        if let Some(worker) = running.get(id) {
            worker.cancel.cancel();
        }
        Ok(())
    }

    pub fn cached_passengers(&self, account_id: &str) -> Result<Vec<Passenger>> {
        let session = self.session.lock().expect("engine session lock");
        session.require_account(account_id)?;
        self.storage
            .lock()
            .expect("storage lock")
            .cached_passengers(account_id)
    }

    pub async fn fetch_passengers(&self, account_id: &str) -> Result<Vec<Passenger>> {
        let _refresh = self.passenger_refresh.lock().await;
        let session = self.session();
        session.require_account(account_id)?;
        match self.refresh_passengers(&session, account_id).await {
            Err(error @ StorageError::Railway(CoreError::Maintenance(_))) => {
                let cached = self.cached_passengers(account_id)?;
                if cached.is_empty() {
                    return Err(error);
                }
                self.report(LogLevel::Warn, format!(
                    "12306 当前处于夜间维护时段，已加载上次缓存的 {} 位乘车人用于预配置任务（将在维护结束后自动刷新凭据）",
                    cached.len()
                ), None);
                Ok(cached)
            }
            result => result,
        }
    }

    async fn refresh_passengers(
        &self,
        session: &Session,
        account_id: &str,
    ) -> Result<Vec<Passenger>> {
        let passengers = session.client.fetch_passengers().await;
        let mut current = self.session.lock().expect("engine session lock");
        if current.revision != session.revision {
            return Err(StorageError::Conflict(
                "查询乘车人期间 12306 登录态已变化，请重试",
            ));
        }
        let passengers = passengers?;
        current.fetched_at_ms = Some(session.client.wall_time_ms());
        self.storage
            .lock()
            .expect("storage lock")
            .save_cached_passengers(account_id, &passengers)?;
        Ok(passengers)
    }

    fn passenger_credentials_ready(
        &self,
        session: &Session,
        passengers: &[Passenger],
        require_fresh: bool,
    ) -> Result<bool> {
        let current = self.session.lock().expect("engine session lock");
        if current.revision != session.revision || current.expired {
            return Err(StorageError::Conflict("铁路登录态已变化，请重新登录"));
        }
        let fresh = current.fetched_at_ms.is_some_and(|fetched| {
            (0..CREDENTIAL_MAX_AGE_MS)
                .contains(&session.client.wall_time_ms().saturating_sub(fetched))
        });
        Ok((!require_fresh || fresh) && session.client.has_passenger_credentials(passengers))
    }

    async fn ensure_passenger_credentials(
        &self,
        session: &Session,
        account_id: &str,
        passengers: &[Passenger],
        require_fresh: bool,
    ) -> Result<()> {
        if self.passenger_credentials_ready(session, passengers, require_fresh)? {
            return Ok(());
        }
        let _refresh = self.passenger_refresh.lock().await;
        if self.passenger_credentials_ready(session, passengers, require_fresh)? {
            return Ok(());
        }
        self.report(LogLevel::Info, "正在从 12306 刷新乘车人凭据", None);
        if let Err(error) = self.refresh_passengers(session, account_id).await {
            return match error {
                StorageError::Railway(CoreError::Maintenance(_)) => Err(error),
                StorageError::Railway(_) => {
                    Err(StorageError::Conflict(MISSING_PASSENGER_CREDENTIALS))
                }
                _ => Err(error),
            };
        }
        if self.passenger_credentials_ready(session, passengers, require_fresh)? {
            Ok(())
        } else {
            Err(StorageError::Conflict(MISSING_PASSENGER_CREDENTIALS))
        }
    }

    async fn refresh_scheduled_credentials(
        &self,
        task: &TaskRecord,
        session: &Session,
    ) -> Result<()> {
        for attempt in 0..2 {
            let result = tokio::time::timeout(
                Duration::from_secs(8),
                self.ensure_passenger_credentials(
                    session,
                    &task.config.account_id,
                    &task.config.passengers,
                    true,
                ),
            )
            .await
            .unwrap_or(Err(StorageError::Conflict(MISSING_PASSENGER_CREDENTIALS)));
            if attempt == 1
                || result.is_ok()
                || matches!(
                    result,
                    Err(StorageError::Railway(CoreError::Maintenance(_)))
                )
                || self.session().revision != session.revision
            {
                return result;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        unreachable!("two bounded refresh attempts")
    }

    pub async fn start_task(self: &Arc<Self>, id: &str) -> Result<TaskRecord> {
        let session = self.session();
        let today = session.client.today_cst();
        let original = {
            let running = self.running.lock().expect("running tasks lock");
            let db = self.storage.lock().expect("storage lock");
            let task = required_task(&db, id)?;
            session.require_task_account(&task.config.account_id)?;
            validate_config(&task.config, &today)?;
            if is_running_task(&running, &task) {
                return Ok(task);
            }
            ensure_task_startable(&db, &task)?;
            task
        };
        if session.expired {
            return Err(StorageError::Conflict("12306 登录态已失效，请重新登录"));
        }
        let defer_refresh = maintenance_window_notice(session.client.wall_time_ms()).is_some()
            && original
                .config
                .sale_start_at_ms
                .is_some_and(|target| !self.time_until(target).is_zero())
            && !session
                .client
                .has_passenger_credentials(&original.config.passengers);
        if !defer_refresh {
            self.ensure_passenger_credentials(
                &session,
                &original.config.account_id,
                &original.config.passengers,
                false,
            )
            .await?;
        }
        let (task, cancel) = {
            let active_session = self.session.lock().expect("engine session lock");
            if active_session.revision != session.revision || active_session.expired {
                return Err(StorageError::Conflict(
                    "12306 登录态已变化，请确认登录后重新启动任务",
                ));
            }
            let mut running = self.running.lock().expect("running tasks lock");
            let db = self.storage.lock().expect("storage lock");
            let mut task = required_task(&db, id)?;
            if is_running_task(&running, &task) {
                return Ok(task);
            }
            if task.generation != original.generation {
                return Err(StorageError::Conflict("任务已变更，请重新启动"));
            }
            ensure_task_startable(&db, &task)?;
            task.generation += 1;
            task.state = TaskState::Monitoring;
            task.last_message = task
                .config
                .sale_start_at_ms
                .filter(|target| !self.time_until(*target).is_zero())
                .map(|_| WAITING_FOR_SALE.to_owned());
            task.updated_at_ms = now();
            db.save_task(&task)?;
            let cancel = CancellationToken::new();
            running.insert(
                task.id.clone(),
                RunningTask {
                    generation: task.generation,
                    cancel: cancel.clone(),
                },
            );
            (task, cancel)
        };

        self.task_event(
            &task,
            task.last_message.as_deref().unwrap_or("已启动余票监控"),
        );
        if defer_refresh {
            self.report(
                LogLevel::Info,
                "任务已进入待起售倒计时，将在维护结束及开售前自动补拉乘车人凭据",
                None,
            );
        }
        self.start_keepalive();
        let engine = self.clone();
        let work = task.clone();
        tokio::spawn(async move {
            if engine.run_task(&work, &cancel).await.is_err() {
                engine.stop_on_worker_error(&work);
            }
            let mut running = engine.running.lock().expect("running tasks lock");
            if running
                .get(&work.id)
                .is_some_and(|worker| worker.generation == work.generation)
            {
                running.remove(&work.id);
            }
        });
        Ok(task)
    }

    pub fn stop_task(&self, id: &str) -> Result<TaskRecord> {
        let task = {
            let session = self.session.lock().expect("engine session lock");
            let running = self.running.lock().expect("running tasks lock");
            let mut storage = self.storage.lock().expect("storage lock");
            let task = required_task(&storage, id)?;
            session.require_task_account(&task.config.account_id)?;
            let task = storage.stop_task(id)?;
            if let Some(worker) = running.get(id) {
                worker.cancel.cancel();
            }
            task
        };
        if task.state == TaskState::UnknownResult {
            self.unknown_event(&task, "已停止任务，提交结果仍需核对");
        } else {
            self.task_event(&task, "已停止任务");
        }
        Ok(task)
    }

    pub fn stop_all_tasks(&self) -> Result<u32> {
        let stopped = {
            let session = self.session.lock().expect("engine session lock");
            let Some(account) = session.account_id.as_deref() else {
                return Ok(0);
            };
            self.stop_monitoring_tasks(None, Some(account))?
        };
        self.report_stopped_tasks(&stopped, "已停止任务");
        Ok(u32::try_from(stopped.len()).unwrap_or(u32::MAX))
    }

    fn stop_monitoring_tasks(
        &self,
        reason: Option<&str>,
        account: Option<&str>,
    ) -> Result<Vec<TaskRecord>> {
        let running = self.running.lock().expect("running tasks lock");
        let mut db = self.storage.lock().expect("storage lock");
        let mut stopped = Vec::new();
        for task in db.list_tasks()?.into_iter().filter(|task| {
            task.state == TaskState::Monitoring
                && account.is_none_or(|account| task.config.account_id == account)
        }) {
            let updated = db.stop_task_with_reason(&task.id, reason)?;
            if let Some(worker) = running.get(&task.id) {
                worker.cancel.cancel();
            }
            stopped.push(updated);
        }
        Ok(stopped)
    }

    fn report_stopped_tasks(&self, tasks: &[TaskRecord], message: &str) {
        for task in tasks {
            if task.state == TaskState::UnknownResult {
                self.unknown_event(task, "已停止任务，提交结果仍需核对");
            } else {
                self.task_event(task, message);
            }
        }
    }

    async fn guard_passenger_credentials(
        &self,
        task: &TaskRecord,
        cancel: &CancellationToken,
        session: &Session,
    ) -> Result<bool> {
        if maintenance_window_notice(session.client.wall_time_ms()).is_some() {
            return Ok(false);
        }
        let refresh = async {
            if task.config.sale_start_at_ms.is_some() {
                self.refresh_scheduled_credentials(task, session).await
            } else {
                self.ensure_passenger_credentials(
                    session,
                    &task.config.account_id,
                    &task.config.passengers,
                    false,
                )
                .await
            }
        };
        let Some(result) = cancellable(cancel, refresh).await else {
            return Ok(false);
        };
        if self.session().revision != session.revision {
            return Ok(false);
        }
        if matches!(
            result,
            Err(StorageError::Railway(CoreError::Maintenance(_)))
        ) {
            return Ok(false);
        }
        if result.is_err() {
            self.block_task(task, MISSING_PASSENGER_CREDENTIALS)?;
            return Ok(false);
        }
        Ok(self.is_current(task)? && !cancel.is_cancelled())
    }

    async fn run_task(
        self: &Arc<Self>,
        task: &TaskRecord,
        cancel: &CancellationToken,
    ) -> Result<()> {
        if let Some(target) = task.config.sale_start_at_ms
            && !self.wait_for_sale(task, target, cancel).await
        {
            return Ok(());
        }
        let mut hydrate_before_query = task.config.sale_start_at_ms.is_some()
            || maintenance_window_notice(self.client().wall_time_ms()).is_some();
        if !self.wait_for_railway_service(cancel).await {
            return Ok(());
        }
        if task.last_message.as_deref() == Some(WAITING_FOR_SALE) {
            let updated = {
                let db = self.storage.lock().expect("storage lock");
                let Some(mut current) = db.get_task(&task.id)? else {
                    return Ok(());
                };
                if current.generation != task.generation
                    || current.state != TaskState::Monitoring
                    || cancel.is_cancelled()
                {
                    return Ok(());
                }
                current.last_message = None;
                current.updated_at_ms = now();
                db.save_task(&current)?;
                current
            };
            self.task_event(&updated, "起售时间已到，开始查询余票");
        }
        let mut train_watch = strategies::TrainWatch::default();
        while !cancel.is_cancelled() && self.is_current(task)? {
            let was_in_maintenance =
                maintenance_window_notice(self.client().wall_time_ms()).is_some();
            if !self.wait_for_railway_service(cancel).await {
                return Ok(());
            }
            if hydrate_before_query || was_in_maintenance {
                if !self
                    .guard_passenger_credentials(task, cancel, &self.session())
                    .await?
                {
                    continue;
                }
                hydrate_before_query = false;
            }
            if self.monitor_round(task, cancel, &mut train_watch).await? {
                return Ok(());
            }
            if cancellable(
                cancel,
                tokio::time::sleep(jittered_delay(
                    task.config.poll_interval_ms,
                    task.config.jitter_ms,
                )),
            )
            .await
            .is_none()
            {
                return Ok(());
            }
        }
        Ok(())
    }

    fn is_current(&self, task: &TaskRecord) -> Result<bool> {
        Ok(self
            .storage
            .lock()
            .expect("storage lock")
            .get_task(&task.id)?
            .is_some_and(|current| {
                current.generation == task.generation && current.state == TaskState::Monitoring
            }))
    }

    fn account_lock(&self, account: &str) -> Arc<AsyncMutex<()>> {
        self.account_locks
            .entry(account.to_owned())
            .or_default()
            .clone()
    }

    async fn attempt_normal(
        &self,
        task: &TaskRecord,
        cancel: &CancellationToken,
        session: &Session,
        train: &TrainTicket,
        seat: SeatType,
        passenger_count: usize,
    ) -> Result<NormalAttempt> {
        let account = &task.config.account_id;
        let Some(_guards) = self.lock_submission(task, cancel).await else {
            return Ok(NormalAttempt::Stop);
        };
        if !self.is_current(task)? {
            return Ok(NormalAttempt::Stop);
        }
        if self.pause_if_account_locked(account)? {
            return Ok(NormalAttempt::Stop);
        }
        if self.group_satisfied(task, false)? {
            self.block_task(task, "替代组已取得结果，已停止本任务")?;
            return Ok(NormalAttempt::Stop);
        }
        if self.session().revision != session.revision {
            return Ok(NormalAttempt::Defer);
        }
        if self
            .storage
            .lock()
            .expect("storage lock")
            .has_active_intents(account)?
        {
            self.block_task(task, "账号有待核对订单，已阻止新的下单请求")?;
            return Ok(NormalAttempt::Stop);
        }

        if !self
            .guard_passenger_credentials(task, cancel, session)
            .await?
        {
            return Ok(NormalAttempt::Defer);
        }
        let client = &session.client;
        let selected = &task.config.passengers[..passenger_count];
        if selected.len() < task.config.passengers.len() {
            self.report(LogLevel::Info,
                format!("余票不足（余 {passenger_count} 张），按优先级部分提交前 {passenger_count} 位乘车人"), None);
        }
        let prepare = async {
            let passengers = client.prepare_passengers(selected, seat, train).await?;
            client
                .submit_order_request(train, task.config.purpose_code)
                .await?;
            let context = client.init_dc(train).await?;
            let capabilities = client.check_order_info(&passengers, &context).await?;
            let queue = client.get_queue_count(train, &passengers, &context).await?;
            Ok::<_, CoreError>((passengers, context, capabilities, queue))
        };
        let Some(prepared) = cancellable(cancel, prepare).await else {
            return Ok(NormalAttempt::Stop);
        };
        let (passengers, context, capabilities, queue) = match prepared {
            Ok(value) => value,
            Err(CoreError::InvalidData(_) | CoreError::InvalidInput(_)) => {
                self.stop_on_worker_error(task);
                return Ok(NormalAttempt::Stop);
            }
            Err(CoreError::Rejected(_)) => return Ok(NormalAttempt::Rejected),
            Err(_) => {
                self.report(LogLevel::Warn, "预订准备未通过，将继续监控余票", None);
                return Ok(NormalAttempt::Defer);
            }
        };

        let at = now();
        let mut intent = OrderIntent {
            id: Uuid::new_v4().to_string(),
            task_id: task.id.clone(),
            account_id: account.clone(),
            intent_type: "normal_booking".into(),
            status: OrderIntentStatus::ConfirmSent,
            order_no: None,
            train_code: train.train_code.clone(),
            train_date: train.query_date.clone(),
            from_station: train.from_station_code.clone(),
            to_station: train.to_station_code.clone(),
            from_station_name: Some(train.from_station_name.clone()),
            to_station_name: Some(train.to_station_name.clone()),
            seat_type: seat,
            waitlist_candidates: Vec::new(),
            passenger_names: selected
                .iter()
                .map(|passenger| passenger.name.clone())
                .collect(),
            reason: None,
            created_at_ms: at,
            updated_at_ms: at,
        };
        let boundary = {
            let session_state = self.session.lock().expect("engine session lock");
            if cancel.is_cancelled() || session_state.revision != session.revision {
                return Ok(if cancel.is_cancelled() {
                    NormalAttempt::Stop
                } else {
                    NormalAttempt::Defer
                });
            }
            self.storage
                .lock()
                .expect("storage lock")
                .begin_confirm(task.generation, &intent)?
        };
        match boundary {
            BeginConfirm::Ready => (),
            BeginConfirm::StaleTask => return Ok(NormalAttempt::Stop),
            BeginConfirm::AccountLocked => {
                self.pause_if_account_locked(account)?;
                return Ok(NormalAttempt::Stop);
            }
            BeginConfirm::AccountBlocked => {
                self.block_task(task, "账号有待核对订单，已阻止新的下单请求")?;
                return Ok(NormalAttempt::Stop);
            }
        }

        self.report(
            LogLevel::Info,
            format!("已保存{}下单记录，正在提交排队", seat.display_name_zh()),
            None,
        );
        let confirmation = client.confirm_single_for_queue(
            &passengers,
            &context,
            &queue,
            &capabilities,
            &task.config.seat_preference,
        );
        match cancellable(cancel, confirmation).await {
            Some(Ok(ConfirmQueueOutcome::Accepted)) => {
                if self
                    .settle(task, &mut intent, OrderIntentStatus::Queued, None, None)?
                    .is_none()
                {
                    return Ok(NormalAttempt::Stop);
                }
            }
            Some(Ok(ConfirmQueueOutcome::ExplicitlyRejected(reason))) => {
                return self
                    .terminal_rejection(
                        task,
                        &mut intent,
                        reason,
                        "铁路接口明确拒绝排队，继续监控余票",
                    )
                    .map(|stopped| {
                        if stopped {
                            NormalAttempt::Stop
                        } else {
                            NormalAttempt::Rejected
                        }
                    });
            }
            Some(Ok(ConfirmQueueOutcome::Ambiguous(reason))) => {
                return self
                    .mark_unknown(task, &mut intent, &reason)
                    .map(|_| NormalAttempt::Stop);
            }
            Some(Err(_)) => {
                return self
                    .mark_unknown(task, &mut intent, "确认排队结果仍需核对")
                    .map(|_| NormalAttempt::Stop);
            }
            None => {
                return self
                    .mark_unknown(task, &mut intent, "已停止任务，排队确认结果仍需核对")
                    .map(|_| NormalAttempt::Stop);
            }
        }

        for index in 0..self.options.wait_attempts {
            if index > 0
                && cancellable(cancel, tokio::time::sleep(self.options.wait_interval))
                    .await
                    .is_none()
            {
                break;
            }
            match cancellable(cancel, client.query_order_wait_time(context.repeat_token())).await {
                Some(Ok(WaitOrderOutcome::OrderConfirmed { order_no })) => {
                    if let Some(updated) = self.settle(
                        task,
                        &mut intent,
                        OrderIntentStatus::ConfirmedOrder,
                        Some(order_no.clone()),
                        None,
                    )? {
                        self.after_order_locked(&updated)?;
                        self.report(
                            LogLevel::Success,
                            "已锁定订单，请前往铁路官方渠道支付",
                            Some(EngineEvent::OrderLocked {
                                task_id: updated.id,
                                order_no,
                            }),
                        );
                    }
                    return Ok(NormalAttempt::Stop);
                }
                Some(Ok(WaitOrderOutcome::Pending { .. })) => (),
                Some(Ok(WaitOrderOutcome::TerminalFailure(reason))) => {
                    return self
                        .terminal_rejection(
                            task,
                            &mut intent,
                            reason,
                            "铁路接口确认本次出票失败，继续监控余票",
                        )
                        .map(|stopped| {
                            if stopped {
                                NormalAttempt::Stop
                            } else {
                                NormalAttempt::Rejected
                            }
                        });
                }
                Some(Ok(WaitOrderOutcome::Ambiguous(reason))) => {
                    return self
                        .mark_unknown(task, &mut intent, &reason)
                        .map(|_| NormalAttempt::Stop);
                }
                Some(Err(_)) | None => break,
            }
        }
        self.mark_unknown(task, &mut intent, "出票结果未确认，需核对未支付订单")
            .map(|_| NormalAttempt::Stop)
    }

    fn settle(
        &self,
        task: &TaskRecord,
        intent: &mut OrderIntent,
        status: OrderIntentStatus,
        order_no: Option<String>,
        reason: Option<String>,
    ) -> Result<Option<TaskRecord>> {
        self.storage
            .lock()
            .expect("storage lock")
            .apply_booking_result(intent, task.generation, status, order_no, reason)
    }

    fn terminal_rejection(
        &self,
        task: &TaskRecord,
        intent: &mut OrderIntent,
        reason: String,
        message: &str,
    ) -> Result<bool> {
        let current = self.settle(
            task,
            intent,
            OrderIntentStatus::FailedTerminal,
            None,
            Some(reason),
        )?;
        if current.is_some() {
            self.report(LogLevel::Info, message, None);
        }
        Ok(current.is_none())
    }

    fn mark_unknown(
        &self,
        task: &TaskRecord,
        intent: &mut OrderIntent,
        reason: &str,
    ) -> Result<bool> {
        if let Some(updated) = self.settle(
            task,
            intent,
            OrderIntentStatus::UnknownResult,
            None,
            Some(reason.to_owned()),
        )? {
            self.unknown_event(&updated, reason);
        }
        Ok(true)
    }

    fn block_task(&self, task: &TaskRecord, message: &str) -> Result<()> {
        let updated = {
            let db = self.storage.lock().expect("storage lock");
            let Some(mut current) = db.get_task(&task.id)? else {
                return Ok(());
            };
            if current.generation != task.generation || current.state != TaskState::Monitoring {
                return Ok(());
            }
            current.state = TaskState::Idle;
            if current.waitlist_state == WaitlistState::Preparing {
                current.waitlist_state = WaitlistState::Cancelled;
            }
            current.last_message = Some(message.into());
            current.updated_at_ms = now();
            db.save_task(&current)?;
            current
        };
        self.report(LogLevel::Warn, message, Some(state_event(&updated)));
        Ok(())
    }

    fn after_order_locked(&self, winner: &TaskRecord) -> Result<()> {
        self.stop_siblings(winner, false)?;
        self.pause_if_account_locked(&winner.config.account_id)?;
        Ok(())
    }

    fn pause_if_account_locked(&self, account: &str) -> Result<bool> {
        let paused = {
            let running = self.running.lock().expect("running tasks lock");
            let mut db = self.storage.lock().expect("storage lock");
            if !db.has_locked_task(account)? {
                return Ok(false);
            }
            let paused = db.pause_account_tasks(account)?;
            for task in &paused {
                if let Some(worker) = running.get(&task.id) {
                    worker.cancel.cancel();
                }
            }
            paused
        };
        for task in paused {
            self.task_event(&task, ACCOUNT_PAUSED);
        }
        Ok(true)
    }

    fn stop_on_worker_error(&self, task: &TaskRecord) {
        self.needs_takeover(task, "预订流程无法安全继续，需要人工核对");
    }

    fn needs_takeover(&self, task: &TaskRecord, reason: &str) {
        let result = (|| -> Result<Option<TaskRecord>> {
            let mut db = self.storage.lock().expect("storage lock");
            let Some(current) = db.get_task(&task.id)? else {
                return Ok(None);
            };
            if current.generation != task.generation || current.state != TaskState::Monitoring {
                return Ok(None);
            }
            let mut updated = db.stop_task(&task.id)?;
            if updated.state != TaskState::UnknownResult {
                updated.state = TaskState::NeedsTakeover;
                updated.last_message = Some(reason.into());
                db.save_task(&updated)?;
            }
            Ok(Some(updated))
        })();
        match result {
            Ok(Some(updated)) if updated.state == TaskState::UnknownResult => {
                self.unknown_event(&updated, "预订流程中断，订单结果需人工核对");
            }
            Ok(Some(updated)) => self.task_event(&updated, reason),
            Err(_) => self.report(
                LogLevel::Error,
                "无法更新任务状态，已有下单记录须在重启后核对",
                None,
            ),
            Ok(None) => {}
        }
    }

    pub async fn reconcile_unknown_orders(
        &self,
        account: &str,
    ) -> std::result::Result<ReconcileOutcome, String> {
        let _guard = self.account_lock(account).lock_owned().await;
        let session = self.session();
        session
            .require_account(account)
            .map_err(|error| error.to_string())?;
        let mut intents = self
            .storage
            .lock()
            .expect("storage lock")
            .active_order_intents(account)
            .map_err(|error| error.to_string())?;
        if intents
            .iter()
            .any(|intent| intent.status != OrderIntentStatus::UnknownResult)
        {
            return Err("存在仍在处理的下单记录，请先停止任务".into());
        }

        let mut outcome = ReconcileOutcome {
            checked_intents: u32::try_from(intents.len()).unwrap_or(u32::MAX),
            resolved_orders: Vec::new(),
            resolved_waitlist_orders: Vec::new(),
            cleared_intents: 0,
            still_unknown: 0,
            message: "当前账号没有待确认的下单记录".into(),
        };
        if !intents.is_empty() {
            let has_normal = intents
                .iter()
                .any(|intent| intent.intent_type != WAITLIST_INTENT);
            let (unpaid, history, waiting) = async {
                let (unpaid, history) = if has_normal {
                    let unpaid = session.client.query_unpaid_reconciliation_orders().await?;
                    let history = session.client.query_reconciliation_order_history().await?;
                    (unpaid, Some(history))
                } else {
                    (Vec::new(), None)
                };
                let waiting = if intents
                    .iter()
                    .any(|intent| intent.intent_type == WAITLIST_INTENT)
                {
                    session.client.query_unpaid_waitlist_orders().await?
                } else {
                    Vec::new()
                };
                Ok::<_, CoreError>((unpaid, history, waiting))
            }
            .await
            .map_err(|error| {
                self.report(LogLevel::Warn, "铁路订单核对未完成，防重保护仍然生效", None);
                error.to_string()
            })?;
            let (tasks, stations) = {
                let db = self.storage.lock().expect("storage lock");
                (db.list_tasks(), db.load_stations())
            };
            let tasks = tasks.map_err(|error| error.to_string())?;
            let stations = stations.map_err(|error| error.to_string())?;
            let normal: Vec<_> = unpaid
                .iter()
                .map(|order| (order, false))
                .chain(
                    history
                        .iter()
                        .flat_map(|history| history.paid.iter().map(|order| (order, true))),
                )
                .collect();
            let key_matches = |intent: &OrderIntent, order_no: &str| {
                intent
                    .order_no
                    .as_deref()
                    .is_none_or(|number| number == order_no)
            };
            let station_matches = |intent: &OrderIntent, code: &str, name: &str| {
                let task = tasks.iter().find(|task| task.id == intent.task_id);
                code == name
                    || stations
                        .iter()
                        .any(|station| station.telecode == code && station.name == name)
                    || (code == intent.from_station
                        && intent.from_station_name.as_deref() == Some(name))
                    || (code == intent.to_station
                        && intent.to_station_name.as_deref() == Some(name))
                    || task.is_some_and(|task| {
                        let config = &task.config;
                        (config.from_station == code && config.from_station_name == name)
                            || (config.to_station == code && config.to_station_name == name)
                            || config.multi_station.extensions.iter().any(|extension| {
                                (extension.from_station == code
                                    && extension.from_station_name == name)
                                    || (extension.to_station == code
                                        && extension.to_station_name == name)
                            })
                    })
            };
            let normal_matches = |intent: &OrderIntent, order: &UnpaidOrder| {
                key_matches(intent, &order.order_no)
                    && same_service(
                        &intent.train_code,
                        &intent.train_date,
                        &order.train_code,
                        &order.train_date,
                    )
                    && order.from_station_code.as_deref().map_or_else(
                        || station_matches(intent, &intent.from_station, &order.from_station_name),
                        |code| code == intent.from_station,
                    )
                    && order.to_station_code.as_deref().map_or_else(
                        || station_matches(intent, &intent.to_station, &order.to_station_name),
                        |code| code == intent.to_station,
                    )
                    && same_passengers(&intent.passenger_names, &order.passenger_names)
            };
            let waitlist_matches =
                |intent: &OrderIntent, order: &core_model::UnpaidWaitlistOrder, exact: bool| {
                    if !key_matches(intent, &order.reserve_no) || order.routes.is_empty() {
                        return false;
                    }
                    let route_matches = |route: &core_model::WaitlistOrderRoute| {
                        let matches =
                            |train: &str, date: &str, from: &str, to: &str| {
                                same_service(train, date, &route.train_code, &route.train_date)
                                    && (!exact
                                        || (route.from_station.as_deref().is_some_and(|name| {
                                            station_matches(intent, from, name)
                                        }) && route
                                            .to_station
                                            .as_deref()
                                            .is_some_and(|name| station_matches(intent, to, name))))
                            };
                        if intent.waitlist_candidates.is_empty() {
                            matches(
                                &intent.train_code,
                                &intent.train_date,
                                &intent.from_station,
                                &intent.to_station,
                            )
                        } else {
                            intent.waitlist_candidates.iter().any(|choice| {
                                matches(
                                    &choice.train_code,
                                    &choice.train_date,
                                    choice
                                        .from_station
                                        .as_deref()
                                        .unwrap_or(&intent.from_station),
                                    choice.to_station.as_deref().unwrap_or(&intent.to_station),
                                )
                            })
                        }
                    };
                    if exact {
                        order.routes.iter().all(route_matches)
                            && same_passengers(&intent.passenger_names, &order.passenger_names)
                    } else {
                        order.routes.iter().any(route_matches)
                    }
                };
            let matches: Vec<Vec<usize>> = intents
                .iter()
                .map(|intent| {
                    if intent.intent_type == WAITLIST_INTENT {
                        waiting
                            .iter()
                            .enumerate()
                            .filter_map(|(i, order)| {
                                waitlist_matches(intent, order, true).then_some(i + normal.len())
                            })
                            .collect()
                    } else {
                        normal
                            .iter()
                            .enumerate()
                            .filter_map(|(i, (order, _))| {
                                normal_matches(intent, order).then_some(i)
                            })
                            .collect()
                    }
                })
                .collect();
            let mut updates = Vec::new();
            for (index, (intent, candidates)) in intents.iter_mut().zip(&matches).enumerate() {
                let mut waitlist_state = None;
                let mut paid = false;
                match candidates.as_slice() {
                    [order]
                        if !matches.iter().enumerate().any(|(position, other)| {
                            index != position && other.contains(order)
                        }) =>
                    {
                        intent.status = OrderIntentStatus::ConfirmedOrder;
                        if let Some((order, already_paid)) = normal.get(*order) {
                            intent.order_no = Some(order.order_no.clone());
                            paid = *already_paid;
                            outcome.resolved_orders.push((*order).clone());
                        } else {
                            let order = &waiting[*order - normal.len()];
                            intent.order_no = Some(order.reserve_no.clone());
                            waitlist_state = Some(order.state);
                            if matches!(
                                order.state,
                                WaitlistState::Cancelled | WaitlistState::Failed
                            ) {
                                intent.status = OrderIntentStatus::FailedTerminal;
                                outcome.cleared_intents += 1;
                            }
                            outcome.resolved_waitlist_orders.push(order.clone());
                        }
                        intent.reason = Some(
                            if paid {
                                "已核对到匹配的铁路已支付订单"
                            } else {
                                "已核对到匹配的铁路订单"
                            }
                            .into(),
                        );
                    }
                    [] if intent.intent_type == WAITLIST_INTENT
                        // Allow for orders that appear after a slow confirm times out.
                        && now().saturating_sub(intent.updated_at_ms) >= 120_000
                        && !waiting
                            .iter()
                            .any(|order| waitlist_matches(intent, order, false)) =>
                    {
                        intent.status = OrderIntentStatus::ReconciledNoOrder;
                        intent.reason = Some("铁路候补订单列表中没有匹配订单".into());
                        outcome.cleared_intents += 1;
                    }
                    [] if intent.intent_type != WAITLIST_INTENT
                        && history.as_ref().is_some_and(|history| {
                            let age = now().saturating_sub(intent.created_at_ms);
                            let plausible_order = |order: &UnpaidOrder| {
                                key_matches(intent, &order.order_no)
                                    && same_service(
                                        &intent.train_code,
                                        &intent.train_date,
                                        &order.train_code,
                                        &order.train_date,
                                    )
                            };
                            !normal.iter().any(|(order, _)| plausible_order(order))
                                && (history
                                    .cancelled
                                    .iter()
                                    .any(|order| normal_matches(intent, order))
                                    || (history.complete
                                        && (120_000..29 * 86_400_000).contains(&age)
                                        && !history.cancelled.iter().any(plausible_order)))
                        }) =>
                    {
                        intent.status = OrderIntentStatus::ReconciledNoOrder;
                        intent.reason =
                            Some("已交叉核对铁路未支付订单和历史订单，没有匹配的有效订单".into());
                        outcome.cleared_intents += 1;
                    }
                    _ => {
                        outcome.still_unknown += 1;
                        continue;
                    }
                }
                intent.updated_at_ms = now();
                updates.push((intent.clone(), waitlist_state, paid));
            }
            let updated = {
                let current_session = self.session.lock().expect("engine session lock");
                if current_session.revision != session.revision
                    || current_session.require_account(account).is_err()
                {
                    return Err("核对期间登录态已变化，请重新核对".into());
                }
                self.storage
                    .lock()
                    .expect("storage lock")
                    .apply_reconciliation(&updates)
                    .map_err(|error| error.to_string())?
            };
            for task in updated {
                if task.state == TaskState::LockedPendingPay {
                    self.after_order_locked(&task)
                        .map_err(|error| error.to_string())?;
                    if let Some(order_no) = task.last_order_no {
                        self.report(
                            LogLevel::Success,
                            "已核对到未支付订单",
                            Some(EngineEvent::OrderLocked {
                                task_id: task.id,
                                order_no,
                            }),
                        );
                    }
                } else {
                    self.waitlist_result(&task)
                        .map_err(|error| error.to_string())?;
                }
            }
            outcome.message = format!(
                "核对完成：确认 {} 笔普通订单、{} 笔候补订单，解除保护 {} 项，仍待核对 {} 项",
                outcome.resolved_orders.len(),
                outcome.resolved_waitlist_orders.len(),
                outcome.cleared_intents,
                outcome.still_unknown
            );
        }
        self.report(
            LogLevel::Info,
            outcome.message.clone(),
            Some(EngineEvent::ReconciliationFinished {
                account_id: account.to_owned(),
                outcome: outcome.clone(),
            }),
        );
        Ok(outcome)
    }

    fn time_until(&self, target: i64) -> Duration {
        self.clock
            .lock()
            .expect("engine clock lock")
            .duration_until_server_ms(target)
    }

    async fn wait_until(&self, target: i64, cancel: &CancellationToken) -> bool {
        loop {
            let changed = self.clock_changed.notified();
            let delay = self.time_until(target);
            if delay.is_zero() {
                return !cancel.is_cancelled();
            }
            tokio::select! {
                _ = cancel.cancelled() => return false,
                _ = changed => (),
                _ = tokio::time::sleep(delay.min(Duration::from_secs(3600))) => (),
            }
        }
    }

    async fn wait_for_railway_service(&self, cancel: &CancellationToken) -> bool {
        let client = self.client();
        loop {
            let wall_time = client.wall_time_ms();
            let Some(resume) = maintenance_ends_at_ms(wall_time) else {
                return !cancel.is_cancelled();
            };
            let delay = Duration::from_millis((resume - wall_time) as u64);
            if cancellable(cancel, tokio::time::sleep(delay))
                .await
                .is_none()
            {
                return false;
            }
        }
    }

    async fn refresh_before_sale(&self, task: &TaskRecord, cancel: &CancellationToken) -> bool {
        let session = self.session();
        match cancellable(cancel, self.refresh_scheduled_credentials(task, &session)).await {
            Some(Ok(())) => true,
            Some(Err(_)) => {
                self.report(
                    LogLevel::Warn,
                    "开售前未能补拉乘车人凭据，开始监控前将重试",
                    None,
                );
                true
            }
            None => false,
        }
    }

    async fn wait_for_sale(
        self: &Arc<Self>,
        task: &TaskRecord,
        target: i64,
        cancel: &CancellationToken,
    ) -> bool {
        if maintenance_window_notice(self.client().wall_time_ms()).is_some()
            && (!self.wait_for_railway_service(cancel).await
                || !self.refresh_before_sale(task, cancel).await)
        {
            return false;
        }
        let lead = self.time_until(target);
        if lead > Duration::from_secs(180)
            && !self
                .wait_until(target.saturating_sub(180_000), cancel)
                .await
        {
            return false;
        }
        if !self.wait_for_railway_service(cancel).await
            || !self.refresh_before_sale(task, cancel).await
        {
            return false;
        }
        if !cancel.is_cancelled()
            && !self.time_until(target).is_zero()
            && self.cdn_automation
            && (self.cdn.is_enabled() || !self.cdn.has_prewarmed_nodes())
        {
            let engine = Arc::downgrade(self);
            tokio::spawn(Self::warm_cdn_in_background(engine));
        }
        if lead > Duration::from_secs(180) {
            let timeout = self.time_until(target.saturating_sub(60_000));
            match cancellable(
                cancel,
                tokio::time::timeout(timeout, self.client().check_user()),
            )
            .await
            {
                Some(Ok(Ok(true))) => self.report(LogLevel::Info, "开售前登录态检查通过", None),
                None => return false,
                _ if maintenance_window_notice(self.client().wall_time_ms()).is_none() => {
                    self.report(LogLevel::Warn, "开售前无法确认登录态", None);
                }
                _ => (),
            }
        }
        if lead > Duration::from_secs(60) {
            if !self.wait_until(target.saturating_sub(60_000), cancel).await {
                return false;
            }
            match cancellable(
                cancel,
                tokio::time::timeout(self.time_until(target), self.sync_clock()),
            )
            .await
            {
                Some(Ok(Ok(_))) => self.report(LogLevel::Info, "开售前时钟校准完成", None),
                None => return false,
                _ => self.report(LogLevel::Warn, "开售前校时未取得有效样本", None),
            }
        }
        self.wait_until(target, cancel).await
    }

    fn task_event(&self, task: &TaskRecord, message: &str) {
        self.report(LogLevel::Info, message, Some(state_event(task)));
    }

    fn unknown_event(&self, task: &TaskRecord, reason: &str) {
        self.report(
            LogLevel::Warn,
            reason,
            Some(EngineEvent::UnknownResultEntered {
                task_id: task.id.clone(),
                account_id: task.config.account_id.clone(),
            }),
        );
    }

    fn report(&self, level: LogLevel, message: impl Into<String>, event: Option<EngineEvent>) {
        self.dispatch_event(event.as_ref());
        (self.emit)(EngineUpdate {
            level,
            message: message.into(),
            event,
        });
    }
}

const MISSING_PASSENGER_CREDENTIALS: &str = "乘车人凭据缺失，请先登录 12306 并重新拉取乘车人列表";

fn is_running_task(running: &HashMap<String, RunningTask>, task: &TaskRecord) -> bool {
    task.state == TaskState::Monitoring
        && running.get(&task.id).is_some_and(|worker| {
            worker.generation == task.generation && !worker.cancel.is_cancelled()
        })
}

fn ensure_task_startable(db: &Storage, task: &TaskRecord) -> Result<()> {
    ensure_editable(db, task)?;
    if db.has_locked_task(&task.config.account_id)? {
        return Err(StorageError::Conflict(
            "当前账号已有待支付订单，请先完成支付或取消后再启动其他任务",
        ));
    }
    if db.has_active_intents(&task.config.account_id)? {
        return Err(StorageError::Conflict("账号有待核对订单，请先核对订单"));
    }
    Ok(())
}

fn required_task(db: &Storage, id: &str) -> Result<TaskRecord> {
    db.get_task(id)?.ok_or(StorageError::Conflict("任务不存在"))
}

fn ensure_editable(db: &Storage, task: &TaskRecord) -> Result<()> {
    if matches!(
        task.state,
        TaskState::UnknownResult | TaskState::LockedPendingPay
    ) || task.has_live_waitlist()
        || db
            .active_order_intents(&task.config.account_id)?
            .iter()
            .any(|intent| intent.task_id == task.id)
    {
        return Err(StorageError::Conflict("任务关联订单需要先核对或支付"));
    }
    Ok(())
}

fn now() -> i64 {
    unix_time_ms(SystemTime::now())
}

fn state_event(task: &TaskRecord) -> EngineEvent {
    EngineEvent::TaskStateChanged {
        task_id: task.id.clone(),
        generation: task.generation,
        state: task.state,
    }
}

async fn cancellable<T>(cancel: &CancellationToken, future: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => None,
        result = future => Some(result),
    }
}

fn same_service(code: &str, date: &str, other_code: &str, other_date: &str) -> bool {
    code.eq_ignore_ascii_case(other_code) && date == other_date
}

fn same_passengers(names: &[String], other: &[String]) -> bool {
    if names.is_empty() || names.len() != other.len() {
        return false;
    }
    let mut names: Vec<_> = names.iter().collect();
    let mut other: Vec<_> = other.iter().collect();
    names.sort_unstable();
    other.sort_unstable();
    names == other
}

fn safe_passenger(passenger: &Passenger) -> bool {
    let mask_valid = |value: &str| {
        value.is_empty()
            || value.strip_prefix("****").is_some_and(|suffix| {
                let tail = suffix.trim_start_matches('*');
                tail.len() <= 4 && tail.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
    };
    !passenger.name.trim().is_empty()
        && !passenger.id_key.trim().is_empty()
        && mask_valid(&passenger.id_no_masked)
        && mask_valid(&passenger.mobile_masked)
        && matches!(passenger.ticket_type_code.as_str(), "Adult" | "Student")
}

fn validate_config(config: &TaskConfig, today: &str) -> Result<()> {
    let telecode = |value: &str| {
        value.len() == 3
            && value
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    };
    if config.name.trim().is_empty() || config.account_id.trim().is_empty() {
        return Err(StorageError::Conflict("任务名称和账号不能为空"));
    }
    if config.train_dates.is_empty() {
        return Err(StorageError::Conflict("请选择有效的乘车日期"));
    }
    for date in &config.train_dates {
        validate_not_past_date(date, today).map_err(|error| match error {
            CoreError::InvalidInput(message) => StorageError::Conflict(message),
            _ => StorageError::Conflict("请选择有效的乘车日期"),
        })?;
    }
    strategies::validate_strategy(config, telecode)?;
    if !telecode(&config.from_station)
        || !telecode(&config.to_station)
        || config.from_station == config.to_station
    {
        return Err(StorageError::Conflict("请选择两个不同的有效车站"));
    }
    let passenger_ids: HashSet<_> = config
        .passengers
        .iter()
        .map(|passenger| &passenger.id_key)
        .collect();
    if !(1..=5).contains(&config.passengers.len())
        || passenger_ids.len() != config.passengers.len()
        || !config.passengers.iter().all(safe_passenger)
    {
        return Err(StorageError::Conflict("请选择一到五位有效且不重复的乘车人"));
    }
    if config.poll_interval_ms < 250 || config.seat_priorities.is_empty() {
        return Err(StorageError::Conflict(
            "监控间隔至少为 250 毫秒，且需选择席别",
        ));
    }
    Ok(())
}
