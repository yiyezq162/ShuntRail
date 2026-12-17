use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CdnNodeSource {
    Ecs,
    SystemDns,
    Seed,
    History,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum CdnNodeHealth {
    Untested,
    Healthy,
    Prewarmed,
    CoolingDown,
    Unhealthy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct CdnNodeSnapshot {
    pub ip: String,
    pub source: CdnNodeSource,
    pub health: CdnNodeHealth,
    pub ewma_ms: Option<f64>,
    pub success_count: u64,
    pub fail_count: u64,
    pub consecutive_failures: u32,
    pub circuit_until_ms: Option<i64>,
    pub last_checked_at_ms: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CdnPoolStatus {
    pub enabled: bool,
    pub total_candidates: u32,
    pub healthy_count: u32,
    pub prewarmed_count: u32,
    pub cooling_down_count: u32,
    pub active_top_n: u32,
    pub write_route_policy: String,
    pub nodes: Vec<CdnNodeSnapshot>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct CdnDiscoveryReport {
    pub ecs_discovered: u32,
    pub system_dns_discovered: u32,
    pub seed_count: u32,
    pub history_count: u32,
    pub total_unique: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct CdnProbeReport {
    pub probed: u32,
    pub healthy: u32,
    pub prewarmed: u32,
    pub failed: u32,
    pub rate_limited: u32,
    pub elapsed_ms: u32,
}
