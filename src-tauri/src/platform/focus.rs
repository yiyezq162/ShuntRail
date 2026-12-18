use tauri::{AppHandle, WebviewWindow};

pub fn bring_window_to_front_takeover(_app: &AppHandle, window: &WebviewWindow) -> bool {
    #[cfg(target_os = "macos")]
    let _ = _app.show();

    // Attempt every operation so a failure to raise the window can still get attention.
    let shown = window.show().is_ok();
    let restored = window.unminimize().is_ok();
    let focused = window.set_focus().is_ok();
    let pinned = window.set_always_on_top(true).is_ok();

    #[cfg(target_os = "windows")]
    let _ = window.request_user_attention(Some(tauri::UserAttentionType::Critical));

    shown && restored && focused && pinned
}

pub fn play_takeover_alert_sound() {
    #[cfg(target_os = "macos")]
    tauri::async_runtime::spawn_blocking(|| {
        use std::process::{Command, Stdio};

        let _ = Command::new("/usr/bin/afplay")
            .arg("/System/Library/Sounds/Glass.aiff")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });

    #[cfg(target_os = "windows")]
    let _ = windows_alert_sound();
}

#[cfg(target_os = "windows")]
pub(super) fn windows_alert_sound() -> bool {
    use windows_sys::Win32::{
        System::Diagnostics::Debug::MessageBeep, UI::WindowsAndMessaging::MB_ICONEXCLAMATION,
    };

    // MessageBeep takes a constant and queues playback asynchronously.
    unsafe { MessageBeep(MB_ICONEXCLAMATION) != 0 }
}
