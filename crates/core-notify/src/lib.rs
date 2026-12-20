use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub use core_model::NotifyEvent;
use core_model::{
    ChannelDispatchResult, NotifyDispatchReport, NotifyEventKind, NotifyPriority, NotifySecrets,
    NotifySettings, SmtpConfig, WeChatPushProvider, WebhookProvider,
};
use lettre::{
    AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
};
use reqwest::{Client, RequestBuilder};
use serde_json::{Value, json};
use tokio::task::JoinSet;
use url::Url;

type SoundHook<T = ()> = Arc<dyn Fn(NotifyPriority) -> T + Send + Sync>;
type NativeHook<T = ()> = Arc<dyn Fn(&str, &str, NotifyPriority) -> T + Send + Sync>;
type SecretHydrator = Arc<dyn Fn(&mut NotifySecrets, &NotifySettings) + Send + Sync>;
type Delivery = Result<(), String>;

const MAX_RECENT: usize = 2048;

#[derive(Clone)]
pub struct NotifyDispatcher {
    http: Client,
    sound: Option<SoundHook<bool>>,
    native: Option<NativeHook<bool>>,
    hydrate_secrets: Option<SecretHydrator>,
    server_chan: Url,
    push_plus: Url,
    recent: Arc<Mutex<HashMap<String, Instant>>>,
}

#[derive(Clone, Copy)]
enum Channel {
    Sound,
    Native,
    Bark,
    Webhook,
    WeChat,
    Smtp,
}

impl Channel {
    fn name(self) -> &'static str {
        match self {
            Self::Sound => "sound",
            Self::Native => "os_native",
            Self::Bark => "bark",
            Self::Webhook => "webhook",
            Self::WeChat => "wechat_push",
            Self::Smtp => "smtp",
        }
    }
}

impl NotifyDispatcher {
    pub fn new(
        sound: Option<SoundHook>,
        native: Option<NativeHook>,
    ) -> Result<Self, reqwest::Error> {
        Self::new_with_status(
            sound.map(|hook| {
                Arc::new(move |priority| {
                    hook(priority);
                    true
                }) as SoundHook<bool>
            }),
            native.map(|hook| {
                Arc::new(move |title: &str, body: &str, priority| {
                    hook(title, body, priority);
                    true
                }) as NativeHook<bool>
            }),
        )
    }

    /// Local hooks return whether the platform accepted the notification.
    pub fn new_with_status(
        sound: Option<SoundHook<bool>>,
        native: Option<NativeHook<bool>>,
    ) -> Result<Self, reqwest::Error> {
        Ok(Self {
            http: Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            sound,
            native,
            hydrate_secrets: None,
            server_chan: Url::parse("https://sctapi.ftqq.com/").expect("valid ServerChan URL"),
            push_plus: Url::parse("https://www.pushplus.plus/send").expect("valid PushPlus URL"),
            recent: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn with_secret_hydrator(
        mut self,
        hydrate: impl Fn(&mut NotifySecrets, &NotifySettings) + Send + Sync + 'static,
    ) -> Self {
        self.hydrate_secrets = Some(Arc::new(hydrate));
        self
    }

    pub fn with_wechat_endpoints(mut self, server_chan: Url, push_plus: Url) -> Self {
        self.server_chan = server_chan;
        self.push_plus = push_plus;
        self
    }

    pub async fn dispatch(
        &self,
        settings: &NotifySettings,
        event: NotifyEvent,
    ) -> NotifyDispatchReport {
        let mut settings = settings.clone();
        let secrets = settings.take_secrets();
        self.dispatch_with_secrets(settings, secrets, event).await
    }

    pub async fn dispatch_with_secrets(
        &self,
        settings: NotifySettings,
        secrets: NotifySecrets,
        event: NotifyEvent,
    ) -> NotifyDispatchReport {
        let enabled: Vec<_> = [
            (Channel::Sound, settings.sound_enabled),
            (Channel::Native, settings.os_native_enabled),
            (Channel::Bark, settings.bark.enabled),
            (Channel::Webhook, settings.webhook.enabled),
            (Channel::WeChat, settings.wechat_push.enabled),
            (Channel::Smtp, settings.smtp.enabled),
        ]
        .into_iter()
        .filter_map(|(channel, enabled)| enabled.then_some(channel))
        .collect();
        if enabled.is_empty() || self.duplicate(&settings, &event) {
            return NotifyDispatchReport {
                event_key: event.event_key,
                results: enabled
                    .into_iter()
                    .map(|channel| ChannelDispatchResult {
                        channel: channel.name().to_owned(),
                        ok: false,
                        skipped_dedup: true,
                        elapsed_ms: 0,
                        error: None,
                    })
                    .collect(),
            };
        }

        let timeout = Duration::from_secs(u64::from(settings.timeout_secs.max(1)));
        let event = Arc::new(event);
        let settings = Arc::new(settings);
        let secrets = if let Some(hydrate) = self.hydrate_secrets.clone()
            && (settings.bark.enabled && secrets.bark_key.is_empty()
                || settings.webhook.enabled && secrets.webhook_url.is_empty()
                || settings.wechat_push.enabled && secrets.wechat_token.is_empty()
                || settings.smtp.enabled && secrets.smtp_password.is_empty())
        {
            let settings = settings.clone();
            tokio::task::spawn_blocking(move || {
                let mut secrets = secrets;
                hydrate(&mut secrets, &settings);
                secrets
            })
            .await
            .unwrap_or_default()
        } else {
            secrets
        };
        let secrets = Arc::new(secrets);
        let mut pending = JoinSet::new();
        let mut channels = HashMap::new();
        for channel in enabled {
            let dispatcher = self.clone();
            let settings = settings.clone();
            let event = event.clone();
            let secrets = secrets.clone();
            let started = Instant::now();
            let task = pending.spawn(async move {
                tokio::time::timeout(
                    timeout,
                    dispatcher.deliver(channel, &settings, &secrets, event),
                )
                .await
                .unwrap_or_else(|_| Err("通知渠道响应超时".into()))
            });
            channels.insert(task.id(), (channel, started));
        }

        let mut results = Vec::new();
        while let Some(outcome) = pending.join_next_with_id().await {
            let (id, result) = match outcome {
                Ok((id, result)) => (id, result),
                Err(error) => (error.id(), Err("通知渠道执行中断".into())),
            };
            if let Some((channel, started)) = channels.remove(&id) {
                results.push(ChannelDispatchResult {
                    channel: channel.name().to_owned(),
                    ok: result.is_ok(),
                    skipped_dedup: false,
                    elapsed_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
                    error: result.err(),
                });
            }
        }
        results.sort_by(|left, right| left.channel.cmp(&right.channel));
        NotifyDispatchReport {
            event_key: event.event_key.clone(),
            results,
        }
    }

    fn duplicate(&self, settings: &NotifySettings, event: &NotifyEvent) -> bool {
        if event.kind == NotifyEventKind::Test || settings.dedup_window_secs == 0 {
            return false;
        }
        let ttl = Duration::from_secs(u64::from(settings.dedup_window_secs));
        let now = Instant::now();
        let mut recent = self
            .recent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        recent.retain(|_, timestamp| now.duration_since(*timestamp) < ttl);
        if recent.contains_key(&event.event_key) {
            return true;
        }
        if recent.len() >= MAX_RECENT
            && let Some(oldest) = recent
                .iter()
                .min_by_key(|(_, time)| *time)
                .map(|(key, _)| key.clone())
        {
            recent.remove(&oldest);
        }
        recent.insert(event.event_key.clone(), now);
        false
    }

    async fn deliver(
        &self,
        channel: Channel,
        settings: &NotifySettings,
        secrets: &NotifySecrets,
        event: Arc<NotifyEvent>,
    ) -> Delivery {
        match channel {
            Channel::Sound => {
                let hook = self.sound.clone().ok_or("当前平台未提供声音通知")?;
                tokio::task::spawn_blocking(move || hook(event.priority))
                    .await
                    .unwrap_or(false)
                    .then_some(())
                    .ok_or_else(|| "声音通知执行失败".into())
            }
            Channel::Native => {
                let hook = self.native.clone().ok_or("当前平台未提供系统通知")?;
                tokio::task::spawn_blocking(move || hook(&event.title, &event.body, event.priority))
                    .await
                    .unwrap_or(false)
                    .then_some(())
                    .ok_or_else(|| "系统通知执行失败".into())
            }
            Channel::Bark => {
                let url = append_segment(http_url(&settings.bark.server_url)?, &secrets.bark_key)?;
                let level = match event.priority {
                    NotifyPriority::Normal => "active",
                    NotifyPriority::High => "timeSensitive",
                    NotifyPriority::Critical => "critical",
                };
                let mut payload = json!({"title":event.title,"body":event.body,"group":settings.bark.group,"level":level});
                if let Some(sound) = &settings.bark.sound {
                    payload["sound"] = json!(sound);
                }
                notify_http(self.http.post(url).json(&payload), Some(("code", 200))).await
            }
            Channel::Webhook => {
                let url = http_url(&secrets.webhook_url)?;
                match settings.webhook.provider {
                    WebhookProvider::WeCom => {
                        let content = format!("**{}**\n{}", event.title, event.body);
                        notify_http(
                            self.http.post(url).json(
                                &json!({"msgtype":"markdown","markdown":{"content":content}}),
                            ),
                            Some(("errcode", 0)),
                        )
                        .await
                    }
                    WebhookProvider::CustomJson => {
                        notify_http(self.http.post(url).json(event.as_ref()), None).await
                    }
                }
            }
            Channel::WeChat => {
                let token = secrets.wechat_token.trim();
                if token.is_empty() {
                    return Err("微信推送凭据为空".into());
                }
                match settings.wechat_push.provider {
                    WeChatPushProvider::ServerChan => {
                        let url =
                            append_segment(self.server_chan.clone(), &format!("{token}.send"))?;
                        notify_http(
                            self.http
                                .post(url)
                                .form(&[("title", &event.title), ("desp", &event.body)]),
                            Some(("code", 0)),
                        )
                        .await
                    }
                    WeChatPushProvider::PushPlus => {
                        notify_http(
                            self.http.post(self.push_plus.clone()).json(
                                &json!({"token":token,"title":event.title,"content":event.body}),
                            ),
                            Some(("code", 200)),
                        )
                        .await
                    }
                }
            }
            Channel::Smtp => smtp(&settings.smtp, &secrets.smtp_password, &event).await,
        }
    }
}

fn http_url(raw: &str) -> Result<Url, String> {
    let parsed = Url::parse(raw)
        .ok()
        .filter(|parsed| {
            matches!(parsed.scheme(), "http" | "https")
                && parsed.has_host()
                && parsed.username().is_empty()
                && parsed.password().is_none()
        })
        .ok_or_else(|| "通知渠道地址无效".to_owned())?;
    if parsed.scheme() == "http"
        && !parsed
            .host_str()
            .is_some_and(|host| matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1"))
    {
        return Err("通知渠道必须使用 HTTPS，HTTP 仅允许 loopback 测试地址".into());
    }
    Ok(parsed)
}

fn append_segment(mut url: Url, value: &str) -> Result<Url, String> {
    if value.trim().is_empty() {
        return Err("通知渠道凭据为空".into());
    }
    url.path_segments_mut()
        .map_err(|_| "通知渠道地址无效")?
        .pop_if_empty()
        .push(value);
    Ok(url)
}

async fn notify_http(request: RequestBuilder, expected: Option<(&str, i64)>) -> Delivery {
    let response = request.send().await.map_err(|_| "通知请求失败")?;
    if !response.status().is_success() {
        return Err(format!("通知服务返回 HTTP {}", response.status().as_u16()));
    }
    if let Some((key, code)) = expected {
        let body: Value = response.json().await.map_err(|_| "通知服务响应无效")?;
        if body[key].as_i64() != Some(code) {
            return Err("通知服务拒绝了请求".into());
        }
    }
    Ok(())
}

async fn smtp(settings: &SmtpConfig, password: &str, event: &NotifyEvent) -> Delivery {
    let message = Message::builder()
        .from(settings.from.parse().map_err(|_| "SMTP 发件地址无效")?)
        .to(settings.to.parse().map_err(|_| "SMTP 收件地址无效")?)
        .subject(&event.title)
        .body(event.body.clone())
        .map_err(|_| "邮件内容无效")?;
    let transport = if settings.use_tls {
        if settings.port == 465 {
            AsyncSmtpTransport::<Tokio1Executor>::relay(&settings.host)
        } else {
            AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&settings.host)
        }
        .map_err(|_| "SMTP TLS 配置无效")?
    } else {
        if !settings.username.is_empty() || !password.is_empty() {
            return Err("SMTP 身份验证需要 TLS".into());
        }
        AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&settings.host)
    };
    let mut transport = transport.port(settings.port);
    if !settings.username.is_empty() {
        if password.is_empty() {
            return Err("SMTP 通知凭据为空".into());
        }
        transport = transport.credentials(Credentials::new(
            settings.username.clone(),
            password.to_owned(),
        ));
    }
    transport
        .build()
        .send(message)
        .await
        .map_err(|_| "SMTP 邮件发送失败")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
        sync::Barrier,
    };

    use super::*;

    #[test]
    fn notification_http_requires_tls_except_explicit_loopback_fixtures() {
        assert!(http_url("https://notify.example.test/hook").is_ok());
        assert!(http_url("http://127.0.0.1:18080/hook").is_ok());
        assert!(http_url("http://localhost/hook").is_ok());
        assert!(http_url("http://[::1]:18080/hook").is_ok());
        let error = http_url("http://notify.example.test/hook").unwrap_err();
        assert!(error.contains("HTTPS"));
        assert!(!error.contains("notify.example.test"));
    }

    fn event(kind: NotifyEventKind) -> NotifyEvent {
        NotifyEvent {
            event_key: "fixture".into(),
            kind,
            priority: NotifyPriority::Normal,
            title: "通知测试".into(),
            body: "本地回归测试".into(),
            ts_ms: 0,
        }
    }

    #[tokio::test]
    async fn local_failures_are_reported_independently_without_content() {
        for (sound, native) in [(false, true), (true, false), (false, false)] {
            let dispatcher = NotifyDispatcher::new_with_status(
                Some(Arc::new(move |_| sound)),
                Some(Arc::new(move |_, _, _| native)),
            )
            .unwrap();
            let report = dispatcher
                .dispatch(&NotifySettings::default(), event(NotifyEventKind::Test))
                .await;
            assert_eq!(report.results.len(), 2);
            for (result, (channel, ok, message)) in report.results.iter().zip([
                ("os_native", native, "系统通知执行失败"),
                ("sound", sound, "声音通知执行失败"),
            ]) {
                assert_eq!(result.channel, channel);
                assert_eq!(result.ok, ok);
                assert!(!result.skipped_dedup);
                assert_eq!(result.error.as_deref(), (!ok).then_some(message));
            }
        }
    }

    #[tokio::test]
    async fn providers_run_concurrently_and_report_dedup_failure_and_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let barrier = Arc::new(Barrier::new(3));
        let app = Router::new()
            .route(
                "/device",
                post(|State(barrier): State<Arc<Barrier>>| async move {
                    barrier.wait().await;
                    Json(json!({"code":200}))
                }),
            )
            .route(
                "/wecom",
                post(
                    |State(barrier): State<Arc<Barrier>>, Json(payload): Json<Value>| async move {
                        assert_eq!(payload["msgtype"], "markdown");
                        barrier.wait().await;
                        (StatusCode::INTERNAL_SERVER_ERROR, "fixture-provider-detail")
                    },
                ),
            )
            .route(
                "/fixture.send",
                post(|State(barrier): State<Arc<Barrier>>| async move {
                    barrier.wait().await;
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    Json(json!({"code":0}))
                }),
            )
            .with_state(barrier);
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let dispatcher = NotifyDispatcher::new(None, None)
            .unwrap()
            .with_wechat_endpoints(
                base.parse().unwrap(),
                format!("{base}/unused").parse().unwrap(),
            );
        let settings = NotifySettings {
            sound_enabled: false,
            os_native_enabled: false,
            timeout_secs: 1,
            bark: core_model::BarkConfig {
                enabled: true,
                server_url: base.clone(),
                device_key: "device".into(),
                ..Default::default()
            },
            webhook: core_model::WebhookConfig {
                enabled: true,
                provider: WebhookProvider::WeCom,
                url: format!("{base}/wecom"),
            },
            wechat_push: core_model::WeChatPushConfig {
                enabled: true,
                provider: WeChatPushProvider::ServerChan,
                token: "fixture".into(),
            },
            ..Default::default()
        };
        let fixture = event(NotifyEventKind::OrderLocked);
        let report = dispatcher.dispatch(&settings, fixture.clone()).await;
        assert_eq!(report.results.len(), 3);
        assert!(report.results[0].ok);
        assert_eq!(
            report.results[1].error.as_deref(),
            Some("通知服务返回 HTTP 500")
        );
        assert_eq!(report.results[2].error.as_deref(), Some("通知渠道响应超时"));
        assert!(
            dispatcher
                .dispatch(&settings, fixture)
                .await
                .results
                .iter()
                .all(|result| result.skipped_dedup)
        );
        server.abort();
    }

    #[tokio::test]
    async fn smtp_delivers_to_loopback_and_test_events_bypass_dedup() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let (read, mut write) = stream.into_split();
                let mut lines = BufReader::new(read).lines();
                write.write_all(b"220 local fixture\r\n").await.unwrap();
                while let Some(line) = lines.next_line().await.unwrap() {
                    let reply = if line.starts_with("EHLO ") {
                        "250 local fixture\r\n"
                    } else if line.starts_with("MAIL FROM:") || line.starts_with("RCPT TO:") {
                        "250 ok\r\n"
                    } else if line == "DATA" {
                        write.write_all(b"354 send content\r\n").await.unwrap();
                        loop {
                            let line = lines
                                .next_line()
                                .await
                                .unwrap()
                                .expect("message terminator");
                            if line == "." {
                                break;
                            }
                        }
                        "250 queued\r\n"
                    } else if line == "QUIT" {
                        write.write_all(b"221 closing\r\n").await.unwrap();
                        break;
                    } else {
                        "500 unsupported fixture command\r\n"
                    };
                    write.write_all(reply.as_bytes()).await.unwrap();
                }
            }
        });
        let dispatcher = NotifyDispatcher::new(None, None).unwrap();
        let settings = NotifySettings {
            sound_enabled: false,
            os_native_enabled: false,
            timeout_secs: 2,
            smtp: SmtpConfig {
                enabled: true,
                host: "127.0.0.1".into(),
                port,
                use_tls: false,
                from: "sender@example.test".into(),
                to: "receiver@example.test".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        for _ in 0..2 {
            let report = dispatcher
                .dispatch(&settings, event(NotifyEventKind::Test))
                .await;
            assert!(report.results[0].ok && !report.results[0].skipped_dedup);
        }
        server.abort();
    }
}
