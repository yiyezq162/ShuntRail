mod booking;
mod client;
mod parser;
pub mod protocol_map;
mod sample;
mod waitlist;

pub use booking::{
    CheckOrderResult, CompletedOrderLookup, ConfirmQueueOutcome, InitDcContext, PassengerSelection,
    QueueCountResult, ReconciliationOrderHistory, WaitOrderOutcome,
};
pub use client::{Client12306, RequestGate};
pub use parser::{
    extract_c_left_ticket_url, maintenance_ends_at_ms, maintenance_window_notice,
    parse_left_ticket_response, parse_station_name_js, search_stations, shift_train_date,
    today_cst_date, validate_not_past_date, validate_train_date,
};
pub use protocol_map::parse_train_row;
pub use sample::{sample_tickets, sample_tickets_with_count};

pub use waitlist::{
    WaitlistConfirmOutcome, WaitlistConfirmParams, WaitlistFaceCheck, WaitlistInitInfo,
    WaitlistQueueOutcome, WaitlistSecrets, WaitlistSuccessRate, waitlist_candidate_key,
    waitlist_secrets,
};

pub const LOGIN_PAGE: &str = "https://kyfw.12306.cn/otn/resources/login.html";
pub const RAILWAY_PAYMENT_PAGE_SCRIPT: &str = include_str!("rail_payment_page.js");

pub const ORDERS_PAGE: &str = "https://kyfw.12306.cn/otn/view/train_order.html";
