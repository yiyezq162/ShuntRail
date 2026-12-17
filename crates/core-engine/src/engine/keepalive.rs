use std::sync::atomic::Ordering;

use super::*;

pub(super) const SESSION_EXPIRED: &str =
    "检测到 12306 登录态已失效，已自动暂停监控任务，请重新登录";

impl BookingEngine {
    pub(super) fn start_keepalive(self: &Arc<Self>) {
        if self.keepalive_started.swap(true, Ordering::Relaxed) {
            return;
        }
        let engine = Arc::downgrade(self);
        let interval = self.options.keepalive_interval;
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                let Some(engine) = engine.upgrade() else {
                    return;
                };
                engine.keepalive_once().await;
            }
        });
    }

    async fn keepalive_once(&self) {
        let session = self.session();
        if session.expired || maintenance_window_notice(session.client.wall_time_ms()).is_some() {
            return;
        }
        let monitoring = self
            .storage
            .lock()
            .expect("storage lock")
            .has_monitoring_tasks();
        match monitoring {
            Ok(true) => (),
            Ok(false) => return,
            Err(_) => {
                self.report(
                    LogLevel::Warn,
                    "无法读取监控任务，已跳过本次登录态检查",
                    None,
                );
                return;
            }
        }
        // Recheck after waiting for the shared budget in case monitoring stopped meanwhile.
        let checked = session
            .client
            .check_user_when(|| {
                let current = self.session.lock().expect("engine session lock");
                current.revision == session.revision
                    && !current.expired
                    && maintenance_window_notice(session.client.wall_time_ms()).is_none()
                    && self
                        .storage
                        .lock()
                        .expect("storage lock")
                        .has_monitoring_tasks()
                        .unwrap_or(false)
            })
            .await;
        if maintenance_window_notice(session.client.wall_time_ms()).is_some() {
            return;
        }
        match checked {
            Ok(None) => (),
            Ok(Some(true)) => self.report(LogLevel::Debug, "12306 登录态定期检查通过", None),
            Err(_) => self.report(
                LogLevel::Warn,
                "12306 登录态定期检查暂时失败，监控继续运行",
                None,
            ),
            Ok(Some(false)) => {
                let stopped = {
                    let mut current = self.session.lock().expect("engine session lock");
                    if current.revision != session.revision {
                        return;
                    }
                    let stopped = self.stop_monitoring_tasks(
                        Some(SESSION_EXPIRED),
                        session.account_id.as_deref(),
                    );
                    if stopped.is_ok() {
                        current.expired = true;
                    }
                    stopped
                };
                match stopped {
                    Ok(stopped) if !stopped.is_empty() => {
                        self.report_stopped_tasks(&stopped, SESSION_EXPIRED);
                        self.report(
                            LogLevel::Warn,
                            SESSION_EXPIRED,
                            Some(EngineEvent::SessionExpired {
                                session_revision: session.revision,
                            }),
                        );
                    }
                    Ok(_) => (),
                    Err(_) => self.report(
                        LogLevel::Error,
                        "12306 登录态已失效，暂停监控任务失败",
                        None,
                    ),
                }
            }
        }
    }
}
