mod cdn;
pub use cdn::*;

mod booking;
mod notification;
mod payment;
mod strategy;
pub use booking::*;
pub use notification::*;
pub use payment::*;
pub use strategy::*;

use std::{
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use specta::Type;
use thiserror::Error;

#[derive(Clone, Debug, Error)]
pub enum CoreError {
    #[error("{0}")]
    InvalidInput(&'static str),
    #[error("{0}")]
    InvalidData(&'static str),
    #[error("12306 已确认登录，但无法解析账号身份（{0}）")]
    AccountIdentity(String),
    #[error("{0}")]
    Rejected(&'static str),
    #[error("{0}")]
    Maintenance(&'static str),
    #[error("{0}: request failed")]
    Network(&'static str),
    #[error("{operation}: HTTP {status}")]
    Http {
        operation: &'static str,
        status: u16,
    },
}

pub fn unix_time_ms(time: SystemTime) -> i64 {
    let millis =
        |duration: std::time::Duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => millis(duration),
        Err(error) => -millis(error.duration()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Station {
    pub name: String,
    pub telecode: String,
    pub phonetic_full: String,
    pub phonetic_initials: String,
    pub code: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum PurposeCode {
    Adult,
    Student,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct TicketQueryParams {
    pub train_date: String,
    pub from_station: String,
    pub to_station: String,
    pub purpose_code: PurposeCode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub enum SeatType {
    BusinessClass,
    PremierClass,
    FirstClass,
    SecondClass,
    DeluxeSoftSleeper,
    SoftSleeper,
    FirstClassSleeper,
    HardSleeper,
    SecondClassSleeper,
    SoftSeat,
    HardSeat,
    NoSeat,
}

impl SeatType {
    pub const ALL: [Self; 12] = [
        Self::BusinessClass,
        Self::PremierClass,
        Self::FirstClass,
        Self::SecondClass,
        Self::DeluxeSoftSleeper,
        Self::SoftSleeper,
        Self::FirstClassSleeper,
        Self::HardSleeper,
        Self::SecondClassSleeper,
        Self::SoftSeat,
        Self::HardSeat,
        Self::NoSeat,
    ];

    pub const fn display_name_zh(self) -> &'static str {
        match self {
            Self::BusinessClass => "商务座",
            Self::PremierClass => "特等座",
            Self::FirstClass => "一等座",
            Self::SecondClass => "二等座",
            Self::DeluxeSoftSleeper => "高级软卧",
            Self::SoftSleeper => "软卧",
            Self::FirstClassSleeper => "一等卧",
            Self::HardSleeper => "硬卧",
            Self::SecondClassSleeper => "二等卧",
            Self::SoftSeat => "软座",
            Self::HardSeat => "硬座",
            Self::NoSeat => "无座",
        }
    }
}

impl fmt::Display for SeatType {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.display_name_zh())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum SeatAvailability {
    Many,
    Count(u32),
    #[default]
    None,
    Waitlist,
    NotOnSale,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SeatInventory {
    pub business_class: SeatAvailability,
    pub premier_class: SeatAvailability,
    pub first_class: SeatAvailability,
    pub second_class: SeatAvailability,
    pub deluxe_soft_sleeper: SeatAvailability,
    pub soft_sleeper: SeatAvailability,
    pub first_class_sleeper: SeatAvailability,
    pub hard_sleeper: SeatAvailability,
    pub second_class_sleeper: SeatAvailability,
    pub soft_seat: SeatAvailability,
    pub hard_seat: SeatAvailability,
    pub no_seat: SeatAvailability,
}

impl SeatInventory {
    pub fn get(&self, seat: SeatType) -> SeatAvailability {
        match seat {
            SeatType::BusinessClass => self.business_class,
            SeatType::PremierClass => self.premier_class,
            SeatType::FirstClass => self.first_class,
            SeatType::SecondClass => self.second_class,
            SeatType::DeluxeSoftSleeper => self.deluxe_soft_sleeper,
            SeatType::SoftSleeper => self.soft_sleeper,
            SeatType::FirstClassSleeper => self.first_class_sleeper,
            SeatType::HardSleeper => self.hard_sleeper,
            SeatType::SecondClassSleeper => self.second_class_sleeper,
            SeatType::SoftSeat => self.soft_seat,
            SeatType::HardSeat => self.hard_seat,
            SeatType::NoSeat => self.no_seat,
        }
    }

    pub fn set(&mut self, seat: SeatType, availability: SeatAvailability) {
        match seat {
            SeatType::BusinessClass => self.business_class = availability,
            SeatType::PremierClass => self.premier_class = availability,
            SeatType::FirstClass => self.first_class = availability,
            SeatType::SecondClass => self.second_class = availability,
            SeatType::DeluxeSoftSleeper => self.deluxe_soft_sleeper = availability,
            SeatType::SoftSleeper => self.soft_sleeper = availability,
            SeatType::FirstClassSleeper => self.first_class_sleeper = availability,
            SeatType::HardSleeper => self.hard_sleeper = availability,
            SeatType::SecondClassSleeper => self.second_class_sleeper = availability,
            SeatType::SoftSeat => self.soft_seat = availability,
            SeatType::HardSeat => self.hard_seat = availability,
            SeatType::NoSeat => self.no_seat = availability,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct SeatPriceInventory {
    pub business_class: Option<f64>,
    pub premier_class: Option<f64>,
    pub first_class: Option<f64>,
    pub second_class: Option<f64>,
    pub deluxe_soft_sleeper: Option<f64>,
    pub soft_sleeper: Option<f64>,
    pub first_class_sleeper: Option<f64>,
    pub hard_sleeper: Option<f64>,
    pub second_class_sleeper: Option<f64>,
    pub soft_seat: Option<f64>,
    pub hard_seat: Option<f64>,
    pub no_seat: Option<f64>,
}

impl SeatPriceInventory {
    /// A seat type can have multiple quoted fares. Keep its lowest displayed fare.
    pub fn record_price(&mut self, seat: SeatType, price_yuan: f64) {
        let price = match seat {
            SeatType::BusinessClass => &mut self.business_class,
            SeatType::PremierClass => &mut self.premier_class,
            SeatType::FirstClass => &mut self.first_class,
            SeatType::SecondClass => &mut self.second_class,
            SeatType::DeluxeSoftSleeper => &mut self.deluxe_soft_sleeper,
            SeatType::SoftSleeper => &mut self.soft_sleeper,
            SeatType::FirstClassSleeper => &mut self.first_class_sleeper,
            SeatType::HardSleeper => &mut self.hard_sleeper,
            SeatType::SecondClassSleeper => &mut self.second_class_sleeper,
            SeatType::SoftSeat => &mut self.soft_seat,
            SeatType::HardSeat => &mut self.hard_seat,
            SeatType::NoSeat => &mut self.no_seat,
        };
        *price = Some(price.map_or(price_yuan, |existing| existing.min(price_yuan)));
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct TrainTicket {
    pub secret_str: String,
    pub button_text: String,
    pub can_buy: bool,
    #[serde(default)]
    pub not_on_sale: bool,
    #[serde(default)]
    pub sale_start_at_ms: Option<i64>,
    pub train_no: String,
    pub train_code: String,
    pub start_station_code: String,
    pub end_station_code: String,
    pub from_station_code: String,
    pub from_station_name: String,
    pub to_station_code: String,
    pub to_station_name: String,
    pub is_start_station: bool,
    pub is_end_station: bool,
    pub start_time: String,
    pub arrive_time: String,
    pub duration: String,
    pub duration_minutes: u32,
    pub left_ticket: String,
    pub train_start_date: String,
    pub query_date: String,
    pub location_code: String,
    pub supported_seats: Vec<SeatType>,
    pub waitlist_eligible: bool,
    pub waitlist_blocked_seats: Vec<SeatType>,
    pub seats: SeatInventory,
    #[serde(default)]
    pub seat_prices: SeatPriceInventory,
    #[serde(default)]
    pub min_price_yuan: Option<f64>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct TicketQueryResult {
    pub trains: Vec<TrainTicket>,
    pub query_path: String,
    pub elapsed_ms: u32,
    pub server_time_ms: Option<i64>,
    pub is_sample: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TrainStop {
    pub station_no: String,
    pub station_name: String,
    pub station_code: Option<String>,
    pub arrive_time: String,
    pub start_time: String,
    pub stopover_time: String,
    pub is_enabled: bool,
    pub boarding_date_offset_days: i8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionStatus {
    pub logged_in: bool,
    #[serde(default)]
    pub login_window_open: bool,
    #[serde(default)]
    pub account_id: Option<String>,
    pub cookie_count: u32,
    pub http_only_count: u32,
    pub last_checked_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum TaskState {
    #[default]
    Idle,
    Monitoring,
    Paused,
    LockedPendingPay,
    WaitlistActive,
    NeedsTakeover,
    UnknownResult,
    Completed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Success,
    Debug,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct LogEntry {
    pub id: u64,
    pub ts_ms: i64,
    pub level: LogLevel,
    pub source: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ClockStatus {
    pub offset_ms: i64,
    pub rtt_ms: Option<u32>,
    pub synced_at_ms: Option<i64>,
    pub synced: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AppStatusSnapshot {
    pub platform: String,
    pub os_version: Option<String>,
    pub profile_supported: bool,
    pub session: SessionStatus,
    pub clock: ClockStatus,
    pub query_path: Option<String>,
    pub station_count: u32,
    pub task_state: TaskState,
    #[serde(default)]
    pub maintenance_notice: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_accessors_and_display_cover_every_seat() {
        let mut inventory = SeatInventory::default();
        let labels = [
            "商务座",
            "特等座",
            "一等座",
            "二等座",
            "高级软卧",
            "软卧",
            "一等卧",
            "硬卧",
            "二等卧",
            "软座",
            "硬座",
            "无座",
        ];
        for (index, (seat, label)) in SeatType::ALL.into_iter().zip(labels).enumerate() {
            assert_eq!(inventory.get(seat), SeatAvailability::None);
            inventory.set(seat, SeatAvailability::Count(index as u32 + 1));
            assert_eq!(seat.display_name_zh(), label);
            assert_eq!(seat.to_string(), label);
        }
        for (index, seat) in SeatType::ALL.into_iter().enumerate() {
            assert_eq!(
                inventory.get(seat),
                SeatAvailability::Count(index as u32 + 1)
            );
        }
    }
}
