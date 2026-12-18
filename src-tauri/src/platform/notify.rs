use core_notify::NotifyDispatcher;

#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn command_succeeded(command: &mut std::process::Command) -> bool {
    use std::process::Stdio;
    command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(target_os = "macos")]
pub fn dispatcher() -> Result<NotifyDispatcher, reqwest::Error> {
    use std::{process::Command, sync::Arc};

    let sound = Arc::new(|_| {
        command_succeeded(Command::new("/usr/bin/afplay").arg("/System/Library/Sounds/Glass.aiff"))
    });
    let native = Arc::new(|title: &str, body: &str, _| {
        let script = "on run argv\n display notification (item 2 of argv) with title (item 1 of argv)\nend run";
        command_succeeded(
            Command::new("/usr/bin/osascript")
                .arg("-e")
                .arg(script)
                .arg("--")
                .arg(title)
                .arg(body),
        )
    });
    NotifyDispatcher::new_with_status(Some(sound), Some(native))
}

#[cfg(target_os = "windows")]
pub fn dispatcher() -> Result<NotifyDispatcher, reqwest::Error> {
    use std::{os::windows::process::CommandExt, process::Command, sync::Arc};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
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
        command_succeeded(
            Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", SCRIPT])
                .env("SHUNTRAIL_NOTIFY_TITLE", title)
                .env("SHUNTRAIL_NOTIFY_BODY", body)
                .creation_flags(CREATE_NO_WINDOW),
        )
    });
    NotifyDispatcher::new_with_status(Some(sound), Some(native))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn dispatcher() -> Result<NotifyDispatcher, reqwest::Error> {
    NotifyDispatcher::new(None, None)
}

#[cfg(test)]
mod tests {
    use super::command_succeeded;
    use std::process::Command;

    #[test]
    fn command_requires_successful_spawn_and_exit() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!command_succeeded(&mut Command::new(
            dir.path().join("missing")
        )));
        for code in ["0", "7"] {
            #[cfg(unix)]
            let mut child = Command::new("/bin/sh");
            #[cfg(unix)]
            child.args(["-c", &format!("exit {code}")]);
            #[cfg(windows)]
            let mut child = Command::new("cmd.exe");
            #[cfg(windows)]
            child.args(["/D", "/C", "exit", code]);
            assert_eq!(command_succeeded(&mut child), code == "0");
        }
    }
}
