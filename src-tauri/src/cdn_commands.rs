use std::sync::Arc;

use core_engine::BookingEngine;
use core_model::{CdnDiscoveryReport, CdnPoolStatus, CdnProbeReport};
use tauri::State;

use crate::commands::AppState;

#[tauri::command]
#[specta::specta]
pub fn get_cdn_status(state: State<'_, AppState>) -> Result<CdnPoolStatus, String> {
    Ok(state.engine.cdn_status())
}

#[tauri::command]
#[specta::specta]
pub async fn set_cdn_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<CdnPoolStatus, String> {
    let engine = state.engine.clone();
    let status = tokio::task::spawn_blocking(move || engine.set_cdn_enabled(enabled))
        .await
        .map_err(|_| "无法更新 CDN 设置")?
        .map_err(|error| error.to_string())?;
    if enabled && status.prewarmed_count == 0 {
        tauri::async_runtime::spawn(BookingEngine::warm_cdn_in_background(Arc::downgrade(
            &state.engine,
        )));
    }
    Ok(status)
}

#[tauri::command]
#[specta::specta]
pub async fn discover_cdn_nodes(state: State<'_, AppState>) -> Result<CdnDiscoveryReport, String> {
    state
        .engine
        .discover_cdn_nodes()
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn probe_cdn_nodes(state: State<'_, AppState>) -> Result<CdnProbeReport, String> {
    state.engine.probe_cdn_nodes().await
}

#[tauri::command]
#[specta::specta]
pub async fn refresh_cdn_pool(state: State<'_, AppState>) -> Result<CdnPoolStatus, String> {
    state.engine.refresh_cdn_pool().await
}

#[tauri::command]
#[specta::specta]
pub async fn reset_cdn_breakers(state: State<'_, AppState>) -> Result<CdnPoolStatus, String> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.reset_cdn_breakers())
        .await
        .map_err(|_| "无法重置 CDN 熔断状态")?
        .map_err(|error| error.to_string())
}
