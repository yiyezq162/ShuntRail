use std::collections::hash_map::Entry;

use core_12306::shift_train_date;
use core_model::{
    AlternativeGroup, MAX_WAITLIST_COMBINATIONS, MAX_WAITLIST_DATES, NormalWaitlistCoordination,
    NotifyEvent, NotifyEventKind, NotifyPriority, NotifySettings,
};
use tokio::sync::OwnedMutexGuard;

use super::*;

#[derive(Default)]
pub(super) struct TrainWatch {
    baseline: HashMap<String, HashSet<String>>,
    enrolled: HashMap<String, HashSet<String>>,
    stops: HashMap<(String, String), Vec<TrainStop>>,
    failed_stops: HashMap<(String, String), StopFailure>,
}

struct StopFailure {
    attempts: u32,
    next_retry: Instant,
}

impl TrainWatch {
    fn can_query_stops(&self, key: &(String, String)) -> bool {
        self.failed_stops
            .get(key)
            .is_none_or(|failure| failure.next_retry <= Instant::now())
    }

    fn stop_failed(&mut self, key: (String, String)) {
        let failure = self.failed_stops.entry(key).or_insert(StopFailure {
            attempts: 0,
            next_retry: Instant::now(),
        });
        failure.attempts = failure.attempts.saturating_add(1).min(6);
        let delay = Duration::from_secs(1_u64 << failure.attempts.min(5));
        failure.next_retry = Instant::now() + delay.min(Duration::from_secs(30));
    }

    fn stop_succeeded(&mut self, key: &(String, String)) {
        self.failed_stops.remove(key);
    }

    fn observe(&mut self, config: &TaskConfig, date: &str, trains: &[TrainTicket]) -> Vec<String> {
        if !config.watch_new_trains {
            return Vec::new();
        }
        let trains = trains.iter().filter(|train| {
            train.from_station_code == config.from_station
                && train.to_station_code == config.to_station
                && (!routes::selected(config, &train.train_code)
                    || routes::base_matches(config, train))
        });
        let baseline = match self.baseline.entry(date.to_owned()) {
            Entry::Vacant(entry) => {
                entry.insert(
                    trains
                        .map(|train| train.train_code.to_ascii_uppercase())
                        .collect(),
                );
                return Vec::new();
            }
            Entry::Occupied(entry) => entry.into_mut(),
        };
        let mut added = Vec::new();
        for train in trains {
            let code = train.train_code.to_ascii_uppercase();
            if baseline.insert(code.clone()) && matches_window_and_type(config, train) {
                added.push(code);
            }
        }
        if config.auto_enroll_new_trains {
            self.enrolled
                .entry(date.to_owned())
                .or_default()
                .extend(added.iter().cloned());
        }
        added
    }

    fn is_enrolled(&self, config: &TaskConfig, train: &TrainTicket) -> bool {
        train.from_station_code == config.from_station
            && train.to_station_code == config.to_station
            && self
                .enrolled
                .get(&train.query_date)
                .is_some_and(|codes| codes.contains(&train.train_code.to_ascii_uppercase()))
            && matches_window_and_type(config, train)
    }
}

pub(super) struct NormalCandidate {
    pub train: TrainTicket,
    pub seat: SeatType,
    pub passenger_count: usize,
    pub extension_base: Option<core_model::VerifiedExtensionBase>,
}

struct VerifiedExtension<'a> {
    from: &'a TrainStop,
    to: &'a TrainStop,
    original_from: &'a TrainStop,
    original_to: &'a TrainStop,
}

fn verified_extension<'a>(
    stops: &'a [TrainStop],
    base: &TrainTicket,
    from: &str,
    to: &str,
) -> Option<VerifiedExtension<'a>> {
    let index = |code: &str| {
        let mut matches = stops
            .iter()
            .enumerate()
            .filter(|(_, stop)| stop.station_code.as_deref() == Some(code));
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    };
    let (from_idx, from) = index(from)?;
    let (to_idx, to) = index(to)?;
    let (start_idx, original_from) = index(&base.from_station_code)?;
    let (end_idx, original_to) = index(&base.to_station_code)?;
    (from_idx <= start_idx
        && start_idx < end_idx
        && end_idx <= to_idx
        && (from_idx < start_idx || end_idx < to_idx)
        && shift_train_date(
            &base.train_start_date,
            i32::from(original_from.boarding_date_offset_days),
        )
        .is_ok_and(|date| date == base.query_date))
    .then_some(VerifiedExtension {
        from,
        to,
        original_from,
        original_to,
    })
}

fn fare_within_cap(original_fen: u64, extended_fen: u64, passengers: usize, max_yuan: f64) -> bool {
    let Some(cap) = crate::payment::minor_units(max_yuan) else {
        return false;
    };
    extended_fen
        .saturating_sub(original_fen)
        .checked_mul(passengers as u64)
        .is_some_and(|extra| i64::try_from(extra).is_ok_and(|extra| extra <= cap))
}

impl BookingEngine {
    pub fn with_notify_dispatcher(mut self, dispatcher: NotifyDispatcher) -> Self {
        self.notifier = Some(dispatcher);
        self
    }

    pub fn list_alternative_groups(&self) -> Result<Vec<AlternativeGroup>> {
        self.storage
            .lock()
            .expect("storage lock")
            .list_alternative_groups()
    }

    pub fn create_alternative_group(
        &self,
        name: String,
        stop_siblings_on_lock: bool,
        stop_siblings_on_waitlist: bool,
    ) -> Result<AlternativeGroup> {
        if name.trim().is_empty() {
            return Err(StorageError::Conflict("替代组名称不能为空"));
        }
        let group = AlternativeGroup {
            id: Uuid::new_v4().to_string(),
            name: name.trim().to_owned(),
            stop_siblings_on_lock,
            stop_siblings_on_waitlist,
            created_at_ms: now(),
        };
        self.storage
            .lock()
            .expect("storage lock")
            .save_alternative_group(&group)?;
        Ok(group)
    }

    pub fn delete_alternative_group(&self, id: &str) -> Result<()> {
        self.storage
            .lock()
            .expect("storage lock")
            .delete_alternative_group(id)
    }

    pub fn get_notify_settings(&self) -> Result<NotifySettings> {
        let mut settings = self
            .storage
            .lock()
            .expect("storage lock")
            .get_notify_settings()?;
        drop(settings.take_secrets());
        Ok(settings)
    }

    pub fn save_notify_settings(&self, settings: &NotifySettings) -> Result<()> {
        self.storage
            .lock()
            .expect("storage lock")
            .save_notify_settings(settings)
    }

    pub(super) async fn lock_submission(
        &self,
        task: &TaskRecord,
        cancel: &CancellationToken,
    ) -> Option<(Option<OwnedMutexGuard<()>>, OwnedMutexGuard<()>)> {
        let group = if let Some(id) = &task.group_id {
            let lock = self.group_locks.entry(id.clone()).or_default().clone();
            Some(cancellable(cancel, lock.lock_owned()).await?)
        } else {
            None
        };
        let account = cancellable(
            cancel,
            self.account_lock(&task.config.account_id).lock_owned(),
        )
        .await?;
        Some((group, account))
    }

    pub(super) fn group_satisfied(&self, task: &TaskRecord, waiting: bool) -> Result<bool> {
        let Some(id) = task.group_id.as_deref() else {
            return Ok(false);
        };
        let db = self.storage.lock().expect("storage lock");
        let policy = db.get_alternative_group(id)?;
        Ok(db.list_tasks()?.into_iter().any(|sibling| {
            sibling.group_id.as_deref() == Some(id)
                && sibling.id != task.id
                && match sibling.state {
                    TaskState::LockedPendingPay => {
                        policy
                            .as_ref()
                            .is_none_or(|group| group.stop_siblings_on_lock)
                            || (waiting
                                && task.config.waitlist.coordination
                                    == NormalWaitlistCoordination::ParallelCancelWaitlistOnNormal)
                    }
                    TaskState::WaitlistActive => {
                        policy
                            .as_ref()
                            .is_some_and(|group| group.stop_siblings_on_waitlist)
                            && matches!(
                                sibling.waitlist_state,
                                WaitlistState::SubmittedPendingPrepay | WaitlistState::Active
                            )
                    }
                    _ => false,
                }
        }))
    }

    pub(super) fn stop_siblings(&self, winner: &TaskRecord, waiting: bool) -> Result<()> {
        let Some(group_id) = winner.group_id.as_deref() else {
            return Ok(());
        };
        let stopped = {
            let workers = self.running.lock().expect("running tasks lock");
            let mut db = self.storage.lock().expect("storage lock");
            let policy = db.get_alternative_group(group_id)?;
            let stop_all = if waiting {
                policy
                    .as_ref()
                    .is_some_and(|group| group.stop_siblings_on_waitlist)
            } else {
                policy
                    .as_ref()
                    .is_none_or(|group| group.stop_siblings_on_lock)
            };
            let mut stopped = Vec::new();
            for task in db.list_tasks()? {
                if task.id == winner.id
                    || task.group_id.as_deref() != Some(group_id)
                    || task.state != TaskState::Monitoring
                {
                    continue;
                }
                let parallel_waitlist = !waiting
                    && task.config.waitlist.enabled
                    && task.config.waitlist.coordination
                        == NormalWaitlistCoordination::ParallelCancelWaitlistOnNormal;
                if stop_all || parallel_waitlist {
                    let task = db.stop_task(&task.id)?;
                    if let Some(worker) = workers.get(&task.id) {
                        worker.cancel.cancel();
                    }
                    stopped.push(task);
                }
            }
            stopped
        };
        for task in stopped {
            if task.state == TaskState::UnknownResult {
                self.unknown_event(&task, "替代组任务已停止，提交结果仍需核对");
            } else {
                self.task_event(&task, "替代组已取得结果，已停止同组任务");
            }
        }
        Ok(())
    }

    async fn verified_stops(
        &self,
        session: &Session,
        train: &TrainTicket,
    ) -> Result<Vec<TrainStop>> {
        self.query_train_stops_with_client(
            &session.client,
            &train.train_no,
            &train.start_station_code,
            &train.end_station_code,
            &train.train_start_date,
        )
        .await
    }

    pub(super) async fn monitor_round(
        &self,
        task: &TaskRecord,
        cancel: &CancellationToken,
        train_watch: &mut TrainWatch,
    ) -> Result<bool> {
        let session = self.session();
        let config = &task.config;
        let waiting_only = config.waitlist.enabled
            && config.waitlist.coordination
                != NormalWaitlistCoordination::NormalFirstFallbackWaitlist;
        let mut waitlist_queries = Vec::new();
        let mut time_window_candidates = Vec::new();

        for date in &config.train_dates {
            let primary = TicketQueryParams {
                train_date: date.clone(),
                from_station: config.from_station.clone(),
                to_station: config.to_station.clone(),
                purpose_code: config.purpose_code,
            };
            let Some(query) = cancellable(
                cancel,
                self.budget
                    .query(&session.client, session.revision, &primary),
            )
            .await
            else {
                return Ok(true);
            };
            let Ok(primary) = query else {
                self.report(LogLevel::Warn, "余票查询失败，将按监控间隔重试", None);
                continue;
            };
            let added = train_watch.observe(config, date, &primary.trains);
            if !added.is_empty() && !cancel.is_cancelled() && self.is_current(task)? {
                self.report(
                    LogLevel::Success,
                    format!(
                        "发现增开列车：{} → {}，{date}，{}",
                        config.from_station_name,
                        config.to_station_name,
                        added.join("、")
                    ),
                    Some(EngineEvent::NewTrainsDetected {
                        task_id: task.id.clone(),
                        train_date: date.clone(),
                        train_codes: added,
                    }),
                );
            }
            if !waiting_only {
                let preferred = |train: &TrainTicket| {
                    routes::selected(config, &train.train_code)
                        || (!config.train_codes.is_empty()
                            && train_watch.is_enrolled(config, train))
                };
                for tier in selection_tiers(config) {
                    if let Some((train, seat, count)) = normal_candidate(
                        config,
                        primary
                            .trains
                            .iter()
                            .filter(|train| matches_tier(config, train, tier, preferred(train))),
                    ) {
                        let candidate = NormalCandidate {
                            train: train.clone(),
                            seat,
                            passenger_count: count,
                            extension_base: None,
                        };
                        if tier || config.train_codes.is_empty() {
                            match self
                                .attempt_normal(task, cancel, &session, candidate)
                                .await?
                            {
                                NormalAttempt::Stop => return Ok(true),
                                NormalAttempt::Defer => return Ok(false),
                                NormalAttempt::Rejected => {}
                            }
                        } else {
                            time_window_candidates.push(candidate);
                        }
                    }
                }
            }
            if config.multi_station.enabled && !waiting_only {
                for extension in &config.multi_station.extensions {
                    for base in &primary.trains {
                        if !routes::base_matches(config, base)
                            || (!routes::selected(config, &base.train_code)
                                && !((config.train_codes.is_empty()
                                    || config.fallback_to_time_window
                                    || train_watch.is_enrolled(config, base))
                                    && matches_window_and_type(config, base)))
                        {
                            continue;
                        }
                        let key = (base.train_no.clone(), base.train_start_date.clone());
                        if !train_watch.can_query_stops(&key) {
                            continue;
                        }
                        if !train_watch.stops.contains_key(&key) {
                            let Some(Ok(stops)) =
                                cancellable(cancel, self.verified_stops(&session, base)).await
                            else {
                                if cancel.is_cancelled() {
                                    return Ok(true);
                                }
                                train_watch.stop_failed(key);
                                continue;
                            };
                            train_watch.stop_succeeded(&key);
                            train_watch.stops.insert(key.clone(), stops);
                        }
                        let Some(route) = verified_extension(
                            &train_watch.stops[&key],
                            base,
                            &extension.from_station,
                            &extension.to_station,
                        ) else {
                            continue;
                        };
                        let Ok(train_date) = shift_train_date(
                            &base.train_start_date,
                            i32::from(route.from.boarding_date_offset_days),
                        ) else {
                            continue;
                        };
                        if validate_not_past_date(&train_date, &session.client.today_cst()).is_err()
                        {
                            continue;
                        }
                        let params = TicketQueryParams {
                            train_date,
                            from_station: extension.from_station.clone(),
                            to_station: extension.to_station.clone(),
                            purpose_code: config.purpose_code,
                        };
                        let Some(results) = cancellable(
                            cancel,
                            self.budget
                                .query(&session.client, session.revision, &params),
                        )
                        .await
                        else {
                            return Ok(true);
                        };
                        let Ok(extended) = results else { continue };
                        let ready = extended.trains.iter().filter(|train| {
                            base.train_no == train.train_no
                                && base.train_code == train.train_code
                                && base.train_start_date == train.train_start_date
                                && train.query_date == params.train_date
                                && train.from_station_code == params.from_station
                                && train.to_station_code == params.to_station
                                && !train.secret_str.is_empty()
                        });
                        let Some((train, seat, count)) = normal_candidate(config, ready) else {
                            continue;
                        };
                        if let Some(cap) = config.multi_station.max_extra_cost_yuan {
                            if config.passengers[..count].iter().any(|passenger| {
                                passenger.passenger_type != core_model::PurposeCode::Adult
                                    || passenger.ticket_type_code != "Adult"
                            }) {
                                continue;
                            }
                            let quote = |ticket: &TrainTicket, from: &TrainStop, to: &TrainStop| {
                                let client = session.client.clone();
                                let (number, date, code) = (
                                    ticket.train_no.clone(),
                                    ticket.query_date.clone(),
                                    ticket.train_code.clone(),
                                );
                                let (from, to) = (from.station_no.clone(), to.station_no.clone());
                                async move {
                                    client
                                        .query_ticket_fare_fen(
                                            &number, &from, &to, &date, seat, &code,
                                        )
                                        .await
                                }
                            };
                            let (original, extended) = tokio::join!(
                                cancellable(
                                    cancel,
                                    quote(base, route.original_from, route.original_to)
                                ),
                                cancellable(cancel, quote(train, route.from, route.to)),
                            );
                            let Some(Ok(original)) = original else {
                                if cancel.is_cancelled() {
                                    return Ok(true);
                                }
                                continue;
                            };
                            let Some(Ok(extended)) = extended else {
                                if cancel.is_cancelled() {
                                    return Ok(true);
                                }
                                continue;
                            };
                            if !fare_within_cap(original, extended, count, cap) {
                                continue;
                            }
                        }
                        let candidate = NormalCandidate {
                            train: train.clone(),
                            seat,
                            passenger_count: count,
                            extension_base: Some(core_model::VerifiedExtensionBase {
                                train_date: base.query_date.clone(),
                                from_station: base.from_station_code.clone(),
                                to_station: base.to_station_code.clone(),
                            }),
                        };
                        if !config.train_codes.is_empty()
                            && !routes::selected(config, &base.train_code)
                            && !train_watch.is_enrolled(config, base)
                        {
                            time_window_candidates.push(candidate);
                        } else {
                            match self
                                .attempt_normal(task, cancel, &session, candidate)
                                .await?
                            {
                                NormalAttempt::Stop => return Ok(true),
                                NormalAttempt::Defer => return Ok(false),
                                NormalAttempt::Rejected => {}
                            }
                        }
                    }
                }
            }
            if config.waitlist.enabled {
                waitlist_queries.push(primary);
            }
        }

        for candidate in time_window_candidates {
            match self
                .attempt_normal(task, cancel, &session, candidate)
                .await?
            {
                NormalAttempt::Stop => return Ok(true),
                NormalAttempt::Defer => return Ok(false),
                NormalAttempt::Rejected => {}
            }
        }
        if !waitlist_queries.is_empty() {
            let candidates = waitlist_candidates(
                config,
                waitlist_queries
                    .iter()
                    .flat_map(|result| result.trains.iter()),
                train_watch,
            );
            if !candidates.is_empty() {
                return self
                    .attempt_waitlist(task, cancel, &session, &candidates)
                    .await;
            }
        }
        Ok(false)
    }

    pub(super) fn dispatch_event(&self, event: Option<&EngineEvent>) {
        let (Some(dispatcher), Some(event), Ok(runtime)) = (
            self.notifier.clone(),
            event,
            tokio::runtime::Handle::try_current(),
        ) else {
            return;
        };
        let Some(mut notification) = notification_for(event) else {
            return;
        };
        let route_task = match event {
            EngineEvent::NewTrainsDetected { task_id, .. } => Some(task_id.clone()),
            _ => None,
        };
        let storage = self.storage.clone();
        runtime.spawn(async move {
            let settings = tokio::task::spawn_blocking(move || {
                let db = storage.lock().ok()?;
                let mut settings = db.get_notify_settings().ok()?;
                drop(settings.take_secrets());
                let route = route_task
                    .and_then(|task_id| db.get_task(&task_id).ok().flatten())
                    .map(|task| {
                        format!(
                            "{} → {}",
                            task.config.from_station_name, task.config.to_station_name
                        )
                    });
                Some((settings, route))
            })
            .await
            .ok()
            .flatten();
            if let Some((settings, route)) = settings {
                if let Some(route) = route {
                    notification.body = format!("{route}，{}", notification.body);
                }
                dispatcher.dispatch(&settings, notification).await;
            }
        });
    }
}

fn notification_for(event: &EngineEvent) -> Option<NotifyEvent> {
    if let EngineEvent::NewTrainsDetected {
        task_id,
        train_date,
        train_codes,
    } = event
    {
        return Some(NotifyEvent {
            event_key: format!(
                "new-trains:{task_id}:{train_date}:{}",
                train_codes.join(",")
            ),
            kind: NotifyEventKind::NewTrainDetected,
            priority: NotifyPriority::High,
            title: "ShuntRail 发现增开列车（临客）".into(),
            body: format!("{train_date} 增开车次：{}", train_codes.join("、")),
            ts_ms: now(),
        });
    }
    let (event_key, kind, priority, title, body) = match event {
        EngineEvent::SessionExpired { session_revision } => (
            format!("session-expired:{session_revision}"),
            NotifyEventKind::SessionExpired,
            NotifyPriority::High,
            "12306 登录态已失效",
            super::keepalive::SESSION_EXPIRED,
        ),
        EngineEvent::OrderLocked { task_id, order_no } => (
            format!("order:{task_id}:{order_no}"),
            NotifyEventKind::OrderLocked,
            NotifyPriority::High,
            "车票已锁定",
            "请在铁路官方渠道核对并支付。",
        ),
        EngineEvent::UnknownResultEntered { task_id, .. } => (
            format!("unknown:{task_id}"),
            NotifyEventKind::UnknownResult,
            NotifyPriority::Critical,
            "订单结果待核对",
            "该账号已暂停下单，请核对铁路未支付订单。",
        ),
        EngineEvent::TaskStateChanged {
            task_id,
            state: TaskState::NeedsTakeover,
            generation,
        } => (
            format!("takeover:{task_id}:{generation}"),
            NotifyEventKind::NeedsTakeover,
            NotifyPriority::High,
            "任务需要人工处理",
            "请前往 ShuntRail 查看任务状态。",
        ),
        EngineEvent::WaitlistStateChanged {
            task_id,
            state,
            reserve_no,
        } => {
            let (kind, title, body) = match state {
                WaitlistState::SubmittedPendingPrepay => (
                    NotifyEventKind::WaitlistPendingPrepay,
                    "候补待预付",
                    "请在铁路官方渠道核对并预付。",
                ),
                WaitlistState::Active => (
                    NotifyEventKind::WaitlistActive,
                    "候补已生效",
                    "可前往铁路官方渠道查看候补状态。",
                ),
                WaitlistState::Fulfilled => (
                    NotifyEventKind::WaitlistFulfilled,
                    "候补已兑现",
                    "请在铁路官方渠道核对车票。",
                ),
                _ => return None,
            };
            (
                format!(
                    "waitlist:{task_id}:{:?}:{}",
                    state,
                    reserve_no.as_deref().unwrap_or_default()
                ),
                kind,
                NotifyPriority::High,
                title,
                body,
            )
        }
        _ => return None,
    };
    Some(NotifyEvent {
        event_key,
        kind,
        priority,
        title: title.into(),
        body: body.into(),
        ts_ms: now(),
    })
}

const TRAIN_TYPES: [&str; 7] = ["G", "D", "C", "Z", "T", "K", "OTHER"];

fn departure_minutes(value: &str) -> Option<u16> {
    let [a, b, b':', c, d] = *value.as_bytes() else {
        return None;
    };
    if ![a, b, c, d].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let hour = (a - b'0') * 10 + (b - b'0');
    let minute = (c - b'0') * 10 + (d - b'0');
    (hour < 24 && minute < 60).then_some(u16::from(hour) * 60 + u16::from(minute))
}

fn train_type(code: &str) -> &str {
    TRAIN_TYPES[..6]
        .iter()
        .copied()
        .find(|kind| {
            code.get(..1)
                .is_some_and(|first| first.eq_ignore_ascii_case(kind))
        })
        .unwrap_or("OTHER")
}

fn matches_window_and_type(config: &TaskConfig, train: &TrainTicket) -> bool {
    if (config.departure_time_start.is_some() || config.departure_time_end.is_some())
        && !departure_minutes(&train.start_time).is_some_and(|departure| {
            config
                .departure_time_start
                .as_deref()
                .and_then(departure_minutes)
                .is_none_or(|start| departure >= start)
                && config
                    .departure_time_end
                    .as_deref()
                    .and_then(departure_minutes)
                    .is_none_or(|end| departure <= end)
        })
    {
        return false;
    }
    config.train_types.is_empty()
        || config
            .train_types
            .iter()
            .any(|kind| kind.eq_ignore_ascii_case(train_type(&train.train_code)))
}

fn selection_tiers(config: &TaskConfig) -> impl Iterator<Item = bool> {
    [
        (!config.train_codes.is_empty()).then_some(true),
        (config.train_codes.is_empty() || config.fallback_to_time_window).then_some(false),
    ]
    .into_iter()
    .flatten()
}

fn matches_tier(
    config: &TaskConfig,
    train: &TrainTicket,
    preferred_tier: bool,
    preferred: bool,
) -> bool {
    routes::base_matches(config, train)
        && !train.secret_str.is_empty()
        && train.train_start_date <= train.query_date
        && if preferred_tier {
            preferred
        } else {
            !preferred && matches_window_and_type(config, train)
        }
}

fn allowed_seats(config: &TaskConfig) -> impl Iterator<Item = SeatType> + '_ {
    config
        .seat_priorities
        .iter()
        .copied()
        .filter(|seat| !(config.reject_no_seat && *seat == SeatType::NoSeat))
}

fn normal_candidate<'a>(
    config: &TaskConfig,
    trains: impl Iterator<Item = &'a TrainTicket> + Clone,
) -> Option<(&'a TrainTicket, SeatType, usize)> {
    allowed_seats(config).find_map(|seat| {
        trains
            .clone()
            .filter(|train| train.can_buy && !train.not_on_sale)
            .find_map(|train| {
                let desired = config.passengers.len();
                let available = match train.seats.get(seat) {
                    SeatAvailability::Many => desired,
                    SeatAvailability::Count(count) => desired.min(count as usize),
                    _ => 0,
                };
                (available == desired
                    || (config.partial_submit.enabled
                        && available >= config.partial_submit.min_passengers.max(1) as usize))
                    .then_some((train, seat, available))
            })
    })
}

fn waitlist_candidates<'a>(
    config: &TaskConfig,
    trains: impl Iterator<Item = &'a TrainTicket> + Clone,
    watch: &TrainWatch,
) -> Vec<(&'a TrainTicket, SeatType)> {
    selection_tiers(config)
        .find_map(|preferred| {
            let mut seen = HashSet::new();
            let mut dates = HashSet::new();
            let mut candidates = Vec::new();
            for seat in allowed_seats(config) {
                for train in trains.clone().filter(|train| {
                    matches_tier(
                        config,
                        train,
                        preferred,
                        routes::selected(config, &train.train_code)
                            || (!config.train_codes.is_empty() && watch.is_enrolled(config, train)),
                    ) && !train.not_on_sale
                        && train.seats.get(seat) != SeatAvailability::NotOnSale
                        && train.waitlist_eligible
                        && !train.waitlist_blocked_seats.contains(&seat)
                        && (train.supported_seats.contains(&seat)
                            || train.seats.get(seat) == SeatAvailability::Waitlist)
                }) {
                    if dates.len() == MAX_WAITLIST_DATES
                        && !dates.contains(train.query_date.as_str())
                    {
                        continue;
                    }
                    if seen.insert(core_12306::waitlist_candidate_key(train, seat)) {
                        dates.insert(train.query_date.as_str());
                        candidates.push((train, seat));
                        if candidates.len() == MAX_WAITLIST_COMBINATIONS {
                            return Some(candidates);
                        }
                    }
                }
            }
            (!candidates.is_empty()).then_some(candidates)
        })
        .unwrap_or_default()
}

pub(super) fn cost_allowed(quoted: Option<f64>, max: Option<f64>) -> bool {
    max.is_none_or(|max| quoted.is_some_and(|quoted| quoted <= max))
}

pub(super) fn validate_strategy(config: &TaskConfig) -> Result<()> {
    let start = config.departure_time_start.as_deref();
    let end = config.departure_time_end.as_deref();
    if [start, end]
        .into_iter()
        .flatten()
        .any(|value| departure_minutes(value).is_none())
        || matches!((start, end), (Some(start), Some(end)) if start > end)
    {
        return Err(StorageError::Conflict(
            "发车时间须为 HH:MM，起始时间不能晚于结束时间",
        ));
    }
    if config.train_types.iter().any(|kind| {
        !TRAIN_TYPES
            .iter()
            .any(|valid| kind.eq_ignore_ascii_case(valid))
    }) {
        return Err(StorageError::Conflict(
            "车次类型须为 G、D、C、Z、T、K 或 OTHER",
        ));
    }
    let valid_price =
        |amount: Option<f64>| amount.is_none_or(|amount| amount.is_finite() && amount >= 0.0);
    if !valid_price(config.waitlist.max_prepay_yuan)
        || !valid_price(config.multi_station.max_extra_cost_yuan)
    {
        return Err(StorageError::Conflict("费用上限必须是有效的非负金额"));
    }
    if config.waitlist.enabled && !config.waitlist.has_valid_deadline() {
        return Err(StorageError::Conflict(
            "候补截止时间须为开车前 20 至 1440 分钟",
        ));
    }
    if config
        .group_id
        .as_deref()
        .is_some_and(|id| id.trim().is_empty())
    {
        return Err(StorageError::Conflict("替代组编号不能为空"));
    }
    if config.multi_station.enabled
        && config
            .multi_station
            .extensions
            .iter()
            .any(|candidate| !valid_price(candidate.extra_cost_yuan))
    {
        return Err(StorageError::Conflict("延伸区间或附加费用无效"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate<'a>(
        config: &TaskConfig,
        trains: &'a [TrainTicket],
    ) -> Option<(&'a TrainTicket, SeatType, usize)> {
        selection_tiers(config).find_map(|tier| {
            normal_candidate(
                config,
                trains.iter().filter(|train| {
                    matches_tier(
                        config,
                        train,
                        tier,
                        routes::selected(config, &train.train_code),
                    )
                }),
            )
        })
    }

    fn config() -> TaskConfig {
        serde_json::from_value(serde_json::json!({
            "name": "测试", "train_dates": ["2026-12-16"], "from_station": "VNP",
            "from_station_name": "北京南", "to_station": "AOH", "to_station_name": "上海虹桥",
            "train_codes": [], "seat_priorities": ["SecondClass"],
            "passengers": [{"id_key":"fixture","name":"乘车人","id_type_code":"证件",
                "id_no_masked":"","mobile_masked":"","passenger_type":"Adult","ticket_type_code":"Adult"}],
            "purpose_code": "Adult", "reject_no_seat": true
        })).unwrap()
    }

    fn train(code: &str, departure: &str) -> TrainTicket {
        let mut train = core_12306::sample_tickets("2026-12-16").remove(0);
        train.train_code = code.into();
        train.train_no = code.into();
        train.start_time = departure.into();
        train.secret_str = "fixture".into();
        train.can_buy = true;
        train
            .seats
            .set(SeatType::SecondClass, SeatAvailability::Many);
        train.waitlist_eligible = true;
        train.waitlist_blocked_seats.clear();
        train.supported_seats = vec![SeatType::SecondClass];
        train
    }

    #[test]
    fn unrestricted_and_legacy_queries_reject_other_stations_in_both_tiers() {
        let mut config = config();
        assert!(config.train_routes.is_empty());
        let mut wrong = train("G1", "08:00");
        wrong.from_station_code = "BJP".into();
        for codes in [vec![], vec!["G1".into()], vec!["D2".into()]] {
            config.train_codes = codes;
            config.fallback_to_time_window = true;
            assert!(candidate(&config, std::slice::from_ref(&wrong)).is_none());
            assert!(
                waitlist_candidates(&config, std::iter::once(&wrong), &TrainWatch::default())
                    .is_empty()
            );
        }
    }

    #[test]
    fn waitlist_skips_unreleased_trains_even_when_the_railway_flags_them_as_eligible() {
        let config = config();
        let mut pending = train("G1", "08:30");
        pending.not_on_sale = true;
        pending
            .seats
            .set(SeatType::SecondClass, SeatAvailability::NotOnSale);
        assert!(pending.waitlist_eligible);
        assert!(
            waitlist_candidates(&config, std::iter::once(&pending), &TrainWatch::default())
                .is_empty()
        );
        let available = train("G2", "09:00");
        assert_eq!(
            waitlist_candidates(
                &config,
                [&pending, &available].into_iter(),
                &TrainWatch::default()
            )[0]
            .0
            .train_code,
            "G2"
        );
    }

    #[test]
    fn failed_stop_lookup_has_bounded_negative_backoff_and_recovers() {
        let mut watch = TrainWatch::default();
        let key = ("24000G00010A".to_owned(), "2026-12-01".to_owned());
        assert!(watch.can_query_stops(&key));
        watch.stop_failed(key.clone());
        assert!(!watch.can_query_stops(&key));
        watch.failed_stops.get_mut(&key).unwrap().next_retry = Instant::now();
        assert!(watch.can_query_stops(&key));
        watch.stop_succeeded(&key);
        assert!(watch.can_query_stops(&key));
    }

    #[test]
    fn extended_fare_cap_checks_total_passenger_cost_and_exact_fen() {
        assert!(fare_within_cap(10_000, 12_500, 2, 50.0));
        assert!(!fare_within_cap(10_000, 12_501, 2, 50.0));
        assert!(!fare_within_cap(10_000, 12_500, 3, 50.0));
        assert!(fare_within_cap(10_000, 9_999, 3, 0.0));
    }

    #[test]
    fn departure_window_and_train_type_filter_candidates_and_validate_config() {
        let mut config = config();
        assert!(config.train_types.is_empty() && !config.fallback_to_time_window);
        config.departure_time_start = Some("08:30".into());
        config.departure_time_end = Some("09:00".into());
        config.train_types = vec!["d".into(), "other".into()];
        assert!(validate_strategy(&config).is_ok());
        let trains = [
            train("D1", "08:29"),
            train("G2", "08:40"),
            train("D3", "08:30"),
        ];
        assert_eq!(candidate(&config, &trains).unwrap().0.train_code, "D3");
        assert!(matches_window_and_type(&config, &train("1234", "09:00")));
        assert!(!matches_window_and_type(&config, &train("D4", "09:01")));
        assert!(!matches_window_and_type(&config, &train("D5", "9:00")));
        config.departure_time_end = Some("24:00".into());
        assert!(validate_strategy(&config).is_err());
        config.departure_time_end = Some("08:00".into());
        assert!(validate_strategy(&config).is_err());
        config.departure_time_end = Some("09:00".into());
        config.train_types.push("X".into());
        assert!(validate_strategy(&config).is_err());
    }

    #[test]
    fn waitlist_collects_prioritized_unique_combinations_and_validates_deadline() {
        let mut config = config();
        config.waitlist.enabled = true;
        for (minutes, valid) in [(19, false), (20, true), (1440, true), (1441, false)] {
            config.waitlist.deadline_minutes_before_departure = minutes;
            assert_eq!(validate_strategy(&config).is_ok(), valid);
        }
        config.seat_priorities = vec![
            SeatType::FirstClass,
            SeatType::SecondClass,
            SeatType::SecondClass,
        ];
        let mut trains = (0..31)
            .map(|id| {
                let mut ticket = train(&format!("G{id}"), "08:30");
                ticket.supported_seats.push(SeatType::FirstClass);
                ticket
            })
            .collect::<Vec<_>>();
        trains.push(trains[0].clone());
        let combos = waitlist_candidates(&config, trains.iter(), &TrainWatch::default());
        assert_eq!(combos.len(), 60);
        assert_eq!(combos[0].1, SeatType::FirstClass);
        assert_eq!(combos[30].0.train_code, "G30");
        assert_eq!(combos[31].1, SeatType::SecondClass);
        assert_eq!(combos.last().unwrap().0.train_code, "G28");
    }

    #[test]
    fn train_watch_filters_alerts_and_seeds_each_date_independently() {
        let mut config = config();
        config.watch_new_trains = true;
        config.auto_enroll_new_trains = true;
        config.train_codes = vec!["G101".into()];
        config.train_types = vec!["G".into()];
        config.departure_time_start = Some("07:00".into());
        config.departure_time_end = Some("10:00".into());
        let mut watch = TrainWatch::default();
        let base = [train("G101", "08:30")];
        assert!(watch.observe(&config, "2026-12-16", &base).is_empty());
        let mut other_station = train("G4099", "08:31");
        other_station.to_station_code = "SHH".into();
        assert!(
            watch
                .observe(&config, "2026-12-16", std::slice::from_ref(&other_station))
                .is_empty()
        );
        let changed = [
            train("G4099", "08:31"),
            train("D4", "08:31"),
            train("G105", "16:00"),
        ];
        assert_eq!(watch.observe(&config, "2026-12-16", &changed), ["G4099"]);
        assert!(watch.observe(&config, "2026-12-16", &changed).is_empty());
        assert!(watch.observe(&config, "2026-12-17", &changed).is_empty());
        assert!(watch.is_enrolled(&config, &changed[0]));
        assert!(!watch.is_enrolled(&config, &other_station));
        assert!(waitlist_candidates(&config, std::iter::once(&other_station), &watch).is_empty());
        assert!(!watch.is_enrolled(&config, &changed[1]));
        let mut different = changed[0].clone();
        different.query_date = "2026-12-17".into();
        assert!(!watch.is_enrolled(&config, &different));
        different.query_date.clone_from(&changed[0].query_date);
        different.start_time = "10:01".into();
        assert!(!watch.is_enrolled(&config, &different));
    }

    #[test]
    fn preferred_codes_precede_time_window_fallback_for_normal_and_waitlist() {
        let mut config = config();
        config.train_codes = vec!["g7".into()];
        config.train_types = vec!["D".into()];
        config.departure_time_start = Some("08:00".into());
        config.departure_time_end = Some("09:00".into());
        config.fallback_to_time_window = true;
        let mut trains = [train("D5", "08:30"), train("G7", "13:00")];
        assert_eq!(candidate(&config, &trains).unwrap().0.train_code, "G7");
        assert_eq!(
            waitlist_candidates(&config, trains.iter(), &TrainWatch::default())[0]
                .0
                .train_code,
            "G7"
        );
        trains[1].can_buy = false;
        trains[1].waitlist_blocked_seats = vec![SeatType::SecondClass];
        assert_eq!(candidate(&config, &trains).unwrap().0.train_code, "D5");
        assert_eq!(
            waitlist_candidates(&config, trains.iter(), &TrainWatch::default())[0]
                .0
                .train_code,
            "D5"
        );
        config.fallback_to_time_window = false;
        assert!(candidate(&config, &trains).is_none());
        assert!(waitlist_candidates(&config, trains.iter(), &TrainWatch::default()).is_empty());
    }
}
