use serde::{Deserialize, Serialize};
use specta::Type;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum NotifyPriority {
    Normal,
    High,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum NotifyEventKind {
    NewTrainDetected,
    OrderLocked,
    WaitlistPendingPrepay,
    WaitlistActive,
    WaitlistFulfilled,
    NeedsTakeover,
    UnknownResult,
    SessionExpired,
    Test,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NotifyEvent {
    pub event_key: String,
    pub kind: NotifyEventKind,
    pub priority: NotifyPriority,
    pub title: String,
    pub body: String,
    pub ts_ms: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum WebhookProvider {
    WeCom,
    #[default]
    CustomJson,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub enum WeChatPushProvider {
    #[default]
    ServerChan,
    PushPlus,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct BarkConfig {
    pub enabled: bool,
    pub server_url: String,
    pub device_key: String,
    pub group: String,
    pub sound: Option<String>,
}

impl Default for BarkConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            server_url: "https://api.day.app".into(),
            device_key: String::new(),
            group: "ShuntRail".into(),
            sound: None,
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct WebhookConfig {
    pub enabled: bool,
    pub provider: WebhookProvider,
    pub url: String,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct WeChatPushConfig {
    pub enabled: bool,
    pub provider: WeChatPushProvider,
    pub token: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct SmtpConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: String,
    pub from: String,
    pub to: String,
    pub use_tls: bool,
}

impl Default for SmtpConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 587,
            username: String::new(),
            password: String::new(),
            from: String::new(),
            to: String::new(),
            use_tls: true,
        }
    }
}

// These settings contain credentials. Keep Debug unavailable on secret-bearing configs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(default)]
pub struct NotifySettings {
    pub sound_enabled: bool,
    pub os_native_enabled: bool,
    pub dedup_window_secs: u32,
    pub timeout_secs: u32,
    pub bark: BarkConfig,
    pub webhook: WebhookConfig,
    pub wechat_push: WeChatPushConfig,
    pub smtp: SmtpConfig,
}

impl Default for NotifySettings {
    fn default() -> Self {
        Self {
            sound_enabled: true,
            os_native_enabled: true,
            dedup_window_secs: 30,
            timeout_secs: 5,
            bark: BarkConfig::default(),
            webhook: WebhookConfig::default(),
            wechat_push: WeChatPushConfig::default(),
            smtp: SmtpConfig::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NotifySecretsStatus {
    pub bark_key_saved: bool,
    pub webhook_url_saved: bool,
    pub wechat_token_saved: bool,
    pub smtp_password_saved: bool,
}

#[derive(Default)]
pub struct NotifySecrets {
    pub bark_key: Zeroizing<String>,
    pub webhook_url: Zeroizing<String>,
    pub wechat_token: Zeroizing<String>,
    pub smtp_password: Zeroizing<String>,
}

impl NotifySettings {
    pub fn take_secrets(&mut self) -> NotifySecrets {
        NotifySecrets {
            bark_key: Zeroizing::new(std::mem::take(&mut self.bark.device_key)),
            webhook_url: Zeroizing::new(std::mem::take(&mut self.webhook.url)),
            wechat_token: Zeroizing::new(std::mem::take(&mut self.wechat_push.token)),
            smtp_password: Zeroizing::new(std::mem::take(&mut self.smtp.password)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ChannelDispatchResult {
    pub channel: String,
    pub ok: bool,
    pub skipped_dedup: bool,
    pub elapsed_ms: u32,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct NotifyDispatchReport {
    pub event_key: String,
    pub results: Vec<ChannelDispatchResult>,
}
