//! Translates the 12306 query and submit formats into domain values.

use std::collections::HashMap;

use core_model::{
    PurposeCode, SeatAvailability, SeatInventory, SeatPriceInventory, SeatType, TrainTicket,
};
use percent_encoding::percent_decode_str;
use time::{Date, Time, macros::format_description};

use crate::{
    parser::{CST, require_success_envelope, train_date, valid_telecode},
    today_cst_date,
};

#[derive(Clone, Copy)]
enum StockColumn {
    Seat(SeatType),
    SharedBerths(SeatType, SeatType),
}

struct QueryColumns {
    secret: usize,
    button: usize,
    train_no: usize,
    train_code: usize,
    start_station: usize,
    end_station: usize,
    from_station: usize,
    to_station: usize,
    start_time: usize,
    arrive_time: usize,
    duration: usize,
    purchase_flag: (usize, &'static str),
    left_ticket: usize,
    train_start_date: usize,
    location: usize,
    stock: [(usize, StockColumn); 10],
    supported_seats: usize,
    waitlist_flag: (usize, &'static str),
    waitlist_blocked_seats: usize,
    inline_prices: usize,
}

// Table 1: positions in the 12306 left-ticket pipe row.
const QUERY_COLUMNS: QueryColumns = QueryColumns {
    secret: 0,
    button: 1,
    train_no: 2,
    train_code: 3,
    start_station: 4,
    end_station: 5,
    from_station: 6,
    to_station: 7,
    start_time: 8,
    arrive_time: 9,
    duration: 10,
    purchase_flag: (11, "Y"),
    left_ticket: 12,
    train_start_date: 13,
    location: 15,
    stock: [
        (32, StockColumn::Seat(SeatType::BusinessClass)),
        (25, StockColumn::Seat(SeatType::PremierClass)),
        (31, StockColumn::Seat(SeatType::FirstClass)),
        (30, StockColumn::Seat(SeatType::SecondClass)),
        (21, StockColumn::Seat(SeatType::DeluxeSoftSleeper)),
        (
            23,
            StockColumn::SharedBerths(SeatType::SoftSleeper, SeatType::FirstClassSleeper),
        ),
        (
            28,
            StockColumn::SharedBerths(SeatType::HardSleeper, SeatType::SecondClassSleeper),
        ),
        (24, StockColumn::Seat(SeatType::SoftSeat)),
        (29, StockColumn::Seat(SeatType::HardSeat)),
        (26, StockColumn::Seat(SeatType::NoSeat)),
    ],
    supported_seats: 35,
    waitlist_flag: (37, "1"),
    waitlist_blocked_seats: 38,
    inline_prices: 39,
};

struct OrderCodes {
    seats: [(SeatType, &'static str); 12],
    inline_sleeper_alias: (u8, SeatType),
    high_speed_prefixes: [u8; 3],
    no_seat_high_speed: SeatType,
    no_seat_conventional: SeatType,
    purposes: [(PurposeCode, &'static str); 2],
}

// Table 2: seat and purpose codes. The query token for NoSeat has two
// characters. Submission uses the seat code appropriate to the train family.
const ORDER_CODES: OrderCodes = OrderCodes {
    seats: [
        (SeatType::BusinessClass, "9"),
        (SeatType::PremierClass, "P"),
        (SeatType::FirstClass, "M"),
        (SeatType::SecondClass, "O"),
        (SeatType::DeluxeSoftSleeper, "6"),
        (SeatType::SoftSleeper, "4"),
        (SeatType::FirstClassSleeper, "I"),
        (SeatType::HardSleeper, "3"),
        (SeatType::SecondClassSleeper, "J"),
        (SeatType::SoftSeat, "2"),
        (SeatType::HardSeat, "1"),
        (SeatType::NoSeat, "WZ"),
    ],
    inline_sleeper_alias: (b'F', SeatType::SoftSleeper),
    high_speed_prefixes: *b"GDC",
    no_seat_high_speed: SeatType::SecondClass,
    no_seat_conventional: SeatType::HardSeat,
    purposes: [
        (PurposeCode::Adult, "ADULT"),
        (PurposeCode::Student, "0X00"),
    ],
};

pub fn to_submit_code(seat: SeatType, train_code: &str) -> &'static str {
    let seat = if seat == SeatType::NoSeat {
        if train_code.as_bytes().first().is_some_and(|prefix| {
            ORDER_CODES
                .high_speed_prefixes
                .contains(&prefix.to_ascii_uppercase())
        }) {
            ORDER_CODES.no_seat_high_speed
        } else {
            ORDER_CODES.no_seat_conventional
        }
    } else {
        seat
    };
    seat_code(seat)
}

/// Maps a one-character code. The two-character no-seat query token is
/// decoded as a unit when reading a seat list.
pub fn from_official_code(code: char) -> Option<SeatType> {
    ORDER_CODES.seats.iter().find_map(|&(seat, wire)| {
        (wire.len() == code.len_utf8() && wire.starts_with(code)).then_some(seat)
    })
}

pub fn purpose_to_official(purpose: PurposeCode) -> &'static str {
    ORDER_CODES
        .purposes
        .iter()
        .find_map(|&(kind, code)| (kind == purpose).then_some(code))
        .expect("every purpose has an official code")
}

fn seat_code(seat: SeatType) -> &'static str {
    ORDER_CODES
        .seats
        .iter()
        .find_map(|&(kind, code)| (kind == seat).then_some(code))
        .expect("every seat has an official code")
}

fn decode_seat_list(mut raw: &str) -> Vec<SeatType> {
    let no_seat = seat_code(SeatType::NoSeat);
    let mut seats = Vec::new();
    while let Some(code) = raw.chars().next() {
        let seat = if let Some(rest) = raw.strip_prefix(no_seat) {
            raw = rest;
            Some(SeatType::NoSeat)
        } else {
            raw = &raw[code.len_utf8()..];
            from_official_code(code)
        };
        if let Some(seat) = seat
            && !seats.contains(&seat)
        {
            seats.push(seat);
        }
    }
    seats
}

pub fn parse_train_row(
    row: &str,
    station_map: &HashMap<String, String>,
    query_date: &str,
) -> Option<TrainTicket> {
    parse_train_row_on(row, station_map, query_date, &today_cst_date())
}

pub(crate) fn parse_train_row_on(
    row: &str,
    station_map: &HashMap<String, String>,
    query_date: &str,
    reference_cst_date: &str,
) -> Option<TrainTicket> {
    let columns = &QUERY_COLUMNS;
    let fields: Vec<_> = row.split('|').collect();
    let item = |index| fields.get(index).copied().unwrap_or_default();
    let train_no = item(columns.train_no);
    let train_code = item(columns.train_code);
    let start_station = item(columns.start_station);
    let end_station = item(columns.end_station);
    let from_station = item(columns.from_station);
    let to_station = item(columns.to_station);
    if fields.len() <= columns.supported_seats
        || train_no.is_empty()
        || train_code.is_empty()
        || ![start_station, end_station, from_station, to_station]
            .into_iter()
            .all(valid_telecode)
    {
        return None;
    }

    let start_time = item(columns.start_time);
    let arrive_time = item(columns.arrive_time);
    for time in [start_time, arrive_time] {
        Time::parse(time, format_description!("[hour]:[minute]")).ok()?;
    }
    let duration = item(columns.duration);
    let (hours, minutes) = duration.split_once(':')?;
    let minutes = minutes
        .parse::<u32>()
        .ok()
        .filter(|minutes| *minutes < 60)?;
    let duration_minutes = hours
        .parse::<u32>()
        .ok()?
        .checked_mul(60)?
        .checked_add(minutes)?;
    let train_start_date = Date::parse(
        item(columns.train_start_date),
        format_description!("[year][month][day]"),
    )
    .ok()?;
    let station_name = |code: &str| {
        station_map
            .get(code)
            .cloned()
            .unwrap_or_else(|| code.to_owned())
    };
    let matches_flag = |(index, expected)| item(index) == expected;
    let button_text = item(columns.button);

    let mut supported_seats = decode_seat_list(item(columns.supported_seats));
    let mut seats = SeatInventory::default();
    for (index, column) in columns.stock {
        let availability = stock(item(index));
        let seat = match column {
            StockColumn::Seat(seat) => seat,
            StockColumn::SharedBerths(first, second) => {
                // Only an unambiguous berth gets the shared stock value.
                match (
                    supported_seats.contains(&first),
                    supported_seats.contains(&second),
                ) {
                    (true, false) => first,
                    (false, true) => second,
                    (true, true) if availability == SeatAvailability::NotOnSale => {
                        seats.set(first, availability);
                        second
                    }
                    _ => continue,
                }
            }
        };
        seats.set(seat, availability);
        if availability == SeatAvailability::NotOnSale && !supported_seats.contains(&seat) {
            supported_seats.push(seat);
        }
    }
    let sale_start_at_ms = parse_sale_start_at_ms(button_text, reference_cst_date);
    let not_on_sale = item(columns.purchase_flag.0) == "IS_TIME_NOT_BUY"
        || sale_start_at_ms.is_some()
        || button_text.contains("起售")
        || {
            let mut available = SeatType::ALL
                .into_iter()
                .map(|seat| seats.get(seat))
                .filter(|stock| *stock != SeatAvailability::None)
                .peekable();
            available.peek().is_some()
                && available.all(|stock| stock == SeatAvailability::NotOnSale)
        };

    let (seat_prices, min_price_yuan) = parse_inline_prices(item(columns.inline_prices));
    Some(TrainTicket {
        secret_str: percent_decode_str(item(columns.secret))
            .decode_utf8()
            .ok()?
            .into_owned(),
        button_text: button_text.to_owned(),
        can_buy: !not_on_sale && (matches_flag(columns.purchase_flag) || button_text == "预订"),
        not_on_sale,
        sale_start_at_ms,
        train_no: train_no.to_owned(),
        train_code: train_code.to_owned(),
        start_station_code: start_station.to_owned(),
        end_station_code: end_station.to_owned(),
        from_station_code: from_station.to_owned(),
        from_station_name: station_name(from_station),
        to_station_code: to_station.to_owned(),
        to_station_name: station_name(to_station),
        is_start_station: start_station == from_station,
        is_end_station: end_station == to_station,
        start_time: start_time.to_owned(),
        arrive_time: arrive_time.to_owned(),
        duration: duration.to_owned(),
        duration_minutes,
        left_ticket: item(columns.left_ticket).to_owned(),
        train_start_date: train_start_date.to_string(),
        query_date: query_date.to_owned(),
        location_code: item(columns.location).to_owned(),
        supported_seats,
        waitlist_eligible: matches_flag(columns.waitlist_flag),
        waitlist_blocked_seats: decode_seat_list(item(columns.waitlist_blocked_seats)),
        seats,
        seat_prices,
        min_price_yuan,
    })
}

fn parse_inline_prices(raw: &str) -> (SeatPriceInventory, Option<f64>) {
    let mut prices = SeatPriceInventory::default();
    let mut minimum: Option<f64> = None;
    let parse_digits = |digits: &[u8]| {
        digits.iter().try_fold(0_u32, |value, digit| {
            digit
                .is_ascii_digit()
                .then(|| value * 10 + u32::from(digit - b'0'))
        })
    };
    let (chunks, _) = raw.as_bytes().as_chunks::<10>();
    for chunk in chunks {
        if !chunk[0].is_ascii_alphanumeric() {
            continue;
        }
        let (Some(tenths @ 1..), Some(count_and_flag)) =
            (parse_digits(&chunk[1..6]), parse_digits(&chunk[6..10]))
        else {
            continue;
        };
        let (alias, sleeper) = ORDER_CODES.inline_sleeper_alias;
        let seat = if count_and_flag >= 3000 {
            Some(SeatType::NoSeat)
        } else if chunk[0] == alias {
            Some(sleeper)
        } else {
            from_official_code(char::from(chunk[0]))
        };
        if let Some(seat) = seat {
            let yuan = f64::from(tenths) / 10.0;
            prices.record_price(seat, yuan);
            minimum = Some(minimum.map_or(yuan, |current| current.min(yuan)));
        }
    }
    (prices, minimum)
}

#[allow(dead_code)]
pub(crate) fn parse_fare_fen(reply: &serde_json::Value, seat: SeatType) -> Option<u64> {
    parse_fare_fen_bound(reply, seat, None)
}

pub(crate) fn parse_fare_fen_bound(
    reply: &serde_json::Value,
    seat: SeatType,
    context: Option<(&str, &str, &str, &str, &str)>,
) -> Option<u64> {
    use SeatType::*;
    let data = require_success_envelope(
        reply,
        core_model::CoreError::InvalidData("铁路区间票价响应格式无效"),
        "铁路接口拒绝区间票价查询",
    )
    .ok()?;
    if let Some((train_no, from_stop, to_stop, boarding_date, train_code)) = context {
        for (keys, expected) in [
            (&["train_no", "trainNo"][..], train_no),
            (&["from_station_no", "fromStationNo"][..], from_stop),
            (&["to_station_no", "toStationNo"][..], to_stop),
            (&["train_date", "trainDate"][..], boarding_date),
            (
                &["station_train_code", "stationTrainCode", "train_code"][..],
                train_code,
            ),
        ] {
            let values = keys
                .iter()
                .flat_map(|key| [reply.get(*key), data.get(*key)])
                .flatten()
                .collect::<Vec<_>>();
            if values.is_empty() || values.iter().any(|value| value.as_str() != Some(expected)) {
                return None;
            }
        }
    }
    let key = match seat {
        BusinessClass => "A9",
        PremierClass => "P",
        FirstClass => "M",
        SecondClass => "O",
        SoftSeat => "A2",
        HardSeat => "A1",
        NoSeat => "WZ",
        // The displayed sleeper price can be for a different berth than the one assigned.
        DeluxeSoftSleeper | SoftSleeper | HardSleeper | FirstClassSleeper | SecondClassSleeper => {
            return None;
        }
    };
    let raw = &data[key];
    let numeric;
    let value = match raw.as_str() {
        Some(value) => value.trim().trim_start_matches(['¥', '￥']).trim(),
        None if raw.is_number() => {
            numeric = raw.to_string();
            &numeric
        }
        None => return None,
    };
    let (yuan, fraction) = value.split_once('.').unwrap_or((value, ""));
    if yuan.is_empty()
        || !yuan.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.len() > 2
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let fraction = match fraction.len() {
        0 => 0,
        1 => fraction.parse::<u64>().ok()? * 10,
        _ => fraction.parse().ok()?,
    };
    yuan.parse::<u64>()
        .ok()?
        .checked_mul(100)?
        .checked_add(fraction)
        .filter(|fare| *fare > 0)
}

fn stock(value: &str) -> SeatAvailability {
    match value {
        "有" => SeatAvailability::Many,
        "候补" => SeatAvailability::Waitlist,
        "*" => SeatAvailability::NotOnSale,
        value => value
            .parse()
            .map_or(SeatAvailability::None, SeatAvailability::Count),
    }
}

pub fn parse_sale_start_at_ms(button_text: &str, reference_cst_date: &str) -> Option<i64> {
    if !button_text.contains("起售") {
        return None;
    }
    let mut label = String::with_capacity(button_text.len());
    let mut parts = button_text.split('<');
    label.push_str(parts.next()?);
    for part in parts {
        let (tag, text) = part.split_once('>')?;
        if !tag
            .trim()
            .trim_end_matches('/')
            .trim_end()
            .eq_ignore_ascii_case("br")
        {
            return None;
        }
        label.push_str(text);
    }
    let label = label.trim().strip_suffix("起售")?.trim_end();
    let reference = train_date(reference_cst_date).ok()?;
    let mut sale_date = reference;
    let groups: Vec<u32> = label
        .split(|ch: char| !ch.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .collect();
    if label.contains('年') && label.contains('月') && label.contains('日') && groups.len() >= 3
    {
        sale_date = train_date(&format!(
            "{:04}-{:02}-{:02}",
            groups[0], groups[1], groups[2]
        ))
        .ok()?;
    } else if label.contains('月') && label.contains('日') && groups.len() >= 2 {
        sale_date = train_date(&format!(
            "{:04}-{:02}-{:02}",
            reference.year(),
            groups[0],
            groups[1]
        ))
        .ok()?;
        if sale_date < reference {
            sale_date = sale_date.checked_add(time::Duration::days(365))?;
        }
    }
    let next_day = label.contains("次日");
    let time_label = label
        .split('日')
        .next_back()
        .unwrap_or(label)
        .trim()
        .trim_start_matches("次日");
    let (hour, minute) = time_label.split_once('点')?;
    let parse_part = |value: &str| {
        let value = value.trim();
        if value.is_empty() || value.len() > 2 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        value.parse::<u8>().ok()
    };
    let hours = parse_part(hour)?;
    let minutes = if minute.trim().is_empty() {
        0
    } else {
        parse_part(minute.trim().strip_suffix('分')?)?
    };
    if hours > 23 {
        return None;
    }
    if next_day {
        sale_date = sale_date.checked_add(time::Duration::days(1))?;
    }
    let time = Time::from_hms(hours, minutes, 0).ok()?;
    Some(
        sale_date
            .with_time(time)
            .assume_offset(CST)
            .unix_timestamp()
            * 1000,
    )
}

pub(crate) fn sample_query_row(
    template: &str,
    today: &str,
    yesterday: &str,
    index: usize,
    repetition: usize,
) -> String {
    let columns = &QUERY_COLUMNS;
    let mut fields: Vec<_> = template.split('|').collect();
    let train_no = format!("{}-{repetition}", fields[columns.train_no]);
    let train_code = format!("{}{}", &fields[columns.train_code][..1], 2000 + index);
    if repetition != 0 {
        fields[columns.train_no] = &train_no;
        fields[columns.train_code] = &train_code;
    }
    fields[columns.train_start_date] =
        if fields[columns.from_station] == fields[columns.start_station] {
            today
        } else {
            yesterday
        };
    fields.join("|")
}

#[cfg(test)]
mod tests {
    use SeatAvailability::{Count, None as Unavailable};
    use SeatType::*;

    use super::*;

    #[test]
    fn seat_and_purpose_codes_round_trip_where_unambiguous() {
        let codes = ['9', 'P', 'M', 'O', '6', '4', 'I', '3', 'J', '2', '1'];
        for (seat, wire) in SeatType::ALL.into_iter().zip(codes) {
            assert_eq!(from_official_code(wire), Some(seat));
            assert_eq!(to_submit_code(seat, "G1"), wire.to_string());
            assert_eq!(to_submit_code(seat, "K1"), wire.to_string());
        }
        for code in ['W', 'Z', 'x', '0', '座'] {
            assert_eq!(from_official_code(code), None);
        }
        for train in ["G1", "d12", "C123"] {
            assert_eq!(to_submit_code(NoSeat, train), "O");
        }
        for train in ["Z1", "T12", "K123", "1234", "", "普快"] {
            assert_eq!(to_submit_code(NoSeat, train), "1");
        }
        assert_eq!(purpose_to_official(PurposeCode::Adult), "ADULT");
        assert_eq!(purpose_to_official(PurposeCode::Student), "0X00");
    }

    #[test]
    fn query_columns_decode_inventory_and_waitlist_without_leaking_wire_codes() {
        let row = "sample|预订|24000G00010A|G1|VNP|AOH|VNP|AOH|08:05|12:39|04:34|Y|fixture|20261201||P2||||||5||6|8|2|10||7|9|4|3|1|||9PMO6IJ21WZ||1|O,WZ#I,J,?,O";
        let columns = &QUERY_COLUMNS;
        let mut fields: Vec<_> = row.split('|').collect();
        let parse = |fields: &[&str]| {
            parse_train_row(&fields.join("|"), &HashMap::new(), "2026-12-02").unwrap()
        };
        let train = parse(&fields);
        assert_eq!(
            train.supported_seats,
            [
                BusinessClass,
                PremierClass,
                FirstClass,
                SecondClass,
                DeluxeSoftSleeper,
                FirstClassSleeper,
                SecondClassSleeper,
                SoftSeat,
                HardSeat,
                NoSeat
            ]
        );
        assert!(train.waitlist_eligible);
        assert_eq!(
            train.waitlist_blocked_seats,
            [SecondClass, NoSeat, FirstClassSleeper, SecondClassSleeper]
        );
        let expected = [
            Count(1),
            Count(2),
            Count(3),
            Count(4),
            Count(5),
            Unavailable,
            Count(6),
            Unavailable,
            Count(7),
            Count(8),
            Count(9),
            Count(10),
        ];
        assert_eq!(SeatType::ALL.map(|seat| train.seats.get(seat)), expected);

        fields[columns.supported_seats] = "4I3J";
        fields[columns.waitlist_flag.0] = "";
        fields[columns.waitlist_blocked_seats] = "--";
        let train = parse(&fields);
        assert_eq!(
            train.supported_seats,
            [
                SoftSleeper,
                FirstClassSleeper,
                HardSleeper,
                SecondClassSleeper
            ]
        );
        for seat in [
            SoftSleeper,
            FirstClassSleeper,
            HardSleeper,
            SecondClassSleeper,
        ] {
            assert_eq!(train.seats.get(seat), Unavailable);
        }
        assert!(!train.waitlist_eligible);
        assert!(train.waitlist_blocked_seats.is_empty());

        fields[columns.supported_seats] = "";
        let train = parse(&fields);
        assert!(train.supported_seats.is_empty());
        for seat in [
            SoftSleeper,
            FirstClassSleeper,
            HardSleeper,
            SecondClassSleeper,
        ] {
            assert_eq!(train.seats.get(seat), Unavailable);
        }
    }

    #[test]
    fn live_inline_price_payloads_keep_seated_and_standing_fares_separate() {
        for (code, raw, expected) in [
            (
                "D2935",
                "M032000013O019900021O019903084",
                [None, Some(320.0), Some(199.0), Some(199.0)],
            ),
            (
                "G3744",
                "9089000001M048200001O030150021O030153000",
                [Some(890.0), Some(482.0), Some(301.5), Some(301.5)],
            ),
            (
                "D3751",
                "M032400021O020100021O020103084",
                [None, Some(324.0), Some(201.0), Some(201.0)],
            ),
        ] {
            let mut fields = vec![""; 40];
            for (index, value) in [
                (0, "fixture"),
                (2, "24000D29350A"),
                (3, code),
                (4, "UCZ"),
                (5, "IZQ"),
                (6, "UCZ"),
                (7, "IZQ"),
                (8, "08:05"),
                (9, "12:39"),
                (10, "04:34"),
                (11, "Y"),
                (13, "20261203"),
                (35, "MO"),
                (39, raw),
            ] {
                fields[index] = value;
            }
            let train = parse_train_row(&fields.join("|"), &HashMap::new(), "2026-12-03").unwrap();
            let prices = train.seat_prices;
            assert_eq!(
                [
                    prices.business_class,
                    prices.first_class,
                    prices.second_class,
                    prices.no_seat
                ],
                expected
            );
            assert_eq!(train.min_price_yuan, expected[2]);
        }
    }

    #[test]
    fn inline_prices_skip_bad_chunks_and_keep_the_lowest_published_fare() {
        let (prices, minimum) = parse_inline_prices(concat!(
            "O000000001",
            "M0x1000012",
            "X000010001",
            "F014000005",
            "O019903001",
            "O019503000",
            "O021000012",
            "short"
        ));
        assert_eq!(prices.soft_sleeper, Some(140.0));
        assert_eq!(prices.no_seat, Some(195.0));
        assert_eq!(prices.second_class, Some(210.0));
        assert_eq!(prices.first_class, None);
        assert_eq!(minimum, Some(140.0));
        assert_eq!(
            parse_inline_prices(""),
            (SeatPriceInventory::default(), None)
        );
    }

    #[test]
    fn price_quotes_require_the_selected_seat_and_an_exact_positive_amount() {
        use serde_json::json;
        assert_eq!(
            parse_fare_fen(
                &json!({"status":true,"data":{"O":"¥150.50","M":"¥10"}}),
                SecondClass
            ),
            Some(15_050)
        );
        assert_eq!(
            parse_fare_fen(&json!({"status":true,"data":{"A3":"¥20.00"}}), HardSleeper),
            None
        );
        for body in [
            json!({"status":true,"data":{"M":"10.00"}}),
            json!({"status":true,"data":{"O":"10.00/19.00"}}),
            json!({"status":true,"data":{"O":"0.00"}}),
            json!({"status":false,"data":{"O":"10.00"}}),
        ] {
            assert_eq!(parse_fare_fen(&body, SecondClass), None);
        }
        let bound = json!({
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
        });
        assert_eq!(
            parse_fare_fen_bound(
                &bound,
                SecondClass,
                Some(("24000G00010A", "01", "06", "2026-12-01", "G1"))
            ),
            Some(15_050)
        );
        let mut wrong = bound.clone();
        wrong["data"]["train_date"] = json!("2026-12-02");
        assert_eq!(
            parse_fare_fen_bound(
                &wrong,
                SecondClass,
                Some(("24000G00010A", "01", "06", "2026-12-01", "G1"))
            ),
            None
        );
        let mut malformed = bound;
        malformed["data"]["train_no"] = json!(24000);
        assert_eq!(
            parse_fare_fen_bound(
                &malformed,
                SecondClass,
                Some(("24000G00010A", "01", "06", "2026-12-01", "G1"))
            ),
            None
        );
        let complete = json!({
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
        });
        for field in [
            "train_no",
            "from_station_no",
            "to_station_no",
            "train_date",
            "station_train_code",
        ] {
            let mut missing = complete.clone();
            missing["data"].as_object_mut().unwrap().remove(field);
            assert_eq!(
                parse_fare_fen_bound(
                    &missing,
                    SecondClass,
                    Some(("24000G00010A", "01", "06", "2026-12-01", "G1"))
                ),
                None,
                "missing bound field {field} must be rejected"
            );
        }
    }

    #[test]
    fn presale_stock_and_release_text_are_kept_as_structured_values() {
        use time::macros::datetime;

        let row = "sample|预订|24000G00010A|G1|VNP|AOH|VNP|AOH|08:05|12:39|04:34|Y|fixture|20261215||P2||||||5||6|8|2|10||7|9|4|3|1|||M||1|";
        let columns = &QUERY_COLUMNS;
        let mut fields = row.split('|').collect::<Vec<_>>();
        let parse = |fields: &[&str]| {
            parse_train_row_on(
                &fields.join("|"),
                &HashMap::new(),
                "2026-12-15",
                "2026-12-01",
            )
            .unwrap()
        };

        fields[30] = "*";
        let train = parse(&fields);
        assert_eq!(train.seats.get(SecondClass), SeatAvailability::NotOnSale);
        assert!(train.supported_seats.contains(&SecondClass));
        assert!(!train.not_on_sale && train.can_buy && train.waitlist_eligible);
        assert_eq!(train.sale_start_at_ms, None);

        fields[30] = "";
        fields[columns.purchase_flag.0] = "IS_TIME_NOT_BUY";
        assert!(parse(&fields).not_on_sale);

        fields[columns.purchase_flag.0] = "N";
        for (label, sale_time) in [
            ("10点15分起售", datetime!(2026-12-01 02:15 UTC)),
            ("17点30分起售", datetime!(2026-12-01 09:30 UTC)),
            ("11点起售", datetime!(2026-12-01 03:00 UTC)),
            ("8点起售", datetime!(2026-12-01 00:00 UTC)),
            ("10点15分<br/>起售", datetime!(2026-12-01 02:15 UTC)),
            ("10点15分<BR />起售", datetime!(2026-12-01 02:15 UTC)),
        ] {
            fields[columns.button] = label;
            let ticket = parse(&fields);
            assert!(ticket.not_on_sale);
            assert_eq!(
                ticket.sale_start_at_ms,
                Some(sale_time.unix_timestamp() * 1000)
            );
        }
        for label in ["24点起售", "10点60分起售", "10点起售后", "预订"] {
            assert_eq!(parse_sale_start_at_ms(label, "2026-12-01"), None);
        }
        assert_eq!(
            parse_sale_start_at_ms("2026年12月02日 8点起售", "2026-12-01"),
            Some(datetime!(2026-12-02 00:00 UTC).unix_timestamp() * 1000)
        );
        assert_eq!(
            parse_sale_start_at_ms("次日0点起售", "2026-12-01"),
            Some(datetime!(2026-12-01 16:00 UTC).unix_timestamp() * 1000)
        );
    }
}
