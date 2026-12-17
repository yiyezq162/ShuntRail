use serde::{Deserialize, Serialize};
use specta::Type;

pub const MAX_WAITLIST_COMBINATIONS: usize = 60;
pub const MAX_WAITLIST_DATES: usize = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum WaitlistState {
    #[default]
    None,
    Preparing,
    SubmittedPendingPrepay,
    PrepayUnknown,
    Active,
    Fulfilled,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum NormalWaitlistCoordination {
    #[default]
    NormalFirstFallbackWaitlist,
    WaitlistOnly,
    ParallelCancelWaitlistOnNormal,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct WaitlistConfig {
    pub enabled: bool,
    pub coordination: NormalWaitlistCoordination,
    pub max_prepay_yuan: Option<f64>,
    pub deadline_minutes_before_departure: u32,
    pub accept_new_train: bool,
}

impl WaitlistConfig {
    pub fn has_valid_deadline(&self) -> bool {
        (20..=1440).contains(&self.deadline_minutes_before_departure)
    }
}

impl Default for WaitlistConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            coordination: NormalWaitlistCoordination::default(),
            max_prepay_yuan: None,
            deadline_minutes_before_departure: 120,
            accept_new_train: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AlternativeGroup {
    pub id: String,
    pub name: String,
    pub stop_siblings_on_lock: bool,
    pub stop_siblings_on_waitlist: bool,
    pub created_at_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct StationExtensionCandidate {
    pub from_station: String,
    pub from_station_name: String,
    pub to_station: String,
    pub to_station_name: String,
    pub extra_cost_yuan: Option<f64>,
    #[serde(default)]
    pub boarding_date_offset_days: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct MultiStationStrategy {
    pub enabled: bool,
    pub max_extra_cost_yuan: Option<f64>,
    pub extensions: Vec<StationExtensionCandidate>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct PartialSubmitPolicy {
    pub enabled: bool,
    pub min_passengers: u32,
}

impl Default for PartialSubmitPolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            min_passengers: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct WaitlistOrderRoute {
    pub train_code: String,
    pub train_date: String,
    pub from_station: Option<String>,
    pub to_station: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct UnpaidWaitlistOrder {
    pub reserve_no: String,
    pub train_code: String,
    pub train_date: String,
    pub passenger_names: Vec<String>,
    pub prepay_yuan: Option<f64>,
    #[serde(default)]
    pub routes: Vec<WaitlistOrderRoute>,
    pub state: WaitlistState,
}
