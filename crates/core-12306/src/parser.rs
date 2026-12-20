use std::collections::HashMap;

use core_model::{CoreError, Station, TrainStop, TrainTicket};
use serde_json::Value;
use time::{
    Date, OffsetDateTime, Time, UtcOffset, Weekday,
    macros::{format_description, offset},
};

use crate::protocol_map::parse_train_row_on;

pub(crate) const CST: UtcOffset = offset!(+8);

fn js_string_assignment<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    text.match_indices(name).find_map(|(index, _)| {
        if text[..index]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))
        {
            return None;
        }

        let value = text[index + name.len()..]
            .trim_start()
            .strip_prefix('=')?
            .trim_start();
        let quote = value.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
        value[1..].split_once(quote).map(|(value, _)| value)
    })
}

pub fn extract_c_left_ticket_url(html: &str) -> Option<String> {
    let path = js_string_assignment(html, "CLeftTicketUrl")?.trim();
    let path = path.trim_start_matches('/');
    let path = path.strip_prefix("otn/").unwrap_or(path);
    let suffix = path.strip_prefix("leftTicket/query")?;

    suffix
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        .then(|| format!("/otn/{path}"))
}

pub fn parse_station_name_js(js: &str) -> Result<Vec<Station>, CoreError> {
    let value = js_string_assignment(js, "station_names").ok_or(CoreError::InvalidData(
        "Station dictionary assignment was not found",
    ))?;
    let stations: Vec<_> = value
        .split('@')
        .filter_map(|entry| {
            let mut fields = entry.split('|').map(str::trim);
            let [_, name, telecode, phonetic_full, phonetic_initials, code] =
                std::array::from_fn(|_| fields.next());
            let (name, telecode, phonetic_full, phonetic_initials, code) =
                (name?, telecode?, phonetic_full?, phonetic_initials?, code?);
            (!name.is_empty() && valid_telecode(telecode) && !code.is_empty()).then(|| Station {
                name: name.to_owned(),
                telecode: telecode.to_owned(),
                phonetic_full: phonetic_full.to_owned(),
                phonetic_initials: phonetic_initials.to_owned(),
                code: code.to_owned(),
            })
        })
        .collect();
    if stations.is_empty() {
        return Err(CoreError::InvalidData(
            "Station dictionary contained no valid entries",
        ));
    }
    Ok(stations)
}

pub fn search_stations(stations: &[Station], query: &str, limit: usize) -> Vec<Station> {
    let query = query.trim().to_ascii_lowercase();
    let mut ranked: Vec<_> = stations
        .iter()
        .filter_map(|station| {
            let phonetic_full = station.phonetic_full.to_ascii_lowercase();
            let short = station.phonetic_initials.to_ascii_lowercase();
            let telecode = station.telecode.to_ascii_lowercase();
            let rank = if station.name == query || telecode == query {
                0
            } else if station.name.starts_with(&query)
                || phonetic_full.starts_with(&query)
                || short.starts_with(&query)
            {
                1
            } else if [station.name.as_str(), &phonetic_full, &short, &telecode]
                .iter()
                .any(|value| value.contains(&query))
            {
                2
            } else {
                return None;
            };
            Some((rank, station))
        })
        .collect();
    ranked.sort_by_key(|(rank, station)| {
        (
            *rank,
            &station.phonetic_full,
            &station.name,
            &station.telecode,
        )
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, station)| station.clone())
        .collect()
}

pub(crate) fn valid_telecode(code: &str) -> bool {
    code.len() == 3
        && code
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

pub fn today_cst_date() -> String {
    OffsetDateTime::now_utc().to_offset(CST).date().to_string()
}

pub(crate) fn cst_datetime(now_ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(now_ms) * 1_000_000)
        .ok()?
        .checked_to_offset(CST)
}

fn maintenance_window(now_ms: i64) -> Option<(&'static str, Date)> {
    let now = cst_datetime(now_ms)?;
    let date = now.date();
    let minutes = u16::from(now.hour()) * 60 + u16::from(now.minute());
    const WEEKLY: &str =
        "12306 每周系统维护中（周二 23:30 至周三 05:00），期间可查票和预配置任务，05:00 后自动恢复";
    const DAILY: &str =
        "12306 夜间系统维护中（每日 01:00–05:00），期间可查票和预配置任务，05:00 后自动恢复";
    match (date.weekday(), minutes) {
        (Weekday::Tuesday, 1410..) => Some((WEEKLY, date.next_day()?)),
        (Weekday::Wednesday, 0..300) => Some((WEEKLY, date)),
        (_, 60..300) => Some((DAILY, date)),
        _ => None,
    }
}

pub fn maintenance_window_notice(now_ms: i64) -> Option<&'static str> {
    maintenance_window(now_ms).map(|(notice, _)| notice)
}

pub fn maintenance_ends_at_ms(now_ms: i64) -> Option<i64> {
    let (_, resume_date) = maintenance_window(now_ms)?;
    let open = Time::from_hms(5, 0, 0).expect("valid CST service hour");
    Some(
        resume_date
            .with_time(open)
            .assume_offset(CST)
            .unix_timestamp()
            * 1000,
    )
}

pub fn validate_not_past_date(date: &str, today_cst: &str) -> Result<(), CoreError> {
    if train_date(date)? < train_date(today_cst)? {
        return Err(CoreError::InvalidInput("出发日期不能早于今天（北京时间）"));
    }
    Ok(())
}

pub fn shift_train_date(date: &str, days: i32) -> Result<String, CoreError> {
    train_date(date)?
        .checked_add(time::Duration::days(i64::from(days)))
        .map(|date| date.to_string())
        .ok_or(CoreError::InvalidInput("延伸区间的出发日期无效"))
}

pub fn validate_train_date(value: &str) -> Result<(), CoreError> {
    train_date(value).map(|_| ())
}

pub(crate) fn train_date(value: &str) -> Result<Date, CoreError> {
    let invalid = CoreError::InvalidInput("Train date must be a valid YYYY-MM-DD date");
    if value.len() != 10
        || !value.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
    {
        return Err(invalid);
    }
    Date::parse(value, format_description!("[year]-[month]-[day]")).map_err(|_| invalid)
}

pub(crate) fn normalize_train_stop_date(value: &str) -> Result<String, CoreError> {
    if value.len() == 8 && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return train_date(&format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..]))
            .map(|date| date.to_string());
    }
    train_date(value).map(|date| date.to_string())
}

pub(crate) fn parse_train_stops(body: &Value) -> Result<Vec<TrainStop>, CoreError> {
    const INVALID: CoreError = CoreError::InvalidData("铁路经停站响应格式无效");
    let data = require_success_envelope(body, INVALID, "铁路接口拒绝经停站请求")?;
    let stops = data["data"].as_array().ok_or(INVALID)?;
    let mut previous = None;
    let mut days = 0i8;
    stops
        .iter()
        .map(|stop| {
            let station_no = stop["station_no"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| stop["station_no"].as_u64().map(|no| no.to_string()))
                .ok_or(INVALID)?;
            let station_name = stop["station_name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(INVALID)?;
            let arrive_time = stop["arrive_time"].as_str().ok_or(INVALID)?;
            let start_time = stop["start_time"].as_str().ok_or(INVALID)?;
            for value in [arrive_time, start_time] {
                let value = value.trim();
                if value.is_empty() || value.bytes().all(|byte| matches!(byte, b'-' | b':')) {
                    continue;
                }
                let time = Time::parse(value, format_description!("[hour]:[minute]"))
                    .map_err(|_| INVALID)?;
                if previous.is_some_and(|previous| time < previous) {
                    days = days.checked_add(1).ok_or(INVALID)?;
                }
                previous = Some(time);
            }
            let is_enabled = match &stop["isEnabled"] {
                Value::Bool(enabled) => *enabled,
                Value::Null => true,
                Value::String(enabled) if matches!(enabled.as_str(), "Y" | "1" | "true") => true,
                Value::String(enabled) if matches!(enabled.as_str(), "N" | "0" | "false") => false,
                _ => return Err(INVALID),
            };
            let station_code = ["station_telecode", "station_code"]
                .into_iter()
                .filter_map(|field| stop[field].as_str())
                .find(|code| valid_telecode(code))
                .map(str::to_owned);
            Ok(TrainStop {
                station_no,
                station_name: station_name.to_owned(),
                station_code,
                arrive_time: arrive_time.to_owned(),
                start_time: start_time.to_owned(),
                stopover_time: stop["stopover_time"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                is_enabled,
                boarding_date_offset_days: days,
            })
        })
        .collect()
}

pub(crate) fn require_success_envelope<'a>(
    body: &'a Value,
    invalid: CoreError,
    rejected: &'static str,
) -> Result<&'a Value, CoreError> {
    match body.get("status").and_then(Value::as_bool) {
        Some(true) => {}
        Some(false) => return Err(CoreError::Rejected(rejected)),
        None => return Err(invalid),
    }
    if body
        .get("httpstatus")
        .is_some_and(|status| status.as_u64() != Some(200))
        || body.get("messages").is_some_and(|messages| match messages {
            Value::Null => false,
            Value::Array(values) => !values.is_empty(),
            Value::String(value) => !value.trim().is_empty(),
            _ => true,
        })
    {
        return Err(invalid);
    }
    body.get("data")
        .filter(|value| value.is_object())
        .ok_or(invalid)
}

pub fn parse_left_ticket_response(
    body: &Value,
    query_date: &str,
) -> Result<Vec<TrainTicket>, CoreError> {
    parse_left_ticket_response_on(body, query_date, &today_cst_date())
}

pub(crate) fn parse_left_ticket_response_on(
    body: &Value,
    query_date: &str,
    reference_cst_date: &str,
) -> Result<Vec<TrainTicket>, CoreError> {
    let data = require_success_envelope(
        body,
        CoreError::InvalidData("12306 did not confirm the ticket query"),
        "12306 拒绝余票查询",
    )?;
    let rows = data["result"].as_array().ok_or(CoreError::InvalidData(
        "Ticket query response is missing its result list",
    ))?;
    let station_map = match &data["map"] {
        Value::Null => HashMap::new(),
        Value::Object(map) => map
            .iter()
            .map(|(code, name)| {
                name.as_str()
                    .map(|name| (code.clone(), name.to_owned()))
                    .ok_or(CoreError::InvalidData(
                        "Ticket query response contains an invalid station name",
                    ))
            })
            .collect::<Result<_, _>>()?,
        _ => {
            return Err(CoreError::InvalidData(
                "Ticket query response has an invalid station map",
            ));
        }
    };
    let mut trains = Vec::with_capacity(rows.len());
    for row in rows {
        let row = row.as_str().ok_or(CoreError::InvalidData(
            "Ticket query result contains a non-string row",
        ))?;
        trains.extend(parse_train_row_on(
            row,
            &station_map,
            query_date,
            reference_cst_date,
        ));
    }
    if !rows.is_empty() && trains.is_empty() {
        return Err(CoreError::InvalidData(
            "Ticket query response contains no valid train rows",
        ));
    }
    Ok(trains)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn train_stop_times_can_wrap_between_stops_and_during_a_stop() {
        let body = serde_json::json!({"status":true,"data":{"data":[
            {"station_no":"01","station_name":"始发","arrive_time":"----","start_time":"23:10","isEnabled":true},
            {"station_no":"02","station_name":"过夜","arrive_time":"23:57","start_time":"00:03","stopover_time":"6", "isEnabled":"Y"},
            {"station_no":"03","station_name":"中途","arrive_time":"23:55","start_time":"23:57","station_telecode":"VNP"},
            {"station_no":"04","station_name":"终点","arrive_time":"00:30","start_time":"----","isEnabled":false}
        ]}});
        let stops = parse_train_stops(&body).unwrap();
        assert_eq!(
            stops
                .iter()
                .map(|stop| stop.boarding_date_offset_days)
                .collect::<Vec<_>>(),
            [0, 1, 1, 2]
        );
        assert_eq!(stops[1].stopover_time, "6");
        assert_eq!(stops[2].station_code.as_deref(), Some("VNP"));
        assert!(!stops[3].is_enabled);
        assert_eq!(normalize_train_stop_date("20261202").unwrap(), "2026-12-02");
        assert_eq!(
            normalize_train_stop_date("2026-12-02").unwrap(),
            "2026-12-02"
        );
        assert!(normalize_train_stop_date("20260230").is_err());
        assert!(
            parse_train_stops(&serde_json::json!({"status":false,"data":body["data"]})).is_err()
        );
    }

    #[test]
    fn maintenance_window_uses_cst_and_spans_tuesday_midnight() {
        let ms = |time: OffsetDateTime| time.unix_timestamp() * 1000;
        let tuesday = ms(datetime!(2026-12-01 23:45 +08:00));
        let wednesday = ms(datetime!(2026-12-02 00:30 +08:00));
        let daily = ms(datetime!(2026-12-03 02:15 +08:00));
        for now in [tuesday, wednesday] {
            assert!(
                maintenance_window_notice(now)
                    .unwrap()
                    .contains("周二 23:30")
            );
            assert_eq!(
                maintenance_ends_at_ms(now),
                Some(ms(datetime!(2026-12-02 05:00 +08:00)))
            );
        }
        assert!(maintenance_window_notice(daily).unwrap().contains("每日"));
        for now in [
            ms(datetime!(2026-11-30 23:45 +08:00)),
            ms(datetime!(2026-12-01 23:29 +08:00)),
            ms(datetime!(2026-12-02 05:00 +08:00)),
            ms(datetime!(2026-12-03 05:05 +08:00)),
        ] {
            assert_eq!(maintenance_window_notice(now), None);
            assert_eq!(maintenance_ends_at_ms(now), None);
        }
    }

    #[test]
    fn discovers_and_normalizes_only_left_ticket_query_paths() {
        for js in [
            "<script>var CLeftTicketUrl = 'leftTicket/queryG';</script>",
            r#"var CLeftTicketUrl="/otn/leftTicket/queryG";"#,
            "var CLeftTicketUrl  =  'otn/leftTicket/queryG';",
        ] {
            assert_eq!(
                extract_c_left_ticket_url(js).as_deref(),
                Some("/otn/leftTicket/queryG")
            );
        }
        for js in [
            "otherCLeftTicketUrl = 'leftTicket/query';",
            "CLeftTicketUrl = 'https://example.test/leftTicket/query';",
            "CLeftTicketUrl = 'leftTicket/query/../../other';",
            "CLeftTicketUrl = 'leftTicket/query?secret=fixture';",
            "CLeftTicketUrl = 'leftTicket/init';",
        ] {
            assert!(extract_c_left_ticket_url(js).is_none());
        }
    }

    #[test]
    fn parses_station_dictionary_and_ranks_exact_prefix_and_contains() {
        let stations = parse_station_name_js(
            "var station_names='@bjb|北京北|VAP|beijingbei|bjb|0@malformed@bj|北京|BJP|beijing|bj|1@lbj|老北京|LBP|laobeijing|lbj|2';",
        ).unwrap();
        assert_eq!(stations.len(), 3);
        assert_eq!(stations[0].code, "0");
        assert_eq!(search_stations(&stations, " vap ", 1)[0].name, "北京北");
        assert_eq!(search_stations(&stations, "BJB", 1)[0].telecode, "VAP");
        let by_name = search_stations(&stations, "北京", 3);
        assert_eq!(
            by_name
                .iter()
                .map(|station| station.telecode.as_str())
                .collect::<Vec<_>>(),
            ["BJP", "VAP", "LBP"]
        );
        assert_eq!(search_stations(&stations, "jing", 2).len(), 2);
        assert!(search_stations(&stations, "absent", 10).is_empty());
        assert!(parse_station_name_js("station_names = 'broken';").is_err());
    }

    #[test]
    fn rejects_malformed_rows_and_accepts_an_empty_result_list() {
        let body = serde_json::json!({"status": true, "data": {"result": ["broken"]}});
        assert!(parse_left_ticket_response(&body, "2026-12-01").is_err());
        let body = serde_json::json!({"status": true, "data": {"result": []}});
        assert!(
            parse_left_ticket_response(&body, "2026-12-01")
                .unwrap()
                .is_empty()
        );
        let body = serde_json::json!({"status": false, "data": {"result": []}});
        assert!(parse_left_ticket_response(&body, "2026-12-01").is_err());
        assert!(validate_train_date("2026-02-29").is_err());
        assert!(validate_train_date("2028-02-29").is_ok());
    }

    #[test]
    fn response_envelope_rejects_missing_or_mistyped_status_and_messages() {
        let valid = serde_json::json!({"status":true,"httpstatus":200,"messages":[],"data":{}});
        assert!(
            require_success_envelope(&valid, CoreError::InvalidData("invalid"), "rejected").is_ok()
        );
        for body in [
            serde_json::json!({"data":{}}),
            serde_json::json!({"status":"true","data":{}}),
            serde_json::json!({"status":true,"httpstatus":401,"data":{}}),
            serde_json::json!({"status":true,"messages":["请先登录"],"data":{}}),
            serde_json::json!({"status":true,"messages":"请先登录","data":{}}),
        ] {
            assert!(
                require_success_envelope(&body, CoreError::InvalidData("invalid"), "rejected")
                    .is_err()
            );
        }
    }
}
