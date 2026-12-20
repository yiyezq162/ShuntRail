use std::{
    net::IpAddr,
    sync::{Weak, atomic::Ordering},
};

use core_cdn::discovery::{discover, is_history_candidate};
use core_model::{CdnDiscoveryReport, CdnPoolStatus, CdnProbeReport};

use super::*;

impl BookingEngine {
    pub fn with_cdn_pool(mut self, pool: Arc<CdnPool>) -> Self {
        let session = self.session.get_mut().expect("engine session lock");
        session.client = session.client.clone().with_cdn_pool(pool.clone());
        self.cdn = pool;
        self
    }

    pub fn with_cdn_automation(mut self) -> Self {
        self.cdn_automation = true;
        self
    }

    pub fn cdn_needs_warmup(&self) -> bool {
        self.cdn.is_enabled() && !self.cdn.has_prewarmed_nodes()
    }

    pub async fn refresh_cdn_pool(&self) -> std::result::Result<CdnPoolStatus, String> {
        let requested = Instant::now();
        let mut refreshed = self.cdn_refresh.lock().await;
        if !refreshed.is_some_and(|at| at >= requested) {
            self.discover_and_probe().await?;
            *refreshed = Some(Instant::now());
        }
        Ok(self.cdn_status())
    }

    pub async fn warm_cdn_in_background(engine: Weak<Self>) {
        let Some(engine) = engine.upgrade() else {
            return;
        };
        if !engine.cdn_automation || !engine.cdn.is_enabled() {
            return;
        }
        let Ok(mut refreshed) = engine.cdn_refresh.try_lock() else {
            return;
        };
        if refreshed.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) {
            return;
        }
        match engine.discover_and_probe().await {
            Ok(()) => {
                *refreshed = Some(Instant::now());
                engine.report(LogLevel::Debug, "已在后台刷新 CDN 节点", None);
            }
            Err(_) => {
                *refreshed = None;
                engine.report(
                    LogLevel::Debug,
                    "暂未完成后台 CDN 节点预热，可继续使用直连查询",
                    None,
                );
            }
        }
    }

    async fn discover_and_probe(&self) -> std::result::Result<(), String> {
        self.discover_cdn_nodes()
            .await
            .map_err(|error| error.to_string())?;
        self.probe_cdn_nodes().await?;
        Ok(())
    }

    pub fn restore_cdn(&self) -> Result<()> {
        let db = self.storage.lock().expect("storage lock");
        self.cdn.restore_scores(
            db.load_cdn_scores()?
                .into_iter()
                .filter(|score| matches!(score.ip, IpAddr::V4(ip) if is_history_candidate(ip))),
        );
        self.cdn.set_enabled(
            db.get_kv("cdn_enabled")?
                .and_then(|value| value.as_bool())
                .unwrap_or(false),
        );
        Ok(())
    }

    pub async fn maintain_cdn(engine: Weak<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Some(engine) = engine.upgrade() else {
                return;
            };
            if engine.cdn.is_enabled()
                && engine.cdn.has_due_nodes()
                && let Ok(_refresh) = engine.cdn_refresh.try_lock()
                && let Ok(target) = engine.client().cdn_probe_target().await
            {
                engine
                    .cdn
                    .probe_due_nodes(&target, Some(engine.budget.probe_gate()))
                    .await;
            }
            if engine.persist_cdn_scores().is_err() {
                engine.report(LogLevel::Warn, "无法保存 CDN 节点评分，下次将重试", None);
            }
        }
    }

    pub fn cdn_status(&self) -> CdnPoolStatus {
        self.cdn.status()
    }

    pub fn set_cdn_enabled(&self, enabled: bool) -> Result<CdnPoolStatus> {
        let db = self.storage.lock().expect("storage lock");
        db.set_kv("cdn_enabled", &enabled.into(), now())?;
        self.cdn.set_enabled(enabled);
        Ok(self.cdn.status())
    }

    pub async fn discover_cdn_nodes(&self) -> Result<CdnDiscoveryReport> {
        let client = self.client();
        let host = client
            .cdn_domain()
            .ok_or(StorageError::Conflict("CDN 发现需要有效的铁路主机名"))?;
        let history: Vec<_> = self
            .cdn
            .scores()
            .into_iter()
            .map(|score| score.ip)
            .collect();
        let (report, candidates) = discover(host, history).await;
        self.cdn.add_candidates(candidates);
        Ok(report)
    }

    pub async fn probe_cdn_nodes(&self) -> std::result::Result<CdnProbeReport, String> {
        let target = self
            .client()
            .cdn_probe_target()
            .await
            .map_err(|error| error.to_string())?;
        let report = self
            .cdn
            .probe_all(&target, Some(self.budget.probe_gate()))
            .await;
        self.persist_cdn_scores()
            .map_err(|error| error.to_string())?;
        Ok(report)
    }

    pub fn reset_cdn_breakers(&self) -> Result<CdnPoolStatus> {
        self.cdn.reset_breakers();
        self.persist_cdn_scores()?;
        Ok(self.cdn.status())
    }

    pub fn persist_cdn_scores(&self) -> Result<()> {
        let mut db = self.storage.lock().expect("storage lock");
        let version = self.cdn.score_version();
        if version != self.saved_cdn_version.load(Ordering::Relaxed) {
            db.save_cdn_scores(&self.cdn.scores())?;
            self.saved_cdn_version.store(version, Ordering::Relaxed);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disabled_cdn_skips_startup_and_background_but_allows_manual_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let db = Storage::open(dir.path().join("cdn.db")).unwrap();
        // A numeric host fails the discovery precondition before any DNS or probes.
        let client = Client12306::new(reqwest::Client::new())
            .with_base_url("http://127.0.0.1")
            .unwrap();
        let engine = Arc::new(
            BookingEngine::new(
                Arc::new(Mutex::new(db)),
                client,
                EngineOptions::default(),
                |_| {},
            )
            .with_cdn_automation(),
        );
        engine.restore_cdn().unwrap();
        assert!(!engine.cdn_needs_warmup());
        BookingEngine::warm_cdn_in_background(Arc::downgrade(&engine)).await;
        assert!(engine.cdn_refresh.lock().await.is_none());

        let error = engine.refresh_cdn_pool().await.unwrap_err();
        assert!(error.contains("CDN 发现需要有效的铁路主机名"));

        engine.set_cdn_enabled(true).unwrap();
        assert!(engine.cdn_needs_warmup());
        BookingEngine::warm_cdn_in_background(Arc::downgrade(&engine)).await;
        assert!(engine.cdn_refresh.lock().await.is_none());
    }
}
