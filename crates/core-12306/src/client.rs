use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex, RwLock},
    time::{Duration, Instant, SystemTime},
};

pub use core_cdn::RequestGate;
use core_cdn::{CdnPool, ProbeOutcome, ProbeTarget, RouteKind};
use core_model::{
    ClockStatus, CoreError, SeatType, Station, TicketQueryParams, TicketQueryResult, TrainStop,
    unix_time_ms,
};
use reqwest::{
    RequestBuilder, Response,
    header::{DATE, REFERER},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use url::Url;
use zeroize::Zeroizing;

use crate::{
    extract_c_left_ticket_url, parse_station_name_js,
    parser::{
        cst_datetime, normalize_train_stop_date, parse_left_ticket_response_on, parse_train_stops,
        require_success_envelope, train_date, valid_telecode,
    },
    today_cst_date, validate_not_past_date,
};

const BASE: &str = "https://kyfw.12306.cn/";
const LEFT_TICKET_INIT: &str = "/otn/leftTicket/init";
const STATIONS: &str = "/otn/resources/js/framework/station_name.js";
const TRAIN_STOPS: &str = "/otn/czxx/queryByTrainNo";
const CHECK_USER: &str = "/otn/login/checkUser";
const SESSION_HOME: &str = "/otn/view/index.html";
const IDENTITY_PROFILE: &str = "/otn/modifyUser/initQueryUserInfoApi";
const IDENTITY_PORTAL: &str = "/otn/index/initMy12306Api";
const PASSPORT_STATIC: &str = "/passport/web/auth/uamtk-static";
const PASSPORT_TOKEN: &str = "/passport/web/auth/uamtk";
const PASSPORT_EXCHANGE: &str = "/otn/uamauthclient";
const PASSPORT_REFERER: &str = "/otn/resources/login.html";
const FALLBACK_PATHS: [&str; 3] = [
    "/otn/leftTicket/query",
    "/otn/leftTicket/queryA",
    "/otn/leftTicket/queryZ",
];
const BEYOND_PRESALE: &str = "该日期尚未进入 12306 15 天预售期，暂不可查询当天余票（可加载最近已开售日车次作参考并预约定时抢票）";
const DISCOVERY_BACKOFF: Duration = Duration::from_secs(2);
const FARE_SUCCESS_CACHE_TTL: Duration = Duration::from_secs(3);
const FARE_FAILURE_CACHE_TTL: Duration = Duration::from_millis(500);
type FareKey = (String, String, String, String, SeatType, String);
type FareResult = Result<u64, CoreError>;
type FareEntry = Arc<Mutex<Option<(Instant, FareResult)>>>;

struct QueryPathState {
    path: Option<String>,
    retry_after: Option<Instant>,
}

fn is_beyond_presale_window(date: &str, today_cst: &str) -> bool {
    match (train_date(date), train_date(today_cst)) {
        (Ok(date), Ok(today)) => (date - today).whole_days() > 14,
        _ => false,
    }
}

#[derive(Clone)]
pub struct Client12306 {
    pub(crate) http: reqwest::Client,
    pub(crate) passenger_cache: Arc<RwLock<HashMap<String, Option<Value>>>>,
    gate: Option<Arc<dyn RequestGate>>,
    cdn: Option<Arc<CdnPool>>,
    base: Url,
    fixed_today_cst: Option<String>,
    wall_clock: Option<Arc<dyn Fn() -> i64 + Send + Sync>>,
    query_path: Arc<Mutex<QueryPathState>>,
    fare_cache: Arc<StdMutex<HashMap<FareKey, FareEntry>>>,
}

impl Client12306 {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            passenger_cache: Default::default(),
            gate: None,
            cdn: None,
            fixed_today_cst: None,
            wall_clock: None,
            base: Url::parse(BASE).expect("valid official base URL"),
            query_path: Arc::new(Mutex::new(QueryPathState {
                path: None,
                retry_after: None,
            })),
            fare_cache: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    pub fn with_http(&self, http: reqwest::Client) -> Self {
        Self {
            http,
            passenger_cache: Default::default(),
            gate: self.gate.clone(),
            cdn: self.cdn.clone(),
            fixed_today_cst: self.fixed_today_cst.clone(),
            wall_clock: self.wall_clock.clone(),
            base: self.base.clone(),
            query_path: self.query_path.clone(),
            fare_cache: self.fare_cache.clone(),
        }
    }

    pub fn with_base_url(mut self, base_url: impl AsRef<str>) -> Result<Self, CoreError> {
        self.base = Url::parse(base_url.as_ref())
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            .ok_or(CoreError::InvalidInput("Invalid 12306 endpoint base URL"))?;
        self.query_path = Arc::new(Mutex::new(QueryPathState {
            path: None,
            retry_after: None,
        }));
        self.passenger_cache = Default::default();
        self.fare_cache = Arc::new(StdMutex::new(HashMap::new()));
        self.cdn = None;
        Ok(self)
    }

    pub fn with_cdn_pool(mut self, pool: Arc<CdnPool>) -> Self {
        self.cdn = Some(pool);
        self
    }

    pub fn is_loopback(&self) -> bool {
        matches!(
            self.base.host_str(),
            Some("127.0.0.1" | "[::1]" | "localhost")
        )
    }

    pub fn cdn_domain(&self) -> Option<&str> {
        self.base.domain()
    }

    pub async fn cdn_probe_target(&self) -> Result<ProbeTarget, CoreError> {
        let path = self.discover_query_path().await;
        let params = TicketQueryParams {
            train_date: crate::shift_train_date(&self.today_cst(), 1)?,
            from_station: "BJP".into(),
            to_station: "SHH".into(),
            purpose_code: core_model::PurposeCode::Adult,
        };
        Ok(ProbeTarget {
            url: self.ticket_query_url(&path, &params),
            referer: self.url(LEFT_TICKET_INIT),
            timeout: Duration::from_secs(5),
            override_port: None,
            require_http2: false,
            warmup_before_probe: self.base.scheme() == "https",
        })
    }

    pub fn with_request_gate(mut self, gate: Arc<dyn RequestGate>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Pins the validation date for deterministic offline fixtures.
    pub fn with_today_cst(mut self, today: impl Into<String>) -> Result<Self, CoreError> {
        let today = today.into();
        crate::validate_train_date(&today)?;
        self.fixed_today_cst = Some(today);
        Ok(self)
    }

    pub fn today_cst(&self) -> String {
        self.fixed_today_cst
            .clone()
            .or_else(|| {
                self.wall_clock
                    .as_ref()
                    .and_then(|clock| cst_datetime(clock()))
                    .map(|now| now.date().to_string())
            })
            .unwrap_or_else(today_cst_date)
    }

    /// Injects a wall clock for deterministic maintenance-window fixtures.
    pub fn with_wall_clock(mut self, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.wall_clock = Some(Arc::new(clock));
        self
    }

    pub fn wall_time_ms(&self) -> i64 {
        self.wall_clock
            .as_ref()
            .map_or_else(|| unix_time_ms(SystemTime::now()), |clock| clock())
    }

    pub async fn cached_query_path(&self) -> Option<String> {
        self.query_path.lock().await.path.clone()
    }

    pub async fn discover_query_path(&self) -> String {
        let mut state = self.query_path.lock().await;
        if let Some(path) = state.path.clone() {
            return path;
        }
        if state
            .retry_after
            .is_some_and(|until| until > Instant::now())
        {
            return FALLBACK_PATHS[0].to_owned();
        }
        if let Ok(response) = self
            .send(
                self.http.get(self.url(LEFT_TICKET_INIT)),
                "Ticket endpoint discovery",
            )
            .await
            && let Ok(html) = response.text().await
            && let Some(path) = extract_c_left_ticket_url(&html)
        {
            state.retry_after = None;
            state.path = Some(path.clone());
            return path;
        }
        state.retry_after = Some(Instant::now() + DISCOVERY_BACKOFF);
        state
            .path
            .clone()
            .unwrap_or_else(|| FALLBACK_PATHS[0].to_owned())
    }

    pub async fn fetch_stations(&self) -> Result<Vec<Station>, CoreError> {
        let operation = "Station dictionary";
        let response = self
            .send(self.http.get(self.url(STATIONS)), operation)
            .await?;
        parse_station_name_js(
            &response
                .text()
                .await
                .map_err(|_| CoreError::Network(operation))?,
        )
    }

    pub async fn query_tickets(
        &self,
        params: &TicketQueryParams,
    ) -> Result<TicketQueryResult, CoreError> {
        let today = self.today_cst();
        validate_not_past_date(&params.train_date, &today)?;
        if !valid_telecode(&params.from_station)
            || !valid_telecode(&params.to_station)
            || params.from_station == params.to_station
        {
            return Err(CoreError::InvalidInput(
                "Select two distinct station telecodes",
            ));
        }

        let started = Instant::now();
        // A cold query must not wait for the HTML discovery request. Use the
        // last known path or the stable fallback immediately, while one
        // background discovery is shared by concurrent callers.
        let beyond_presale = is_beyond_presale_window(&params.train_date, &today);
        let cached = self.cached_query_path().await;
        let discovered = if beyond_presale && cached.is_none() {
            self.discover_query_path().await
        } else {
            cached
                .clone()
                .unwrap_or_else(|| FALLBACK_PATHS[0].to_owned())
        };
        let discovery = if cached.is_none() && !beyond_presale {
            let client = self.clone();
            Some(tokio::spawn(
                async move { client.discover_query_path().await },
            ))
        } else {
            None
        };
        let mut check_presale_redirect = beyond_presale;
        if let Some(pool) = &self.cdn
            && let Some(node) = pool.select_read_node()
            && let Some(http) = node.client_for(&self.base)
        {
            self.acquire().await;
            if pool.is_read_node_active(&node) {
                let response = self.query_path_acquired(http, &discovered, params).await;
                let feedback = read_feedback(
                    response.as_ref().map(|(_, _, latency)| *latency),
                    "节点余票响应无效",
                );
                pool.report_query_result(node.ip, feedback);
                if let Ok((trains, server_time_ms, _)) = response {
                    if discovery.is_none() || !FALLBACK_PATHS.contains(&discovered.as_str()) {
                        let mut state = self.query_path.lock().await;
                        state.path = Some(discovered.clone());
                        state.retry_after = None;
                    }
                    return Ok(TicketQueryResult {
                        trains,
                        query_path: discovered,
                        elapsed_ms: elapsed_ms(started),
                        server_time_ms,
                        is_sample: false,
                    });
                }
            }
            // The direct fallback acquires its own slot, respecting 403/429 backoff.
        }
        let candidates = std::iter::once(discovered.as_str()).chain(
            FALLBACK_PATHS
                .into_iter()
                .filter(|path| *path != discovered),
        );
        let mut last_error =
            CoreError::InvalidData("No ticket query endpoint returned valid results");
        for path in candidates {
            self.acquire().await;
            let check_presale = std::mem::take(&mut check_presale_redirect);
            match self.query_path_acquired(&self.http, path, params).await {
                Ok((trains, server_time_ms, _)) => {
                    if discovery.is_none() || !FALLBACK_PATHS.contains(&path) {
                        let mut state = self.query_path.lock().await;
                        state.path = Some(path.to_owned());
                        state.retry_after = None;
                    }
                    return Ok(TicketQueryResult {
                        trains,
                        query_path: path.to_owned(),
                        elapsed_ms: elapsed_ms(started),
                        server_time_ms,
                        is_sample: false,
                    });
                }
                Err(CoreError::Http { status: 302, .. }) if check_presale => {
                    return Err(CoreError::InvalidData(BEYOND_PRESALE));
                }
                Err(
                    error @ CoreError::Http {
                        status: 403 | 429, ..
                    },
                ) => return Err(error),
                Err(error) => last_error = error,
            }
        }

        let discovered_path = if let Some(discovery) = discovery {
            discovery.await.ok()
        } else {
            None
        };
        let mut state = self.query_path.lock().await;
        if state.path.as_deref() == Some(&discovered)
            && discovered_path.as_deref() != Some(discovered.as_str())
        {
            state.path = None;
            state.retry_after = Some(Instant::now() + DISCOVERY_BACKOFF);
        }
        if let Some(path) = discovered_path
            .filter(|path| path != &discovered)
            .filter(|path| !FALLBACK_PATHS.contains(&path.as_str()))
        {
            drop(state);
            self.acquire().await;
            match self.query_path_acquired(&self.http, &path, params).await {
                Ok((trains, server_time_ms, _)) => {
                    let mut state = self.query_path.lock().await;
                    state.path = Some(path.clone());
                    state.retry_after = None;
                    return Ok(TicketQueryResult {
                        trains,
                        query_path: path,
                        elapsed_ms: elapsed_ms(started),
                        server_time_ms,
                        is_sample: false,
                    });
                }
                Err(error) => return Err(error),
            }
        }
        Err(last_error)
    }

    pub async fn query_ticket_fare_fen(
        &self,
        train_no: &str,
        from_stop: &str,
        to_stop: &str,
        boarding_date: &str,
        seat: SeatType,
        train_code: &str,
    ) -> Result<u64, CoreError> {
        let key = (
            train_no.to_owned(),
            from_stop.to_owned(),
            to_stop.to_owned(),
            boarding_date.to_owned(),
            seat,
            train_code.to_owned(),
        );
        let entry = {
            let mut cache = self.fare_cache.lock().expect("fare cache lock");
            cache
                .entry(key)
                .or_insert_with(|| Arc::new(Mutex::new(None)))
                .clone()
        };
        let mut current = entry.lock().await;
        if let Some((created, result)) = current.as_ref()
            && created.elapsed()
                < if result.is_ok() {
                    FARE_SUCCESS_CACHE_TTL
                } else {
                    FARE_FAILURE_CACHE_TTL
                }
        {
            return result.clone();
        }
        let operation = "查询铁路区间票价";
        let mut url = self.url("/otn/leftTicket/queryTicketPrice");
        url.query_pairs_mut()
            .append_pair("train_no", train_no)
            .append_pair("from_station_no", from_stop)
            .append_pair("to_station_no", to_stop)
            .append_pair(
                "seat_types",
                crate::protocol_map::to_submit_code(seat, train_code),
            )
            .append_pair("train_date", boarding_date);
        let body = match self
            .booking_json(self.xhr(self.http.get(url), LEFT_TICKET_INIT), operation)
            .await
        {
            Ok(body) => body,
            Err(error) => {
                *current = Some((Instant::now(), Err(error.clone())));
                return Err(error);
            }
        };
        let result = crate::protocol_map::parse_fare_fen_bound(
            &body,
            seat,
            Some((train_no, from_stop, to_stop, boarding_date, train_code)),
        )
        .ok_or(CoreError::InvalidData("铁路未提供可确认的区间票价"));
        *current = Some((Instant::now(), result.clone()));
        result
    }

    pub async fn query_train_stops(
        &self,
        train_no: &str,
        from_station: &str,
        to_station: &str,
        depart_date: &str,
    ) -> Result<Vec<TrainStop>, CoreError> {
        if train_no.is_empty()
            || train_no.len() > 32
            || !train_no.bytes().all(|byte| byte.is_ascii_alphanumeric())
            || !valid_telecode(from_station)
            || !valid_telecode(to_station)
            || from_station == to_station
        {
            return Err(CoreError::InvalidInput("请选择有效的车次与乘车区间"));
        }
        let date = normalize_train_stop_date(depart_date)?;
        let mut url = self.url(TRAIN_STOPS);
        url.query_pairs_mut()
            .append_pair("train_no", train_no)
            .append_pair("from_station_telecode", from_station)
            .append_pair("to_station_telecode", to_station)
            .append_pair("depart_date", &date);
        if let Some(pool) = &self.cdn
            && let Some(node) = pool.select_node(RouteKind::ReadQuery)
            && let Some(http) = node.client_for(&self.base)
        {
            self.acquire().await;
            if pool.is_read_node_active(&node) {
                let started = Instant::now();
                let result = self.query_train_stops_acquired(http, url.clone()).await;
                pool.report_query_result(
                    node.ip,
                    read_feedback(
                        result.as_ref().map(|_| elapsed_ms(started)),
                        "节点经停站响应无效",
                    ),
                );
                if result.is_ok() {
                    return result;
                }
            }
        }
        self.acquire().await;
        self.query_train_stops_acquired(&self.http, url).await
    }

    async fn query_train_stops_acquired(
        &self,
        http: &reqwest::Client,
        url: Url,
    ) -> Result<Vec<TrainStop>, CoreError> {
        let response = self
            .send_acquired(self.xhr(http.get(url), LEFT_TICKET_INIT), "查询列车经停站")
            .await?;
        let body = response.json().await.map_err(|error| {
            if error.is_timeout() || error.is_body() {
                CoreError::Network("查询列车经停站")
            } else {
                CoreError::InvalidData("铁路经停站响应不是有效 JSON")
            }
        })?;
        parse_train_stops(&body)
    }

    fn ticket_query_url(&self, path: &str, params: &TicketQueryParams) -> Url {
        let mut url = self.url(path);
        url.query_pairs_mut()
            .append_pair("leftTicketDTO.train_date", &params.train_date)
            .append_pair("leftTicketDTO.from_station", &params.from_station)
            .append_pair("leftTicketDTO.to_station", &params.to_station)
            .append_pair(
                "purpose_codes",
                crate::protocol_map::purpose_to_official(params.purpose_code),
            );
        url
    }

    async fn query_path_acquired(
        &self,
        http: &reqwest::Client,
        path: &str,
        params: &TicketQueryParams,
    ) -> Result<(Vec<core_model::TrainTicket>, Option<i64>, u32), CoreError> {
        let url = self.ticket_query_url(path, params);
        let operation = "Ticket query";
        let started = Instant::now();
        let response = self
            .send_acquired(self.xhr(http.get(url), LEFT_TICKET_INIT), operation)
            .await?;
        let server_time_ms = response_date_ms(&response);
        let body = response.json::<Value>().await.map_err(|error| {
            if error.is_timeout() || error.is_body() {
                CoreError::Network(operation)
            } else {
                CoreError::InvalidData("Ticket query did not return valid JSON")
            }
        })?;
        Ok((
            parse_left_ticket_response_on(&body, &params.train_date, &self.today_cst())?,
            server_time_ms,
            elapsed_ms(started),
        ))
    }

    pub async fn authenticated_account_id(&self) -> Result<Option<String>, CoreError> {
        let data = check_user_data(self.check_user_response().await?).await?;
        if data["flag"].as_bool() == Some(false) {
            return Ok(None);
        }
        if data["flag"].as_bool() != Some(true) {
            return Err(CoreError::InvalidData("铁路会话缺少登录状态"));
        }
        if let Some(account) = account_identity(&data) {
            return Ok(Some(account));
        }
        if self.is_loopback() {
            return Ok(Some("default".to_owned()));
        }
        let mut diagnostics = Vec::new();
        for path in [IDENTITY_PROFILE, IDENTITY_PORTAL] {
            let result = self
                .identity_reply(path, SESSION_HOME, &[("_json_att", "")])
                .await
                .and_then(|reply| {
                    if reply
                        .get("status")
                        .is_some_and(|status| status.as_bool() != Some(true))
                        || reply
                            .get("httpstatus")
                            .is_some_and(|status| status.as_u64() != Some(200))
                    {
                        return Err("接口拒绝".to_owned());
                    }
                    let data = &reply["data"];
                    let identity = if path == IDENTITY_PROFILE {
                        profile_identity(&data["userDTO"]["loginUserDTO"])
                    } else {
                        username_identity(data["user_name"].as_str())
                    };
                    identity.ok_or_else(|| "缺少身份字段".to_owned())
                });
            match result {
                Ok(account) => return Ok(Some(account)),
                Err(reason) => diagnostics.push(format!("{path} {reason}")),
            }
        }

        // The token exchange can refresh railway cookies. Use it only after the
        // authenticated read-only endpoints have failed to identify the account.
        for path in [PASSPORT_STATIC, PASSPORT_TOKEN] {
            let token = self
                .identity_reply(path, PASSPORT_REFERER, &[("appid", "otn")])
                .await
                .and_then(|mut reply| {
                    require_passport_success(&reply)?;
                    match reply["newapptk"].take() {
                        Value::String(token) if !token.is_empty() => Ok(Zeroizing::new(token)),
                        _ => Err("缺少会话令牌".to_owned()),
                    }
                });
            let token = match token {
                Ok(token) => token,
                Err(reason) => {
                    diagnostics.push(format!("{path} {reason}"));
                    continue;
                }
            };
            let identity = self
                .identity_reply(
                    PASSPORT_EXCHANGE,
                    PASSPORT_REFERER,
                    &[("tk", token.as_str())],
                )
                .await
                .and_then(|reply| {
                    require_passport_success(&reply)?;
                    account_identity(&reply).ok_or_else(|| "缺少身份字段".to_owned())
                });
            match identity {
                Ok(account) => return Ok(Some(account)),
                Err(reason) => diagnostics.push(format!("{path} → {PASSPORT_EXCHANGE} {reason}")),
            }
        }
        Err(CoreError::AccountIdentity(diagnostics.join("，")))
    }

    async fn identity_reply(
        &self,
        path: &'static str,
        referer: &str,
        form: &[(&str, &str)],
    ) -> Result<Value, String> {
        let request = self.xhr(self.http.post(self.url(path)).form(form), referer);
        let response = self
            .send(request, path)
            .await
            .map_err(|error| match error {
                CoreError::Http { status, .. } => format!("HTTP {status}"),
                _ => "请求失败".to_owned(),
            })?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(format!("HTTP {}", response.status().as_u16()));
        }
        response
            .json::<Value>()
            .await
            .ok()
            .filter(Value::is_object)
            .ok_or_else(|| "响应格式无效".to_owned())
    }

    pub async fn check_user(&self) -> Result<bool, CoreError> {
        parse_check_user(self.check_user_response().await?).await
    }

    pub async fn check_user_when(
        &self,
        should_send: impl FnOnce() -> bool + Send,
    ) -> Result<Option<bool>, CoreError> {
        self.acquire().await;
        if !should_send() {
            return Ok(None);
        }
        let response = self
            .send_acquired(self.check_user_request(), "Login session check")
            .await?;
        parse_check_user(response).await.map(Some)
    }

    pub async fn check_user_diagnostics(&self) -> Result<(u16, Option<bool>), CoreError> {
        match self.check_user_response().await {
            Ok(response) => Ok((
                response.status().as_u16(),
                parse_check_user(response).await.ok(),
            )),
            Err(CoreError::Http { status, .. }) => Ok((status, None)),
            Err(error) => Err(error),
        }
    }

    fn check_user_request(&self) -> RequestBuilder {
        self.xhr(self.http.post(self.url(CHECK_USER)), LEFT_TICKET_INIT)
            .form(&[("_json_att", "")])
    }

    async fn check_user_response(&self) -> Result<Response, CoreError> {
        self.send(self.check_user_request(), "Login session check")
            .await
    }

    pub async fn sync_clock(&self) -> Result<ClockStatus, CoreError> {
        self.sync_clock_multi_sample(1).await
    }

    pub async fn sync_clock_multi_sample(&self, samples: usize) -> Result<ClockStatus, CoreError> {
        let mut best: Option<(std::time::Duration, ClockStatus)> = None;
        let mut last_error = CoreError::InvalidData("需要至少一个校时样本");
        for _ in 0..samples {
            match self.clock_sample().await {
                Ok(sample) if best.as_ref().is_none_or(|(rtt, _)| sample.0 < *rtt) => {
                    best = Some(sample)
                }
                Ok(_) => {}
                Err(error) => last_error = error,
            }
        }
        best.map(|(_, clock)| clock).ok_or(last_error)
    }

    async fn clock_sample(&self) -> Result<(std::time::Duration, ClockStatus), CoreError> {
        self.acquire().await;
        let started = Instant::now();
        let response = self
            .send_acquired(self.http.head(self.url(LEFT_TICKET_INIT)), "服务器校时")
            .await?;
        let ended_at = unix_time_ms(SystemTime::now());
        let rtt = started.elapsed();
        let rtt_ms = u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX);
        let server_time = response_date_ms(&response)
            .ok_or(CoreError::InvalidData("校时响应缺少有效的日期头"))?;
        Ok((
            rtt,
            ClockStatus {
                offset_ms: server_time + i64::from(rtt_ms) / 2 - ended_at,
                rtt_ms: Some(rtt_ms),
                synced_at_ms: Some(ended_at),
                synced: true,
            },
        ))
    }

    async fn acquire(&self) {
        if let Some(gate) = &self.gate {
            gate.acquire().await;
        }
    }

    pub(crate) async fn send(
        &self,
        request: RequestBuilder,
        operation: &'static str,
    ) -> Result<Response, CoreError> {
        self.acquire().await;
        self.send_acquired(request, operation).await
    }

    async fn send_acquired(
        &self,
        request: RequestBuilder,
        operation: &'static str,
    ) -> Result<Response, CoreError> {
        let response = request
            .send()
            .await
            .map_err(|_| CoreError::Network(operation))?;
        let status = response.status();
        if let Some(gate) = &self.gate {
            gate.observe(status.as_u16());
        }
        if !status.is_success() {
            return Err(CoreError::Http {
                operation,
                status: status.as_u16(),
            });
        }
        Ok(response)
    }

    pub(crate) fn url(&self, path: &str) -> Url {
        self.base.join(path).expect("validated 12306 request path")
    }

    pub(crate) fn xhr(&self, request: RequestBuilder, referer: &str) -> RequestBuilder {
        request
            .header(REFERER, self.url(referer).as_str())
            .header("X-Requested-With", "XMLHttpRequest")
    }
}

fn require_passport_success(reply: &Value) -> Result<(), String> {
    let code = &reply["result_code"];
    let code = code
        .as_i64()
        .and_then(|value| i16::try_from(value).ok())
        .or_else(|| code.as_str()?.parse::<i16>().ok());
    match code {
        Some(0) => Ok(()),
        Some(code) => Err(format!("结果码 {code}")),
        None => Err("缺少有效结果码".to_owned()),
    }
}

fn account_identity(data: &Value) -> Option<String> {
    username_identity(data["username"].as_str())
        .or_else(|| username_identity(data["user_name"].as_str()))
}

fn username_identity(username: Option<&str>) -> Option<String> {
    let name = username?.trim();
    if name.is_empty() {
        return None;
    }
    let name = Zeroizing::new(name.to_ascii_lowercase());
    let mut digest = Sha256::new();
    digest.update(b"shuntrail:12306:username:");
    digest.update(name.as_bytes());
    Some(finish_account_id(digest))
}

fn profile_identity(user: &Value) -> Option<String> {
    if let Some(account) = username_identity(user["user_name"].as_str()) {
        return Some(account);
    }
    let name = user["name"].as_str()?.trim();
    let id = user["id_no"].as_str()?.trim();
    if name.is_empty() || id.is_empty() {
        return None;
    }
    let id = Zeroizing::new(id.to_ascii_uppercase());
    let mut digest = Sha256::new();
    digest.update(b"shuntrail:12306:person:");
    digest.update((name.len() as u64).to_be_bytes());
    digest.update(name.as_bytes());
    digest.update(id.as_bytes());
    Some(finish_account_id(digest))
}

fn finish_account_id(digest: Sha256) -> String {
    use std::fmt::Write;
    let mut account = String::from("railway-");
    for byte in digest.finalize() {
        write!(&mut account, "{byte:02x}").expect("format account identifier");
    }
    account
}

async fn parse_check_user(response: Response) -> Result<bool, CoreError> {
    check_user_data(response).await?["flag"]
        .as_bool()
        .ok_or(CoreError::InvalidData(
            "Session check is missing its boolean login flag",
        ))
}

async fn check_user_data(response: Response) -> Result<Value, CoreError> {
    let body = response
        .json::<Value>()
        .await
        .map_err(|_| CoreError::InvalidData("Session check did not return valid JSON"))?;
    require_success_envelope(
        &body,
        CoreError::InvalidData("12306 did not confirm the session check"),
        "12306 拒绝会话检查",
    )
    .cloned()
}

fn response_date_ms(response: &Response) -> Option<i64> {
    let date = response.headers().get(DATE)?.to_str().ok()?;
    httpdate::parse_http_date(date).ok().map(unix_time_ms)
}

fn elapsed_ms(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX)
}

fn read_feedback(result: Result<u32, &CoreError>, invalid: &'static str) -> ProbeOutcome {
    match result {
        Ok(latency_ms) => ProbeOutcome::Healthy { latency_ms },
        Err(CoreError::Http {
            status: status @ (403 | 429),
            ..
        }) => ProbeOutcome::RateLimited { status: *status },
        Err(CoreError::Network(_)) => ProbeOutcome::TransportError("节点连接或响应超时"),
        Err(_) => ProbeOutcome::DirtyResponse(invalid),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::{
        Form, Json, Router,
        extract::Path,
        http::{HeaderMap, StatusCode, Uri},
        routing::{get, post},
    };
    use core_model::PurposeCode;
    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;

    async fn fixture_client(routes: Router) -> Client12306 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut client = Client12306::new(http);
        client.base = Url::parse(&base).unwrap();
        client.with_today_cst("2026-12-01").unwrap()
    }

    fn assert_xhr(headers: &HeaderMap) {
        assert_eq!(headers["X-Requested-With"], "XMLHttpRequest");
        assert!(
            headers[REFERER]
                .to_str()
                .unwrap()
                .ends_with(LEFT_TICKET_INIT)
        );
    }

    #[test]
    fn presale_window_includes_today_and_the_following_fourteen_days() {
        assert!(!is_beyond_presale_window("2026-12-15", "2026-12-01"));
        assert!(is_beyond_presale_window("2026-12-16", "2026-12-01"));
        assert!(!is_beyond_presale_window("2027-01-01", "2026-12-18"));
        assert!(is_beyond_presale_window("2027-01-02", "2026-12-18"));
    }

    #[tokio::test]
    async fn first_redirect_short_circuits_only_beyond_presale() {
        let calls = Arc::new(AtomicUsize::new(0));
        let queries = calls.clone();
        let fallbacks = calls.clone();
        let routes = Router::new()
            .route(
                LEFT_TICKET_INIT,
                get(|| async { "var CLeftTicketUrl = 'leftTicket/queryG';" }),
            )
            .route(
                "/otn/leftTicket/queryG",
                get(move || {
                    queries.fetch_add(1, Ordering::Relaxed);
                    async { StatusCode::FOUND }
                }),
            )
            .route(
                "/otn/leftTicket/query",
                get(move || {
                    fallbacks.fetch_add(1, Ordering::Relaxed);
                    async { Json(json!({"status": true, "data": {"result": []}})) }
                }),
            );
        let client = fixture_client(routes).await;
        let mut params = TicketQueryParams {
            train_date: "2026-12-16".into(),
            from_station: "VNP".into(),
            to_station: "AOH".into(),
            purpose_code: PurposeCode::Adult,
        };
        assert!(matches!(
            client.query_tickets(&params).await,
            Err(CoreError::InvalidData(BEYOND_PRESALE))
        ));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        params.train_date = "2026-12-15".into();
        assert_eq!(
            client.query_tickets(&params).await.unwrap().query_path,
            "/otn/leftTicket/query"
        );
        assert_eq!(calls.load(Ordering::Relaxed), 3);
    }

    #[tokio::test]
    async fn discovered_query_falls_back_and_caches_the_working_path() {
        let endpoints = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls = endpoints.clone();
        let routes = Router::new()
            .route(
                LEFT_TICKET_INIT,
                get(|| async { "var CLeftTicketUrl = 'leftTicket/queryG';" }),
            )
            .route(
                "/otn/leftTicket/{name}",
                get(
                    move |Path(name): Path<String>, uri: Uri, headers: HeaderMap| {
                        let calls = calls.clone();
                        async move {
                            assert_xhr(&headers);
                            let params: std::collections::HashMap<_, _> =
                                url::form_urlencoded::parse(uri.query().unwrap().as_bytes())
                                    .collect();
                            assert_eq!(params["leftTicketDTO.train_date"], "2026-12-02");
                            assert_eq!(params["leftTicketDTO.from_station"], "VNP");
                            assert_eq!(params["leftTicketDTO.to_station"], "AOH");
                            assert_eq!(
                                params["purpose_codes"],
                                crate::protocol_map::purpose_to_official(PurposeCode::Student)
                            );
                            let status = if name == "queryZ" {
                                StatusCode::OK
                            } else {
                                StatusCode::BAD_GATEWAY
                            };
                            calls.lock().unwrap().push(name);
                            (
                                status,
                                Json(json!({"status": true, "data": {"result": []}})),
                            )
                        }
                    },
                ),
            );
        let client = fixture_client(routes).await;
        assert_eq!(client.discover_query_path().await, "/otn/leftTicket/queryG");
        let params = TicketQueryParams {
            train_date: "2026-12-02".to_owned(),
            from_station: "VNP".to_owned(),
            to_station: "AOH".to_owned(),
            purpose_code: PurposeCode::Student,
        };

        let first = client.query_tickets(&params).await.unwrap();
        assert_eq!(first.query_path, "/otn/leftTicket/queryZ");
        assert!(first.trains.is_empty() && !first.is_sample && first.server_time_ms.is_some());
        assert_eq!(
            client.cached_query_path().await.as_deref(),
            Some("/otn/leftTicket/queryZ")
        );
        client.query_tickets(&params).await.unwrap();
        assert_eq!(
            *endpoints.lock().unwrap(),
            ["queryG", "query", "queryA", "queryZ", "queryZ"]
        );
    }

    #[tokio::test]
    async fn concurrent_endpoint_discovery_is_single_flight() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let routes = Router::new().route(
            LEFT_TICKET_INIT,
            get(move || {
                let counter = counter.clone();
                async move {
                    counter.fetch_add(1, Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    "var CLeftTicketUrl = 'leftTicket/queryG';"
                }
            }),
        );
        let client = fixture_client(routes).await;
        let tasks = (0..10)
            .map(|_| {
                let client = client.clone();
                tokio::spawn(async move { client.discover_query_path().await })
            })
            .collect::<Vec<_>>();
        for task in tasks {
            assert_eq!(task.await.unwrap(), "/otn/leftTicket/queryG");
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn fare_queries_share_a_short_context_bound_cache() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let routes = Router::new().route(
            "/otn/leftTicket/queryTicketPrice",
            get(move || {
                counter.fetch_add(1, Ordering::Relaxed);
                async {
                    Json(json!({
                        "status": true,
                        "httpstatus": 200,
                        "data": {
                            "train_no": "24000G00010A",
                            "from_station_no": "01",
                            "to_station_no": "06",
                            "train_date": "2026-12-01",
                            "station_train_code": "G1",
                            "O": "¥150.50"
                        }
                    }))
                }
            }),
        );
        let client = fixture_client(routes).await;
        for _ in 0..2 {
            assert_eq!(
                client
                    .query_ticket_fare_fen(
                        "24000G00010A",
                        "01",
                        "06",
                        "2026-12-01",
                        SeatType::SecondClass,
                        "G1",
                    )
                    .await
                    .unwrap(),
                15_050
            );
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn completed_order_lookup_sends_required_form_fields_with_cst_date_range() {
        let routes = Router::new().route(
            "/otn/queryOrder/queryMyOrder",
            post(|Form(form): Form<HashMap<String, String>>| async move {
                for (key, expected) in [
                    ("queryType", "1"),
                    ("query_where", "G"),
                    ("come_from_flag", "my_order"),
                    ("queryStartDate", "2026-11-01"),
                    ("queryEndDate", "2026-12-01"),
                    ("sequeue_train_name", ""),
                    ("pageSize", "8"),
                    ("pageIndex", "0"),
                    ("_json_att", ""),
                ] {
                    assert_eq!(form[key], expected);
                }
                Json(json!({"status": true, "httpstatus": 200, "messages": []}))
            }),
        );
        let client = fixture_client(routes).await;
        assert_eq!(
            client.query_completed_order_lookup().await.unwrap(),
            Default::default()
        );
    }

    async fn account_fixture(routes: Router) -> Client12306 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .resolve("railway.fixture", address)
            .build()
            .unwrap();
        Client12306::new(http)
            .with_base_url("http://railway.fixture")
            .unwrap()
    }

    fn authenticated_fixture() -> Router {
        Router::new().route(
            CHECK_USER,
            post(|| async { Json(json!({"status":true,"data":{"flag":true}})) }),
        )
    }

    #[tokio::test]
    async fn account_profile_prefers_login_id_and_avoids_the_passport_exchange() {
        let calls = Arc::new(AtomicUsize::new(0));
        let passport_calls = calls.clone();
        let router = authenticated_fixture()
            .route(
                IDENTITY_PROFILE,
                post(
                    |headers: HeaderMap, Form(form): Form<HashMap<String, String>>| async move {
                        assert_eq!(
                            headers[REFERER],
                            "http://railway.fixture/otn/view/index.html"
                        );
                        assert_eq!(headers["X-Requested-With"], "XMLHttpRequest");
                        assert_eq!(form["_json_att"], "");
                        Json(json!({"status":true,"data":{"userDTO":{"loginUserDTO":{
                            "user_name":"Fixture-A","name":"测试用户","id_no":"4501**********219"
                        }}}}))
                    },
                ),
            )
            .route(
                PASSPORT_TOKEN,
                post(move || async move {
                    passport_calls.fetch_add(1, Ordering::Relaxed);
                    StatusCode::NOT_FOUND
                }),
            );
        let client = account_fixture(router).await;
        assert_eq!(
            client.authenticated_account_id().await.unwrap(),
            username_identity(Some("fixture-a"))
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn account_profile_can_use_a_masked_id_paired_with_the_name() {
        let person = json!({"name":"测试用户","id_no":"4501**********219"});
        let reply = json!({"status":true,"data":{"userDTO":{"loginUserDTO":person}}});
        let client = account_fixture(
            authenticated_fixture()
                .route(IDENTITY_PROFILE, post(move || async move { Json(reply) })),
        )
        .await;
        let account = client.authenticated_account_id().await.unwrap();
        assert_eq!(account, profile_identity(&person));
        assert_ne!(
            account,
            profile_identity(&json!({"name":"另一个用户","id_no":"4501**********219"}))
        );
        assert!(profile_identity(&json!({"name":"测试用户","id_no":""})).is_none());
    }

    #[tokio::test]
    async fn account_portal_uses_stable_username_without_personalization_fields() {
        let client = account_fixture(authenticated_fixture()
            .route(IDENTITY_PROFILE, post(|| async { StatusCode::NOT_FOUND }))
            .route(IDENTITY_PORTAL, post(|headers: HeaderMap, Form(form): Form<HashMap<String, String>>| async move {
                assert_eq!(headers[REFERER], "http://railway.fixture/otn/view/index.html");
                assert_eq!(form["_json_att"], "");
                Json(json!({"data":{"user_name":"Fixture-B","user_email":"fixture@example.test","user_regard":"上午好"}}))
            }))).await;
        assert_eq!(
            client.authenticated_account_id().await.unwrap(),
            username_identity(Some("fixture-b"))
        );
    }

    #[tokio::test]
    async fn masked_check_user_login_is_hashed_and_the_flag_controls_the_gate() {
        let calls = Arc::new(AtomicUsize::new(0));
        let session_calls = calls.clone();
        let router = Router::new()
            .route(CHECK_USER, post(move || {
                let logged_in = session_calls.fetch_add(1, Ordering::Relaxed) != 0;
                async move { Json(json!({"status":true,"data":{"flag":logged_in,"user_name":"  134****2344  "}})) }
            }))
            .route(IDENTITY_PROFILE, post(|| async { StatusCode::INTERNAL_SERVER_ERROR }));
        let client = account_fixture(router).await;
        assert!(client.authenticated_account_id().await.unwrap().is_none());
        let first = client.authenticated_account_id().await.unwrap().unwrap();
        let second = client.authenticated_account_id().await.unwrap().unwrap();
        assert_eq!(first, second);
        assert_eq!(Some(first.clone()), username_identity(Some("134****2344")));
        assert!(first.starts_with("railway-") && first.len() == "railway-".len() + 64);
        assert!(!first.contains("134****2344"));
    }

    #[tokio::test]
    async fn authenticated_identity_uses_static_or_legacy_token_exchange_as_a_last_resort() {
        for endpoint in [PASSPORT_STATIC, PASSPORT_TOKEN] {
            let routes = authenticated_fixture()
                .route(
                    endpoint,
                    post(|Form(form): Form<HashMap<String, String>>| async move {
                        assert_eq!(form["appid"], "otn");
                        Json(json!({"result_code":"0","newapptk":"fixture-ephemeral"}))
                    }),
                )
                .route(
                    PASSPORT_EXCHANGE,
                    post(|Form(form): Form<HashMap<String, String>>| async move {
                        assert_eq!(form["tk"], "fixture-ephemeral");
                        Json(json!({"result_code":0,"username":"Fixture-A"}))
                    }),
                );
            let client = account_fixture(routes).await;
            assert_eq!(
                client.authenticated_account_id().await.unwrap(),
                username_identity(Some(" fixture-a "))
            );
        }
    }

    #[tokio::test]
    async fn failed_identity_sources_report_only_routes_and_sanitized_outcomes() {
        let client = account_fixture(authenticated_fixture()
            .route(IDENTITY_PROFILE, post(|| async { StatusCode::FORBIDDEN }))
            .route(IDENTITY_PORTAL, post(|| async {
                Json(json!({"status":true,"data":{"user_regard":"private-display-name","user_email":"private@example.test"}}))
            }))
            .route(PASSPORT_STATIC, post(|| async { Json(json!({"result_code":0,"newapptk":"private-fixture-token"})) }))
            .route(PASSPORT_TOKEN, post(|| async { StatusCode::NOT_FOUND }))
            .route(PASSPORT_EXCHANGE, post(|| async { Json(json!({"result_code":7,"result_message":"private-fixture-error"})) })))
            .await;
        let error = client.authenticated_account_id().await.unwrap_err();
        let CoreError::AccountIdentity(details) = error else {
            panic!("expected sanitized identity diagnostic")
        };
        assert!(details.contains(&format!("{IDENTITY_PROFILE} HTTP 403")));
        assert!(details.contains(&format!("{IDENTITY_PORTAL} 缺少身份字段")));
        assert!(details.contains(&format!("{PASSPORT_STATIC} → {PASSPORT_EXCHANGE} 结果码 7")));
        assert!(details.contains(&format!("{PASSPORT_TOKEN} HTTP 404")));
        assert!(!details.contains("private"));
    }

    #[tokio::test]
    async fn local_fixture_validates_check_user_stations_and_clock() {
        let sequence = Arc::new(AtomicUsize::new(0));
        let routes = Router::new()
            .route(
                CHECK_USER,
                post(move |headers: HeaderMap, body: String| {
                    let attempt = sequence.fetch_add(1, Ordering::Relaxed);
                    async move {
                        assert_xhr(&headers);
                        assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
                        assert!(body == "_json_att=");
                        Json(match attempt {
                            0 => json!({"status": true, "data": {"flag": true}}),
                            1 => json!({"status": true, "data": {"flag": false}}),
                            2 => json!({"status": true, "data": {"flag": "false"}}),
                            _ => json!({"status": false, "data": {"flag": false}}),
                        })
                    }
                }),
            )
            .route(
                STATIONS,
                get(|| async { "var station_names='@bjn|北京南|VNP|beijingnan|bjn|0';" }),
            )
            .route(
                LEFT_TICKET_INIT,
                axum::routing::head(|| async { ([("date", "Fri, 02 Jan 1970 00:00:00 GMT")], "") }),
            );
        let client = fixture_client(routes).await;
        assert_eq!(
            client.authenticated_account_id().await.unwrap().as_deref(),
            Some("default")
        );
        assert!(!client.check_user().await.unwrap());
        assert!(client.check_user().await.is_err());
        assert!(client.check_user().await.is_err());
        assert_eq!(client.fetch_stations().await.unwrap()[0].telecode, "VNP");

        let before = unix_time_ms(SystemTime::now());
        let clock = client.sync_clock().await.unwrap();
        let midpoint = 86_400_000 - clock.offset_ms;
        assert!((before..=clock.synced_at_ms.unwrap()).contains(&midpoint));
        assert!(clock.synced && clock.rtt_ms.is_some());
    }
}
