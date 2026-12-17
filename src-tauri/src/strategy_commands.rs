use std::time::SystemTime;

use core_engine::StorageError;
use core_model::{
    AlternativeGroup, NotifyDispatchReport, NotifyEvent, NotifyEventKind, NotifyPriority,
    NotifySecretsStatus, NotifySettings, unix_time_ms,
};
use tauri::State;

use crate::{commands::AppState, platform::secret::KeyringSecretStore};

#[tauri::command]
#[specta::specta]
pub async fn list_alternative_groups(
    state: State<'_, AppState>,
) -> Result<Vec<AlternativeGroup>, String> {
    state
        .engine
        .list_alternative_groups()
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn create_alternative_group(
    state: State<'_, AppState>,
    name: String,
    stop_siblings_on_lock: bool,
    stop_siblings_on_waitlist: bool,
) -> Result<AlternativeGroup, String> {
    state
        .engine
        .create_alternative_group(name, stop_siblings_on_lock, stop_siblings_on_waitlist)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_alternative_group(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<(), String> {
    state
        .engine
        .delete_alternative_group(&group_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_notify_settings(state: State<'_, AppState>) -> Result<NotifySettings, String> {
    state
        .database(|storage| KeyringSecretStore.migrate_notify_settings(storage))
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn save_notify_settings(
    state: State<'_, AppState>,
    mut settings: NotifySettings,
) -> Result<NotifySettings, String> {
    let secrets = settings.take_secrets();
    state
        .database(move |storage| {
            let store = KeyringSecretStore;
            store.migrate_notify_settings(storage)?;
            store
                .save_notify_secrets(&secrets)
                .map_err(|error| StorageError::Conflict(error.0))?;
            storage.save_notify_settings(&settings)?;
            Ok(settings)
        })
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn get_notify_secrets_status(
    state: State<'_, AppState>,
) -> Result<NotifySecretsStatus, String> {
    state
        .database(|storage| {
            let store = KeyringSecretStore;
            store.migrate_notify_settings(storage)?;
            store
                .notify_secrets_status()
                .map_err(|error| StorageError::Conflict(error.0))
        })
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn clear_notify_secret(
    state: State<'_, AppState>,
    channel: String,
) -> Result<NotifySecretsStatus, String> {
    state
        .database(move |storage| {
            let store = KeyringSecretStore;
            store.migrate_notify_settings(storage)?;
            store
                .clear_notify_secret(&channel)
                .map_err(|error| StorageError::Conflict(error.0))?;
            store
                .notify_secrets_status()
                .map_err(|error| StorageError::Conflict(error.0))
        })
        .await
}

#[tauri::command]
#[specta::specta]
pub async fn test_notify_channels(
    state: State<'_, AppState>,
    mut settings: NotifySettings,
) -> Result<NotifyDispatchReport, String> {
    let secrets = settings.take_secrets();
    let ts_ms = unix_time_ms(SystemTime::now());
    Ok(state
        .notifier
        .dispatch_with_secrets(
            settings,
            secrets,
            NotifyEvent {
                event_key: format!("test:{ts_ms}"),
                kind: NotifyEventKind::Test,
                priority: NotifyPriority::Normal,
                title: "ShuntRail 测试通知".into(),
                body: "这是一条通知渠道测试消息。".into(),
                ts_ms,
            },
        )
        .await)
}
