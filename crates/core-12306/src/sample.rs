use core_model::TrainTicket;
use serde_json::json;
use time::Date;

use crate::{parse_left_ticket_response, parser::train_date, protocol_map::sample_query_row};

// Curated synthetic responses use the same positions as the 12306 query feed.
const ROWS: [&str; 6] = [
    "sample%2Ffixture%2B|预订|24000G00010A|G1|VNP|AOH|VNP|AOH|08:05|12:39|04:34|Y|fixture|20261201||P2||||||||||2|||||有|5|1|||9PMO||0|",
    "sample%2Ffixture%2B|预订|55000D00020A|D2|SHH|BJP|NJH|BJP|23:40|07:56|08:16|Y|fixture|20261201||P2||||||||3|||||有||2|||||IJO||0|",
    "sample%2Ffixture%2B|候补|24000C20130A|C2013|VNP|TJP|VNP|TJP|09:10|09:46|00:36|N|fixture|20261201||P2|||||||||||候补||||候补|无||||MO||1|O,WZ",
    "sample%2Ffixture%2B|预订|24000Z00190A|Z19|VNP|XAY|VNP|XAY|20:12|07:54|11:42|Y|fixture|20261201||P2||||||1||有|||||6|有||||||6431||0|",
    "sample%2Ffixture%2B|售完|24000T01090A|T109|VNP|SHH|VNP|SHH|19:47|12:10|16:23|N|fixture|20261201||P2||||||||无|无||无||--|无||||||4321||0|",
    "sample%2Ffixture%2B|预订|24000K06030A|K603|BJP|TYV|BJP|TYV|17:26|07:48|14:22|Y|fixture|20261201||P2||||||||2|||有||4|有||||||4I3J1||0|",
];

pub fn sample_tickets(query_date: &str) -> Vec<TrainTicket> {
    sample_tickets_with_count(query_date, ROWS.len())
}

pub fn sample_tickets_with_count(query_date: &str, count: usize) -> Vec<TrainTicket> {
    let Ok(date) = train_date(query_date) else {
        return Vec::new();
    };
    let raw_date = |date: Date| date.to_string().replace('-', "");
    let today = raw_date(date);
    let yesterday = raw_date(date.previous_day().unwrap_or(date));
    let result: Vec<_> = (0..count)
        .map(|index| {
            sample_query_row(
                ROWS[index % ROWS.len()],
                &today,
                &yesterday,
                index,
                index / ROWS.len(),
            )
        })
        .collect();
    let body = json!({
        "status": true,
        "data": {
            "result": result,
            "map": {
                "VNP": "北京南", "BJP": "北京", "AOH": "上海虹桥", "SHH": "上海",
                "NJH": "南京", "TJP": "天津", "XAY": "西安", "TYV": "太原"
            }
        }
    });
    parse_left_ticket_response(&body, query_date).expect("curated sample query rows are valid")
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use core_model::{
        SeatAvailability::{Count, Many, None, Waitlist},
        SeatType,
    };

    use crate::parse_train_row;

    use super::*;

    #[test]
    fn samples_use_the_real_parser_for_all_train_families() {
        let trains = sample_tickets("2026-12-02");
        assert_eq!(
            trains
                .iter()
                .map(|train| &train.train_code[..1])
                .collect::<Vec<_>>(),
            ["G", "D", "C", "Z", "T", "K"]
        );
        let [g, d, c, z, t, k] = trains.as_slice() else {
            panic!("expected six sample families")
        };
        assert!(g.secret_str == "sample/fixture+");
        assert_eq!(g.from_station_name, "北京南");
        assert_eq!(g.duration_minutes, 274);
        assert!(g.is_start_station && g.is_end_station && g.can_buy);
        assert_eq!(
            (
                g.seats.business_class,
                g.seats.premier_class,
                g.seats.first_class,
                g.seats.second_class
            ),
            (Count(1), Count(2), Count(5), Many)
        );
        assert_eq!(
            (
                d.seats.soft_sleeper,
                d.seats.first_class_sleeper,
                d.seats.hard_sleeper,
                d.seats.second_class_sleeper
            ),
            (None, Count(3), None, Many)
        );
        assert_eq!(d.train_start_date, "2026-12-01");
        assert_eq!(d.query_date, "2026-12-02");
        assert!(!d.is_start_station && d.is_end_station);
        assert!(c.waitlist_eligible && !c.can_buy);
        assert_eq!(
            c.waitlist_blocked_seats,
            [SeatType::SecondClass, SeatType::NoSeat]
        );
        assert_eq!(c.seats.no_seat, Waitlist);
        assert_eq!(
            (
                z.seats.deluxe_soft_sleeper,
                z.seats.soft_sleeper,
                z.seats.hard_sleeper,
                z.seats.hard_seat
            ),
            (Count(1), Many, Count(6), Many)
        );
        assert!(!t.can_buy && !t.waitlist_eligible);
        assert_eq!((t.seats.soft_seat, t.seats.hard_seat), (None, None));
        assert_eq!(
            (
                k.seats.soft_sleeper,
                k.seats.first_class_sleeper,
                k.seats.hard_sleeper,
                k.seats.second_class_sleeper
            ),
            (None, None, None, None)
        );
    }

    #[test]
    fn generates_unique_rows_and_rejects_bad_pipe_data() {
        let trains = sample_tickets_with_count("2026-12-02", 120);
        assert_eq!(trains.len(), 120);
        assert_eq!(
            trains
                .iter()
                .map(|train| &train.train_no)
                .collect::<HashSet<_>>()
                .len(),
            120
        );
        assert!(sample_tickets_with_count("2026-12-02", 0).is_empty());

        for (valid, malformed) in [
            ("|04:34|", "|04:60|"),
            ("|20261201|", "|20260230|"),
            ("|VNP|AOH|VNP|AOH|", "|VNP|AOH||AOH|"),
        ] {
            let row = ROWS[0].replacen(valid, malformed, 1);
            assert!(parse_train_row(&row, &HashMap::new(), "2026-12-02").is_none());
        }
    }
}
