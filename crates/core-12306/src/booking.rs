use std::{collections::HashMap, time::SystemTime};

use core_model::{
    CoreError, Passenger, PurposeCode, SeatPreference, SeatType, TrainTicket, UnpaidOrder,
    unix_time_ms,
};
use reqwest::{RequestBuilder, Response, StatusCode};
use serde_json::Value;
use time::{OffsetDateTime, UtcOffset};

use crate::{
    Client12306,
    parser::{shift_train_date, train_date},
    protocol_map::{from_official_code, purpose_to_official, to_submit_code},
};

const SUBMIT: &str = "/otn/leftTicket/submitOrderRequest";
const INIT: &str = "/otn/confirmPassenger/initDc";
const PASSENGERS: &str = "/otn/confirmPassenger/getPassengerDTOs";
const CHECK: &str = "/otn/confirmPassenger/checkOrderInfo";
const COUNT: &str = "/otn/confirmPassenger/getQueueCount";
const CONFIRM: &str = "/otn/confirmPassenger/confirmSingleForQueue";
const WAIT: &str = "/otn/confirmPassenger/queryOrderWaitTime";
const COMPLETED: &str = "/otn/queryOrder/queryMyOrder";
const COMPLETED_PAGE: &str = "/otn/view/train_order.html";
const UNPAID: &str = "/otn/queryOrder/queryMyOrderNoComplete";
const QUERY_PAGE: &str = "/otn/leftTicket/init";
const UNPAID_PAGE: &str = "/otn/queryOrder/initNoComplete";
const EMPTY_FORM: [(&str, &str); 1] = [("_json_att", "")];
const BAD_INIT: CoreError = CoreError::InvalidData("订单确认页缺少有效的凭据或车次信息");
const BAD_PASSENGERS: CoreError = CoreError::InvalidData("乘车人资料无效，请重新读取乘车人");
const BAD_UNPAID: CoreError = CoreError::InvalidData("未支付订单响应格式无效，无法确认订单状态");

pub struct InitDcContext {
    repeat_token: String,
    check_key: String,
    left_ticket: String,
    location: String,
    business_layout: String,
    quiet_available: bool,
}

impl InitDcContext {
    pub fn repeat_token(&self) -> &str {
        &self.repeat_token
    }
}

pub struct PassengerSelection {
    tickets: String,
    previous: String,
    seat: SeatType,
    count: usize,
}

pub struct QueueCountResult {
    left_ticket: String,
}

pub struct CheckOrderResult {
    pub can_choose_seats: bool,
    pub can_choose_beds: bool,
    pub allowed_seats: Vec<SeatType>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfirmQueueOutcome {
    Accepted,
    ExplicitlyRejected(String),
    Ambiguous(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum WaitOrderOutcome {
    OrderConfirmed {
        order_no: String,
    },
    Pending {
        wait_time_sec: i64,
        wait_count: Option<u32>,
        message: Option<String>,
    },
    TerminalFailure(String),
    Ambiguous(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CompletedOrderLookup {
    pub paid: Vec<String>,
    pub cancelled: Vec<String>,
    seat_labels: HashMap<String, String>,
}

impl CompletedOrderLookup {
    // Status-only history can verify an already known order number. When the
    // railway also returns seats, contradictory evidence must not clear it.
    pub fn seat_conflicts(&self, number: &str, expected: SeatType) -> bool {
        self.seat_labels
            .get(number)
            .is_some_and(|label| label != expected.display_name_zh())
    }
}

pub struct ReconciliationOrderHistory {
    pub paid: Vec<UnpaidOrder>,
    pub cancelled: Vec<UnpaidOrder>,
    pub complete: bool,
}

impl Client12306 {
    async fn exact_response(
        &self,
        request: RequestBuilder,
        operation: &'static str,
    ) -> Result<Response, CoreError> {
        let response = self.send(request, operation).await.map_err(|error| {
            if matches!(error, CoreError::Http { status: 302, .. })
                && let Some(notice) = crate::maintenance_window_notice(self.wall_time_ms())
            {
                CoreError::Maintenance(notice)
            } else {
                error
            }
        })?;
        if response.status() != StatusCode::OK {
            return Err(CoreError::Http {
                operation,
                status: response.status().as_u16(),
            });
        }
        Ok(response)
    }

    pub(crate) async fn booking_json(
        &self,
        request: RequestBuilder,
        operation: &'static str,
    ) -> Result<Value, CoreError> {
        self.exact_response(request, operation)
            .await?
            .json()
            .await
            .map_err(|_| CoreError::InvalidData("铁路接口响应不是有效的 JSON"))
    }

    pub(crate) fn booking_post(&self, endpoint: &str, referer: &str) -> RequestBuilder {
        self.xhr(self.http.post(self.url(endpoint)), referer)
    }

    async fn passenger_data(&self) -> Result<Vec<Value>, CoreError> {
        let body = self
            .booking_json(
                self.booking_post(PASSENGERS, INIT).form(&EMPTY_FORM),
                "读取乘车人",
            )
            .await?;
        if body
            .get("status")
            .is_some_and(|status| status.as_bool() != Some(true))
        {
            return Err(BAD_PASSENGERS);
        }
        let entries = body["data"]["normal_passengers"]
            .as_array()
            .ok_or(BAD_PASSENGERS)?;
        Ok(entries.clone())
    }

    pub async fn fetch_passengers(&self) -> Result<Vec<Passenger>, CoreError> {
        let mut cache = HashMap::new();
        let mut passengers = Vec::new();
        for row in self.passenger_data().await? {
            let summary = passenger_summary(&row)?;
            cache
                .entry(summary.id_key.clone())
                .and_modify(|entry| *entry = None)
                .or_insert(Some(row));
            passengers.push(summary);
        }
        *self.passenger_cache.write().expect("乘车人缓存锁") = cache;
        Ok(passengers)
    }

    pub fn has_passenger_credentials(&self, passengers: &[Passenger]) -> bool {
        let cache = self.passenger_cache.read().expect("乘车人缓存锁");
        passengers
            .iter()
            .all(|person| cached_passenger(&cache, person).is_some())
    }

    pub async fn prepare_passengers(
        &self,
        chosen: &[Passenger],
        seat: SeatType,
        train: &TrainTicket,
    ) -> Result<PassengerSelection, CoreError> {
        if !(1..=5).contains(&chosen.len()) {
            return Err(BAD_PASSENGERS);
        }
        let cache = self.passenger_cache.read().expect("乘车人缓存锁");
        let mut tickets = Vec::with_capacity(chosen.len());
        let mut previous = String::new();
        for passenger in chosen {
            let raw = cached_passenger(&cache, passenger).ok_or(BAD_PASSENGERS)?;
            let name = text(raw, "passenger_name").ok_or(BAD_PASSENGERS)?;
            let id_type = text(raw, "passenger_id_type_code").ok_or(BAD_PASSENGERS)?;
            let id = text(raw, "passenger_id_no").ok_or(BAD_PASSENGERS)?;
            let mobile = text(raw, "mobile_no").unwrap_or_default();
            let original_type = text(raw, "passenger_type").unwrap_or("1");
            let ticket_type = match passenger.ticket_type_code.as_str() {
                "Adult" => "1",
                "Student" => "3",
                _ => return Err(BAD_PASSENGERS),
            };
            let mut fields = vec![
                to_submit_code(seat, train.train_code.as_str()),
                "0",
                ticket_type,
                name,
                id_type,
                id,
                mobile,
                "N",
            ];
            if let Some(encrypted) = text(raw, "allEncStr").or_else(|| text(raw, "allEncstr")) {
                fields.push(encrypted);
            }
            tickets.push(fields.join(","));
            previous.push_str(&format!("{name},{id_type},{id},{original_type}_"));
        }
        Ok(PassengerSelection {
            tickets: tickets.join("_"),
            previous,
            seat,
            count: chosen.len(),
        })
    }

    pub async fn submit_order_request(
        &self,
        train: &TrainTicket,
        purpose: PurposeCode,
    ) -> Result<(), CoreError> {
        let body = self
            .booking_json(
                self.booking_post(SUBMIT, QUERY_PAGE).form(&[
                    ("secretStr", train.secret_str.as_str()),
                    ("train_date", train.query_date.as_str()),
                    ("back_train_date", train.query_date.as_str()),
                    ("tour_flag", "dc"),
                    ("purpose_codes", purpose_to_official(purpose)),
                    ("query_from_station_name", train.from_station_name.as_str()),
                    ("query_to_station_name", train.to_station_name.as_str()),
                    ("undefined", ""),
                ]),
                "提交预订请求",
            )
            .await?;
        require_success(&body, "预订请求被拒绝")
    }

    pub async fn init_dc(&self, candidate: &TrainTicket) -> Result<InitDcContext, CoreError> {
        let response = self
            .exact_response(
                self.booking_post(INIT, QUERY_PAGE).form(&EMPTY_FORM),
                "读取订单确认页",
            )
            .await?;
        let html = response.text().await.map_err(|_| BAD_INIT)?;
        parse_init(&html, candidate)
    }

    pub async fn check_order_info(
        &self,
        selection: &PassengerSelection,
        context: &InitDcContext,
    ) -> Result<CheckOrderResult, CoreError> {
        let body = self
            .booking_json(
                self.booking_post(CHECK, INIT).form(&[
                    ("cancel_flag", "2"),
                    ("bed_level_order_num", "000000000000000000000000000000"),
                    ("passengerTicketStr", selection.tickets.as_str()),
                    ("oldPassengerStr", selection.previous.as_str()),
                    ("tour_flag", "dc"),
                    ("randCode", ""),
                    ("whatsSelect", "1"),
                    ("sessionId", ""),
                    ("sig", ""),
                    ("scene", "nc_login"),
                    ("_json_att", ""),
                    ("REPEAT_SUBMIT_TOKEN", context.repeat_token.as_str()),
                ]),
                "校验订单信息",
            )
            .await?;
        require_success(&body, "订单信息校验被拒绝")?;
        match body["data"]["submitStatus"].as_bool() {
            Some(true) => {}
            Some(false) => return Err(CoreError::Rejected("订单信息校验被拒绝")),
            None => return Err(CoreError::InvalidData("订单校验响应缺少明确的提交状态")),
        }
        let data = &body["data"];
        let capability = |key| {
            data.get(key)
                .is_some_and(|value| value.as_bool() == Some(true) || value.as_str() == Some("Y"))
        };
        Ok(CheckOrderResult {
            can_choose_seats: capability("canChooseSeats"),
            can_choose_beds: capability("canChooseBeds"),
            allowed_seats: text(data, "choose_Seats")
                .filter(|wire| wire.chars().all(|code| "QMDOP9".contains(code)))
                .unwrap_or_default()
                .chars()
                .filter_map(from_official_code)
                .collect(),
        })
    }

    pub async fn get_queue_count(
        &self,
        train: &TrainTicket,
        selection: &PassengerSelection,
        context: &InitDcContext,
        purpose: PurposeCode,
    ) -> Result<QueueCountResult, CoreError> {
        let date = queue_date(&train.query_date)?;
        let body = self
            .booking_json(
                self.booking_post(COUNT, INIT).form(&[
                    ("train_date", date.as_str()),
                    ("train_no", train.train_no.as_str()),
                    ("stationTrainCode", train.train_code.as_str()),
                    (
                        "seatType",
                        to_submit_code(selection.seat, train.train_code.as_str()),
                    ),
                    ("fromStationTelecode", train.from_station_code.as_str()),
                    ("toStationTelecode", train.to_station_code.as_str()),
                    ("leftTicket", context.left_ticket.as_str()),
                    ("purpose_codes", purpose_to_official(purpose)),
                    ("train_location", context.location.as_str()),
                    ("_json_att", ""),
                    ("REPEAT_SUBMIT_TOKEN", context.repeat_token.as_str()),
                ]),
                "读取排队信息",
            )
            .await?;
        require_success(&body, "铁路接口拒绝排队请求")?;
        if !body["data"].is_object() {
            return Err(CoreError::InvalidData("排队响应缺少有效数据"));
        }
        Ok(QueueCountResult {
            left_ticket: text(&body["data"], "ticket")
                .unwrap_or(&context.left_ticket)
                .to_owned(),
        })
    }

    pub async fn confirm_single_for_queue(
        &self,
        selection: &PassengerSelection,
        context: &InitDcContext,
        queue: &QueueCountResult,
        capabilities: &CheckOrderResult,
        preference: &SeatPreference,
        purpose: PurposeCode,
    ) -> Result<ConfirmQueueOutcome, CoreError> {
        let choices = choose_seats(selection, context, capabilities, preference);
        let quiet = if selection.seat == SeatType::SecondClass
            && preference.quiet_carriage
            && context.quiet_available
        {
            "Y"
        } else {
            "N"
        };
        let response = self
            .booking_json(
                self.booking_post(CONFIRM, INIT).form(&[
                    ("passengerTicketStr", selection.tickets.as_str()),
                    ("oldPassengerStr", selection.previous.as_str()),
                    ("randCode", ""),
                    ("purpose_codes", purpose_to_official(purpose)),
                    ("key_check_isChange", context.check_key.as_str()),
                    ("leftTicketStr", queue.left_ticket.as_str()),
                    ("train_location", context.location.as_str()),
                    ("choose_seats", choices.as_str()),
                    ("seatDetailType", "000"),
                    ("whatsSelect", "1"),
                    ("roomType", "00"),
                    ("dwAll", "N"),
                    ("is_jy", quiet),
                    ("_json_att", ""),
                    ("REPEAT_SUBMIT_TOKEN", context.repeat_token.as_str()),
                ]),
                "确认排队",
            )
            .await;
        let Ok(body) = response else {
            return Ok(ConfirmQueueOutcome::Ambiguous(
                "确认排队响应未能确认订单结果".to_owned(),
            ));
        };
        Ok(
            match (
                body["status"].as_bool(),
                body["data"]["submitStatus"].as_bool(),
            ) {
                (Some(true), Some(true)) => ConfirmQueueOutcome::Accepted,
                (Some(false), _) | (Some(true), Some(false)) => {
                    ConfirmQueueOutcome::ExplicitlyRejected(
                        terminal_message(&body)
                            .unwrap_or("铁路接口明确拒绝确认排队")
                            .to_owned(),
                    )
                }
                _ => ConfirmQueueOutcome::Ambiguous("确认排队响应缺少明确的布尔状态".to_owned()),
            },
        )
    }

    pub async fn query_order_wait_time(
        &self,
        repeat_submit_token: &str,
    ) -> Result<WaitOrderOutcome, CoreError> {
        let mut url = self.url(WAIT);
        url.query_pairs_mut()
            .append_pair("random", &unix_time_ms(SystemTime::now()).to_string())
            .append_pair("tourFlag", "dc")
            .append_pair("_json_att", "")
            .append_pair("REPEAT_SUBMIT_TOKEN", repeat_submit_token);
        let response = self
            .booking_json(self.xhr(self.http.get(url), INIT), "读取出票结果")
            .await;
        let Ok(body) = response else {
            return Ok(WaitOrderOutcome::Ambiguous(
                "出票查询响应无法确认订单状态".to_owned(),
            ));
        };
        Ok(parse_wait(&body))
    }

    pub async fn query_unpaid_orders(&self) -> Result<Vec<UnpaidOrder>, CoreError> {
        parse_unpaid(&self.unpaid_order_response().await?)
    }

    async fn unpaid_order_response(&self) -> Result<Value, CoreError> {
        self.booking_json(
            self.booking_post(UNPAID, UNPAID_PAGE).form(&EMPTY_FORM),
            "查询未支付订单",
        )
        .await
    }

    pub async fn query_unpaid_reconciliation_orders(&self) -> Result<Vec<UnpaidOrder>, CoreError> {
        let body = self.unpaid_order_response().await?;
        let data = &body["data"];
        if !data
            .get("orderDBList")
            .or_else(|| data.get("orderDBlist"))
            .is_some_and(Value::is_array)
            || has_error_messages(&body)
        {
            return Err(BAD_UNPAID);
        }
        parse_unpaid(&body)
    }

    pub async fn query_completed_orders(&self) -> Result<Vec<String>, CoreError> {
        Ok(self.query_completed_order_lookup().await?.paid)
    }

    pub async fn query_completed_order_lookup(&self) -> Result<CompletedOrderLookup, CoreError> {
        parse_completed_order_lookup(&self.completed_order_response(0).await?)
    }

    pub async fn query_reconciliation_order_history(
        &self,
    ) -> Result<ReconciliationOrderHistory, CoreError> {
        let mut history = ReconciliationOrderHistory {
            paid: Vec::new(),
            cancelled: Vec::new(),
            complete: true,
        };
        for page in 0..10 {
            let body = self.completed_order_response(page).await?;
            let lookup = parse_completed_order_lookup(&body)?;
            if body["data"]
                .get("flag")
                .is_some_and(|flag| flag.as_bool() != Some(true))
            {
                return Err(BAD_COMPLETED);
            }
            let orders = body["data"]["OrderDTODataList"]
                .as_array()
                .ok_or(CoreError::InvalidData("铁路历史订单未提供明确列表"))?;
            for raw in orders {
                let number = text(raw, "sequence_no").ok_or(BAD_COMPLETED)?;
                let destination = if lookup.paid.iter().any(|id| id == number) {
                    &mut history.paid
                } else if lookup.cancelled.iter().any(|id| id == number) {
                    &mut history.cancelled
                } else {
                    history.complete = false;
                    continue;
                };
                match parse_unpaid_order(raw) {
                    Ok(order)
                        if !destination
                            .iter()
                            .any(|old: &UnpaidOrder| old.order_no == number) =>
                    {
                        destination.push(order)
                    }
                    Ok(_) => {}
                    Err(_) => history.complete = false,
                }
            }
            if orders.len() < 8 {
                return Ok(history);
            }
        }
        history.complete = false;
        Ok(history)
    }

    async fn completed_order_response(&self, page: u32) -> Result<Value, CoreError> {
        let today = self.today_cst();
        let start_date = shift_train_date(&today, -30)?;
        let page = page.to_string();
        let form = [
            ("queryType", "1"),
            ("query_where", "G"),
            ("come_from_flag", "my_order"),
            ("queryStartDate", start_date.as_str()),
            ("queryEndDate", today.as_str()),
            ("sequeue_train_name", ""),
            ("pageSize", "8"),
            ("pageIndex", page.as_str()),
            ("_json_att", ""),
        ];
        self.booking_json(
            self.booking_post(COMPLETED, COMPLETED_PAGE).form(&form),
            "查询铁路已支付订单",
        )
        .await
    }
}

pub(crate) fn cached_passenger<'a>(
    cache: &'a HashMap<String, Option<Value>>,
    person: &Passenger,
) -> Option<&'a Value> {
    cache
        .get(&person.id_key)?
        .as_ref()
        .filter(|row| text(row, "passenger_name") == Some(&person.name))
}

pub(crate) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn require_success(value: &Value, rejection: &'static str) -> Result<(), CoreError> {
    match value["status"].as_bool() {
        Some(true) => Ok(()),
        Some(false) => Err(CoreError::Rejected(rejection)),
        None => Err(CoreError::InvalidData("铁路接口缺少明确的布尔状态")),
    }
}

fn masked(value: &str) -> String {
    let tail_len = value
        .bytes()
        .rev()
        .take_while(u8::is_ascii_alphanumeric)
        .take(4)
        .count();
    let tail = value.len() - tail_len;
    // Keep short, unmasked identifiers fully redacted.
    if tail == 0 {
        return "****".into();
    }
    format!("****{}", &value[tail..])
}

pub(crate) fn passenger_summary(raw: &Value) -> Result<Passenger, CoreError> {
    let name = text(raw, "passenger_name").ok_or(BAD_PASSENGERS)?;
    let id = raw["passenger_id_no"]
        .as_str()
        .ok_or(BAD_PASSENGERS)?
        .trim();
    text(raw, "passenger_id_type_code").ok_or(BAD_PASSENGERS)?;
    let id_type = text(raw, "passenger_id_type_name").unwrap_or("证件");
    let id_no_masked = masked(id);
    let mobile_masked = text(raw, "mobile_no").map_or_else(String::new, masked);
    let student = text(raw, "passenger_type") == Some("3");
    Ok(Passenger {
        id_key: format!("{name}|{id_type}|{id_no_masked}"),
        name: name.to_owned(),
        id_type_code: id_type.to_owned(),
        id_no_masked,
        mobile_masked,
        passenger_type: if student {
            PurposeCode::Student
        } else {
            PurposeCode::Adult
        },
        ticket_type_code: if student { "Student" } else { "Adult" }.to_owned(),
    })
}

fn queue_date(value: &str) -> Result<String, CoreError> {
    let date = train_date(value)?;
    let weekdays = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    Ok(format!(
        "{} {} {:02} {} 00:00:00 GMT+0800 (中国标准时间)",
        weekdays[usize::from(date.weekday().number_days_from_monday())],
        months[usize::from(u8::from(date.month()) - 1)],
        date.day(),
        date.year()
    ))
}

pub(crate) fn parsed_boarding_date(value: &Value) -> Option<String> {
    if let Some(value) = value.as_str() {
        let date = value.split_ascii_whitespace().next()?;
        if date.len() == 8 && date.bytes().all(|byte| byte.is_ascii_digit()) {
            return train_date(&format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]))
                .ok()
                .map(|date| date.to_string());
        }
        return train_date(date).ok().map(|date| date.to_string());
    }
    let millis = value.as_i64().or_else(|| value["time"].as_i64())?;
    let timestamp =
        OffsetDateTime::from_unix_timestamp_nanos(i128::from(millis) * 1_000_000).ok()?;
    Some(
        timestamp
            .to_offset(UtcOffset::from_hms(8, 0, 0).ok()?)
            .date()
            .to_string(),
    )
}

fn parse_init(html: &str, train: &TrainTicket) -> Result<InitDcContext, CoreError> {
    let sources = inline_sources(html);
    let token = sources
        .iter()
        .find_map(|source| {
            assignments(source, "globalRepeatSubmitToken")
                .into_iter()
                .find_map(|(_, raw)| quoted(raw))
        })
        .ok_or(BAD_INIT)?;
    let raw = sources
        .iter()
        .find_map(|source| {
            assignments(source, "ticketInfoForPassengerForm")
                .into_iter()
                .find_map(|(_, raw)| object_literal(raw))
        })
        .ok_or(BAD_INIT)?;
    let info: Value = json5::from_str(&normalize_undefined(raw)).map_err(|_| BAD_INIT)?;
    let query = &info["queryLeftTicketRequestDTO"];
    let order = &info["orderRequestDTO"];
    if (!query.is_null() && !query.is_object()) || (!order.is_null() && !order.is_object()) {
        return Err(BAD_INIT);
    }
    let mismatch = CoreError::InvalidData("订单确认页与候选车次或乘车区间不一致");
    for (key, expected) in [
        ("train_no", train.train_no.as_str()),
        ("station_train_code", train.train_code.as_str()),
        ("from_station_telecode", train.from_station_code.as_str()),
        ("to_station_telecode", train.to_station_code.as_str()),
    ] {
        let mut values = [&query[key], &order[key], &info[key]]
            .into_iter()
            .filter(|value| !value.is_null())
            .peekable();
        if values.peek().is_none() || !values.all(|value| value.as_str() == Some(expected)) {
            return Err(mismatch);
        }
    }
    let mut dates = [
        &order["train_date"],
        &query["train_date"],
        &info["train_date"],
    ]
    .into_iter()
    .filter(|value| !value.is_null())
    .peekable();
    if dates.peek().is_none()
        || !dates
            .all(|date| parsed_boarding_date(date).as_deref() == Some(train.query_date.as_str()))
    {
        return Err(mismatch);
    }
    let quiet_assignments: Vec<_> = sources
        .iter()
        .flat_map(|source| {
            assignments(source, "is_jy")
                .into_iter()
                .map(move |(index, tail)| {
                    let prefix = source[..index].trim_end();
                    let declaration = prefix
                        .split(|character: char| character.is_whitespace() || character == ';')
                        .next_back();
                    let outside = javascript_code(prefix);
                    let depth = prefix
                        .bytes()
                        .zip(outside)
                        .fold(0_i64, |depth, (byte, active)| {
                            depth
                                + if active {
                                    match byte {
                                        b'{' | b'(' | b'[' => 1,
                                        b'}' | b')' | b']' => -1,
                                        _ => 0,
                                    }
                                } else {
                                    0
                                }
                        });
                    depth == 0
                        && matches!(declaration, Some("var" | "let" | "const"))
                        && quiet_literal(tail)
                })
        })
        .collect();
    Ok(InitDcContext {
        repeat_token: token.to_owned(),
        check_key: text(&info, "key_check_isChange")
            .ok_or(BAD_INIT)?
            .to_owned(),
        left_ticket: text(&info, "leftTicketStr").ok_or(BAD_INIT)?.to_owned(),
        location: text(&info, "train_location").ok_or(BAD_INIT)?.to_owned(),
        business_layout: text(order, "dw_flag").unwrap_or_default().to_owned(),
        quiet_available: quiet_assignments == [true],
    })
}

fn inline_sources(mut html: &str) -> Vec<&str> {
    if !html.contains("<script") {
        return vec![html];
    }
    let mut scripts = Vec::new();
    while let Some((_, rest)) = html.split_once("<script") {
        let Some((_, content)) = rest.split_once('>') else {
            break;
        };
        let Some((script, tail)) = content.split_once("</script") else {
            break;
        };
        scripts.push(script);
        html = tail;
    }
    scripts
}

fn is_identifier(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

// Marks code bytes while skipping string literals and comments.
fn javascript_code(source: &str) -> Vec<bool> {
    let bytes = source.as_bytes();
    let mut active = vec![false; bytes.len()];
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            quote @ (b'\'' | b'"' | b'`') => {
                index += 1;
                while index < bytes.len() {
                    let byte = bytes[index];
                    index += 1;
                    if byte == quote {
                        break;
                    }
                    if byte == b'\\' {
                        index = (index + 1).min(bytes.len());
                    }
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && &bytes[index..index + 2] != b"*/" {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
            }
            _ => {
                active[index] = true;
                index += 1;
            }
        }
    }
    active
}

fn identifiers<'a>(source: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    let bytes = source.as_bytes();
    let active = javascript_code(source);
    source.match_indices(name).filter_map(move |(index, _)| {
        (active[index]
            && index
                .checked_sub(1)
                .is_none_or(|index| !is_identifier(bytes[index]) && bytes[index] != b'.')
            && bytes
                .get(index + name.len())
                .is_none_or(|byte| !is_identifier(*byte)))
        .then_some(index)
    })
}

fn assignments<'a>(source: &'a str, name: &'a str) -> Vec<(usize, &'a str)> {
    identifiers(source, name)
        .filter_map(|index| {
            let tail = source[index + name.len()..]
                .trim_start()
                .strip_prefix('=')?
                .trim_start();
            Some((index, tail))
        })
        .collect()
}

fn quoted(value: &str) -> Option<&str> {
    let delimiter = value
        .chars()
        .next()
        .filter(|character| matches!(character, '\'' | '"'))?;
    let (literal, _) = value[1..].split_once(delimiter)?;
    (!literal.is_empty() && !literal.contains('\\')).then_some(literal)
}

fn quiet_literal(value: &str) -> bool {
    quoted(value) == Some("Y")
        && value.get(3..).is_some_and(|tail| {
            let tail = tail.trim_start();
            tail.is_empty() || tail.starts_with(';')
        })
}

fn object_literal(source: &str) -> Option<&str> {
    if !source.starts_with('{') {
        return None;
    }
    let mut depth = 0;
    for (index, (byte, active)) in source.bytes().zip(javascript_code(source)).enumerate() {
        if !active {
            continue;
        }
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&source[..=index]);
                }
            }
            _ => {}
        }
    }
    None
}

fn normalize_undefined(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut offset = 0;
    for index in identifiers(source, "undefined") {
        // A bare property key named undefined is valid JSON5.
        if source[index + "undefined".len()..]
            .trim_start()
            .starts_with(':')
        {
            continue;
        }
        output.push_str(&source[offset..index]);
        output.push_str("null");
        offset = index + "undefined".len();
    }
    output.push_str(&source[offset..]);
    output
}

fn choose_seats(
    selection: &PassengerSelection,
    context: &InitDcContext,
    capabilities: &CheckOrderResult,
    preference: &SeatPreference,
) -> String {
    if !capabilities.can_choose_seats
        || !capabilities.allowed_seats.contains(&selection.seat)
        || preference.choose_seats.len() != selection.count
    {
        return String::new();
    }
    let letters = match selection.seat {
        SeatType::BusinessClass => {
            if context
                .business_layout
                .split(',')
                .nth(3)
                .is_some_and(|value| !value.trim().is_empty() && !value.eq_ignore_ascii_case("S"))
            {
                "ACF"
            } else {
                "AF"
            }
        }
        SeatType::PremierClass => "ACF",
        SeatType::FirstClass => "ACDF",
        SeatType::SecondClass => "ABCDF",
        _ => return String::new(),
    };
    let mut positions = Vec::with_capacity(selection.count);
    for choice in &preference.choose_seats {
        let (row, letter) = match choice.as_bytes() {
            [letter] => (b'1', *letter),
            [row @ (b'1' | b'2'), letter] => (*row, *letter),
            _ => return String::new(),
        };
        if !letters.as_bytes().contains(&letter) || positions.contains(&(row, letter)) {
            return String::new();
        }
        positions.push((row, letter));
    }
    positions.sort_unstable();
    positions
        .into_iter()
        .flat_map(|(row, letter)| [char::from(row), char::from(letter)])
        .collect()
}

fn terminal_message(body: &Value) -> Option<&'static str> {
    const MARKERS: [&str; 7] = [
        "没有足够的票",
        "余票不足",
        "出票失败",
        "占座失败",
        "排队失败",
        "订单提交失败",
        "取消排队",
    ];
    let data = &body["data"];
    let direct = [
        text(body, "messages"),
        text(body, "message"),
        text(data, "msg"),
        text(data, "errMsg"),
    ];
    let listed = body["messages"]
        .as_array()
        .filter(|values| values.iter().all(Value::is_string))
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    direct
        .into_iter()
        .flatten()
        .chain(listed)
        .find_map(|message| MARKERS.into_iter().find(|marker| message.contains(marker)))
}

fn parse_wait(body: &Value) -> WaitOrderOutcome {
    let ambiguous = || WaitOrderOutcome::Ambiguous("出票查询返回的状态无法确认".to_owned());
    let Some(success) = body["status"].as_bool() else {
        return ambiguous();
    };
    let data = &body["data"];
    if success && !data.is_object() {
        return ambiguous();
    }
    if success {
        if let Some(id) = text(data, "orderId") {
            return WaitOrderOutcome::OrderConfirmed {
                order_no: id.to_owned(),
            };
        }
        if !data["orderId"].is_null() && !data["orderId"].is_string() {
            return ambiguous();
        }
    }
    if let Some(message) = terminal_message(body) {
        return WaitOrderOutcome::TerminalFailure(message.to_owned());
    }
    if !success {
        return ambiguous();
    }
    let wait_time_sec = match data["waitTime"].as_i64() {
        Some(time) => time.max(0),
        None if data["waitTime"].is_null()
            && data["queryOrderWaitTimeStatus"].as_bool() == Some(true) =>
        {
            0
        }
        None => return ambiguous(),
    };
    let count = &data["waitCount"];
    if !count.is_null() && !count.is_i64() && !count.is_u64() {
        return ambiguous();
    }
    WaitOrderOutcome::Pending {
        wait_time_sec,
        wait_count: count.as_u64().and_then(|value| u32::try_from(value).ok()),
        message: text(data, "msg").map(|_| "铁路接口仍在处理出票请求".to_owned()),
    }
}

const BAD_COMPLETED: CoreError = CoreError::InvalidData("铁路历史订单响应格式无效");

fn parse_completed_order_lookup(body: &Value) -> Result<CompletedOrderLookup, CoreError> {
    require_success(body, "铁路拒绝查询历史订单")?;
    if body
        .get("httpstatus")
        .is_some_and(|value| value.as_u64() != Some(200))
        || has_error_messages(body)
    {
        return Err(BAD_COMPLETED);
    }
    let mut lookup = CompletedOrderLookup::default();
    let data = match &body["data"] {
        Value::Null => return Ok(lookup),
        Value::String(value) if value.trim().is_empty() => return Ok(lookup),
        Value::Object(data) => data,
        _ => return Err(BAD_COMPLETED),
    };
    if data
        .get("flag")
        .is_some_and(|flag| !flag.is_null() && flag.as_bool() != Some(true))
    {
        return Err(BAD_COMPLETED);
    }
    let orders = match data.get("OrderDTODataList") {
        None | Some(Value::Null) => return Ok(lookup),
        Some(Value::Array(orders)) => orders,
        _ => return Err(BAD_COMPLETED),
    };
    for order in orders {
        let number = text(order, "sequence_no").ok_or(BAD_COMPLETED)?;
        let Some(tickets) = order["tickets"]
            .as_array()
            .filter(|tickets| !tickets.is_empty())
        else {
            continue;
        };
        if let Some(label) = order_seat_label(tickets) {
            lookup.seat_labels.insert(number.to_owned(), label);
        }
        // A partially refunded order may still contain paid tickets.
        let mut statuses = tickets
            .iter()
            .map(|ticket| text(ticket, "ticket_status_name"));
        if statuses
            .clone()
            .all(|status| matches!(status, Some("已支付" | "已出票" | "已购票")))
        {
            lookup.paid.push(number.to_owned());
        } else if statuses.all(|status| matches!(status, Some("已取消" | "已退票" | "已改签")))
        {
            lookup.cancelled.push(number.to_owned());
        }
    }
    Ok(lookup)
}

fn parse_unpaid(body: &Value) -> Result<Vec<UnpaidOrder>, CoreError> {
    if body["status"].as_bool() != Some(true)
        || body
            .get("httpstatus")
            .is_some_and(|status| status.as_u64() != Some(200))
    {
        return Err(BAD_UNPAID);
    }
    let list = match &body["data"] {
        Value::Null => None,
        Value::String(value) if value.trim().is_empty() => None,
        Value::Object(data) => {
            if data
                .get("flag")
                .is_some_and(|flag| flag.as_bool() != Some(true))
            {
                return Err(BAD_UNPAID);
            }
            let primary = data.get("orderDBList");
            let alias = data.get("orderDBlist");
            if matches!((primary, alias), (Some(primary), Some(alias)) if primary != alias) {
                return Err(BAD_UNPAID);
            }
            primary.or(alias)
        }
        _ => return Err(BAD_UNPAID),
    };
    if let Some(list) = list.filter(|list| !list.is_null()) {
        let entries = list.as_array().ok_or(BAD_UNPAID)?;
        if !entries.is_empty() {
            return entries.iter().map(parse_unpaid_order).collect();
        }
    }
    if has_error_messages(body) {
        return Err(BAD_UNPAID);
    }
    Ok(Vec::new())
}

fn has_error_messages(body: &Value) -> bool {
    match &body["messages"] {
        Value::Null => false,
        Value::Array(entries) => !entries.is_empty(),
        Value::String(message) => !message.trim().is_empty(),
        _ => true,
    }
}

// Only a complete, uniform set of tickets may produce a single seat label.
// Mixed labels remain visible on external orders, including no-seat warnings.
fn order_seat_label(tickets: &[Value]) -> Option<String> {
    let mut labels = Vec::new();
    let mut missing = false;
    for ticket in tickets {
        let label = if ["seat_type_name", "seat_name", "seat_no"]
            .iter()
            .filter_map(|key| text(ticket, key))
            .any(|seat| seat.contains("无座") || seat.contains("无席"))
        {
            SeatType::NoSeat.display_name_zh()
        } else if let Some(name) = text(ticket, "seat_type_name") {
            name
        } else {
            missing = true;
            continue;
        };
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    if labels.is_empty() {
        return None;
    }
    if missing {
        return Some(if labels.contains(&SeatType::NoSeat.display_name_zh()) {
            "含无座".into()
        } else {
            String::new()
        });
    }
    Some(labels.join("、"))
}

fn parse_unpaid_order(raw: &Value) -> Result<UnpaidOrder, CoreError> {
    let order_no = text(raw, "sequence_no").ok_or(BAD_UNPAID)?;
    let tickets = raw["tickets"]
        .as_array()
        .filter(|tickets| !tickets.is_empty())
        .ok_or(BAD_UNPAID)?;
    let first = &tickets[0];
    let train = &first["stationTrainDTO"];
    let train_code = text(train, "station_train_code").ok_or(BAD_UNPAID)?;
    let from_code = text(train, "from_station_telecode");
    let to_code = text(train, "to_station_telecode");
    let from = text(train, "from_station_name")
        .or(from_code)
        .ok_or(BAD_UNPAID)?;
    let to = text(train, "to_station_name")
        .or(to_code)
        .ok_or(BAD_UNPAID)?;
    let date = parsed_boarding_date(&first["train_date"]).ok_or(BAD_UNPAID)?;
    let mut names = Vec::with_capacity(tickets.len());
    for ticket in tickets {
        let train = &ticket["stationTrainDTO"];
        if text(train, "station_train_code") != Some(train_code)
            || text(train, "from_station_telecode") != from_code
            || text(train, "to_station_telecode") != to_code
            || text(train, "from_station_name").or(from_code) != Some(from)
            || text(train, "to_station_name").or(to_code) != Some(to)
            || parsed_boarding_date(&ticket["train_date"]).as_deref() != Some(&date)
        {
            return Err(BAD_UNPAID);
        }
        names.push(
            text(&ticket["passengerDTO"], "passenger_name")
                .ok_or(BAD_UNPAID)?
                .to_owned(),
        );
    }
    let price = unpaid_price_fen(raw, tickets).map(|fen| format!("{}.{:02}", fen / 100, fen % 100));
    Ok(UnpaidOrder {
        order_no: order_no.to_owned(),
        train_code: train_code.to_owned(),
        train_date: date,
        from_station_name: from.to_owned(),
        to_station_name: to.to_owned(),
        from_station_code: from_code.map(str::to_owned),
        to_station_code: to_code.map(str::to_owned),
        seat_type_name: order_seat_label(tickets).unwrap_or_default(),
        passenger_names: names,
        total_price: price,
        status_text: text(first, "ticket_status_name")
            .unwrap_or("未支付")
            .to_owned(),
    })
}

fn unpaid_price_fen(order: &Value, tickets: &[Value]) -> Option<u64> {
    fn positive_fen(value: f64) -> Option<u64> {
        (value >= 1.0 && value < u64::MAX as f64).then_some(value as u64)
    }

    fn yuan_page(value: &Value) -> Option<u64> {
        let yuan = value
            .as_f64()
            .or_else(|| value.as_str()?.trim().parse().ok())?;
        positive_fen((yuan * 100.0).round())
    }

    fn whole_fen(value: &Value) -> Option<u64> {
        value
            .as_u64()
            .or_else(|| {
                let digits = value.as_str()?.trim();
                if digits.bytes().all(|byte| byte.is_ascii_digit()) {
                    digits.parse().ok()
                } else {
                    None
                }
            })
            .or_else(|| {
                let fen = value.as_f64()?;
                if fen.fract() == 0.0 {
                    positive_fen(fen)
                } else {
                    None
                }
            })
            .filter(|fen| *fen > 0)
    }

    yuan_page(&order["ticket_total_price_page"])
        .or_else(|| {
            let total = &order["ticket_price_all"];
            if total.as_str().is_some_and(|price| price.contains('.')) {
                yuan_page(total)
            } else {
                whole_fen(total)
            }
        })
        .or_else(|| {
            tickets.iter().try_fold(0u64, |total, ticket| {
                let fen = yuan_page(&ticket["str_ticket_price_page"])
                    .or_else(|| whole_fen(&ticket["ticket_price"]))?;
                total.checked_add(fen)
            })
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn passenger_summary_keeps_only_the_visible_masked_tail() {
        for (id, mobile, expected_id, expected_mobile) in [
            ("4501**********219", "134****2344", "****219", "****2344"),
            ("4501***********19", "***********", "****19", "****"),
            ("3301***********1X", "", "****1X", ""),
            ("******************", "", "****", ""),
            ("", "", "****", ""),
        ] {
            let summary = passenger_summary(&json!({
                "passenger_name": "乘车人",
                "passenger_id_no": id,
                "passenger_id_type_code": "1",
                "mobile_no": mobile,
            }))
            .unwrap();
            assert_eq!(summary.id_no_masked, expected_id);
            assert_eq!(summary.mobile_masked, expected_mobile);
        }
        assert_eq!(masked(""), "****");
    }

    #[test]
    fn completed_orders_distinguish_paid_and_fully_cancelled_orders() {
        let response = json!({"status":true,"httpstatus":200,"data":{"OrderDTODataList":[
            {"sequence_no":"E-PAID","tickets":[{"ticket_status_name":"已支付"},{"ticket_status_name":"已出票"}]},
            {"sequence_no":"E-CANCELLED","tickets":[{"ticket_status_name":"已取消"}]},
            {"sequence_no":"E-CHANGED","tickets":[{"ticket_status_name":"已改签"},{"ticket_status_name":"已退票"}]},
            {"sequence_no":"E-MIXED","tickets":[{"ticket_status_name":"已支付"},{"ticket_status_name":"已退票"}]},
            {"sequence_no":"E-UNKNOWN","tickets":[{}]}
        ]}});
        let lookup = parse_completed_order_lookup(&response).unwrap();
        assert_eq!(lookup.paid, ["E-PAID"]);
        assert_eq!(lookup.cancelled, ["E-CANCELLED", "E-CHANGED"]);
    }

    #[test]
    fn completed_order_lookup_accepts_empty_results_only_on_success() {
        for body in [
            json!({"status": true, "httpstatus": 200, "messages": []}),
            json!({"status": true, "data": null}),
            json!({"status": true, "data": ""}),
            json!({"status": true, "data": {"OrderDTODataList": null}}),
            json!({"status": true, "data": {"flag": true}}),
        ] {
            assert_eq!(
                parse_completed_order_lookup(&body).unwrap(),
                CompletedOrderLookup::default()
            );
        }
        for body in [
            json!({"status": false}),
            json!({"status": "true"}),
            json!({"status": true, "httpstatus": 401}),
            json!({"status": true, "data": null, "messages": ["请先登录"]}),
            json!({"status": true, "data": {"flag": false}}),
            json!({"status": true, "data": {"OrderDTODataList": {}}}),
            json!({"status": true, "data": "unexpected"}),
        ] {
            assert!(parse_completed_order_lookup(&body).is_err());
        }
    }

    #[test]
    fn order_wait_accepts_negative_and_null_queue_sentinels() {
        for data in [
            json!({"waitTime": -1, "waitCount": -1, "orderId": null}),
            json!({"waitTime": -100, "orderId": null}),
            json!({"waitTime": null, "queryOrderWaitTimeStatus": true, "waitCount": null}),
        ] {
            assert_eq!(
                parse_wait(&json!({"status": true, "data": data})),
                WaitOrderOutcome::Pending {
                    wait_time_sec: 0,
                    wait_count: None,
                    message: None
                }
            );
        }
        assert_eq!(
            parse_wait(&json!({"status": true, "data":{"waitTime": -2, "msg": "余票不足"}})),
            WaitOrderOutcome::TerminalFailure("余票不足".into())
        );
        for data in [
            json!({"waitTime": -1, "waitCount": true}),
            json!({"waitTime": -1, "waitCount": {}}),
            json!({"waitTime": "-100"}),
            json!({"waitTime": null, "queryOrderWaitTimeStatus": false}),
            json!({"waitTime": -1, "orderId": 123}),
        ] {
            assert!(matches!(
                parse_wait(&json!({"status": true, "data": data})),
                WaitOrderOutcome::Ambiguous(_)
            ));
        }
    }

    #[test]
    fn unpaid_price_supports_wire_units_and_requires_a_complete_ticket_sum() {
        let order_with_prices = |page, total, prices: [(Value, Value); 2]| {
            let tickets: Vec<_> = prices.into_iter().map(|(page, fen)| json!({
                "train_date": "2026-12-02",
                "stationTrainDTO": {"station_train_code":"D8258", "from_station_name":"南宁", "to_station_name":"南宁东"},
                "passengerDTO": {"passenger_name":"示例乘车人"},
                "str_ticket_price_page": page,
                "ticket_price": fen,
            })).collect();
            let mut order = json!({"sequence_no":"E-FIXTURE", "ticket_total_price_page":page, "tickets":tickets});
            if total != Value::Null {
                order["ticket_price_all"] = total;
            }
            parse_unpaid_order(&order).unwrap().total_price
        };
        let no_ticket_prices = [(Value::Null, Value::Null), (Value::Null, Value::Null)];
        for (page, total) in [
            (Value::Null, json!(700)),
            (Value::Null, json!(700.0)),
            (Value::Null, json!("700")),
            (Value::Null, json!("7.0")),
            (json!("7.0"), json!(900)),
            (json!(7.0), Value::Null),
        ] {
            assert_eq!(
                order_with_prices(page, total, no_ticket_prices.clone()).as_deref(),
                Some("7.00")
            );
        }
        for prices in [
            [(json!("7.0"), Value::Null), (json!("7.0"), Value::Null)],
            [(Value::Null, json!(700.0)), (Value::Null, json!("700"))],
        ] {
            assert_eq!(
                order_with_prices(Value::Null, Value::Null, prices).as_deref(),
                Some("14.00")
            );
        }
        for total in [
            json!(0),
            json!(-700),
            json!(7.5),
            json!("NaN"),
            json!("inf"),
        ] {
            assert_eq!(
                order_with_prices(
                    json!("0"),
                    total,
                    [(json!("7.0"), Value::Null), (Value::Null, Value::Null)]
                ),
                None
            );
        }
    }

    #[test]
    fn unpaid_empty_response_requires_success_and_no_error_message() {
        for response in [
            json!({"status": false, "httpstatus": 200}),
            json!({"status": "true", "data": {}}),
            json!({"status": true, "httpstatus": 401, "data": {}}),
            json!({"status": true, "data": {"flag": false}}),
            json!({"status": true, "data": {"flag": "false"}}),
            json!({"status": true, "data": null, "messages": ["请先登录"]}),
            json!({"status": true, "data": {"orderDBList":null}, "messages": ["请先登录"]}),
            json!({"status": true, "data": "unexpected"}),
            json!({"status": true, "data": {"orderDBList": null, "orderDBlist": []}}),
            json!({"status": true, "data": {"orderDBList": [{"sequence_no": "E-FIXTURE"}]}}),
        ] {
            assert!(parse_unpaid(&response).is_err());
        }
        for response in [
            json!({"status": true, "httpstatus": 200, "messages": [], "validateMessages": {}}),
            json!({"status": true, "httpstatus": 200, "data": null}),
            json!({"status": true, "data": "  "}),
            json!({"status": true, "data": {}}),
            json!({"status": true, "data": {"orderDBList": null}}),
            json!({"status": true, "data": {"orderDBlist": null}}),
            json!({"status": true, "data": {"orderDBList": []}}),
            json!({"status": true, "data": {"orderDBlist": []}}),
        ] {
            assert!(parse_unpaid(&response).unwrap().is_empty());
        }
    }

    #[test]
    fn init_context_uses_boarding_date_and_rejects_wrong_train_or_segment() {
        let train = crate::sample_tickets("2026-12-02").remove(1);
        let html = "<script>var globalRepeatSubmitToken='fixture';
            var ticketInfoForPassengerForm={
                key_check_isChange:'fixture',leftTicketStr:'fixture',train_location:'P2',
                queryLeftTicketRequestDTO:{
                    train_no:'55000D00020A',station_train_code:'D2',
                    from_station_telecode:'NJH',to_station_telecode:'BJP'},
                orderRequestDTO:{train_date:'2026-12-02'},extra:undefined};
            var is_jy='Y'+other;</script>";
        let context = parse_init(html, &train).unwrap();
        assert!(!context.quiet_available);
        assert_ne!(train.query_date, train.train_start_date);
        for (expected, mismatch) in [
            ("55000D00020A", "wrong"),
            ("from_station_telecode:'NJH'", "from_station_telecode:'SHH'"),
            ("2026-12-02", "2026-12-01"),
        ] {
            assert!(parse_init(&html.replace(expected, mismatch), &train).is_err());
        }
    }
}
