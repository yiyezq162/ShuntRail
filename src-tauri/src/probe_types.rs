// Describe the Phase 0 wire types without touching the platform modules.
#![allow(dead_code)]

use std::collections::BTreeSet;

use serde::Serialize;
use specta::Type;

#[derive(Type)]
#[specta(remote = crate::platform::OsProfileSupport)]
struct OsProfileSupport {
    platform: &'static str,
    version: Option<String>,
    minimum_major: u32,
    supported: bool,
}

#[derive(Type)]
#[specta(remote = crate::platform::RedactedCookieSummary)]
struct RedactedCookieSummary {
    name: String,
    domain: Option<String>,
    path: Option<String>,
    http_only: bool,
    secure: bool,
    same_site: Option<String>,
    has_expiry: bool,
}

#[derive(Type)]
#[specta(remote = crate::platform::cookie::CookieHandoffReport)]
struct CookieHandoffReport {
    passed: bool,
    attempted: usize,
    verified: usize,
    missing_names: BTreeSet<String>,
    profile_marker_preserved: Option<bool>,
}

#[derive(Type)]
#[specta(remote = crate::platform::secret::KeychainReport)]
struct KeychainReport {
    backend: &'static str,
    status: &'static str,
    elapsed_ms: u128,
}

#[derive(Type, Serialize)]
#[specta(remote = crate::pay::probe::PayMonitorStatus)]
#[serde(tag = "status", rename_all = "snake_case")]
enum PayMonitorStatus {
    Idle,
    Monitoring,
    TakenOver { reason: String },
}

#[derive(Type, Serialize)]
#[specta(remote = crate::pay::probe::PayMonitorSnapshot)]
struct PayMonitorSnapshot {
    generation: u64,
    #[serde(flatten)]
    status: crate::pay::probe::PayMonitorStatus,
}
