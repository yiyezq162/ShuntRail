#[cfg(target_os = "windows")]
use tauri::Manager;
use tauri::{AppHandle, WebviewWindowBuilder, Wry};

#[cfg(not(target_os = "windows"))]
use super::SHARED_USER_AGENT;
use super::{OsProfileSupport, ProfileKind};
use crate::{ProbeError, Result};

pub fn apply_persistent_profile<'a>(
    builder: WebviewWindowBuilder<'a, Wry, AppHandle>,
    _app: &AppHandle,
    kind: ProfileKind,
) -> Result<WebviewWindowBuilder<'a, Wry, AppHandle>> {
    if !check_os_profile_support().supported {
        return Err(ProbeError(
            "Persistent profiles require macOS 14+ or WebView2 Runtime 101+.",
        ));
    }

    let builder = builder.profile_identifier(kind.id()).incognito(false);
    #[cfg(not(target_os = "windows"))]
    let builder = builder.user_agent(SHARED_USER_AGENT);

    #[cfg(target_os = "windows")]
    let builder = builder.data_directory(
        _app.path()
            .app_local_data_dir()
            .map_err(|_| ProbeError("Could not resolve the WebView2 data directory."))?
            .join("webview2"),
    );

    Ok(builder)
}

pub fn check_os_profile_support() -> OsProfileSupport {
    #[cfg(target_os = "macos")]
    let (platform, version, minimum_major) = (
        "macOS",
        std::process::Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|version| version.trim().to_owned()),
        14,
    );

    // Tauri's named profiles require WebView2 Runtime 101 or newer.
    #[cfg(target_os = "windows")]
    let (platform, version, minimum_major) = ("WebView2", tauri::webview_version().ok(), 101);

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let (platform, version, minimum_major) = (std::env::consts::OS, None::<String>, 1);

    let supported = version
        .as_deref()
        .and_then(|version| version.split('.').next()?.parse::<u32>().ok())
        .is_some_and(|major| major >= minimum_major);
    OsProfileSupport {
        platform,
        version,
        minimum_major,
        supported,
    }
}
