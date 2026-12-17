use core_notify::NotifyDispatcher;

#[cfg(target_os = "macos")]
pub fn dispatcher() -> Result<NotifyDispatcher, reqwest::Error> {
    use std::{
        process::{Command, Stdio},
        sync::Arc,
    };

    let sound = Arc::new(|_| {
        let _ = Command::new("/usr/bin/afplay")
            .arg("/System/Library/Sounds/Glass.aiff")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
    let native = Arc::new(|title: &str, body: &str, _| {
        let script = "on run argv\n display notification (item 2 of argv) with title (item 1 of argv)\nend run";
        let _ = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .arg("--")
            .arg(title)
            .arg(body)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
    NotifyDispatcher::new(Some(sound), Some(native))
}

#[cfg(target_os = "windows")]
pub fn dispatcher() -> Result<NotifyDispatcher, reqwest::Error> {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
        sync::Arc,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$icon = New-Object System.Windows.Forms.NotifyIcon
try {
    $icon.Icon = [System.Drawing.SystemIcons]::Application
    $icon.Visible = $true
    $icon.ShowBalloonTip(4000, $env:SHUNTRAIL_NOTIFY_TITLE, $env:SHUNTRAIL_NOTIFY_BODY,
        [System.Windows.Forms.ToolTipIcon]::Info)
    Start-Sleep -Seconds 3
} finally {
    $icon.Dispose()
}
"#;
    let sound = Arc::new(|_| super::focus::windows_alert_sound());
    let native = Arc::new(|title: &str, body: &str, _| {
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", SCRIPT])
            .env("SHUNTRAIL_NOTIFY_TITLE", title)
            .env("SHUNTRAIL_NOTIFY_BODY", body)
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
    NotifyDispatcher::new(Some(sound), Some(native))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn dispatcher() -> Result<NotifyDispatcher, reqwest::Error> {
    NotifyDispatcher::new(None, None)
}
