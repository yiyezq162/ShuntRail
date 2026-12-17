use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

use core_model::{LogEntry, LogLevel, unix_time_ms};
use regex::Regex;
use tauri::ipc::Channel;
use time::{OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description};

const HISTORY_LIMIT: usize = 500;
const FILE_LIMIT: u64 = 2 * 1024 * 1024;
const FILE_NAME: &str = "shuntrail.log";
const BACKUP_NAME: &str = "shuntrail.log.1";
static SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r#"(?ix) (?:https?://|\bbearer\s+|\b[a-z0-9._%+\-]+@[a-z0-9.\-]+\.[a-z]{2,}\b)
       | (?:cookie|authorization|passwd|password|token|secret(?:_?str)?|account|device_key|api_key|passenger_id_no|id_no|mobile(?:_no)?|allEncStr|支付密码|证件号码|手机号|支付宝账号)
         ["']?\s*[:=：]"#,
).expect("valid sensitive field pattern")
});
static PRIVATE_NUMBERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9]{11,}[Xx]?|(?-u:\b)[0-9]{6}(?-u:\b)").expect("valid private number pattern")
});

#[derive(Default)]
pub struct LogHub(Mutex<LogState>);

#[derive(Default)]
struct LogState {
    recent: VecDeque<LogEntry>,
    subscribers: Vec<Channel<LogEntry>>,
    next_id: u64,
    file_path: Option<PathBuf>,
}

impl LogHub {
    pub fn open(folder: &Path) -> io::Result<Self> {
        fs::create_dir_all(folder)?;
        let path = folder.join(FILE_NAME);
        open_log(&path)?;
        Ok(Self(Mutex::new(LogState {
            file_path: Some(path),
            ..Default::default()
        })))
    }

    pub fn record(&self, level: LogLevel, source: &'static str, message: impl Into<String>) {
        let mut state = self.0.lock().expect("log hub lock");
        state.next_id += 1;
        let entry = LogEntry {
            id: state.next_id,
            ts_ms: unix_time_ms(SystemTime::now()),
            level,
            source: source.into(),
            message: sanitize(&message.into()),
        };
        if let Some(path) = &state.file_path
            && append_log(path, &format_entry(&entry)).is_err()
        {
            tracing::warn!("无法写入本地诊断日志");
        }
        if state.recent.len() == HISTORY_LIMIT {
            state.recent.pop_front();
        }
        state.recent.push_back(entry.clone());
        state
            .subscribers
            .retain(|channel| channel.send(entry.clone()).is_ok());
    }

    pub fn clear_subscribers(&self) {
        self.0.lock().expect("log hub lock").subscribers.clear();
    }

    pub fn subscribe(&self, channel: Channel<LogEntry>) -> Vec<LogEntry> {
        let mut state = self.0.lock().expect("log hub lock");
        state
            .subscribers
            .retain(|existing| existing.id() != channel.id());
        state.subscribers.push(channel);
        // IDs let consumers merge the replay with any live delivery before the invoke resolves.
        state.recent.iter().cloned().collect()
    }

    pub fn export(&self, folder: &Path) -> io::Result<PathBuf> {
        let state = self.0.lock().expect("log hub lock");
        let previous = read_log(&folder.join(BACKUP_NAME))?;
        let current = read_log(&folder.join(FILE_NAME))?;
        let persisted: HashSet<_> = previous.lines().chain(current.lines()).collect();
        let now = OffsetDateTime::now_utc()
            .format(format_description!(
                "[year][month][day]-[hour][minute][second]"
            ))
            .map_err(io::Error::other)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut suffix = 0_u64;
        let (path, mut file) = loop {
            let name = if suffix == 0 {
                format!("shuntrail-logs-{now}.log")
            } else {
                format!("shuntrail-logs-{now}-{suffix}.log")
            };
            let path = folder.join(name);
            match options.open(&path) {
                Ok(file) => break (path, file),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => suffix += 1,
                Err(error) => return Err(error),
            }
        };
        for line in previous.lines().chain(current.lines()) {
            writeln!(file, "{}", sanitize(line))?;
        }
        for entry in &state.recent {
            let line = format_entry(entry);
            if !persisted.contains(line.trim_end_matches('\n')) {
                writeln!(file, "{}", sanitize(line.trim_end_matches('\n')))?;
            }
        }
        file.flush()?;
        Ok(path)
    }
}

fn sanitize(message: &str) -> String {
    if SENSITIVE.is_match(message) {
        return "日志含敏感字段，内容已隐藏".into();
    }
    PRIVATE_NUMBERS
        .replace_all(message, "[已隐藏]")
        .chars()
        .take(4096)
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

fn format_entry(entry: &LogEntry) -> String {
    let timestamp = OffsetDateTime::from_unix_timestamp_nanos(i128::from(entry.ts_ms) * 1_000_000)
        .ok()
        .and_then(|time| time.format(&Rfc3339).ok())
        .unwrap_or_else(|| entry.ts_ms.to_string());
    let level = match entry.level {
        LogLevel::Info => "INFO",
        LogLevel::Warn => "WARN",
        LogLevel::Error => "ERROR",
        LogLevel::Success => "SUCCESS",
        LogLevel::Debug => "DEBUG",
    };
    format!(
        "[{timestamp}] [{level}] [{}] {}\n",
        entry.source, entry.message
    )
}

fn open_log(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn append_log(path: &Path, line: &str) -> io::Result<()> {
    if path
        .metadata()
        .is_ok_and(|file| file.len() + line.len() as u64 > FILE_LIMIT)
    {
        let backup = path.with_file_name(BACKUP_NAME);
        match fs::remove_file(&backup) {
            Ok(()) => (),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        fs::rename(path, backup)?;
    }
    open_log(path)?.write_all(line.as_bytes())
}

fn read_log(path: &Path) -> io::Result<String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => fs::read_to_string(path),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "诊断日志来源不是普通文件",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn repeated_export_is_unique_and_rechecks_persisted_line_sensitivity() {
        let folder = tempfile::tempdir().unwrap();
        let hub = LogHub::open(folder.path()).unwrap();
        fs::write(
            folder.path().join(FILE_NAME),
            "早期记录\nCookie: fixture-value\n",
        )
        .unwrap();
        let first = hub.export(folder.path()).unwrap();
        let second = hub.export(folder.path()).unwrap();
        assert_ne!(first, second);
        let exported = fs::read_to_string(first).unwrap();
        assert!(exported.contains("早期记录"));
        assert!(!exported.contains("fixture-value"));
    }

    #[cfg(unix)]
    #[test]
    fn export_rejects_symlink_sources_and_never_writes_through_destination_links() {
        use std::os::unix::fs::symlink;

        let folder = tempfile::tempdir().unwrap();
        let hub = LogHub::open(folder.path()).unwrap();
        let target = folder.path().join("unrelated");
        fs::write(&target, "保留原内容").unwrap();
        let previous = folder.path().join(BACKUP_NAME);
        symlink(&target, &previous).unwrap();
        assert_eq!(
            hub.export(folder.path()).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        fs::remove_file(previous).unwrap();

        let now = OffsetDateTime::now_utc();
        for delta in 0..=2 {
            let stamp = (now + time::Duration::seconds(delta))
                .format(format_description!(
                    "[year][month][day]-[hour][minute][second]"
                ))
                .unwrap();
            symlink(
                &target,
                folder.path().join(format!("shuntrail-logs-{stamp}.log")),
            )
            .unwrap();
        }
        assert!(
            hub.export(folder.path())
                .unwrap()
                .symlink_metadata()
                .unwrap()
                .is_file()
        );
        assert_eq!(fs::read_to_string(target).unwrap(), "保留原内容");
    }

    #[test]
    fn disk_rotation_and_export_preserve_recent_sanitized_logs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let hub = LogHub::open(dir.path()).unwrap();
        let seed = "earlier".repeat(FILE_LIMIT as usize / 7);
        fs::write(&path, format!("{seed}\n")).unwrap();
        hub.record(
            LogLevel::Warn,
            "session",
            "Cookie: test-cookie; password=654321",
        );
        hub.record(
            LogLevel::Info,
            "payment",
            "证件 11010520000101123X 手机 13800138000\n支付检查",
        );
        let backup = dir.path().join(BACKUP_NAME);
        assert!(backup.exists());
        assert!(path.metadata().unwrap().len() < FILE_LIMIT);
        let active = read_log(&path).unwrap();
        let export = hub.export(dir.path()).unwrap();
        assert!(export.is_absolute());
        assert!(
            export
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("shuntrail-logs-")
        );
        let exported = read_log(&export).unwrap();
        assert!(exported.starts_with("earlier"));
        assert!(active.contains("[WARN] [session] 日志含敏感字段，内容已隐藏"));
        assert!(active.contains("[INFO] [payment] 证件 [已隐藏] 手机 [已隐藏] 支付检查"));
        assert_eq!(exported.matches("支付检查").count(), 1);
        for secret in ["test-cookie", "654321", "11010520000101123X", "13800138000"] {
            assert!(!active.contains(secret) && !exported.contains(secret));
        }
    }

    #[test]
    fn subscription_gets_bounded_replay_and_ordered_live_entries() {
        let hub = LogHub::default();
        for _ in 0..HISTORY_LIMIT + 2 {
            hub.record(LogLevel::Info, "test", "测试日志");
        }
        let live = Arc::new(Mutex::new(Vec::new()));
        let received = live.clone();
        let channel = Channel::new(move |body| {
            received
                .lock()
                .unwrap()
                .push(body.deserialize::<LogEntry>()?.id);
            Ok(())
        });
        let replay = hub.subscribe(channel.clone());
        assert_eq!(replay.len(), HISTORY_LIMIT);
        assert_eq!(replay[0].id, 3);
        assert_eq!(replay.last().unwrap().id, HISTORY_LIMIT as u64 + 2);

        hub.subscribe(channel);
        let second_live = Arc::new(Mutex::new(Vec::new()));
        let received = second_live.clone();
        hub.subscribe(Channel::new(move |body| {
            received
                .lock()
                .unwrap()
                .push(body.deserialize::<LogEntry>()?.id);
            Ok(())
        }));
        hub.record(LogLevel::Info, "test", "订阅后的第一条日志");
        hub.record(LogLevel::Success, "test", "订阅后的第二条日志");
        assert_eq!(
            *live.lock().unwrap(),
            [HISTORY_LIMIT as u64 + 3, HISTORY_LIMIT as u64 + 4]
        );
        assert_eq!(*second_live.lock().unwrap(), *live.lock().unwrap());
        hub.clear_subscribers();
        hub.record(LogLevel::Info, "test", "页面跳转后的日志");
        assert_eq!(live.lock().unwrap().len(), 2);
        assert_eq!(second_live.lock().unwrap().len(), 2);
    }
}
