#[path = "../../core-12306/test-support/phase3.rs"]
mod rail;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use core_12306::Client12306;
use core_engine::{BookingEngine, EngineOptions, Storage};
use core_model::{
    AutoPaySettings, BarkConfig, MultiStationStrategy, NormalWaitlistCoordination, NotifyEvent,
    NotifyEventKind, NotifyPriority, NotifySettings, OrderIntentStatus, PartialSubmitPolicy,
    PayOrderTarget, PurposeCode, SeatType, SmtpConfig, StationExtensionCandidate, TaskConfig,
    TaskRecord, TaskState, TicketQueryParams, TrainRoute, WaitlistConfig, WaitlistState,
    WeChatPushConfig, WeChatPushProvider, WebhookConfig,
};
use core_notify::NotifyDispatcher;
use rail::{RailMock, Route};
use serde_json::{Value, json};
use tokio::sync::Barrier;

const TODAY: &str = "2026-12-01";
const TRAVEL: &str = "2026-12-02";
const LATER: &str = "2026-12-03";
const YESTERDAY: &str = "2026-11-30";

struct Rig {
    _dir: tempfile::TempDir,
    path: PathBuf,
    mock: Arc<RailMock>,
    client: Client12306,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Rig {
    async fn new(routes: Vec<Route>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("phase3.db");
        let mock = Arc::new(RailMock::new(routes, path.clone()));
        let (base, server) = rail::serve(mock.clone()).await;
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_millis(400))
            .retry(reqwest::retry::never())
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let client = Client12306::new(http)
            .with_base_url(base)
            .unwrap()
            .with_today_cst(TODAY)
            .unwrap()
            .with_wall_clock(|| 1_796_097_600_000); // 2026-12-01 12:00 CST
        Self {
            _dir: dir,
            path,
            mock,
            client,
            server,
        }
    }

    fn engine(&self, notify: Option<NotifyDispatcher>) -> Arc<BookingEngine> {
        let mut engine = BookingEngine::new(
            Arc::new(Mutex::new(Storage::open(&self.path).unwrap())),
            self.client.clone(),
            EngineOptions {
                request_spacing: Duration::ZERO,
                wait_attempts: 2,
                wait_interval: Duration::from_millis(10),
                clock_samples: 1,
                keepalive_interval: Duration::from_secs(240),
            },
            |_| {},
        );
        if let Some(notify) = notify {
            engine = engine.with_notify_dispatcher(notify);
        }
        Arc::new(engine)
    }

    async fn config(&self, date: &str, count: usize) -> TaskConfig {
        let mut passengers = self.client.fetch_passengers().await.unwrap();
        passengers.truncate(count);
        TaskConfig {
            name: "第三阶段回归".into(),
            account_id: "default".into(),
            train_dates: vec![date.into()],
            from_station: "VNP".into(),
            from_station_name: "北京南".into(),
            to_station: "AOH".into(),
            to_station_name: "上海虹桥".into(),
            train_codes: vec!["G1".into()],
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
            seat_preference: Default::default(),
            group_id: None,
            waitlist: Default::default(),
            multi_station: Default::default(),
            partial_submit: Default::default(),
        }
    }
}

fn route(from: &'static str, date: &'static str, seats: u32, waiting: bool) -> Route {
    Route {
        from,
        to: "AOH",
        date,
        seats,
        waiting,
    }
}

async fn until(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("fixture condition did not become true");
}

async fn state(engine: &BookingEngine, id: &str, wanted: TaskState) -> TaskRecord {
    let current = || engine.get_task(id).unwrap().unwrap();
    until(|| current().state == wanted).await;
    current()
}

#[tokio::test]
async fn waitlist_prepay_cap_happy_path_and_timeout_recovery() {
    for (cap, timeout) in [(300.0, false), (350.0, false), (350.0, true)] {
        let rig = Rig::new(vec![route("VNP", TRAVEL, 0, true)]).await;
        rig.mock.waitlist_timeout.store(timeout, SeqCst);
        let engine = rig.engine(None);
        let mut config = rig.config(TRAVEL, 1).await;
        config.waitlist = WaitlistConfig {
            enabled: true,
            max_prepay_yuan: Some(cap),
            coordination: if timeout {
                NormalWaitlistCoordination::WaitlistOnly
            } else {
                NormalWaitlistCoordination::NormalFirstFallbackWaitlist
            },
            ..Default::default()
        };
        let task = engine.create_task(config.clone()).unwrap();
        engine.start_task(&task.id).await.unwrap();
        if cap < 350.0 {
            until(|| {
                engine
                    .get_task(&task.id)
                    .unwrap()
                    .unwrap()
                    .last_message
                    .is_some_and(|message| message.contains("预付款超过上限"))
            })
            .await;
            assert_eq!(rig.mock.waitlist_confirms.load(SeqCst), 0);
            assert!(engine.list_order_intents(10).unwrap().is_empty());
            assert_eq!(engine.stop_task(&task.id).unwrap().state, TaskState::Idle);
        } else if timeout {
            let unknown = state(&engine, &task.id, TaskState::UnknownResult).await;
            assert_eq!(unknown.waitlist_state, WaitlistState::PrepayUnknown);
            assert_eq!(
                engine.list_order_intents(10).unwrap()[0].status,
                OrderIntentStatus::UnknownResult
            );
            let sibling = engine.create_task(config).unwrap();
            assert!(engine.start_task(&sibling.id).await.is_err());
            until(|| Arc::strong_count(&engine) == 1).await;
            drop(engine);

            let engine = rig.engine(None);
            assert_eq!(engine.recover_on_startup().unwrap(), 1);
            assert_eq!(
                engine.get_task(&task.id).unwrap().unwrap().waitlist_state,
                WaitlistState::PrepayUnknown
            );
            rig.mock.malformed_unpaid.store(true, SeqCst);
            assert!(engine.reconcile_unknown_orders("default").await.is_err());
            assert!(engine.start_task(&sibling.id).await.is_err());
            rig.mock.malformed_unpaid.store(false, SeqCst);
            let empty = engine.reconcile_unknown_orders("default").await.unwrap();
            assert_eq!(empty.checked_intents, 1);
            assert_eq!(empty.cleared_intents, 0);
            assert_eq!(empty.still_unknown, 1);
            assert!(empty.resolved_waitlist_orders.is_empty());
            assert!(empty.message.contains("仍待核对 1 项"));
            let saved = engine.get_task(&task.id).unwrap().unwrap();
            assert_eq!(saved.state, TaskState::UnknownResult);
            assert_eq!(saved.waitlist_state, WaitlistState::PrepayUnknown);
            assert_eq!(saved.last_message, unknown.last_message);
            assert_eq!(
                engine.list_order_intents(10).unwrap()[0].status,
                OrderIntentStatus::UnknownResult
            );
            assert!(engine.start_task(&sibling.id).await.is_err());

            rig.mock.waitlist_recovery.store(true, SeqCst);
            let db = Storage::open(&rig.path).unwrap();
            let mut mismatched = unknown.clone();
            mismatched
                .config
                .train_routes
                .push(selected_route("BJP", "AOH"));
            db.save_task(&mismatched).unwrap();
            let blocked = engine.reconcile_unknown_orders("default").await.unwrap();
            assert_eq!((blocked.still_unknown, blocked.cleared_intents), (1, 0));
            assert!(blocked.resolved_waitlist_orders.is_empty());
            db.save_task(&unknown).unwrap();
            let resolved = engine.reconcile_unknown_orders("default").await.unwrap();
            assert_eq!(resolved.resolved_waitlist_orders.len(), 1);
            assert_eq!(resolved.cleared_intents, 0);
            assert_eq!(
                resolved.resolved_waitlist_orders[0].reserve_no,
                "W-RECOVERED"
            );
            assert_eq!(resolved.still_unknown, 0);
            let saved = state(&engine, &task.id, TaskState::WaitlistActive).await;
            assert_eq!(saved.waitlist_state, WaitlistState::SubmittedPendingPrepay);
            assert_eq!(saved.last_waitlist_no.as_deref(), Some("W-RECOVERED"));
            assert_eq!(rig.mock.waitlist_confirms.load(SeqCst), 1);
        } else {
            let waiting = state(&engine, &task.id, TaskState::WaitlistActive).await;
            assert_eq!(
                waiting.waitlist_state,
                WaitlistState::SubmittedPendingPrepay
            );
            assert_eq!(waiting.last_waitlist_no.as_deref(), Some("W-FIXTURE"));
            let intent = &engine.list_order_intents(10).unwrap()[0];
            assert_eq!(intent.status, OrderIntentStatus::ConfirmedOrder);
            assert_eq!(intent.intent_type, "waitlist");
        }
        assert!(rig.mock.submits.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn waitlist_empty_reconciliation_ages_from_unknown_result_after_restart() {
    let rig = Rig::new(vec![route("VNP", TRAVEL, 0, true)]).await;
    rig.mock.waitlist_timeout.store(true, SeqCst);
    let engine = rig.engine(None);
    let mut config = rig.config(TRAVEL, 1).await;
    config.waitlist = WaitlistConfig {
        enabled: true,
        coordination: NormalWaitlistCoordination::WaitlistOnly,
        ..Default::default()
    };
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::UnknownResult).await;
    let mut intent = engine.list_order_intents(10).unwrap().remove(0);
    until(|| Arc::strong_count(&engine) == 1).await;
    drop(engine);

    let db = rusqlite::Connection::open(&rig.path).unwrap();
    // Simulate a slow confirm and advance the persisted clock without waiting two minutes.
    intent.created_at_ms -= 240_000;
    let mut restart_at_age = |age_ms| {
        intent.updated_at_ms = core_model::unix_time_ms(std::time::SystemTime::now()) - age_ms;
        db.execute(
            "UPDATE order_intents SET created_at=?1, updated_at=?2, payload_json=?3 WHERE id=?4",
            rusqlite::params![
                intent.created_at_ms,
                intent.updated_at_ms,
                serde_json::to_string(&intent).unwrap(),
                intent.id
            ],
        )
        .unwrap();
        let engine = rig.engine(None);
        assert_eq!(engine.recover_on_startup().unwrap(), 1);
        (engine, intent.updated_at_ms)
    };
    let (engine, updated_at_ms) = restart_at_age(119_000);
    let early = engine.reconcile_unknown_orders("default").await.unwrap();
    assert_eq!(early.checked_intents, 1);
    assert_eq!(early.cleared_intents, 0);
    assert_eq!(early.still_unknown, 1);
    assert!(early.resolved_waitlist_orders.is_empty());
    let stored = engine.list_order_intents(10).unwrap().remove(0);
    assert_eq!(stored.status, OrderIntentStatus::UnknownResult);
    assert_eq!(stored.updated_at_ms, updated_at_ms);
    assert!(engine.start_task(&task.id).await.is_err());
    drop(engine);

    let (engine, _) = restart_at_age(120_000);
    let mature = engine.reconcile_unknown_orders("default").await.unwrap();
    assert_eq!(mature.checked_intents, 1);
    assert_eq!(mature.cleared_intents, 1);
    assert_eq!(mature.still_unknown, 0);
    assert!(mature.resolved_waitlist_orders.is_empty());
    assert_eq!(
        engine.list_order_intents(10).unwrap()[0].status,
        OrderIntentStatus::ReconciledNoOrder
    );
    let saved = engine.get_task(&task.id).unwrap().unwrap();
    assert_eq!(saved.state, TaskState::Idle);
    assert_eq!(saved.waitlist_state, WaitlistState::None);
    assert_eq!(
        saved.last_message.as_deref(),
        Some("铁路候补订单列表中没有匹配订单")
    );
    assert_eq!(rig.mock.waitlist_confirms.load(SeqCst), 1);
    rig.mock.waitlist_timeout.store(false, SeqCst);
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::WaitlistActive).await;
    assert_eq!(rig.mock.waitlist_confirms.load(SeqCst), 2);
}

#[tokio::test]
async fn missing_waitlist_rate_clears_a_previously_persisted_estimate() {
    let rig = Rig::new(vec![route("VNP", TRAVEL, 0, true)]).await;
    rig.mock.missing_waitlist_rate.store(true, SeqCst);
    let engine = rig.engine(None);
    let mut config = rig.config(TRAVEL, 1).await;
    config.waitlist = WaitlistConfig {
        enabled: true,
        coordination: NormalWaitlistCoordination::WaitlistOnly,
        ..Default::default()
    };
    let mut task = engine.create_task(config).unwrap();
    task.last_waitlist_success_rate = Some("高".into());
    Storage::open(&rig.path).unwrap().save_task(&task).unwrap();
    engine.start_task(&task.id).await.unwrap();
    let waiting = state(&engine, &task.id, TaskState::WaitlistActive).await;
    assert!(waiting.last_waitlist_success_rate.is_none());
}

#[tokio::test]
async fn multi_combo_waitlist_sends_one_order_persists_rate_and_recovers_a_later_choice() {
    let rig = Rig::new(vec![route("VNP", TRAVEL, 0, true)]).await;
    rig.mock.multi_waitlist.store(true, SeqCst);
    rig.mock.waitlist_timeout.store(true, SeqCst);
    let engine = rig.engine(None);
    let mut config = rig.config(TRAVEL, 1).await;
    config.train_codes.clear();
    config.seat_priorities = vec![SeatType::SecondClass, SeatType::FirstClass];
    config.waitlist = WaitlistConfig {
        enabled: true,
        deadline_minutes_before_departure: 20,
        coordination: NormalWaitlistCoordination::WaitlistOnly,
        ..Default::default()
    };
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    let observed = state(&engine, &task.id, TaskState::UnknownResult).await;
    assert_eq!(
        observed.last_waitlist_success_rate.as_deref(),
        Some("成功率较高 / 中")
    );
    assert_eq!(rig.mock.waitlist_confirms.load(SeqCst), 1);
    let intent = &engine.list_order_intents(5).unwrap()[0];
    assert_eq!(
        intent
            .waitlist_candidates
            .iter()
            .map(|choice| (choice.train_code.as_str(), choice.seat_type))
            .collect::<Vec<_>>(),
        [
            ("G1", SeatType::SecondClass),
            ("G2", SeatType::SecondClass),
            ("G2", SeatType::FirstClass)
        ]
    );
    until(|| Arc::strong_count(&engine) == 1).await;
    drop(engine);

    let engine = rig.engine(None);
    assert_eq!(engine.recover_on_startup().unwrap(), 1);
    rig.mock.waitlist_recovery.store(true, SeqCst);
    let outcome = engine.reconcile_unknown_orders("default").await.unwrap();
    assert_eq!(outcome.resolved_waitlist_orders.len(), 1);
    assert_eq!(outcome.resolved_waitlist_orders[0].train_code, "G2");
    assert_eq!(outcome.resolved_waitlist_orders[0].routes.len(), 2);
    let saved = engine.get_task(&task.id).unwrap().unwrap();
    assert_eq!(saved.state, TaskState::WaitlistActive);
    assert_eq!(
        saved.last_waitlist_success_rate.as_deref(),
        Some("成功率较高 / 中")
    );
    assert_eq!(rig.mock.waitlist_confirms.load(SeqCst), 1);
}

#[tokio::test]
async fn alternative_group_stops_only_its_own_siblings() {
    let rig = Rig::new(vec![
        route("VNP", TRAVEL, 1, false),
        route("VNP", LATER, 0, false),
    ])
    .await;
    let engine = rig.engine(None);
    let group = engine
        .create_alternative_group("行程一".into(), true, false)
        .unwrap();
    let mut a = rig.config(TRAVEL, 1).await;
    a.group_id = Some(group.id.clone());
    let mut b = rig.config(LATER, 1).await;
    b.group_id = Some(group.id);
    b.waitlist = WaitlistConfig {
        enabled: true,
        coordination: NormalWaitlistCoordination::ParallelCancelWaitlistOnNormal,
        ..Default::default()
    };
    let a = engine.create_task(a).unwrap();
    let b = engine.create_task(b).unwrap();
    let mut independent = rig.config(LATER, 1).await;
    independent.account_id = "another".into();
    let c = engine.create_task(independent).unwrap();
    let running_b = engine.start_task(&b.id).await.unwrap();
    let running_c = engine.start_task(&c.id).await.unwrap();
    until(|| {
        rig.mock
            .queries
            .lock()
            .unwrap()
            .iter()
            .any(|(_, _, date)| date == LATER)
    })
    .await;

    engine.start_task(&a.id).await.unwrap();
    state(&engine, &a.id, TaskState::LockedPendingPay).await;
    let sibling = state(&engine, &b.id, TaskState::Idle).await;
    assert!(sibling.generation > running_b.generation);
    assert_eq!(sibling.waitlist_state, WaitlistState::Cancelled);
    let independent = state(&engine, &c.id, TaskState::Monitoring).await;
    assert_eq!(independent.generation, running_c.generation);
    assert_eq!(rig.mock.submits.lock().unwrap().len(), 1);
    engine.stop_task(&c.id).unwrap();
}

#[tokio::test]
async fn buy_long_ride_short_skips_over_cap_and_preserves_boarding_date() {
    let rig = Rig::new(vec![
        route("VNP", LATER, 0, false),
        route("NJH", TRAVEL, 1, false),
        route("BJP", TRAVEL, 1, false),
        route("TSH", LATER, 1, false),
    ])
    .await;
    let engine = rig.engine(None);
    let mut config = rig.config(LATER, 1).await;
    let options = [
        ("TSH", "测试站", 1.0),
        ("NJH", "南京", 1.0),
        ("BJP", "北京", 999.0),
    ];
    config.multi_station = MultiStationStrategy {
        enabled: true,
        max_extra_cost_yuan: Some(50.0),
        extensions: options
            .into_iter()
            .map(|(code, name, cost)| StationExtensionCandidate {
                from_station: code.into(),
                from_station_name: name.into(),
                to_station: "AOH".into(),
                to_station_name: "上海虹桥".into(),
                extra_cost_yuan: Some(cost),
                boarding_date_offset_days: 0,
            })
            .collect(),
    };
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::LockedPendingPay).await;
    assert_eq!(rig.mock.stop_queries.load(SeqCst), 1);
    let mut fares = {
        let fares_guard = rig.mock.fares.lock().unwrap();
        fares_guard
            .iter()
            .map(|(from, _, date)| (from.clone(), date.clone()))
            .collect::<Vec<_>>()
    };
    fares.sort_unstable();
    assert_eq!(
        fares,
        [
            ("02".to_string(), TRAVEL.to_string()),
            ("03".to_string(), TRAVEL.to_string()),
            ("04".to_string(), LATER.to_string())
        ]
    );
    let queries = rig.mock.queries.lock().unwrap().clone();
    assert_eq!(
        queries,
        [
            ("VNP".into(), "AOH".into(), LATER.into()),
            ("NJH".into(), "AOH".into(), TRAVEL.into()),
            ("BJP".into(), "AOH".into(), TRAVEL.into())
        ]
    );
    assert_eq!(
        *rig.mock.submits.lock().unwrap(),
        [("BJP".into(), "AOH".into(), TRAVEL.into())]
    );
    let intent = &engine.list_order_intents(10).unwrap()[0];
    assert_eq!(intent.train_date, TRAVEL);
    assert_eq!(
        intent.verified_extension_base.as_ref().unwrap().train_date,
        LATER
    );
    *rig.mock.unpaid.lock().unwrap() = vec![unpaid_order("BJP", "AOH")];
    let reopened = rig.engine(None);
    reopened
        .authorize_payment(payment_target(), true, false)
        .await
        .unwrap();
    assert_eq!(rig.mock.unpaid_queries.load(SeqCst), 1);
    let result = engine
        .query_tickets(&TicketQueryParams {
            train_date: TRAVEL.into(),
            from_station: "BJP".into(),
            to_station: "AOH".into(),
            purpose_code: PurposeCode::Adult,
        })
        .await
        .unwrap();
    assert_eq!(result.trains[0].train_start_date, TODAY);
    assert_eq!(result.trains[0].query_date, TRAVEL);
}

#[tokio::test]
async fn partial_submit_uses_passenger_priority_and_disabled_policy_skips() {
    for enabled in [false, true] {
        let rig = Rig::new(vec![route("VNP", TRAVEL, 2, false)]).await;
        let engine = rig.engine(None);
        let mut config = rig.config(TRAVEL, 3).await;
        config.partial_submit = PartialSubmitPolicy {
            enabled,
            min_passengers: 2,
        };
        let task = engine.create_task(config).unwrap();
        engine.start_task(&task.id).await.unwrap();
        if enabled {
            state(&engine, &task.id, TaskState::LockedPendingPay).await;
            let intent = &engine.list_order_intents(10).unwrap()[0];
            assert_eq!(intent.passenger_names, ["第一优先", "第二优先"]);
            assert_eq!(
                *rig.mock.selected_passengers.lock().unwrap(),
                ["第一优先", "第二优先"]
            );
        } else {
            until(|| rig.mock.queries.lock().unwrap().len() >= 2).await;
            assert!(rig.mock.submits.lock().unwrap().is_empty());
            assert!(engine.list_order_intents(10).unwrap().is_empty());
            engine.stop_task(&task.id).unwrap();
        }
    }
}

#[tokio::test]
async fn past_dates_fail_before_query_or_task_creation_or_update() {
    let rig = Rig::new(Vec::new()).await;
    let engine = rig.engine(None);
    let query = TicketQueryParams {
        train_date: YESTERDAY.into(),
        from_station: "VNP".into(),
        to_station: "AOH".into(),
        purpose_code: PurposeCode::Adult,
    };
    let error = match rig.client.query_tickets(&query).await {
        Ok(_) => panic!("a past date must fail"),
        Err(error) => error,
    };
    assert_eq!(error.to_string(), "出发日期不能早于今天（北京时间）");
    let config = rig.config(YESTERDAY, 1).await;
    assert_eq!(
        engine.create_task(config.clone()).unwrap_err().to_string(),
        "出发日期不能早于今天（北京时间）"
    );
    let task = engine.create_task(rig.config(TODAY, 1).await).unwrap();
    assert!(engine.update_task(&task.id, config).is_err());
    assert_eq!(
        engine
            .get_task(&task.id)
            .unwrap()
            .unwrap()
            .config
            .train_dates,
        [TODAY]
    );
    assert!(rig.mock.queries.lock().unwrap().is_empty());
}

async fn notification_server() -> (String, tokio::task::JoinHandle<()>, Arc<AtomicUsize>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let barrier = Arc::new(Barrier::new(3));
    let slow_hits = Arc::new(AtomicUsize::new(0));
    let counted = slow_hits.clone();
    let app = Router::new()
        .route(
            "/bark/device",
            post(
                |State(barrier): State<Arc<Barrier>>, Json(payload): Json<Value>| async move {
                    assert_eq!(payload["level"], "critical");
                    barrier.wait().await;
                    Json(json!({"code":200}))
                },
            ),
        )
        .route(
            "/webhook",
            post(
                |State(barrier): State<Arc<Barrier>>, Json(payload): Json<Value>| async move {
                    assert_eq!(payload["event_key"], "fixture-event");
                    barrier.wait().await;
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .route(
            "/wechat",
            post(|State(barrier): State<Arc<Barrier>>| async move {
                barrier.wait().await;
                StatusCode::INTERNAL_SERVER_ERROR
            }),
        )
        .route(
            "/slow",
            post(move || {
                let counted = counted.clone();
                async move {
                    counted.fetch_add(1, SeqCst);
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    StatusCode::NO_CONTENT
                }
            }),
        )
        .with_state(barrier);
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{address}"), server, slow_hits)
}

#[tokio::test]
async fn six_notification_channels_isolate_failures_and_never_block_booking() {
    let (base, web, slow_hits) = notification_server().await;
    let smtp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let smtp_port = smtp.local_addr().unwrap().port();
    let slow_mail = tokio::spawn(async move {
        let (_stream, _) = smtp.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let hooks = Arc::new(AtomicUsize::new(0));
    let sound = hooks.clone();
    let native = hooks.clone();
    let dispatcher = NotifyDispatcher::new(
        Some(Arc::new(move |_| {
            sound.fetch_add(1, SeqCst);
        })),
        Some(Arc::new(move |_, _, _| {
            native.fetch_add(1, SeqCst);
        })),
    )
    .unwrap()
    .with_wechat_endpoints(
        base.parse().unwrap(),
        format!("{base}/wechat").parse().unwrap(),
    );
    let settings = NotifySettings {
        timeout_secs: 1,
        bark: BarkConfig {
            enabled: true,
            server_url: format!("{base}/bark"),
            device_key: "device".into(),
            ..Default::default()
        },
        webhook: WebhookConfig {
            enabled: true,
            url: format!("{base}/webhook"),
            ..Default::default()
        },
        wechat_push: WeChatPushConfig {
            enabled: true,
            provider: WeChatPushProvider::PushPlus,
            token: "fixture".into(),
        },
        smtp: SmtpConfig {
            enabled: true,
            port: smtp_port,
            host: "127.0.0.1".into(),
            from: "test@example.test".into(),
            to: "test@example.test".into(),
            use_tls: false,
            ..Default::default()
        },
        ..Default::default()
    };
    let event = NotifyEvent {
        event_key: "fixture-event".into(),
        kind: NotifyEventKind::UnknownResult,
        priority: NotifyPriority::Critical,
        title: "测试".into(),
        body: "仅本地".into(),
        ts_ms: 0,
    };
    let report = dispatcher.dispatch(&settings, event.clone()).await;
    assert_eq!(report.results.len(), 6);
    for name in ["bark", "webhook", "sound", "os_native"] {
        assert!(
            report
                .results
                .iter()
                .any(|channel| channel.channel == name && channel.ok)
        );
    }
    for (name, message) in [("wechat_push", "HTTP 500"), ("smtp", "超时")] {
        let result = report
            .results
            .iter()
            .find(|channel| channel.channel == name)
            .unwrap();
        assert!(!result.ok && result.error.as_deref().unwrap().contains(message));
    }
    assert_eq!(hooks.load(SeqCst), 2);
    assert!(
        dispatcher
            .dispatch(&settings, event)
            .await
            .results
            .iter()
            .all(|channel| channel.skipped_dedup)
    );

    let rig = Rig::new(vec![route("VNP", TRAVEL, 1, false)]).await;
    let webhook = format!("{base}/slow");
    let engine = rig.engine(Some(dispatcher.with_secret_hydrator(move |secrets, _| {
        secrets.webhook_url.push_str(&webhook);
    })));
    let only_slow = NotifySettings {
        sound_enabled: false,
        os_native_enabled: false,
        timeout_secs: 2,
        webhook: WebhookConfig {
            enabled: true,
            ..Default::default()
        },
        ..Default::default()
    };
    engine.save_notify_settings(&only_slow).unwrap();
    let task = engine.create_task(rig.config(TRAVEL, 1).await).unwrap();
    let started = Instant::now();
    engine.start_task(&task.id).await.unwrap();
    state(&engine, &task.id, TaskState::LockedPendingPay).await;
    until(|| slow_hits.load(SeqCst) == 1 && Arc::strong_count(&engine) == 1).await;
    assert!(started.elapsed() < Duration::from_millis(1500));
    slow_mail.abort();
    web.abort();
}

#[tokio::test]
async fn wrong_station_only_never_submits() {
    let mut counts = vec![];
    for waiting in [false, true] {
        for pair in [("BJP", "AOH"), ("VNP", "SHH")] {
            let rig = Rig::new(vec![route("VNP", TRAVEL, u32::from(!waiting), waiting)]).await;
            *rig.mock.station_pairs.lock().unwrap() = vec![pair];
            let engine = rig.engine(None);
            let mut config = rig.config(TRAVEL, 1).await;
            config.waitlist.enabled = waiting;
            config.waitlist.coordination = NormalWaitlistCoordination::WaitlistOnly;
            let task = engine.create_task(config).unwrap();
            engine.start_task(&task.id).await.unwrap();
            until(|| {
                rig.mock.queries.lock().unwrap().len() >= 2
                    || matches!(
                        engine.get_task(&task.id).unwrap().unwrap().state,
                        TaskState::LockedPendingPay | TaskState::WaitlistActive
                    )
            })
            .await;
            counts.push((
                rig.mock.submits.lock().unwrap().len(),
                rig.mock.waitlist_submits.load(SeqCst),
                rig.mock.waitlist_confirms.load(SeqCst),
                engine.list_order_intents(10).unwrap().len(),
            ));
            if rig.mock.queries.lock().unwrap().len() >= 2 {
                assert_eq!(rig.mock.normal_confirms.load(SeqCst), 0);
                engine.stop_task(&task.id).unwrap();
            }
        }
    }
    assert_eq!(counts, [(0, 0, 0, 0); 4]);
}

fn selected_route(from: &str, to: &str) -> TrainRoute {
    TrainRoute {
        train_code: "g1".into(),
        from_station: from.into(),
        from_station_name: if from == "VNP" { "北京南" } else { "北京" }.into(),
        to_station: to.into(),
        to_station_name: if to == "AOH" {
            "上海虹桥"
        } else {
            "上海"
        }
        .into(),
    }
}

#[tokio::test]
async fn mixed_same_code_rows_in_either_order_use_only_the_selected_pair() {
    for waiting in [false, true] {
        for ((from, to), other) in [
            (("BJP", "AOH"), ("VNP", "AOH")),
            (("VNP", "AOH"), ("BJP", "AOH")),
            (("VNP", "SHH"), ("VNP", "AOH")),
            (("VNP", "AOH"), ("VNP", "SHH")),
        ] {
            for reverse in [false, true] {
                let rig = Rig::new(vec![route("VNP", LATER, u32::from(!waiting), waiting)]).await;
                let mut pairs = vec![other, (from, to)];
                *rig.mock.selected_pair.lock().unwrap() = Some((from, to));
                if reverse {
                    pairs.reverse();
                }
                *rig.mock.station_pairs.lock().unwrap() = pairs;
                let engine = rig.engine(None);
                let mut config = rig.config(TRAVEL, 1).await;
                config.train_dates.push(LATER.into());
                config.train_routes = vec![selected_route(from, to)];
                config.fallback_to_time_window = true;
                config.waitlist.enabled = waiting;
                config.waitlist.coordination = NormalWaitlistCoordination::WaitlistOnly;
                let task = engine.create_task(config).unwrap();
                engine.start_task(&task.id).await.unwrap();
                state(
                    &engine,
                    &task.id,
                    if waiting {
                        TaskState::WaitlistActive
                    } else {
                        TaskState::LockedPendingPay
                    },
                )
                .await;
                let intents = engine.list_order_intents(10).unwrap();
                assert_eq!(intents.len(), 1);
                let intent = &intents[0];
                assert_eq!(
                    (
                        &*intent.from_station,
                        &*intent.to_station,
                        &*intent.train_date
                    ),
                    (from, to, LATER)
                );
                assert_eq!(rig.mock.waitlist_submits.load(SeqCst), usize::from(waiting));
                assert_eq!(
                    rig.mock.waitlist_confirms.load(SeqCst),
                    usize::from(waiting)
                );
                assert_eq!(rig.mock.normal_confirms.load(SeqCst), usize::from(!waiting));
                if waiting {
                    assert_eq!(intent.waitlist_candidates.len(), 1);
                    assert!(rig.mock.submits.lock().unwrap().is_empty());
                } else {
                    assert_eq!(
                        *rig.mock.submits.lock().unwrap(),
                        [(from.into(), to.into(), LATER.into())]
                    );
                }
            }
        }
    }
}

#[tokio::test]
async fn wrong_pair_is_not_a_fallback_or_extension_base() {
    for selected in [false, true] {
        let rig = Rig::new(vec![route("VNP", LATER, 1, false)]).await;
        *rig.mock.station_pairs.lock().unwrap() = vec![("BJP", "AOH")];
        let engine = rig.engine(None);
        let mut config = rig.config(LATER, 1).await;
        if selected {
            config.train_routes = vec![selected_route("VNP", "AOH")];
        } else {
            config.train_codes = vec!["G2".into()];
        }
        config.fallback_to_time_window = true;
        config.multi_station.enabled = true;
        config
            .multi_station
            .extensions
            .push(StationExtensionCandidate {
                from_station: "NJH".into(),
                from_station_name: "南京".into(),
                to_station: "AOH".into(),
                to_station_name: "上海虹桥".into(),
                extra_cost_yuan: None,
                boarding_date_offset_days: 0,
            });
        let task = engine.create_task(config).unwrap();
        engine.start_task(&task.id).await.unwrap();
        until(|| rig.mock.queries.lock().unwrap().len() >= 2).await;
        engine.stop_task(&task.id).unwrap();
        assert_eq!(rig.mock.stop_queries.load(SeqCst), 0);
        assert!(rig.mock.submits.lock().unwrap().is_empty());
        assert!(engine.list_order_intents(10).unwrap().is_empty());
    }
}

fn unpaid_order(from: &str, to: &str) -> Value {
    json!({
        "sequence_no":"E-PHASE3","ticket_price_all":12300.0,"tickets":[{
            "stationTrainDTO":{"station_train_code":"G1","from_station_telecode":from,"to_station_telecode":to},
            "passengerDTO":{"passenger_name":"第一优先"},
            "train_date":TRAVEL,"seat_type_name":"二等座"
        }]
    })
}

fn payment_target() -> PayOrderTarget {
    PayOrderTarget {
        order_no: "E-PHASE3".into(),
        account_id: "default".into(),
        task_id: None,
        seat_type: None,
        seat_label: String::new(),
        amount_yuan: None,
        explicit_user_selected: true,
    }
}

#[tokio::test]
async fn payment_rechecks_actual_trip_and_rejects_unverified_legacy_extension() {
    let rig = Rig::new(vec![route("VNP", TRAVEL, 1, false)]).await;
    let engine = rig.engine(None);
    let config = rig.config(TRAVEL, 1).await;
    let task = engine.create_task(config).unwrap();
    engine.start_task(&task.id).await.unwrap();
    let mut locked = state(&engine, &task.id, TaskState::LockedPendingPay).await;
    engine
        .save_auto_pay_settings(&AutoPaySettings {
            enabled: true,
            ..Default::default()
        })
        .unwrap();
    let valid = unpaid_order("VNP", "AOH");
    let mut wrong_date = valid.clone();
    wrong_date["tickets"][0]["train_date"] = json!(LATER);
    let mut wrong_code = valid.clone();
    wrong_code["tickets"][0]["stationTrainDTO"]["station_train_code"] = json!("G2");
    let mut wrong_name = valid.clone();
    wrong_name["tickets"][0]["stationTrainDTO"]["from_station_name"] = json!("北京");
    let mut wrong_person = valid.clone();
    wrong_person["tickets"][0]["passengerDTO"]["passenger_name"] = json!("第二优先");
    for invalid in [
        vec![unpaid_order("BJP", "AOH")],
        vec![unpaid_order("VNP", "SHH")],
        vec![unpaid_order("", "AOH")],
        vec![wrong_code],
        vec![wrong_date],
        vec![wrong_name],
        vec![wrong_person],
        vec![valid.clone(), unpaid_order("BJP", "AOH")],
    ] {
        *rig.mock.unpaid.lock().unwrap() = invalid;
        assert!(
            engine
                .authorize_payment(payment_target(), true, true)
                .await
                .is_err()
        );
    }
    *rig.mock.unpaid.lock().unwrap() = vec![valid];
    engine
        .authorize_payment(payment_target(), true, true)
        .await
        .unwrap();
    // Reproduce an older intent which matched the actual order, but not its task.
    locked.config.from_station = "BJP".into();
    locked.config.from_station_name = "北京".into();
    locked.config.multi_station.enabled = true;
    locked
        .config
        .multi_station
        .extensions
        .push(StationExtensionCandidate {
            from_station: "VNP".into(),
            from_station_name: "北京南".into(),
            to_station: "AOH".into(),
            to_station_name: "上海虹桥".into(),
            extra_cost_yuan: None,
            boarding_date_offset_days: 0,
        });
    Storage::open(&rig.path)
        .unwrap()
        .save_task(&locked)
        .unwrap();
    let reopened = rig.engine(None);
    for automatic in [true, false] {
        assert!(
            reopened
                .authorize_payment(payment_target(), true, automatic)
                .await
                .is_err()
        );
    }
    let intent = reopened.list_order_intents(1).unwrap().remove(0);
    Storage::open(&rig.path)
        .unwrap()
        .delete_order_intent(&intent.id)
        .unwrap();
    assert!(
        reopened
            .authorize_payment(payment_target(), true, false)
            .await
            .is_err()
    );
    assert_eq!(rig.mock.unpaid_queries.load(SeqCst), 12);
}

#[tokio::test]
async fn routes_must_cover_exactly_the_selected_codes_without_duplicates() {
    let rig = Rig::new(vec![]).await;
    let engine = rig.engine(None);
    let mut config = rig.config(TRAVEL, 1).await;
    config.train_routes = vec![selected_route("BJP", "AOH"), selected_route("VNP", "SHH")];
    let task = engine.create_task(config.clone()).unwrap();
    let mut invalid = config.clone();
    invalid.train_routes[1].from_station_name = "北京".into();
    assert!(engine.update_task(&task.id, invalid).is_err());
    for codes in [
        vec![],
        vec!["G2".into()],
        vec!["G1".into(), "G2".into()],
        vec!["G1".into(), "g1".into()],
    ] {
        let mut invalid = config.clone();
        invalid.train_codes = codes;
        assert!(engine.create_task(invalid).is_err());
    }
    for pair in [("BJP", "AOH"), ("BJP", "BJP"), ("bad", "AOH")] {
        let mut invalid = config.clone();
        invalid.train_routes.push(selected_route(pair.0, pair.1));
        assert!(engine.create_task(invalid).is_err());
    }
    assert_eq!(engine.get_task(&task.id).unwrap().unwrap().config, config);
    assert!(rig.mock.queries.lock().unwrap().is_empty());
}
