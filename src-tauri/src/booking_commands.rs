use core_model::{
    OrderIntent, Passenger, ReconcileOutcome, TaskConfig, TaskRecord, TrainStop, UnpaidOrder,
};
use tauri::{AppHandle, State};

use crate::commands::AppState;

fn active_account(state: &AppState) -> Result<String, String> {
    state
        .engine
        .active_account_id()
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn fetch_passengers(state: State<'_, AppState>) -> Result<Vec<Passenger>, String> {
    let account = active_account(&state)?;
    state
        .engine
        .fetch_passengers(&account)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn get_cached_passengers(state: State<'_, AppState>) -> Result<Vec<Passenger>, String> {
    let Ok(account) = active_account(&state) else {
        return Ok(Vec::new());
    };
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || engine.cached_passengers(&account))
        .await
        .map_err(|_| "无法读取本机乘车人缓存".to_owned())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn query_train_stops(
    state: State<'_, AppState>,
    train_no: String,
    from_station: String,
    to_station: String,
    depart_date: String,
) -> Result<Vec<TrainStop>, String> {
    state
        .engine
        .query_train_stops(&train_no, &from_station, &to_station, &depart_date)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_tasks(state: State<'_, AppState>) -> Result<Vec<TaskRecord>, String> {
    let Ok(account) = active_account(&state) else {
        return Ok(Vec::new());
    };
    let mut tasks = state
        .engine
        .list_tasks()
        .map_err(|error| error.to_string())?;
    tasks.retain(|task| task.config.account_id == account);
    Ok(tasks)
}

#[tauri::command]
#[specta::specta]
pub async fn create_task(
    state: State<'_, AppState>,
    mut config: TaskConfig,
) -> Result<TaskRecord, String> {
    let active = active_account(&state)?;
    if config.account_id != "default" && config.account_id != active {
        return Err("该任务不属于当前登录的铁路账号".into());
    }
    config.account_id = active;
    state
        .engine
        .create_task(config)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn update_task(
    state: State<'_, AppState>,
    task_id: String,
    mut config: TaskConfig,
) -> Result<TaskRecord, String> {
    let active = active_account(&state)?;
    if config.account_id != "default" && config.account_id != active {
        return Err("该任务不属于当前登录的铁路账号".into());
    }
    config.account_id = active;
    state
        .engine
        .update_task(&task_id, config)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn delete_task(state: State<'_, AppState>, task_id: String) -> Result<(), String> {
    state
        .engine
        .delete_task(&task_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn start_task(
    app: AppHandle,
    state: State<'_, AppState>,
    task_id: String,
) -> Result<TaskRecord, String> {
    let task = state
        .engine
        .get_task(&task_id)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "任务不存在".to_owned())?;
    let started = state
        .engine
        .start_task(&task_id)
        .await
        .map_err(|error| error.to_string())?;
    if started.generation != task.generation {
        crate::payment_commands::spawn_payment_preflight(&app);
    }
    Ok(started)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_task(state: State<'_, AppState>, task_id: String) -> Result<TaskRecord, String> {
    state
        .engine
        .stop_task(&task_id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn stop_all_tasks(state: State<'_, AppState>) -> Result<u32, String> {
    state
        .engine
        .stop_all_tasks()
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn list_order_intents(
    state: State<'_, AppState>,
    limit: u32,
) -> Result<Vec<OrderIntent>, String> {
    let Ok(account) = active_account(&state) else {
        return Ok(Vec::new());
    };
    state
        .engine
        .list_account_order_intents(&account, limit)
        .map_err(|error| error.to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn reconcile_unknown_orders(
    state: State<'_, AppState>,
    account_id: Option<String>,
) -> Result<ReconcileOutcome, String> {
    let active = active_account(&state)?;
    let account = account_id.as_deref().unwrap_or(&active);
    state.engine.reconcile_unknown_orders(account).await
}

#[tauri::command]
#[specta::specta]
pub async fn query_unpaid_orders(state: State<'_, AppState>) -> Result<Vec<UnpaidOrder>, String> {
    let _session = state.session_update.lock().await;
    active_account(&state)?;
    state
        .engine
        .client()
        .query_unpaid_orders()
        .await
        .map_err(|error| error.to_string())
}
