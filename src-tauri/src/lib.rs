mod booking_commands;
mod cdn_commands;
mod commands;
mod local_probe_server;
mod log_hub;
mod pay;
mod payment_commands;
mod platform;
mod probe;
mod probe_types;
mod strategy_commands;
mod update_commands;

use serde::{Serialize, Serializer};
use tauri::Manager;
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
struct ProbeError(&'static str);

impl Serialize for ProbeError {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl specta::Type for ProbeError {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <String as specta::Type>::definition(types)
    }
}

type Result<T> = std::result::Result<T, ProbeError>;

fn bindings_builder() -> tauri_specta::Builder<tauri::Wry> {
    tauri_specta::Builder::<tauri::Wry>::new()
        .commands(tauri_specta::collect_commands![
            commands::get_app_status,
            cdn_commands::get_cdn_status,
            cdn_commands::set_cdn_enabled,
            cdn_commands::discover_cdn_nodes,
            cdn_commands::probe_cdn_nodes,
            cdn_commands::refresh_cdn_pool,
            cdn_commands::reset_cdn_breakers,
            commands::load_stations,
            commands::search_stations,
            commands::query_tickets,
            commands::load_sample_tickets,
            commands::sync_server_clock,
            commands::open_login_window,
            commands::sync_login_session,
            commands::logout_session,
            commands::subscribe_logs,
            commands::export_diagnostic_logs,
            booking_commands::fetch_passengers,
            booking_commands::get_cached_passengers,
            booking_commands::query_train_stops,
            booking_commands::list_tasks,
            booking_commands::create_task,
            booking_commands::update_task,
            booking_commands::delete_task,
            booking_commands::start_task,
            booking_commands::stop_task,
            booking_commands::stop_all_tasks,
            booking_commands::list_order_intents,
            booking_commands::reconcile_unknown_orders,
            booking_commands::query_unpaid_orders,
            strategy_commands::list_alternative_groups,
            strategy_commands::create_alternative_group,
            strategy_commands::delete_alternative_group,
            strategy_commands::get_notify_settings,
            strategy_commands::save_notify_settings,
            strategy_commands::get_notify_secrets_status,
            strategy_commands::clear_notify_secret,
            strategy_commands::test_notify_channels,
            probe::test_keychain_roundtrip,
            probe::get_env_diagnostics,
            probe::open_login_probe_window,
            probe::extract_login_cookies,
            probe::open_pay_window,
            probe::handoff_login_to_pay,
            probe::start_pay_risk_monitor,
            probe::stop_pay_risk_monitor,
            probe::get_pay_monitor_status,
            payment_commands::get_auto_pay_settings,
            payment_commands::save_auto_pay_settings,
            payment_commands::get_pay_credentials_status,
            payment_commands::save_pay_credentials,
            payment_commands::delete_pay_credentials,
            payment_commands::check_pay_environment,
            payment_commands::get_pay_session_snapshot,
            payment_commands::start_auto_pay_for_order,
            payment_commands::run_mock_cashier_pay_test,
            payment_commands::run_offline_rehearsal,
            payment_commands::open_pay_warmup_window,
            payment_commands::get_pay_warmup_status,
            payment_commands::trigger_manual_pay_takeover,
            payment_commands::dismiss_pay_takeover,
            payment_commands::focus_pay_window,
            payment_commands::verify_post_pay_order,
            payment_commands::dismiss_cancelled_order,
            update_commands::check_app_update,
            update_commands::download_and_install_update,
        ])
        .typ::<core_model::SeatType>()
        .typ::<core_model::EngineEvent>()
        .typ::<core_model::NotifyEventKind>()
        .typ::<core_model::PayAuthorizationVerdict>()
        // Epoch milliseconds and incremental log IDs stay within JS's safe integer range.
        .dangerously_cast_bigints_to_number()
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter("off,shuntrail_tauri=info")
        .init();

    let bindings = bindings_builder();
    let commands = bindings.invoke_handler();
    tauri::Builder::default()
        .setup(|app| {
            let data_dir = app.path().app_local_data_dir()?;
            let state = match commands::AppState::open(&data_dir.join("shuntrail.db"), app.handle())
            {
                Ok(state) => state,
                Err(error) if error.is::<commands::InstanceAlreadyRunning>() => {
                    eprintln!("{error}");
                    app.handle().exit(1);
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            let port = local_probe_server::start()?;
            app.manage(probe::ProbeState::new(port));
            app.manage(state);
            app.state::<commands::AppState>().start_background_tasks();
            Ok(())
        })
        .on_page_load(|webview, payload| {
            if webview.label() == "main"
                && matches!(payload.event(), tauri::webview::PageLoadEvent::Started)
                && let Some(state) = webview.try_state::<commands::AppState>()
            {
                state.clear_log_subscribers();
            }
        })
        .invoke_handler(move |invoke| {
            if invoke.message.webview().label() != "main" {
                invoke
                    .resolver
                    .reject("Only the main window can invoke commands.");
                return true;
            }
            commands(invoke)
        })
        .build(tauri::generate_context!())
        .expect("ShuntRail could not start")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit)
                && let Some(state) = app.try_state::<commands::AppState>()
                && state.engine.persist_cdn_scores().is_err()
            {
                tracing::warn!("退出时无法保存 CDN 节点评分");
            }
        });
}

#[cfg(test)]
mod tests {
    #[test]
    fn export_typescript_bindings() {
        let path = std::env::var_os("SHUNTRAIL_BINDINGS_TEST_OUTPUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/bindings.ts")
            });
        super::bindings_builder()
            .export(specta_typescript::Typescript::default(), &path)
            .expect("export ShuntRail command bindings");
        let generated = std::fs::read_to_string(path).expect("read generated bindings");
        for declaration in [
            "getCachedPassengers:",
            "account_id?: string | null",
            "login_window_open: boolean",
            "banner_dismissed?: boolean",
            "export type WaitlistOrderRoute",
            "queryTrainStops:",
            "export type TrainStop",
            "watch_new_trains:",
            "auto_enroll_new_trains:",
            "last_waitlist_success_rate:",
            "maintenance_notice:",
            "not_on_sale:",
            "sale_start_at_ms:",
            "\"NotOnSale\"",
            "exportDiagnosticLogs:",
            r#"export type PurposeCode = "Adult" | "Student";"#,
            r#"export type SeatType = "BusinessClass""#,
            "second_class: SeatAvailability",
            "supported_seats: SeatType[]",
            "waitlist_eligible: boolean",
            "waitlist_blocked_seats: SeatType[]",
            "phonetic_full: string",
            "phonetic_initials: string",
            "export type AutoPaySettings",
            "export type PayCredentialsStatus",
            "export type PayWarmupStatus",
            "getPayWarmupStatus:",
            "export type PaySessionSnapshot",
            "export type PostPayCheckOutcome",
            "dismissCancelledOrder:",
            "dismissPayTakeover:",
            "runMockCashierPayTest:",
            "runOfflineRehearsal:",
            "export type SeatPriceInventory",
            "seat_prices: SeatPriceInventory",
            "min_price_yuan: number | null",
            "openPayWarmupWindow:",
            "getNotifySecretsStatus:",
            "clearNotifySecret:",
            "export type NotifySecretsStatus",
            "getCdnStatus:",
            "setCdnEnabled:",
            "discoverCdnNodes:",
            "probeCdnNodes:",
            "refreshCdnPool:",
            "resetCdnBreakers:",
            "export type CdnPoolStatus",
            r#""Stage2Submitted""#,
            "startAutoPayForOrder:",
            "checkAppUpdate:",
            "downloadAndInstallUpdate:",
            "export type AppUpdateInfo",
            "export type AppUpdateProgress",
        ] {
            assert!(
                generated.contains(declaration),
                "missing binding: {declaration}"
            );
        }
    }
}
