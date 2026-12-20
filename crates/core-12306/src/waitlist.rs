use std::collections::{HashMap, HashSet};

use core_model::{
    CoreError, MAX_WAITLIST_COMBINATIONS, MAX_WAITLIST_DATES, Passenger, SeatType, TrainTicket,
    UnpaidWaitlistOrder, WaitlistConfig, WaitlistOrderRoute, WaitlistState,
};
use serde_json::Value;

use crate::{
    Client12306,
    booking::{cached_passenger, parsed_boarding_date, passenger_summary, text},
    parser::{require_success_envelope, train_date},
    protocol_map::{from_official_code, to_submit_code},
};

const PAGE: &str = "/otn/leftTicket/init";
const FACE: &str = "/otn/afterNate/chechFace";
const SUCCESS_RATE: &str = "/otn/afterNate/getSuccessRate";
const SUBMIT: &str = "/otn/afterNate/submitOrderRequest";
const INIT: &str = "/otn/afterNate/passengerInitApi";
const CONFIRM: &str = "/otn/afterNate/confirmHB";
const QUEUE: &str = "/otn/afterNate/queryQueue";
const UNPAID: &str = "/otn/afterNate/queryUnpaidOrder";
const BAD_REPLY: CoreError = CoreError::InvalidData("铁路候补接口响应格式无效");

pub struct WaitlistFaceCheck {
    pub logged_in: bool,
    pub face_verified: bool,
}

pub struct WaitlistSuccessRate {
    pub level: Option<u32>,
    pub info: Option<String>,
    pub seat: Option<SeatType>,
}

impl WaitlistSuccessRate {
    pub fn label(&self) -> Option<&str> {
        self.info.as_deref().or(match self.level {
            Some(0 | 1) => Some("低"),
            Some(2) => Some("中"),
            Some(3) => Some("高"),
            _ => None,
        })
    }
}

pub struct WaitlistInitInfo {
    pub estimated_prepay_yuan: Option<f64>,
    pub passengers: Vec<Passenger>,
    pub max_passengers: Option<u32>,
}

pub struct WaitlistConfirmParams {
    passenger_info: String,
    train: String,
    deadline_minutes: u32,
    accept_standing: bool,
    accept_new_train: bool,
}

pub enum WaitlistConfirmOutcome {
    Accepted,
    ExplicitlyRejected(String),
    Ambiguous(String),
}

pub enum WaitlistQueueOutcome {
    Submitted { reserve_no: String },
    Pending { wait_time_sec: u32, message: String },
    TerminalFailure(String),
    Ambiguous(String),
}

pub struct WaitlistSecrets {
    pub secret_list: String,
    pub success_info: String,
    train_selection: String,
}

pub fn waitlist_candidate_key(
    train: &TrainTicket,
    seat: SeatType,
) -> (&str, &str, &str, &str, &str, &'static str) {
    (
        &train.train_start_date,
        &train.query_date,
        &train.train_no,
        &train.from_station_code,
        &train.to_station_code,
        to_submit_code(seat, &train.train_code),
    )
}

pub fn waitlist_secrets(
    candidates: &[(&TrainTicket, SeatType)],
) -> Result<WaitlistSecrets, CoreError> {
    let mut seen = HashSet::new();
    let mut dates = HashSet::new();
    let mut fragments = Vec::new();
    let mut train_selection = String::new();
    for &(train, seat) in candidates {
        if dates.len() == MAX_WAITLIST_DATES && !dates.contains(train.query_date.as_str()) {
            continue;
        }
        if !seen.insert(waitlist_candidate_key(train, seat)) {
            continue;
        }
        if train.secret_str.is_empty()
            || train.secret_str.contains(['#', '|'])
            || train.train_no.is_empty()
            || train.train_no.contains([',', '#'])
        {
            return Err(CoreError::InvalidData("候补车次信息格式无效"));
        }
        dates.insert(train.query_date.as_str());
        let code = to_submit_code(seat, &train.train_code);
        fragments.push(format!("{}#{code}", train.secret_str));
        train_selection.push_str(&format!("{},{code}#", train.train_no));
        if fragments.len() == MAX_WAITLIST_COMBINATIONS {
            break;
        }
    }
    if fragments.is_empty() {
        return Err(CoreError::InvalidInput("候补至少需要一个车次与席别组合"));
    }
    let success_info = fragments.join("|");
    let secret_list = format!("{success_info}|");
    Ok(WaitlistSecrets {
        secret_list,
        success_info,
        train_selection,
    })
}

impl Client12306 {
    async fn waitlist_json(
        &self,
        endpoint: &str,
        form: &[(&str, &str)],
    ) -> Result<Value, CoreError> {
        self.booking_json(self.booking_post(endpoint, PAGE).form(form), "铁路候补请求")
            .await
    }

    pub async fn check_waitlist_face(
        &self,
        candidates: &[(&TrainTicket, SeatType)],
    ) -> Result<WaitlistFaceCheck, CoreError> {
        let secrets = waitlist_secrets(candidates)?;
        let body = self
            .waitlist_json(
                FACE,
                &[("secretList", &secrets.secret_list), ("_json_att", "")],
            )
            .await?;
        let data = success_data(&body)?;
        Ok(WaitlistFaceCheck {
            logged_in: data["login_flag"].as_bool().ok_or(BAD_REPLY)?,
            face_verified: data["face_flag"].as_bool().ok_or(BAD_REPLY)?,
        })
    }

    pub async fn get_waitlist_success_rate(
        &self,
        candidates: &[(&TrainTicket, SeatType)],
    ) -> Result<Vec<WaitlistSuccessRate>, CoreError> {
        let secrets = waitlist_secrets(candidates)?;
        let body = self
            .waitlist_json(
                SUCCESS_RATE,
                &[("successSecret", &secrets.success_info), ("_json_att", "")],
            )
            .await?;
        let data = success_data(&body)?;
        let rates = data["flag"].as_array().ok_or(BAD_REPLY)?;
        rates
            .iter()
            .map(|value| {
                let level = number_u32(&value["level"]).or_else(|| number_u32(&value["flag"]));
                let info = text(value, "info")
                    .and_then(valid_rate_label)
                    .map(str::to_owned);
                if level.is_none() && info.is_none() {
                    return Err(BAD_REPLY);
                }
                let seat = text(value, "seatType").and_then(|code| {
                    let mut code = code.chars();
                    let first = code.next()?;
                    if code.next().is_some() {
                        None
                    } else {
                        from_official_code(first)
                    }
                });
                Ok(WaitlistSuccessRate { level, info, seat })
            })
            .collect()
    }

    pub async fn submit_waitlist_order_request(
        &self,
        candidates: &[(&TrainTicket, SeatType)],
    ) -> Result<(), CoreError> {
        let secrets = waitlist_secrets(candidates)?;
        let body = self
            .waitlist_json(
                SUBMIT,
                &[("secretList", &secrets.secret_list), ("_json_att", "")],
            )
            .await?;
        match success_data(&body)?["flag"].as_bool() {
            Some(true) => Ok(()),
            Some(false) => Err(CoreError::Rejected("铁路接口拒绝候补准备")),
            None => Err(BAD_REPLY),
        }
    }

    pub async fn init_waitlist_passenger_api(&self) -> Result<WaitlistInitInfo, CoreError> {
        let body = self.waitlist_json(INIT, &[("_json_att", "")]).await?;
        let data = success_data(&body)?;
        if data
            .get("flag")
            .is_some_and(|flag| flag.as_bool() != Some(true))
        {
            return Err(BAD_REPLY);
        }
        let estimated_prepay_yuan = yuan(data)?;
        let passengers = if let Some(passengers) = data.get("normal_passengers") {
            passengers
                .as_array()
                .ok_or(BAD_REPLY)?
                .iter()
                .map(passenger_summary)
                .collect::<Result<_, _>>()?
        } else {
            Vec::new()
        };
        let max_passengers = optional_u32(data, "maxPassengers")?;
        Ok(WaitlistInitInfo {
            estimated_prepay_yuan,
            passengers,
            max_passengers,
        })
    }

    pub async fn prepare_waitlist_confirmation(
        &self,
        candidates: &[(&TrainTicket, SeatType)],
        passengers: &[Passenger],
        settings: &WaitlistConfig,
        accept_standing: bool,
    ) -> Result<WaitlistConfirmParams, CoreError> {
        if !(1..=5).contains(&passengers.len()) {
            return Err(CoreError::InvalidInput("候补乘车人数必须为一到五位"));
        }
        if !settings.has_valid_deadline() {
            return Err(CoreError::InvalidInput(
                "候补截止时间须为开车前 20 至 1440 分钟",
            ));
        }
        let secrets = waitlist_secrets(candidates)?;
        let cache = self.passenger_cache.read().expect("乘车人缓存锁");
        let today = train_date(&self.today_cst())?;
        let mut passenger_info = String::new();
        for selected in passengers {
            let raw = cached_passenger(&cache, selected).ok_or(BAD_REPLY)?;
            let category = match selected.ticket_type_code.as_str() {
                "Adult" => "1",
                "Student" => "3",
                _ => return Err(BAD_REPLY),
            };
            let name = text(raw, "passenger_name").ok_or(BAD_REPLY)?;
            let id_type = text(raw, "passenger_id_type_code").ok_or(BAD_REPLY)?;
            let identity = text(raw, "passenger_id_no").ok_or(BAD_REPLY)?;
            let envelope = text(raw, "allEncStr")
                .or_else(|| text(raw, "allEncstr"))
                .ok_or(BAD_REPLY)?;
            let senior = text(raw, "born_date")
                .and_then(|date| train_date(date.split_ascii_whitespace().next()?).ok())
                .is_some_and(|birthday| {
                    let years = today.year() - birthday.year();
                    years > 60
                        || (years == 60
                            && (u8::from(today.month()), today.day())
                                >= (u8::from(birthday.month()), birthday.day()))
                });
            let senior = if senior { "1" } else { "0" };
            for field in [name, id_type, identity, envelope] {
                if field.contains(['#', ';']) {
                    return Err(BAD_REPLY);
                }
            }
            passenger_info.push_str(&format!(
                "{category}#{name}#{id_type}#{identity}#{envelope}#{senior};"
            ));
        }
        Ok(WaitlistConfirmParams {
            passenger_info,
            train: secrets.train_selection,
            deadline_minutes: settings.deadline_minutes_before_departure,
            accept_standing,
            accept_new_train: settings.accept_new_train,
        })
    }

    pub async fn confirm_waitlist(
        &self,
        request: &WaitlistConfirmParams,
    ) -> Result<WaitlistConfirmOutcome, CoreError> {
        let yes_no = |value| if value { "Y" } else { "N" };
        let duration = request.deadline_minutes.to_string();
        let response = self
            .waitlist_json(
                CONFIRM,
                &[
                    ("passengerInfo", &request.passenger_info),
                    ("jzParam", ""),
                    ("hbTrain", &request.train),
                    ("lkParam", ""),
                    ("sessionId", ""),
                    ("sig", ""),
                    ("scene", "nc_login"),
                    ("encryptedData", ""),
                    ("if_receive_wseat", yes_no(request.accept_standing)),
                    ("if_receive_new_train", yes_no(request.accept_new_train)),
                    ("realize_limit_time_diff", &duration),
                ],
            )
            .await;
        let ambiguous = || WaitlistConfirmOutcome::Ambiguous("候补提交响应无法确认结果".into());
        let Ok(body) = response else {
            return Ok(ambiguous());
        };
        match require_success_envelope(&body, BAD_REPLY, "铁路接口明确拒绝候补提交") {
            Ok(data) => match data["flag"].as_bool() {
                Some(true) => Ok(WaitlistConfirmOutcome::Accepted),
                Some(false) => Ok(WaitlistConfirmOutcome::ExplicitlyRejected(
                    "铁路接口明确拒绝候补提交".into(),
                )),
                None => Ok(ambiguous()),
            },
            Err(CoreError::Rejected(reason)) => Ok(WaitlistConfirmOutcome::ExplicitlyRejected(
                reason.to_owned(),
            )),
            Err(_) => Ok(ambiguous()),
        }
    }

    pub async fn query_waitlist_queue(&self) -> Result<WaitlistQueueOutcome, CoreError> {
        let ambiguous = || WaitlistQueueOutcome::Ambiguous("候补排队结果无法确认".into());
        let body = match self.waitlist_json(QUEUE, &[("_json_att", "")]).await {
            Ok(body) => body,
            Err(error) if retryable_waitlist_error(&error) => {
                return Ok(WaitlistQueueOutcome::Pending {
                    wait_time_sec: 0,
                    message: "候补排队请求暂时失败，将按退避重试".into(),
                });
            }
            Err(_) => return Ok(ambiguous()),
        };
        let data = match success_data(&body) {
            Ok(data) => data,
            Err(error) if retryable_waitlist_error(&error) => {
                return Ok(WaitlistQueueOutcome::Pending {
                    wait_time_sec: 0,
                    message: "候补排队响应暂时无效，将按退避重试".into(),
                });
            }
            Err(_) => return Ok(ambiguous()),
        };
        if data["flag"].as_bool() != Some(true) {
            return Ok(ambiguous());
        }
        Ok(match data["status"].as_i64() {
            Some(1) => match reserve_number(data) {
                Some(reserve_no) => WaitlistQueueOutcome::Submitted {
                    reserve_no: reserve_no.to_owned(),
                },
                None => ambiguous(),
            },
            Some(-1) => WaitlistQueueOutcome::TerminalFailure("铁路接口确认候补排队失败".into()),
            Some(0) | None
                if data.get("status").is_none() || data["status"].as_i64() == Some(0) =>
            {
                match number_u32(&data["waitTime"]) {
                    Some(wait_time_sec) => WaitlistQueueOutcome::Pending {
                        wait_time_sec,
                        message: "候补仍在排队".into(),
                    },
                    None => ambiguous(),
                }
            }
            _ => ambiguous(),
        })
    }

    pub async fn query_unpaid_waitlist_orders(
        &self,
    ) -> Result<Vec<UnpaidWaitlistOrder>, CoreError> {
        let body = self.waitlist_json(UNPAID, &[("_json_att", "")]).await?;
        let data = require_success_envelope(&body, BAD_REPLY, "铁路接口拒绝候补订单查询")?;
        if data
            .get("flag")
            .is_some_and(|flag| flag.as_bool() != Some(true))
        {
            return Err(BAD_REPLY);
        }
        let rows = data
            .as_array()
            .or_else(|| data.get("orderList").and_then(Value::as_array))
            .ok_or(BAD_REPLY)?;
        group_unpaid(rows)
    }
}

fn valid_rate_label(info: &str) -> Option<&str> {
    // Keep human-readable estimates without retaining arbitrary wire response data.
    (info.chars().count() <= 24
        && info.chars().all(|ch| matches!(ch, '\u{4e00}'..='\u{9fff}' | '0'..='9' | ' ' | '%' | '％' | '.' | '～' | '-'))
        && !info.as_bytes().windows(4).any(|digits| digits.iter().all(u8::is_ascii_digit)))
        .then_some(info)
}

fn success_data(reply: &Value) -> Result<&Value, CoreError> {
    require_success_envelope(reply, BAD_REPLY, "铁路接口拒绝候补请求")
}

fn retryable_waitlist_error(error: &CoreError) -> bool {
    matches!(
        error,
        CoreError::Network(_)
            | CoreError::InvalidData(_)
            | CoreError::Http {
                status: 500..=599,
                ..
            }
    )
}

fn number_u32(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .or_else(|| value.as_str()?.parse().ok())
}

fn optional_u32(value: &Value, key: &str) -> Result<Option<u32>, CoreError> {
    value
        .get(key)
        .filter(|entry| !entry.is_null())
        .map(|entry| number_u32(entry).ok_or(BAD_REPLY))
        .transpose()
}

fn yuan(value: &Value) -> Result<Option<f64>, CoreError> {
    let field = value
        .get("estimatedPrepayYuan")
        .or_else(|| value.get("prepayYuan"))
        .or_else(|| value.get("estimated_prepay_yuan"));
    field
        .filter(|value| !value.is_null())
        .map(|value| {
            value
                .as_f64()
                .or_else(|| value.as_str()?.parse().ok())
                .filter(|value| value.is_finite() && *value >= 0.0)
                .ok_or(BAD_REPLY)
        })
        .transpose()
}

fn reserve_number(value: &Value) -> Option<&str> {
    text(value, "reserve_no").or_else(|| text(value, "reserveNo"))
}

fn group_unpaid(rows: &[Value]) -> Result<Vec<UnpaidWaitlistOrder>, CoreError> {
    let mut indexes = HashMap::new();
    let mut orders: Vec<UnpaidWaitlistOrder> = Vec::new();
    for row in rows {
        let order = read_unpaid(row)?;
        if let Some(&index) = indexes.get(&order.reserve_no) {
            let existing: &mut UnpaidWaitlistOrder = &mut orders[index];
            if existing.passenger_names != order.passenger_names || existing.state != order.state {
                return Err(BAD_REPLY);
            }
            for route in order.routes {
                if !existing.routes.contains(&route) {
                    existing.routes.push(route);
                }
            }
        } else {
            indexes.insert(order.reserve_no.clone(), orders.len());
            orders.push(order);
        }
    }
    Ok(orders)
}

fn read_waitlist_route(value: &Value) -> Result<WaitlistOrderRoute, CoreError> {
    let station = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| text(value, key))
            .map(str::to_owned)
    };
    Ok(WaitlistOrderRoute {
        train_code: text(value, "trainCode").ok_or(BAD_REPLY)?.to_owned(),
        train_date: parsed_boarding_date(&value["trainDate"]).ok_or(BAD_REPLY)?,
        from_station: station(&[
            "fromStationTelecode",
            "from_station_telecode",
            "fromStationName",
            "from_station_name",
        ]),
        to_station: station(&[
            "toStationTelecode",
            "to_station_telecode",
            "toStationName",
            "to_station_name",
        ]),
    })
}

fn read_unpaid(value: &Value) -> Result<UnpaidWaitlistOrder, CoreError> {
    let passengers = value["passengerNames"]
        .as_array()
        .filter(|values| !values.is_empty())
        .ok_or(BAD_REPLY)?;
    let mut passenger_names: Vec<String> = passengers
        .iter()
        .map(|name| {
            name.as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(ToOwned::to_owned)
                .ok_or(BAD_REPLY)
        })
        .collect::<Result<_, _>>()?;
    passenger_names.sort_unstable();
    let state = match text(value, "orderState") {
        None | Some("PENDING_PREPAY") => WaitlistState::SubmittedPendingPrepay,
        Some("ACTIVE") => WaitlistState::Active,
        Some("FULFILLED") => WaitlistState::Fulfilled,
        Some("CANCELLED") => WaitlistState::Cancelled,
        Some("FAILED") => WaitlistState::Failed,
        _ => return Err(BAD_REPLY),
    };
    let routes = match value.get("choices").or_else(|| value.get("trainList")) {
        Some(list) => list
            .as_array()
            .filter(|routes| !routes.is_empty())
            .ok_or(BAD_REPLY)?
            .iter()
            .map(read_waitlist_route)
            .collect::<Result<Vec<_>, _>>()?,
        None => vec![read_waitlist_route(value)?],
    };
    Ok(UnpaidWaitlistOrder {
        reserve_no: reserve_number(value).ok_or(BAD_REPLY)?.to_owned(),
        train_code: routes[0].train_code.clone(),
        train_date: routes[0].train_date.clone(),
        routes,
        passenger_names,
        prepay_yuan: yuan(value)?,
        state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpaid_reservation_groups_nested_and_flat_choices() {
        use serde_json::json;
        let rows = [
            json!({"reserve_no":"W-1","orderState":"ACTIVE","passengerNames":["乙","甲"],"choices":[
                {"trainCode":"G1","trainDate":"2026-12-02","fromStationTelecode":"VNP","toStationTelecode":"AOH"},
                {"trainCode":"G2","trainDate":"2026-12-03","fromStationTelecode":"VNP","toStationTelecode":"AOH"}
            ]}),
            json!({"reserveNo":"W-1","orderState":"ACTIVE","passengerNames":["甲","乙"],
                "trainCode":"G2","trainDate":"2026-12-03","fromStationTelecode":"VNP","toStationTelecode":"AOH"}),
        ];
        let orders = group_unpaid(&rows).unwrap();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].routes.len(), 2);
        assert_eq!(orders[0].routes[0].from_station.as_deref(), Some("VNP"));
        let mut conflicting = rows;
        conflicting[1]["passengerNames"] = json!(["丙"]);
        assert!(group_unpaid(&conflicting).is_err());
    }

    #[test]
    fn repeated_train_number_on_different_boarding_dates_is_preserved() {
        let mut a = crate::sample_tickets("2026-12-02").remove(0);
        a.secret_str = "day-one".into();
        let mut b = a.clone();
        b.query_date = "2026-12-03".into();
        b.train_start_date = b.query_date.clone();
        b.secret_str = "day-two".into();
        let secrets = waitlist_secrets(&[
            (&a, SeatType::SecondClass),
            (&b, SeatType::SecondClass),
            (&a, SeatType::SecondClass),
        ])
        .unwrap();
        assert_eq!(secrets.secret_list, "day-one#O|day-two#O|");
    }

    #[test]
    fn waitlist_secrets_preserve_wire_separators_deduplicate_and_cap_combinations() {
        let mut trains = (0..61)
            .map(|id| {
                let mut train = crate::sample_tickets("2026-12-02").remove(0);
                train.train_no = format!("G{id}");
                train.secret_str = format!("fixture{id}");
                train
            })
            .collect::<Vec<_>>();
        let mut candidates = vec![
            (&trains[0], SeatType::SecondClass),
            (&trains[0], SeatType::SecondClass),
            (&trains[0], SeatType::FirstClass),
            (&trains[1], SeatType::SecondClass),
        ];
        let payload = waitlist_secrets(&candidates).unwrap();
        assert_eq!(payload.secret_list, "fixture0#O|fixture0#M|fixture1#O|");
        assert_eq!(payload.success_info, "fixture0#O|fixture0#M|fixture1#O");
        assert_eq!(payload.train_selection, "G0,O#G0,M#G1,O#");
        candidates.extend(
            trains
                .iter()
                .skip(2)
                .map(|train| (train, SeatType::SecondClass)),
        );
        let capped = waitlist_secrets(&candidates).unwrap();
        assert_eq!(capped.secret_list.matches('|').count(), 60);
        assert!(capped.secret_list.ends_with("fixture58#O|"));
        assert!(waitlist_secrets(&[]).is_err());

        for (index, date) in ["2026-12-02", "2026-12-03", "2026-12-04", "2026-12-05"]
            .into_iter()
            .enumerate()
        {
            trains[index].query_date = date.into();
        }
        let candidates = trains[..4]
            .iter()
            .map(|train| (train, SeatType::SecondClass))
            .collect::<Vec<_>>();
        let capped = waitlist_secrets(&candidates).unwrap();
        assert_eq!(capped.secret_list, "fixture0#O|fixture1#O|fixture2#O|");
    }

    #[test]
    fn waitlist_responses_require_boolean_success_http_200_and_empty_messages() {
        use serde_json::json;
        assert!(
            success_data(&json!({
                "status": true,
                "httpstatus": 200,
                "messages": [],
                "data": {}
            }))
            .is_ok()
        );
        for body in [
            json!({"data":{}}),
            json!({"status":"true","data":{}}),
            json!({"status":true,"httpstatus":500,"data":{}}),
            json!({"status":true,"messages":["请先登录"],"data":{}}),
        ] {
            assert!(success_data(&body).is_err());
        }
    }
}
