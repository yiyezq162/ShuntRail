#[path = "../../core-12306/test-support/mock.rs"]
mod mock;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

use core_12306::Client12306;
use core_engine::{BookingEngine, EngineOptions, Storage};
use core_model::{
    OrderIntent, OrderIntentStatus, Passenger, PurposeCode, SeatPreference, SeatType, TaskConfig,
    TaskRecord, TaskState,
};
use mock::Mock;

const FIXTURE_DAYTIME: i64 = 1_796_097_600_000; // 2026-12-01 12:00 CST
const FIXTURE_MAINTENANCE: i64 = 1_796_139_900_000; // 2026-12-01 23:45 CST
const FIXTURE_REOPEN: i64 = 1_796_158_800_000; // 2026-12-02 05:00 CST

struct Rig {
    _temp: tempfile::TempDir,
    path: PathBuf,
    mock: Arc<Mock>,
    client: Client12306,
    url: String,
    server: tokio::task::JoinHandle<()>,
    locked_events: Arc<AtomicUsize>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Rig {
    async fn new(mut mock: Mock) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("phase2.db");
        mock.database = Some(path.clone());
        let mock = Arc::new(mock);
        let (url, server) = mock::serve(mock.clone()).await;
        let client = fixture_client(&url);
        Self {
            _temp: temp,
            path,
            mock,
            client,
            url,
            server,
            locked_events: Arc::default(),
        }
    }

    fn engine(&self) -> Arc<BookingEngine> {
        let locks = self.locked_events.clone();
        Arc::new(BookingEngine::new(
            Arc::new(Mutex::new(Storage::open(&self.path).unwrap())),
            self.client.clone(),
            EngineOptions {
                request_spacing: Duration::ZERO,
                wait_attempts: 2,
                wait_interval: Duration::from_millis(10),
                clock_samples: 3,
                keepalive_interval: Duration::from_secs(240),
            },
            move |update| {
                if matches!(
                    update.event,
                    Some(core_model::EngineEvent::OrderLocked { .. })
                ) {
                    locks.fetch_add(1, SeqCst);
                }
            },
        ))
    }

    async fn config(&self, name: &str) -> TaskConfig {
        let passengers = self.client.fetch_passengers().await.unwrap();
        assert!(passengers[0].id_no_masked == "****0002");
        assert!(passengers[0].mobile_masked == "****0003");
        config(name, passengers)
    }
}

fn fixture_client(url: &str) -> Client12306 {
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(350))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .build()
        .unwrap();
    Client12306::new(http)
        .with_base_url(url)
        .unwrap()
        .with_today_cst("2026-12-01")
        .unwrap()
        .with_wall_clock(|| FIXTURE_DAYTIME)
}

fn config(name: &str, passengers: Vec<Passenger>) -> TaskConfig {
    TaskConfig {
        name: name.to_owned(),
        account_id: "default".to_owned(),
        train_dates: vec!["2026-12-02".to_owned()],
        from_station: "VNP".to_owned(),
        from_station_name: "北京南".to_owned(),
        to_station: "AOH".to_owned(),
        to_station_name: "上海虹桥".to_owned(),
        train_codes: vec!["G1".to_owned()],
        train_routes: vec![],
        departure_time_start: None,
        departure_time_end: None,
        train_types: Vec::new(),
        fallback_to_time_window: false,
        watch_new_trains: false,
        auto_enroll_new_trains: false,
        seat_priorities: vec![SeatType::SecondClass],
        passengers,
        purpose_code: PurposeCode::Adult,
        reject_no_seat: true,
        poll_interval_ms: 250,
        jitter_ms: 0,
        sale_start_at_ms: None,
        group_id: None,
        waitlist: Default::default(),
        multi_station: Default::default(),
        partial_submit: Default::default(),
        seat_preference: SeatPreference {
            choose_seats: vec!["A".to_owned()],
            quiet_carriage: true,
        },
    }
}

async fn until(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("fixture condition did not become true");
}

async fn state(engine: &BookingEngine, id: &str, wanted: TaskState) -> TaskRecord {
    let current = || {
        engine
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|task| task.id == id)
            .unwrap()
    };
    until(|| current().state == wanted).await;
    current()
}

fn stored_intents(path: &Path) -> Vec<OrderIntent> {
    Storage::open(path).unwrap().list_order_intents(20).unwrap()
}

#[tokio::test]
async fn happy_path_waits_through_negative_sentinel_and_persists_confirmed_order() {
    let rig = Rig::new(Mock {
        wait_mode: 4.into(),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    assert!(engine.sync_clock().await.unwrap().synced);
    let task = engine.create_task(rig.config("正常预订").await).unwrap();
    engine.start_task(&task.id).await.unwrap();
    let task = state(&engine, &task.id, TaskState::LockedPendingPay).await;
    assert_eq!(task.last_order_no.as_deref(), Some("E-FIXTURE-1"));
    assert_eq!(rig.mock.waits.load(SeqCst), 2);
    assert_eq!(task.attempts, 1);
    let intents = stored_intents(&rig.path);
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].status, OrderIntentStatus::ConfirmedOrder);
    assert_eq!(intents[0].order_no, task.last_order_no);
}

#[tokio::test]
async fn fetched_masked_passengers_work_in_scheduled_tasks_beyond_presale() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    for (mode, expected_id, expected_phone) in [(2, "****219", "****2344"), (3, "****1X", "")] {
        rig.mock.passenger_mode.store(mode, SeqCst);
        let passengers = rig.client.fetch_passengers().await.unwrap();
        assert_eq!(passengers[0].id_no_masked, expected_id);
        assert_eq!(passengers[0].mobile_masked, expected_phone);
        let mut config = config("预售期外的定时任务", passengers);
        config.train_dates = vec!["2026-12-16".into()];
        config.sale_start_at_ms = Some(1_797_379_200_000);
        let scheduled = engine.create_task(config.clone()).unwrap();
        assert_eq!(scheduled.config.train_dates, ["2026-12-16"]);
        assert_eq!(scheduled.config.sale_start_at_ms, config.sale_start_at_ms);

        let mut unmasked_id = config.clone();
        unmasked_id.passengers[0].id_no_masked = "123456789012345678".into();
        assert!(engine.create_task(unmasked_id).is_err());
        config.passengers[0].mobile_masked = "12345678901".into();
        assert!(engine.create_task(config).is_err());
    }
}

#[tokio::test]
async fn confirm_timeout_blocks_writes_across_restart_and_matches_unpaid_order() {
    for stop_after_send in [false, true] {
        let rig = Rig::new(Mock {
            confirm_mode: 1.into(),
            unpaid_mode: 1.into(),
            ..Mock::default()
        })
        .await;
        let engine = rig.engine();
        let task = engine.create_task(rig.config("超时").await).unwrap();
        let other = engine
            .create_task(rig.config("同账号另一任务").await)
            .unwrap();
        let started = engine.start_task(&task.id).await.unwrap();
        if stop_after_send {
            until(|| rig.mock.confirms.load(SeqCst) == 1).await;
            let stopped = engine.stop_task(&task.id).unwrap();
            assert_eq!(stopped.state, TaskState::UnknownResult);
            assert!(stopped.generation > started.generation);
        }
        state(&engine, &task.id, TaskState::UnknownResult).await;
        assert!(engine.start_task(&other.id).await.is_err());
        assert_eq!(rig.mock.submits.load(SeqCst), 1);
        until(|| Arc::strong_count(&engine) == 1).await;
        drop(engine);

        let engine = rig.engine();
        assert_eq!(engine.recover_on_startup().unwrap(), 1);
        assert!(engine.start_task(&other.id).await.is_err());
        {
            let db = Storage::open(&rig.path).unwrap();
            let mut waiting = db.get_task(&other.id).unwrap().unwrap();
            waiting.state = TaskState::WaitlistActive;
            waiting.waitlist_state = core_model::WaitlistState::Active;
            waiting.last_waitlist_no = Some("W-FIXTURE".into());
            db.save_task(&waiting).unwrap();
        }
        let original = engine.get_task(&task.id).unwrap().unwrap();
        let mut legacy = original.clone();
        legacy.config.from_station = "BJP".into();
        legacy.config.from_station_name = "北京".into();
        let db = Storage::open(&rig.path).unwrap();
        db.save_task(&legacy).unwrap();
        let blocked = engine.reconcile_unknown_orders("default").await.unwrap();
        assert_eq!((blocked.still_unknown, blocked.cleared_intents), (1, 0));
        assert!(blocked.resolved_orders.is_empty());
        db.save_task(&original).unwrap();
        let report = engine.reconcile_unknown_orders("default").await.unwrap();
        assert_eq!(report.resolved_orders[0].order_no, "E-RECOVERED");
        assert_eq!(report.still_unknown, 0);
        let task = state(&engine, &task.id, TaskState::LockedPendingPay).await;
        assert_eq!(task.last_order_no.as_deref(), Some("E-RECOVERED"));
        let paused = state(&engine, &other.id, TaskState::WaitlistActive).await;
        assert!(engine.start_task(&other.id).await.is_err());
        assert!(engine.delete_task(&other.id).is_err());
        assert!(
            engine
                .update_task(&other.id, paused.config.clone())
                .is_err()
        );
        assert_eq!(paused.waitlist_state, core_model::WaitlistState::Active);
        assert_eq!(paused.last_waitlist_no.as_deref(), Some("W-FIXTURE"));
        assert_eq!(
            stored_intents(&rig.path)[0].status,
            OrderIntentStatus::ConfirmedOrder
        );
        assert_eq!(rig.mock.confirms.load(SeqCst), 1);
    }
}

#[tokio::test]
async fn cold_start_protects_incomplete_confirm_and_empty_reconciliation_releases_it() {
    for interrupted_status in [OrderIntentStatus::ConfirmSent, OrderIntentStatus::Queued] {
        let rig = Rig::new(Mock::default()).await;
        let engine = rig.engine();
        let task = engine.create_task(rig.config("重启保护").await).unwrap();
        let idle = engine
            .create_task(rig.config("重启时仅监控").await)
            .unwrap();
        drop(engine);
        {
            let db = Storage::open(&rig.path).unwrap();
            for record in [&task, &idle] {
                let mut monitoring = record.clone();
                monitoring.state = TaskState::Monitoring;
                db.save_task(&monitoring).unwrap();
            }
            db.record_order_intent(&OrderIntent {
                id: "interrupted-confirm".into(),
                task_id: task.id.clone(),
                account_id: "default".into(),
                intent_type: "normal_booking".into(),
                status: interrupted_status,
                order_no: None,
                train_code: "G1".into(),
                train_date: "2026-12-02".into(),
                from_station: "VNP".into(),
                to_station: "AOH".into(),
                from_station_name: None,
                to_station_name: None,
                seat_type: SeatType::SecondClass,
                verified_extension_base: None,
                waitlist_candidates: Vec::new(),
                passenger_names: vec!["示例乘车人".into()],
                reason: None,
                created_at_ms: core_model::unix_time_ms(std::time::SystemTime::now()) - 180_000,
                updated_at_ms: 0,
            })
            .unwrap();
        }
        let engine = rig.engine();
        assert_eq!(engine.recover_on_startup().unwrap(), 1);
        state(&engine, &task.id, TaskState::UnknownResult).await;
        state(&engine, &idle.id, TaskState::Idle).await;
        assert!(engine.start_task(&idle.id).await.is_err());
        let report = engine.reconcile_unknown_orders("default").await.unwrap();
        assert_eq!(report.cleared_intents, 1);
        assert_eq!(rig.mock.completed_checks.load(SeqCst), 1);
        assert_eq!(
            stored_intents(&rig.path)[0].status,
            OrderIntentStatus::ReconciledNoOrder
        );
        state(&engine, &task.id, TaskState::Idle).await;
        engine.start_task(&task.id).await.unwrap();
        state(&engine, &task.id, TaskState::LockedPendingPay).await;
    }
}

async fn seed_unknown_order(rig: &Rig, engine: &BookingEngine, names: &[&str]) -> TaskRecord {
    let task = engine
        .create_task(rig.config("核对全体乘车人").await)
        .unwrap();
    let submitted_at = core_model::unix_time_ms(std::time::SystemTime::now());
    let db = Storage::open(&rig.path).unwrap();
    db.record_order_intent(&OrderIntent {
        id: "fresh".into(),
        task_id: task.id.clone(),
        account_id: "default".into(),
        intent_type: "normal_booking".into(),
        status: OrderIntentStatus::ConfirmSent,
        order_no: None,
        train_code: "G1".into(),
        train_date: "2026-12-02".into(),
        from_station: "VNP".into(),
        to_station: "AOH".into(),
        from_station_name: None,
        to_station_name: None,
        seat_type: SeatType::SecondClass,
        verified_extension_base: None,
        waitlist_candidates: Vec::new(),
        passenger_names: names.iter().map(|name| (*name).into()).collect(),
        reason: None,
        created_at_ms: submitted_at,
        updated_at_ms: submitted_at,
    })
    .unwrap();
    engine.recover_on_startup().unwrap();
    task
}

#[tokio::test]
async fn fresh_reconciliation_needs_explicit_lists_and_full_paid_match() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    let task = seed_unknown_order(&rig, &engine, &["示例乘车人", "第二位"]).await;
    let fresh = engine.reconcile_unknown_orders("default").await.unwrap();
    assert_eq!((fresh.cleared_intents, fresh.still_unknown), (0, 1));
    rig.mock.completed_mode.store(4, SeqCst);
    assert!(engine.reconcile_unknown_orders("default").await.is_err());
    rig.mock.unpaid_mode.store(7, SeqCst);
    rig.mock.completed_mode.store(0, SeqCst);
    let partial = engine.reconcile_unknown_orders("default").await.unwrap();
    assert_eq!(partial.still_unknown, 1);
    rig.mock.unpaid_mode.store(0, SeqCst);
    for different in [6, 7] {
        rig.mock.completed_mode.store(different, SeqCst);
        let partial = engine.reconcile_unknown_orders("default").await.unwrap();
        assert_eq!(partial.still_unknown, 1);
    }
    rig.mock.completed_mode.store(5, SeqCst);
    let paid = engine.reconcile_unknown_orders("default").await.unwrap();
    assert_eq!(paid.still_unknown, 0);
    assert_eq!(paid.resolved_orders[0].order_no, "E-RECOVERED");
    assert_eq!(
        state(&engine, &task.id, TaskState::Completed)
            .await
            .last_order_no
            .as_deref(),
        Some("E-RECOVERED")
    );
    assert_eq!(
        stored_intents(&rig.path)[0].status,
        OrderIntentStatus::ConfirmedOrder
    );
    assert_eq!(rig.mock.completed_checks.load(SeqCst), 6);
}

#[tokio::test]
async fn account_switch_stops_old_workers_and_isolates_passengers_and_reconciliation() {
    let rig = Rig::new(Mock {
        no_seat_only: true,
        session_mode: 3.into(),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let first = rig
        .client
        .authenticated_account_id()
        .await
        .unwrap()
        .unwrap();
    assert!(first.starts_with("railway-") && !first.contains("fixture"));
    assert_eq!(
        rig.client
            .authenticated_account_id()
            .await
            .unwrap()
            .as_deref(),
        Some(first.as_str())
    );
    engine
        .replace_session(fixture_client(&rig.url), Some(first.clone()))
        .unwrap();
    let passengers = engine.fetch_passengers(&first).await.unwrap();
    let mut config = config("原账号监控", passengers);
    config.account_id = first.clone();
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::Monitoring).await;
    rig.mock.session_mode.store(4, SeqCst);
    let second = rig
        .client
        .authenticated_account_id()
        .await
        .unwrap()
        .unwrap();
    assert_ne!(first, second);
    engine
        .replace_session(fixture_client(&rig.url), Some(second.clone()))
        .unwrap();
    state(&engine, &task.id, TaskState::Idle).await;
    assert!(engine.start_task(&task.id).await.is_err());
    assert!(engine.reconcile_unknown_orders(&first).await.is_err());
    assert!(engine.fetch_passengers(&first).await.is_err());
    assert!(engine.cached_passengers(&second).unwrap().is_empty());
    assert_eq!(
        Storage::open(&rig.path)
            .unwrap()
            .get_kv(&format!("cached_passengers:{first}"))
            .unwrap()
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    engine
        .replace_session(fixture_client(&rig.url), None)
        .unwrap();
    assert!(engine.active_account_id().is_err());
}

#[tokio::test]
async fn definite_inventory_rejection_tries_time_window_fallback_in_same_round() {
    let rig = Rig::new(Mock {
        confirm_mode: 2.into(),
        new_train_mode: 3.into(),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let mut config = rig.config("优先车次余票不足").await;
    config.fallback_to_time_window = true;
    config.departure_time_start = Some("08:00".into());
    config.departure_time_end = Some("09:00".into());
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::LockedPendingPay).await;
    let intents = engine.list_order_intents(5).unwrap();
    assert!(
        intents.iter().any(|intent| intent.train_code == "G1"
            && intent.status == OrderIntentStatus::FailedTerminal)
    );
    assert!(
        intents.iter().any(|intent| intent.train_code == "G4099"
            && intent.status == OrderIntentStatus::ConfirmedOrder)
    );
    assert_eq!(rig.mock.queries.load(SeqCst), 1);
}

#[tokio::test]
async fn reconciliation_errors_never_clear_protection() {
    let rig = Rig::new(Mock {
        confirm_mode: 3.into(),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let task = engine.create_task(rig.config("核对失败").await).unwrap();
    let other = engine
        .create_task(rig.config("等待保护解除").await)
        .unwrap();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::UnknownResult).await;
    for mode in [2, 3, 4, 5, 6] {
        rig.mock.unpaid_mode.store(mode, SeqCst);
        assert!(engine.reconcile_unknown_orders("default").await.is_err());
        assert!(engine.start_task(&other.id).await.is_err());
        assert_eq!(
            stored_intents(&rig.path)[0].status,
            OrderIntentStatus::UnknownResult
        );
    }
    assert_eq!(rig.mock.confirms.load(SeqCst), 1);
}

#[tokio::test]
async fn wait_exhaustion_and_malformed_response_never_repeat_confirm() {
    for (mode, calls) in [(1, 2), (2, 1)] {
        let rig = Rig::new(Mock {
            wait_mode: mode.into(),
            ..Mock::default()
        })
        .await;
        let engine = rig.engine();
        let task = engine.create_task(rig.config("等候出票").await).unwrap();
        engine.start_task(&task.id).await.unwrap();
        state(&engine, &task.id, TaskState::UnknownResult).await;
        assert!(engine.start_task(&task.id).await.is_err());
        assert_eq!(rig.mock.waits.load(SeqCst), calls);
        assert_eq!(rig.mock.confirms.load(SeqCst), 1);
        assert_eq!(
            stored_intents(&rig.path)[0].status,
            OrderIntentStatus::UnknownResult
        );
    }
}

#[tokio::test]
async fn explicit_rejections_resume_monitoring_and_next_attempt_succeeds() {
    for (confirm_mode, wait_mode) in [(2, 0), (0, 3)] {
        let rig = Rig::new(Mock {
            confirm_mode: confirm_mode.into(),
            wait_mode: wait_mode.into(),
            ..Mock::default()
        })
        .await;
        let engine = rig.engine();
        let task = engine.create_task(rig.config("可重试拒绝").await).unwrap();
        engine.start_task(&task.id).await.unwrap();
        let task = state(&engine, &task.id, TaskState::LockedPendingPay).await;
        assert_eq!(task.last_order_no.as_deref(), Some("E-FIXTURE-2"));
        assert_eq!(task.attempts, 2);
        let intents = stored_intents(&rig.path);
        assert_eq!(intents[0].status, OrderIntentStatus::ConfirmedOrder);
        assert_eq!(intents[1].status, OrderIntentStatus::FailedTerminal);
    }
}

#[tokio::test]
async fn concurrent_tasks_coalesce_queries_pause_the_same_account_and_ignore_stale_generations() {
    let rig = Rig::new(Mock {
        query_delay: Duration::from_millis(100),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let first = engine.create_task(rig.config("并发一").await).unwrap();
    let second = engine.create_task(rig.config("并发二").await).unwrap();
    engine.start_task(&first.id).await.unwrap();
    engine.start_task(&second.id).await.unwrap();
    until(|| {
        let tasks = engine.list_tasks().unwrap();
        tasks
            .iter()
            .any(|task| task.state == TaskState::LockedPendingPay)
            && tasks.iter().any(|task| task.state == TaskState::Paused)
    })
    .await;
    let paused = engine
        .list_tasks()
        .unwrap()
        .into_iter()
        .find(|task| task.state == TaskState::Paused)
        .unwrap();
    assert_eq!(
        paused.last_message.as_deref(),
        Some("同账号已有任务锁票待支付，已自动暂停防重复下单")
    );
    assert_eq!(rig.mock.queries.load(SeqCst), 1);
    assert_eq!(rig.mock.peak.load(SeqCst), 1);
    assert_eq!(rig.mock.confirms.load(SeqCst), 1);
    let blocked = engine
        .create_task(rig.config("同账号新任务").await)
        .unwrap();
    assert_eq!(
        engine
            .start_task(&blocked.id)
            .await
            .unwrap_err()
            .to_string(),
        "当前账号已有待支付订单，请先完成支付或取消后再启动其他任务"
    );

    let mut config = rig.config("待更新").await;
    config.account_id = "another".into();
    config.purpose_code = PurposeCode::Student;
    let pending = engine.create_task(config.clone()).unwrap();
    let running = engine.start_task(&pending.id).await.unwrap();
    until(|| rig.mock.queries.load(SeqCst) == 2).await;
    config.name = "已更新".to_owned();
    let updated = engine.update_task(&pending.id, config).unwrap();
    assert!(updated.generation > running.generation);
    let stopped = engine.stop_task(&pending.id).unwrap();
    assert!(stopped.generation > updated.generation);
    until(|| Arc::strong_count(&engine) == 1).await;
    let current = state(&engine, &pending.id, TaskState::Idle).await;
    assert_eq!(current.generation, stopped.generation);
    assert_eq!(current.attempts, 0);
    assert_eq!(rig.mock.submits.load(SeqCst), 1);
    let purposes = rig.mock.purpose_codes.lock().unwrap().clone();
    assert!(purposes.iter().any(|purpose| purpose == "ADULT"));
}

#[tokio::test]
async fn student_purpose_code_reaches_queue_and_confirm_requests() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    let mut config = rig.config("学生票目的码").await;
    config.purpose_code = PurposeCode::Student;
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::LockedPendingPay).await;
    let purposes = rig.mock.purpose_codes.lock().unwrap().clone();
    assert!(purposes.iter().any(|purpose| purpose == "0X00"));
    engine.stop_task(&task.id).unwrap();
}

#[tokio::test]
async fn scheduled_presale_task_stays_monitoring_without_querying_before_sale_start() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    let mut config = rig.config("等待起售").await;
    config.train_dates = vec!["2026-12-16".into()];
    config.sale_start_at_ms = Some(core_model::unix_time_ms(std::time::SystemTime::now()) + 30_000);
    let task = engine.create_task(config).unwrap();
    let running = engine.start_task(&task.id).await.unwrap();
    assert_eq!(running.last_message.as_deref(), Some("等待起售时间到达…"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.mock.queries.load(SeqCst), 0);
    assert_eq!(
        engine.get_task(&task.id).unwrap().unwrap().state,
        TaskState::Monitoring
    );
    engine.stop_task(&task.id).unwrap();
}

#[tokio::test]
async fn rejects_no_seat_before_any_booking_write() {
    let rig = Rig::new(Mock {
        no_seat_only: true,
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let mut config = rig.config("拒绝无座").await;
    config.seat_priorities = vec![SeatType::SecondClass, SeatType::NoSeat];
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    until(|| rig.mock.queries.load(SeqCst) >= 2).await;
    assert_eq!(rig.mock.submits.load(SeqCst), 0);
    assert!(stored_intents(&rig.path).is_empty());
    assert_eq!(engine.stop_all_tasks().unwrap(), 1);
    state(&engine, &task.id, TaskState::Idle).await;
}

#[tokio::test]
async fn train_watch_alerts_only_after_baseline_and_books_new_train_when_enrolled() {
    use axum::{Json, Router, routing::post};
    use core_model::{
        EngineEvent, LogLevel, NotifyEvent, NotifyEventKind, NotifyPriority, NotifySettings,
    };
    use core_notify::NotifyDispatcher;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/notify", listener.local_addr().unwrap());
    let (send, mut notifications) = tokio::sync::mpsc::unbounded_channel::<NotifyEvent>();
    let server = tokio::spawn(async move {
        let routes = Router::new().route(
            "/notify",
            post(move |Json(event): Json<NotifyEvent>| async move {
                let _ = send.send(event);
                axum::http::StatusCode::OK
            }),
        );
        axum::serve(listener, routes).await.unwrap();
    });
    let dispatcher = NotifyDispatcher::new(None, None)
        .unwrap()
        .with_secret_hydrator(move |secrets, _| secrets.webhook_url.push_str(&endpoint));
    for auto_enroll in [false, true] {
        let rig = Rig::new(Mock {
            new_train_mode: 1.into(),
            ..Mock::default()
        })
        .await;
        let (send, mut updates) = tokio::sync::mpsc::unbounded_channel();
        let engine = Arc::new(
            BookingEngine::new(
                Arc::new(Mutex::new(Storage::open(&rig.path).unwrap())),
                rig.client.clone(),
                EngineOptions {
                    request_spacing: Duration::ZERO,
                    ..Default::default()
                },
                move |update| {
                    if matches!(update.event, Some(EngineEvent::NewTrainsDetected { .. })) {
                        let _ = send.send(update);
                    }
                },
            )
            .with_notify_dispatcher(dispatcher.clone()),
        );
        let mut notify = NotifySettings {
            sound_enabled: false,
            os_native_enabled: false,
            ..Default::default()
        };
        notify.webhook.enabled = true;
        engine.save_notify_settings(&notify).unwrap();
        let mut config = rig.config("增开列车").await;
        config.train_codes = vec!["G101".into()];
        config.watch_new_trains = true;
        config.auto_enroll_new_trains = auto_enroll;
        let task = engine.create_task(config).unwrap();
        engine.start_task(&task.id).await.unwrap();
        until(|| rig.mock.queries.load(SeqCst) >= 2).await;
        assert!(updates.try_recv().is_err());
        assert!(notifications.try_recv().is_err());
        assert_eq!(rig.mock.submits.load(SeqCst), 0);

        rig.mock.new_train_mode.store(2, SeqCst);
        let update = tokio::time::timeout(Duration::from_secs(3), updates.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(update.level, LogLevel::Success);
        assert!(
            matches!(update.event, Some(EngineEvent::NewTrainsDetected { task_id, train_date, train_codes })
            if task_id == task.id && train_date == "2026-12-02" && train_codes == ["G4099"])
        );
        let notice = tokio::time::timeout(Duration::from_secs(3), notifications.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(notice.kind, NotifyEventKind::NewTrainDetected);
        assert_eq!(notice.priority, NotifyPriority::High);
        assert!(notice.body.contains("北京南 → 上海虹桥") && notice.body.contains("G4099"));
        if auto_enroll {
            state(&engine, &task.id, TaskState::LockedPendingPay).await;
            assert_eq!(stored_intents(&rig.path)[0].train_code, "G4099");
            assert_eq!(rig.mock.submits.load(SeqCst), 1);
        } else {
            let observed = rig.mock.queries.load(SeqCst);
            until(|| rig.mock.queries.load(SeqCst) > observed).await;
            assert_eq!(rig.mock.submits.load(SeqCst), 0);
            assert!(updates.try_recv().is_err());
            engine.stop_task(&task.id).unwrap();
        }
    }
    server.abort();
}

#[tokio::test]
async fn train_stop_lookup_normalizes_dates_and_enriches_station_names_from_sqlite() {
    let rig = Rig::new(Mock::default()).await;
    let station = |name: &str, telecode: &str| core_model::Station {
        name: name.into(),
        telecode: telecode.into(),
        phonetic_full: String::new(),
        phonetic_initials: String::new(),
        code: String::new(),
    };
    Storage::open(&rig.path)
        .unwrap()
        .save_stations(
            &[
                station("北京南", "VNP"),
                station("南京南", "NKH"),
                station("上海虹桥", "ZZZ"),
            ],
            FIXTURE_DAYTIME,
        )
        .unwrap();
    let engine = rig.engine();
    let stops = engine
        .query_train_stops("24000G00010A", "VNP", "AOH", "20261202")
        .await
        .unwrap();
    assert_eq!(
        stops
            .iter()
            .map(|stop| stop.station_code.as_deref())
            .collect::<Vec<_>>(),
        [Some("VNP"), Some("NKH"), Some("AOH")]
    );
    assert_eq!(
        stops
            .iter()
            .map(|stop| stop.boarding_date_offset_days)
            .collect::<Vec<_>>(),
        [0, 1, 1]
    );
}

async fn locked_payment_task(rig: &Rig, engine: &BookingEngine) -> TaskRecord {
    let mut task = engine.create_task(rig.config("支付核对").await).unwrap();
    let db = Storage::open(&rig.path).unwrap();
    task.state = TaskState::LockedPendingPay;
    task.last_order_no = Some("E-RECOVERED".into());
    db.save_task(&task).unwrap();
    db.record_order_intent(&OrderIntent {
        id: "locked-to-pay".into(),
        task_id: task.id.clone(),
        account_id: "default".into(),
        intent_type: "normal_booking".into(),
        status: OrderIntentStatus::ConfirmedOrder,
        order_no: Some("E-RECOVERED".into()),
        train_code: "G1".into(),
        train_date: "2026-12-02".into(),
        from_station: "VNP".into(),
        to_station: "AOH".into(),
        from_station_name: None,
        to_station_name: None,
        seat_type: SeatType::SecondClass,
        verified_extension_base: None,
        waitlist_candidates: Vec::new(),
        passenger_names: vec!["示例乘车人".into()],
        reason: None,
        created_at_ms: 0,
        updated_at_ms: 0,
    })
    .unwrap();
    task
}

#[tokio::test]
async fn post_pay_requires_positive_payment_after_disappearance_from_unpaid_orders() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    let task = locked_payment_task(&rig, &engine).await;
    rig.mock.unpaid_mode.store(1, SeqCst);
    let unpaid = engine.verify_post_pay_order("E-RECOVERED").await.unwrap();
    assert!(unpaid.still_unpaid && !unpaid.confirmed_paid);
    assert_eq!(unpaid.status, "still_unpaid");
    for mode in [2, 3, 4, 5] {
        rig.mock.unpaid_mode.store(mode, SeqCst);
        assert!(engine.verify_post_pay_order("E-RECOVERED").await.is_err());
        assert_eq!(
            engine.get_task(&task.id).unwrap().unwrap().state,
            TaskState::LockedPendingPay
        );
        assert!(stored_intents(&rig.path)[0].reason.is_none());
    }
    rig.mock.unpaid_mode.store(0, SeqCst);
    assert!(engine.verify_post_pay_order("fabricated").await.is_err());
    for mode in [0] {
        rig.mock.completed_mode.store(mode, SeqCst);
        let outcome = engine.verify_post_pay_order("E-RECOVERED").await.unwrap();
        assert_eq!(outcome.status, "absent_from_unpaid_needs_verify");
        assert!(!outcome.confirmed_paid && !outcome.still_unpaid);
        assert_eq!(
            engine.get_task(&task.id).unwrap().unwrap().state,
            TaskState::LockedPendingPay
        );
        assert!(stored_intents(&rig.path)[0].reason.is_none());
    }
    *rig.mock.history_tickets.lock().unwrap() =
        vec![mock::order_ticket("示例乘车人", "已支付", "北京南")];
    rig.mock.completed_mode.store(1, SeqCst);
    let confirmed = engine.verify_post_pay_order("E-RECOVERED").await.unwrap();
    assert!(!confirmed.still_unpaid && confirmed.confirmed_paid);
    assert_eq!(confirmed.status, "paid_confirmed");
    assert_eq!(
        engine.get_task(&task.id).unwrap().unwrap().state,
        TaskState::Completed
    );
    assert!(
        stored_intents(&rig.path)[0]
            .reason
            .as_deref()
            .unwrap()
            .contains("已支付订单列表")
    );
}

#[tokio::test]
async fn verified_cancellation_unlocks_the_matching_task() {
    let rig = Rig::new(Mock {
        completed_mode: 2.into(),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let task = locked_payment_task(&rig, &engine).await;
    *rig.mock.history_tickets.lock().unwrap() =
        vec![mock::order_ticket("示例乘车人", "已取消", "北京南")];
    let result = engine.verify_post_pay_order("E-RECOVERED").await.unwrap();
    assert_eq!(result.status, "cancelled_on_12306");
    assert!(!result.confirmed_paid && !result.still_unpaid);
    let updated = engine.get_task(&task.id).unwrap().unwrap();
    assert_eq!(updated.state, TaskState::Idle);
    assert_eq!(updated.last_order_no, None);
    assert_eq!(updated.last_message.as_deref(), Some("订单已在 12306 取消"));
    let intents = stored_intents(&rig.path);
    assert_eq!(intents[0].status, OrderIntentStatus::FailedTerminal);
    assert_eq!(
        intents[0].reason.as_deref(),
        updated.last_message.as_deref()
    );
}

#[tokio::test]
async fn dismiss_requires_complete_cancellation_evidence_before_unlocking() {
    let rig = Rig::new(Mock {
        completed_mode: 3.into(),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let task = locked_payment_task(&rig, &engine).await;
    assert!(engine.delete_task(&task.id).is_err());
    assert!(
        engine
            .dismiss_cancelled_order(&task.id, "E-WRONG")
            .await
            .is_err()
    );
    rig.mock.unpaid_mode.store(1, SeqCst);
    assert_eq!(
        engine
            .dismiss_cancelled_order(&task.id, "E-RECOVERED")
            .await
            .unwrap_err()
            .to_string(),
        "该订单仍在 12306 未支付列表中，请先在 12306 取消后再关闭"
    );
    rig.mock.unpaid_mode.store(2, SeqCst);
    assert_eq!(
        engine
            .dismiss_cancelled_order(&task.id, "E-RECOVERED")
            .await
            .unwrap_err()
            .to_string(),
        "无法核对 12306 未支付订单，请确认登录态后重试"
    );
    assert_eq!(
        engine.get_task(&task.id).unwrap().unwrap().state,
        TaskState::LockedPendingPay
    );
    assert_eq!(
        stored_intents(&rig.path)[0].status,
        OrderIntentStatus::ConfirmedOrder
    );

    rig.mock.unpaid_mode.store(0, SeqCst);
    let still_locked = engine
        .dismiss_cancelled_order(&task.id, "E-RECOVERED")
        .await
        .unwrap_err();
    assert!(still_locked.to_string().contains("无法核对 12306 历史订单"));
    assert_eq!(
        engine.get_task(&task.id).unwrap().unwrap().state,
        TaskState::LockedPendingPay
    );
    *rig.mock.history_tickets.lock().unwrap() =
        vec![mock::order_ticket("示例乘车人", "已取消", "北京南")];
    let unlocked = engine
        .dismiss_cancelled_order(&task.id, "E-RECOVERED")
        .await
        .unwrap();
    assert_eq!(unlocked.state, TaskState::Idle);
    assert!(unlocked.generation > task.generation);
    assert_eq!(unlocked.last_order_no, None);
    assert_eq!(
        unlocked.last_message.as_deref(),
        Some("已确认订单取消，可重新监控或删除任务")
    );
    let intents = stored_intents(&rig.path);
    assert_eq!(intents[0].status, OrderIntentStatus::FailedTerminal);
    assert_eq!(
        intents[0].reason.as_deref(),
        Some("用户已确认该订单在 12306 取消")
    );
    engine.delete_task(&task.id).unwrap();
    assert!(engine.get_task(&task.id).unwrap().is_none());
}

#[tokio::test]
async fn dismissing_an_already_paid_order_records_payment_and_refuses_cancellation() {
    let rig = Rig::new(Mock {
        completed_mode: 1.into(),
        ..Mock::default()
    })
    .await;
    let engine = rig.engine();
    let task = locked_payment_task(&rig, &engine).await;
    *rig.mock.history_tickets.lock().unwrap() =
        vec![mock::order_ticket("示例乘车人", "已支付", "北京南")];
    assert_eq!(
        engine
            .dismiss_cancelled_order(&task.id, "E-RECOVERED")
            .await
            .unwrap_err()
            .to_string(),
        "该订单在 12306 已显示支付成功，已更新为已完成"
    );
    assert_eq!(
        engine.get_task(&task.id).unwrap().unwrap().state,
        TaskState::Completed
    );
    assert_eq!(
        stored_intents(&rig.path)[0].status,
        OrderIntentStatus::ConfirmedOrder
    );
}

#[tokio::test]
async fn explicit_payment_uses_railway_amount_and_reservation_survives_restart() {
    use core_model::PayOrderTarget;

    let rig = Rig::new(Mock::default()).await;
    rig.mock.unpaid_mode.store(1, SeqCst);
    let engine = rig.engine();
    assert!(!engine.auto_pay_settings().unwrap().enabled);
    assert!(engine.auto_pay_settings().unwrap().auto_trigger_on_lock);
    let target = PayOrderTarget {
        order_no: "E-RECOVERED".into(),
        account_id: "default".into(),
        task_id: Some("untrusted task".into()),
        seat_type: None,
        seat_label: "untrusted seat".into(),
        amount_yuan: Some(1.0),
        explicit_user_selected: true,
    };
    assert!(
        engine
            .authorize_payment(target.clone(), true, true)
            .await
            .is_err()
    );
    assert!(
        engine
            .authorize_payment(
                PayOrderTarget {
                    explicit_user_selected: false,
                    ..target.clone()
                },
                true,
                false
            )
            .await
            .is_err()
    );
    let mut standing = mock::order_ticket("第二位", "待支付", "北京南");
    standing["seat_no"] = serde_json::json!("无席");
    *rig.mock.unpaid_tickets.lock().unwrap() = vec![
        mock::order_ticket("示例乘车人", "待支付", "北京南"),
        standing,
    ];
    assert!(
        engine
            .authorize_payment(target.clone(), true, false)
            .await
            .is_err()
    );
    rig.mock.unpaid_tickets.lock().unwrap().clear();
    let payment = engine
        .authorize_payment(target.clone(), true, false)
        .await
        .unwrap();
    assert_eq!(payment.order().amount_yuan, Some(553.0));
    assert_eq!(payment.order().seat_label, "二等座");
    assert!(payment.order().task_id.is_none());
    engine.reserve_payment_submission(&payment).unwrap();
    assert!(engine.reserve_payment_submission(&payment).is_err());
    drop(payment);
    drop(engine);
    let reopened = rig.engine();
    assert!(
        reopened
            .authorize_payment(target, true, false)
            .await
            .is_err()
    );
    assert!(
        reopened
            .verify_post_pay_order("E-RECOVERED")
            .await
            .unwrap()
            .still_unpaid
    );
}

#[tokio::test]
async fn cold_restart_hydrates_a_persisted_passenger_once_before_booking() {
    let rig = Rig::new(Mock::default()).await;
    let task = rig
        .engine()
        .create_task(rig.config("重启后启动").await)
        .unwrap();
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 1);
    let client = fixture_client(&rig.url);
    assert!(!client.has_passenger_credentials(&task.config.passengers));
    let engine = rig.engine();
    engine.replace_client(client.clone());
    engine.recover_on_startup().unwrap();
    engine.start_task(&task.id).await.unwrap();
    assert!(client.has_passenger_credentials(&task.config.passengers));
    state(&engine, &task.id, TaskState::LockedPendingPay).await;
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 2);
}

#[tokio::test]
async fn persisted_passenger_cache_is_masked_and_available_on_maintenance_redirect() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    let live = engine.fetch_passengers("default").await.unwrap();
    let db = Storage::open(&rig.path).unwrap();
    let snapshot = db
        .get_kv("cached_passengers:default")
        .unwrap()
        .unwrap()
        .to_string();
    for sensitive in [
        "DUMMY0000000000002",
        "00000000003",
        "allEncStr",
        "synthetic",
    ] {
        assert!(!snapshot.contains(sensitive));
    }
    assert!(snapshot.contains("****0002") && snapshot.contains("****0003"));
    drop(db);
    drop(engine);

    let engine = rig.engine();
    let client = fixture_client(&rig.url).with_wall_clock(|| FIXTURE_MAINTENANCE);
    engine.replace_client(client.clone());
    rig.mock.passenger_mode.store(4, SeqCst);
    assert_eq!(engine.cached_passengers("default").unwrap(), live);
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 1);
    assert_eq!(engine.fetch_passengers("default").await.unwrap(), live);
    assert!(!client.has_passenger_credentials(&live));
    engine
        .replace_session(client.clone(), Some("missing".into()))
        .unwrap();
    let error = engine.fetch_passengers("missing").await.unwrap_err();
    assert!(matches!(
        error,
        core_engine::StorageError::Railway(core_model::CoreError::Maintenance(_))
    ));
    assert!(error.to_string().contains("周二 23:30"));

    engine
        .replace_session(fixture_client(&rig.url), Some("default".into()))
        .unwrap();
    assert!(matches!(
        engine.fetch_passengers("default").await,
        Err(core_engine::StorageError::Railway(
            core_model::CoreError::Http { status: 302, .. }
        ))
    ));
}

#[tokio::test]
async fn scheduled_task_starts_on_masked_cache_during_maintenance_and_hydrates_at_reopen() {
    let rig = Rig::new(Mock::default()).await;
    let engine = Arc::new(BookingEngine::new(
        Arc::new(Mutex::new(Storage::open(&rig.path).unwrap())),
        rig.client.clone(),
        EngineOptions {
            request_spacing: Duration::ZERO,
            keepalive_interval: Duration::from_millis(10),
            ..Default::default()
        },
        |_| {},
    ));
    engine.fetch_passengers("default").await.unwrap();
    let mut config = config(
        "维护期间预配置",
        engine.cached_passengers("default").unwrap(),
    );
    config.sale_start_at_ms = Some(core_model::unix_time_ms(std::time::SystemTime::now()) + 30_000);
    let task = engine.create_task(config).unwrap();
    let wall = Arc::new(AtomicI64::new(FIXTURE_REOPEN - 120));
    let time = wall.clone();
    let client = fixture_client(&rig.url).with_wall_clock(move || time.load(SeqCst));
    engine.replace_client(client.clone());
    rig.mock.passenger_mode.store(4, SeqCst);
    rig.mock.session_mode.store(2, SeqCst);

    let started = engine.start_task(&task.id).await.unwrap();
    assert_eq!(started.state, TaskState::Monitoring);
    assert!(!client.has_passenger_credentials(&started.config.passengers));
    tokio::time::sleep(Duration::from_millis(45)).await;
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 1);
    assert_eq!(rig.mock.session_checks.load(SeqCst), 0);
    assert!(!engine.session_expired());

    rig.mock.passenger_mode.store(0, SeqCst);
    rig.mock.session_mode.store(0, SeqCst);
    wall.store(FIXTURE_REOPEN, SeqCst);
    until(|| client.has_passenger_credentials(&started.config.passengers)).await;
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 2);
    assert_eq!(rig.mock.queries.load(SeqCst), 0);
    assert_eq!(
        engine.get_task(&task.id).unwrap().unwrap().state,
        TaskState::Monitoring
    );
    engine.stop_task(&task.id).unwrap();
}

#[tokio::test]
async fn scheduled_tasks_share_one_refresh_of_stale_passenger_credentials() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    let wall = Arc::new(AtomicI64::new(FIXTURE_DAYTIME));
    let time = wall.clone();
    let client = fixture_client(&rig.url).with_wall_clock(move || time.load(SeqCst));
    engine.replace_client(client.clone());
    let passengers = engine.fetch_passengers("default").await.unwrap();
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 1);
    let mut config = config("两个倒计时任务", passengers);
    config.sale_start_at_ms = Some(core_model::unix_time_ms(std::time::SystemTime::now()) + 60_000);
    let first = engine.create_task(config.clone()).unwrap();
    let second = engine.create_task(config).unwrap();
    wall.store(FIXTURE_DAYTIME + 16 * 60_000, SeqCst);
    let (first_start, second_start) =
        tokio::join!(engine.start_task(&first.id), engine.start_task(&second.id));
    assert!(first_start.is_ok() && second_start.is_ok());
    until(|| rig.mock.passenger_fetches.load(SeqCst) == 2).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 2);
    assert_eq!(rig.mock.queries.load(SeqCst), 0);
    engine.stop_all_tasks().unwrap();
}

#[tokio::test]
async fn missing_passengers_after_refresh_prevent_monitoring() {
    let rig = Rig::new(Mock::default()).await;
    let task = rig
        .engine()
        .create_task(rig.config("乘车人已删除").await)
        .unwrap();
    rig.mock.passenger_mode.store(1, SeqCst);
    let engine = rig.engine();
    engine.replace_client(fixture_client(&rig.url));
    let error = engine.start_task(&task.id).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "乘车人凭据缺失，请先登录 12306 并重新拉取乘车人列表"
    );
    assert_eq!(
        engine.get_task(&task.id).unwrap().unwrap().state,
        TaskState::Idle
    );
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 2);
    assert_eq!(rig.mock.queries.load(SeqCst), 0);
    assert_eq!(rig.mock.submits.load(SeqCst), 0);
}

#[tokio::test]
async fn keepalive_ignores_transient_errors_and_notifies_only_on_confirmed_expiry() {
    use axum::{Json, Router, routing::post};
    use core_model::{LogLevel, NotifyEvent, NotifyEventKind, NotifyPriority, NotifySettings};
    use core_notify::NotifyDispatcher;

    let rig = Rig::new(Mock {
        no_seat_only: true,
        ..Default::default()
    })
    .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/notify", listener.local_addr().unwrap());
    let (send, mut notifications) = tokio::sync::mpsc::unbounded_channel();
    let routes = Router::new().route(
        "/notify",
        post(move |Json(event): Json<NotifyEvent>| async move {
            send.send(event).unwrap();
            axum::http::StatusCode::OK
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let dispatcher = NotifyDispatcher::new(None, None)
        .unwrap()
        .with_secret_hydrator(move |secrets, _| secrets.webhook_url.push_str(&endpoint));
    let warnings = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = warnings.clone();
    let engine = Arc::new(
        BookingEngine::new(
            Arc::new(Mutex::new(Storage::open(&rig.path).unwrap())),
            rig.client.clone(),
            EngineOptions {
                request_spacing: Duration::ZERO,
                keepalive_interval: Duration::from_millis(40),
                ..Default::default()
            },
            move |entry| {
                if entry.level == LogLevel::Warn {
                    log.lock().unwrap().push(entry.message);
                }
            },
        )
        .with_notify_dispatcher(dispatcher),
    );
    let mut settings = NotifySettings {
        sound_enabled: false,
        os_native_enabled: false,
        ..Default::default()
    };
    settings.webhook.enabled = true;
    engine.save_notify_settings(&settings).unwrap();
    let config = rig.config("登录态持续监控").await;
    let first = engine.create_task(config.clone()).unwrap();
    let second = engine.create_task(config).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(rig.mock.session_checks.load(SeqCst), 0);

    rig.mock.session_mode.store(1, SeqCst);
    engine.start_task(&first.id).await.unwrap();
    engine.start_task(&second.id).await.unwrap();
    until(|| {
        warnings
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.contains("监控继续运行"))
    })
    .await;
    for task in [&first, &second] {
        assert_eq!(
            engine.get_task(&task.id).unwrap().unwrap().state,
            TaskState::Monitoring
        );
    }
    assert!(notifications.try_recv().is_err());

    rig.mock.session_mode.store(2, SeqCst);
    for task in [&first, &second] {
        let stopped = state(&engine, &task.id, TaskState::Idle).await;
        assert_eq!(
            stopped.last_message.as_deref(),
            Some("检测到 12306 登录态已失效，已自动暂停监控任务，请重新登录")
        );
    }
    let notice = tokio::time::timeout(Duration::from_secs(2), notifications.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notice.kind, NotifyEventKind::SessionExpired);
    assert_eq!(notice.priority, NotifyPriority::High);
    let requests = rig.mock.session_checks.load(SeqCst);
    tokio::time::sleep(Duration::from_millis(130)).await;
    assert_eq!(rig.mock.session_checks.load(SeqCst), requests);
    assert!(notifications.try_recv().is_err());
    assert_eq!(rig.mock.submits.load(SeqCst), 0);
    server.abort();
}

#[tokio::test]
async fn cdn_read_falls_back_after_throttling_and_never_receives_booking_or_session_requests() {
    use axum::{Json, Router, extract::Request, http::StatusCode, response::IntoResponse};
    use core_cdn::{CdnPool, PoolOptions};
    use core_model::{CdnNodeHealth, CdnNodeSource, TicketQueryParams};
    use serde_json::json;
    use std::sync::atomic::AtomicBool;

    let rig = Rig::new(Mock::default()).await;
    let direct_address = rig.url.strip_prefix("http://").unwrap().parse().unwrap();
    let base = "http://rail.test/";
    let direct = reqwest::Client::builder()
        .no_proxy()
        .resolve("rail.test", direct_address)
        .build()
        .unwrap();
    let client = Client12306::new(direct)
        .with_base_url(base)
        .unwrap()
        .with_today_cst("2026-12-01")
        .unwrap()
        .with_wall_clock(|| FIXTURE_DAYTIME);
    let pool = Arc::new(CdnPool::new(PoolOptions::default()));
    let local = "127.0.0.1".parse().unwrap();
    pool.add_candidates([(local, CdnNodeSource::Seed)]);
    pool.set_enabled(true);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let received = requests.clone();
    let limited = Arc::new(AtomicBool::new(false));
    let throttled = limited.clone();
    let routes = Router::new().fallback(move |request: Request| {
        let received = received.clone();
        let throttled = throttled.clone();
        async move {
            received
                .lock()
                .unwrap()
                .push((request.method().clone(), request.uri().path().to_owned()));
            if request.method() == "GET" && request.uri().path() == "/otn/czxx/queryByTrainNo" {
                return Json(mock::train_stops_payload()).into_response();
            }
            if request.method() != "GET" || request.uri().path() != "/otn/leftTicket/query" {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            if throttled.load(SeqCst) {
                return StatusCode::TOO_MANY_REQUESTS.into_response();
            }
            Json(json!({"status":true,"data":{"result":[]}})).into_response()
        }
    });
    let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    let engine = Arc::new(
        BookingEngine::new(
            Arc::new(Mutex::new(Storage::open(&rig.path).unwrap())),
            client,
            EngineOptions {
                request_spacing: Duration::ZERO,
                ..Default::default()
            },
            |_| {},
        )
        .with_cdn_pool(pool.clone()),
    );
    let sticky = engine.client();
    engine
        .replace_session(sticky.clone(), Some("default".into()))
        .unwrap();
    let mut target = sticky.cdn_probe_target().await.unwrap();
    assert!(
        target
            .url
            .query_pairs()
            .any(|(key, value)| key == "leftTicketDTO.train_date" && value == "2026-12-02")
    );
    target.override_port = Some(port);
    assert_eq!(pool.probe_all(&target, None).await.prewarmed, 1);
    let stops = sticky
        .query_train_stops("24000G00010A", "VNP", "AOH", "20261202")
        .await
        .unwrap();
    assert_eq!(stops[1].boarding_date_offset_days, 1);
    let passengers = sticky.fetch_passengers().await.unwrap();
    assert!(sticky.check_user().await.unwrap());
    assert_eq!(rig.mock.passenger_fetches.load(SeqCst), 1);
    assert_eq!(rig.mock.session_checks.load(SeqCst), 1);

    let params = TicketQueryParams {
        train_date: "2026-12-02".into(),
        from_station: "VNP".into(),
        to_station: "AOH".into(),
        purpose_code: PurposeCode::Adult,
    };
    assert!(
        sticky
            .query_tickets(&params)
            .await
            .unwrap()
            .trains
            .is_empty()
    );
    assert_eq!(rig.mock.queries.load(SeqCst), 0);
    let beyond_presale = TicketQueryParams {
        train_date: "2026-12-16".into(),
        ..params.clone()
    };
    assert!(pool.select_read_node().is_some());
    limited.store(true, SeqCst);
    assert!(matches!(
        sticky.query_tickets(&beyond_presale).await,
        Err(core_model::CoreError::InvalidData(message)) if message.contains("尚未进入")
    ));
    assert_eq!(rig.mock.queries.load(SeqCst), 1);
    let fallback = sticky.query_tickets(&params).await.unwrap();
    assert_eq!(fallback.trains[0].train_code, "G1");
    assert_eq!(rig.mock.queries.load(SeqCst), 2);
    assert!(pool.select_read_node().is_none());
    assert_eq!(pool.status().nodes[0].health, CdnNodeHealth::CoolingDown);
    assert_eq!(
        pool.status().nodes[0].last_error.as_deref(),
        Some("HTTP 429")
    );

    let task = engine
        .create_task(config("仅余票走 CDN", passengers))
        .unwrap();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::LockedPendingPay).await;
    assert_eq!(rig.mock.submits.load(SeqCst), 1);
    assert_eq!(rig.mock.confirms.load(SeqCst), 1);
    assert!(sticky.query_unpaid_orders().await.unwrap().is_empty());
    assert!(sticky.query_completed_orders().await.unwrap().is_empty());
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests
            .iter()
            .filter(|(_, path)| path == "/otn/czxx/queryByTrainNo")
            .count(),
        1
    );
    assert!(requests.iter().all(|(method, path)| method == "GET"
        && matches!(
            path.as_str(),
            "/otn/leftTicket/query" | "/otn/czxx/queryByTrainNo"
        )));
    server.abort();
}

#[tokio::test]
async fn cdn_scores_and_enabled_flag_restore_without_warming_on_database_open() {
    use core_cdn::PersistedScore;
    use core_model::{CdnNodeHealth, CdnNodeSource, unix_time_ms};

    let rig = Rig::new(Mock::default()).await;
    let ip = "203.119.1.1".parse().unwrap();
    let now = unix_time_ms(std::time::SystemTime::now());
    let score = PersistedScore {
        ip,
        ewma_ms: Some(57.5),
        success_count: 4,
        fail_count: 2,
        consecutive_failures: 2,
        circuit_until_ms: Some(now + 60_000),
        last_checked_at_ms: Some(now),
        cooldown_level: 1,
    };
    {
        let mut storage = Storage::open(&rig.path).unwrap();
        storage.save_cdn_scores(&[score]).unwrap();
        let engine = rig.engine();
        engine.set_cdn_enabled(true).unwrap();
    }
    let engine = rig.engine();
    engine.restore_cdn().unwrap();
    let status = engine.cdn_status();
    assert!(status.enabled);
    assert_eq!(status.active_top_n, 0);
    let node = status
        .nodes
        .iter()
        .find(|node| node.ip == ip.to_string())
        .unwrap();
    assert_eq!(node.source, CdnNodeSource::History);
    assert_eq!(node.health, CdnNodeHealth::CoolingDown);
    assert_eq!(node.ewma_ms, Some(57.5));
    assert_eq!(node.consecutive_failures, 2);
    engine.reset_cdn_breakers().unwrap();
    let storage = Storage::open(&rig.path).unwrap();
    let saved = storage.load_cdn_scores().unwrap();
    assert_eq!(saved[0].circuit_until_ms, None);
    assert_eq!(saved[0].cooldown_level, 0);
    assert_eq!(rig.mock.queries.load(SeqCst), 0);
}

#[tokio::test]
async fn seat_evidence_required_for_recovery_and_automatic_payment() {
    use core_model::{AutoPaySettings, PayOrderTarget};
    for seats in [
        vec!["一等座"],
        vec!["二等座", "一等座"],
        vec!["一等座", "二等座"],
        vec!["二等座", ""],
        vec!["", "二等座"],
        vec![""],
    ] {
        let rig = Rig::new(Mock::default()).await;
        let engine = rig.engine();
        let names = &["示例乘车人", "第二位"][..seats.len()];
        let task = seed_unknown_order(&rig, &engine, names).await;
        engine
            .save_auto_pay_settings(&AutoPaySettings {
                enabled: true,
                ..Default::default()
            })
            .unwrap();
        let valid: Vec<_> = names
            .iter()
            .map(|name| mock::order_ticket(name, "待支付", "北京南"))
            .collect();
        let mut invalid = valid.clone();
        for (ticket, seat) in invalid.iter_mut().zip(seats) {
            if seat.is_empty() {
                ticket.as_object_mut().unwrap().remove("seat_type_name");
            } else {
                ticket["seat_type_name"] = serde_json::json!(seat);
            }
        }
        *rig.mock.unpaid_tickets.lock().unwrap() = invalid.clone();
        let result = engine.reconcile_unknown_orders("default").await.unwrap();
        assert_eq!((result.still_unknown, result.cleared_intents), (1, 0));
        assert!(result.resolved_orders.is_empty());
        assert_eq!(rig.locked_events.load(SeqCst), 0);
        assert_eq!(
            engine.get_task(&task.id).unwrap().unwrap().state,
            TaskState::UnknownResult
        );
        assert_eq!(
            stored_intents(&rig.path)[0].status,
            OrderIntentStatus::UnknownResult
        );
        *rig.mock.unpaid_tickets.lock().unwrap() = valid.clone();
        assert_eq!(
            engine
                .reconcile_unknown_orders("default")
                .await
                .unwrap()
                .resolved_orders
                .len(),
            1
        );
        assert_eq!(rig.locked_events.load(SeqCst), 1);
        let target = PayOrderTarget {
            order_no: "E-RECOVERED".into(),
            account_id: "default".into(),
            task_id: Some(task.id),
            seat_type: Some(SeatType::SecondClass),
            seat_label: "二等座".into(),
            amount_yuan: None,
            explicit_user_selected: false,
        };
        *rig.mock.unpaid_tickets.lock().unwrap() = invalid;
        assert!(
            engine
                .authorize_payment(target.clone(), true, true)
                .await
                .is_err()
        );
        *rig.mock.unpaid_tickets.lock().unwrap() = valid;
        engine.authorize_payment(target, true, true).await.unwrap();
        assert_eq!(rig.mock.unpaid_checks.load(SeqCst), 4);
        assert_eq!(rig.mock.completed_checks.load(SeqCst), 2);
        assert_eq!(rig.mock.submits.load(SeqCst), 0);
        assert_eq!(rig.mock.confirms.load(SeqCst), 0);
    }
}

#[tokio::test]
async fn seat_evidence_conflicts_cannot_clear_as_paid_or_cancelled() {
    for status in ["已支付", "已取消"] {
        let rig = Rig::new(Mock::default()).await;
        let engine = rig.engine();
        let mut ticket = mock::order_ticket("示例乘车人", status, "北京南");
        ticket["seat_type_name"] = serde_json::json!("一等座");
        *rig.mock.history_tickets.lock().unwrap() = vec![ticket.clone()];
        let task = seed_unknown_order(&rig, &engine, &["示例乘车人"]).await;
        let result = engine.reconcile_unknown_orders("default").await.unwrap();
        assert_eq!((result.still_unknown, result.cleared_intents), (1, 0));
        assert_eq!(
            engine.get_task(&task.id).unwrap().unwrap().state,
            TaskState::UnknownResult
        );
        ticket.as_object_mut().unwrap().remove("seat_type_name");
        *rig.mock.history_tickets.lock().unwrap() = vec![ticket];
        assert_eq!(
            engine
                .reconcile_unknown_orders("default")
                .await
                .unwrap()
                .still_unknown,
            1
        );
        assert_eq!(rig.locked_events.load(SeqCst), 0);
    }
}

#[tokio::test]
async fn seat_evidence_conflicts_keep_known_order_locked() {
    let rig = Rig::new(Mock::default()).await;
    let engine = rig.engine();
    let task = locked_payment_task(&rig, &engine).await;
    for status in ["已支付", "已取消"] {
        let mut ticket = mock::order_ticket("示例乘车人", status, "北京南");
        ticket["seat_type_name"] = serde_json::json!("一等座");
        *rig.mock.history_tickets.lock().unwrap() = vec![ticket];
        let result = engine.verify_post_pay_order("E-RECOVERED").await.unwrap();
        assert_eq!(result.status, "absent_from_unpaid_needs_verify");
        assert!(
            engine
                .dismiss_cancelled_order(&task.id, "E-RECOVERED")
                .await
                .is_err()
        );
        assert_eq!(
            engine.get_task(&task.id).unwrap().unwrap().state,
            TaskState::LockedPendingPay
        );
    }
}
