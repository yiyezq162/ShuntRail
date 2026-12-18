use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    MultiStationStrategy, PartialSubmitPolicy, PurposeCode, SeatType, TaskState,
    UnpaidWaitlistOrder, WaitlistConfig, WaitlistState,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Passenger {
    pub id_key: String,
    pub name: String,
    pub id_type_code: String,
    pub id_no_masked: String,
    pub mobile_masked: String,
    pub passenger_type: PurposeCode,
    pub ticket_type_code: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SeatPreference {
    pub choose_seats: Vec<String>,
    pub quiet_carriage: bool,
}

fn default_account() -> String {
    "default".to_owned()
}
const fn default_interval() -> u32 {
    1000
}
const fn default_jitter() -> u32 {
    200
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TrainRoute {
    pub train_code: String,
    pub from_station: String,
    pub from_station_name: String,
    pub to_station: String,
    pub to_station_name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TaskConfig {
    pub name: String,
    #[serde(default = "default_account")]
    pub account_id: String,
    pub train_dates: Vec<String>,
    pub from_station: String,
    pub from_station_name: String,
    pub to_station: String,
    pub to_station_name: String,
    pub train_codes: Vec<String>,
    #[serde(default)]
    pub train_routes: Vec<TrainRoute>,
    #[serde(default)]
    pub departure_time_start: Option<String>,
    #[serde(default)]
    pub departure_time_end: Option<String>,
    #[serde(default)]
    pub train_types: Vec<String>,
    #[serde(default)]
    pub fallback_to_time_window: bool,
    #[serde(default)]
    pub watch_new_trains: bool,
    #[serde(default)]
    pub auto_enroll_new_trains: bool,
    pub seat_priorities: Vec<SeatType>,
    pub passengers: Vec<Passenger>,
    pub purpose_code: PurposeCode,
    pub reject_no_seat: bool,
    #[serde(default = "default_interval")]
    pub poll_interval_ms: u32,
    #[serde(default = "default_jitter")]
    pub jitter_ms: u32,
    pub sale_start_at_ms: Option<i64>,
    #[serde(default)]
    pub seat_preference: SeatPreference,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub waitlist: WaitlistConfig,
    #[serde(default)]
    pub multi_station: MultiStationStrategy,
    #[serde(default)]
    pub partial_submit: PartialSubmitPolicy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TaskRecord {
    pub id: String,
    pub group_id: Option<String>,
    pub config: TaskConfig,
    pub state: TaskState,
    pub generation: u64,
    pub last_order_no: Option<String>,
    #[serde(default)]
    pub waitlist_state: WaitlistState,
    #[serde(default)]
    pub last_waitlist_no: Option<String>,
    #[serde(default)]
    pub last_waitlist_success_rate: Option<String>,
    pub last_message: Option<String>,
    pub attempts: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl TaskRecord {
    pub fn has_live_waitlist(&self) -> bool {
        self.state == TaskState::WaitlistActive
            || matches!(
                self.waitlist_state,
                WaitlistState::SubmittedPendingPrepay
                    | WaitlistState::PrepayUnknown
                    | WaitlistState::Active
            )
            || (self.last_waitlist_no.is_some()
                && !matches!(
                    self.waitlist_state,
                    WaitlistState::Cancelled | WaitlistState::Failed | WaitlistState::Fulfilled
                ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum OrderIntentStatus {
    ConfirmSent,
    Queued,
    ConfirmedOrder,
    FailedTerminal,
    UnknownResult,
    ReconciledNoOrder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WaitlistOrderCandidate {
    pub train_code: String,
    pub train_date: String,
    pub seat_type: SeatType,
    #[serde(default)]
    pub from_station: Option<String>,
    #[serde(default)]
    pub to_station: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct VerifiedExtensionBase {
    pub train_date: String,
    pub from_station: String,
    pub to_station: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OrderIntent {
    pub id: String,
    pub task_id: String,
    pub account_id: String,
    pub intent_type: String,
    pub status: OrderIntentStatus,
    pub order_no: Option<String>,
    pub train_code: String,
    pub train_date: String,
    pub from_station: String,
    pub to_station: String,
    #[serde(default)]
    pub from_station_name: Option<String>,
    #[serde(default)]
    pub to_station_name: Option<String>,
    pub seat_type: SeatType,
    #[serde(default)]
    pub waitlist_candidates: Vec<WaitlistOrderCandidate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_extension_base: Option<VerifiedExtensionBase>,
    pub passenger_names: Vec<String>,
    pub reason: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UnpaidOrder {
    pub order_no: String,
    pub train_code: String,
    pub train_date: String,
    pub from_station_name: String,
    pub to_station_name: String,
    #[serde(default)]
    pub from_station_code: Option<String>,
    #[serde(default)]
    pub to_station_code: Option<String>,
    pub seat_type_name: String,
    pub passenger_names: Vec<String>,
    pub total_price: Option<String>,
    pub status_text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ReconcileOutcome {
    pub checked_intents: u32,
    pub resolved_orders: Vec<UnpaidOrder>,
    #[serde(default)]
    pub resolved_waitlist_orders: Vec<UnpaidWaitlistOrder>,
    pub cleared_intents: u32,
    pub still_unknown: u32,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EngineEvent {
    NewTrainsDetected {
        task_id: String,
        train_date: String,
        train_codes: Vec<String>,
    },
    SessionExpired {
        session_revision: u64,
    },
    TaskStateChanged {
        task_id: String,
        generation: u64,
        state: TaskState,
    },
    OrderLocked {
        task_id: String,
        order_no: String,
    },
    UnknownResultEntered {
        task_id: String,
        account_id: String,
    },
    WaitlistStateChanged {
        task_id: String,
        state: WaitlistState,
        reserve_no: Option<String>,
    },
    ReconciliationFinished {
        account_id: String,
        outcome: ReconcileOutcome,
    },
}
