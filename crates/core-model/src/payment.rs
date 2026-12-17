use serde::{Deserialize, Serialize};
use specta::Type;

use crate::SeatType;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct AutoPaySettings {
    pub enabled: bool,
    pub reject_no_seat_pay: bool,
    pub max_single_amount_yuan: f64,
    pub max_task_total_yuan: f64,
    pub allowed_payment_methods: Vec<String>,
    pub selector_timeout_secs: u32,
    pub auto_trigger_on_lock: bool,
}

impl Default for AutoPaySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            reject_no_seat_pay: true,
            max_single_amount_yuan: 1000.0,
            max_task_total_yuan: 2000.0,
            allowed_payment_methods: ["余额宝", "余额", "花呗", "储蓄卡"]
                .map(str::to_owned)
                .into(),
            selector_timeout_secs: 15,
            auto_trigger_on_lock: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PayCredentialsStatus {
    pub backend: String,
    pub has_account: bool,
    pub account_masked: Option<String>,
    pub has_pay_password: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct PayWarmupStatus {
    pub completed: bool,
    pub updated_at_ms: Option<i64>,
    pub window_open: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PayOrderTarget {
    pub order_no: String,
    pub account_id: String,
    pub task_id: Option<String>,
    pub seat_type: Option<SeatType>,
    pub seat_label: String,
    pub amount_yuan: Option<f64>,
    pub explicit_user_selected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PayAuthorizationVerdict {
    pub allowed: bool,
    pub reasons: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum PayFlowPhase {
    #[default]
    Idle,
    Authorizing,
    HandingOffSession,
    Stage1Account,
    Stage2Cashier,
    Stage2Submitted,
    PostPayVerifying,
    PaidConfirmed,
    TakenOver,
    Blocked,
    Failed,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct PaySessionSnapshot {
    pub generation: u64,
    pub phase: PayFlowPhase,
    pub order_no: Option<String>,
    pub is_mock_test: bool,
    pub stage_detail: Option<String>,
    pub takeover_reason: Option<String>,
    #[serde(default)]
    pub banner_dismissed: bool,
    pub selected_method: Option<String>,
    pub observed_amount_yuan: Option<f64>,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PayEnvCheckItem {
    pub key: String,
    pub label: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PayEnvCheckReport {
    pub ready: bool,
    pub items: Vec<PayEnvCheckItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PostPayCheckOutcome {
    pub order_no: String,
    pub status: String,
    pub confirmed_paid: bool,
    pub still_unpaid: bool,
    pub message: String,
}
