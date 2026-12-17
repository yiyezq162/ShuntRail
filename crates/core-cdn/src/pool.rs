use std::{
    net::IpAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use arc_swap::ArcSwap;
use core_model::{
    CdnNodeHealth, CdnNodeSnapshot, CdnNodeSource, CdnPoolStatus, CdnProbeReport, unix_time_ms,
};
use dashmap::DashMap;
use reqwest::Client;
use tokio::{sync::Mutex as AsyncMutex, task::JoinSet};
use url::{Origin, Url};

use crate::{ProbeOutcome, ProbeTarget, QueryFeedback, RequestGate, RouteKind, probe_node};

pub struct PrewarmedNode {
    pub ip: IpAddr,
    client: Client,
    origin: Origin,
}

impl PrewarmedNode {
    pub(crate) fn new(ip: IpAddr, client: Client, origin: Origin) -> Self {
        Self { ip, client, origin }
    }

    pub fn client_for(&self, url: &Url) -> Option<&Client> {
        (url.origin() == self.origin).then_some(&self.client)
    }
}

#[derive(Clone, Debug)]
pub struct PersistedScore {
    pub ip: IpAddr,
    pub ewma_ms: Option<f64>,
    pub success_count: u64,
    pub fail_count: u64,
    pub consecutive_failures: u32,
    pub circuit_until_ms: Option<i64>,
    pub last_checked_at_ms: Option<i64>,
    pub cooldown_level: u32,
}

impl PersistedScore {
    fn new(ip: IpAddr) -> Self {
        Self {
            ip,
            ewma_ms: None,
            success_count: 0,
            fail_count: 0,
            consecutive_failures: 0,
            circuit_until_ms: None,
            last_checked_at_ms: None,
            cooldown_level: 0,
        }
    }

    fn rank(&self) -> f64 {
        let attempts = (self.success_count.saturating_add(self.fail_count)) as f64;
        let penalty = 1.0 + 2.0 * self.fail_count as f64 / attempts.max(1.0);
        self.ewma_ms.unwrap_or(f64::MAX) * penalty
    }
}

struct NodeRecord {
    source: CdnNodeSource,
    score: PersistedScore,
    client: Option<Arc<PrewarmedNode>>,
    last_error: Option<String>,
    revision: u64,
    tested: bool,
}

impl NodeRecord {
    fn new(source: CdnNodeSource, score: PersistedScore) -> Self {
        Self {
            source,
            score,
            client: None,
            last_error: None,
            revision: 0,
            tested: false,
        }
    }

    fn health(&self, now: i64) -> CdnNodeHealth {
        if let Some(until) = self.score.circuit_until_ms {
            return if now < until {
                CdnNodeHealth::CoolingDown
            } else {
                CdnNodeHealth::Unhealthy
            };
        }
        if self.client.is_some() {
            CdnNodeHealth::Prewarmed
        } else if !self.tested {
            CdnNodeHealth::Untested
        } else if self.last_error.is_none() {
            CdnNodeHealth::Healthy
        } else {
            CdnNodeHealth::Unhealthy
        }
    }

    fn snapshot(&self, now: i64) -> CdnNodeSnapshot {
        let score = &self.score;
        CdnNodeSnapshot {
            ip: score.ip.to_string(),
            source: self.source,
            health: self.health(now),
            ewma_ms: score.ewma_ms,
            success_count: score.success_count,
            fail_count: score.fail_count,
            consecutive_failures: score.consecutive_failures,
            circuit_until_ms: score.circuit_until_ms,
            last_checked_at_ms: score.last_checked_at_ms,
            last_error: self.last_error.clone(),
        }
    }
}

pub struct PoolOptions {
    pub top_n: usize,
    pub cooldowns: [Duration; 4],
}

impl Default for PoolOptions {
    fn default() -> Self {
        Self {
            top_n: 6,
            cooldowns: [30, 60, 120, 300].map(Duration::from_secs),
        }
    }
}

pub struct CdnPool {
    options: PoolOptions,
    records: DashMap<IpAddr, NodeRecord>,
    active: ArcSwap<Vec<Arc<PrewarmedNode>>>,
    enabled: AtomicBool,
    cursor: AtomicUsize,
    version: AtomicU64,
    updates: Mutex<()>,
    probes: AsyncMutex<()>,
}

fn now() -> i64 {
    unix_time_ms(SystemTime::now())
}

impl CdnPool {
    pub fn new(options: PoolOptions) -> Self {
        Self {
            options,
            records: DashMap::new(),
            active: ArcSwap::from_pointee(Vec::new()),
            enabled: AtomicBool::new(false),
            cursor: AtomicUsize::new(0),
            version: AtomicU64::new(0),
            updates: Mutex::new(()),
            probes: AsyncMutex::new(()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    pub fn add_candidates(&self, nodes: impl IntoIterator<Item = (IpAddr, CdnNodeSource)>) {
        let _updates = self.updates.lock().expect("CDN update lock");
        for (ip, source) in nodes {
            self.records
                .entry(ip)
                .and_modify(|node| {
                    if source != CdnNodeSource::History {
                        node.source = source;
                    }
                })
                .or_insert_with(|| NodeRecord::new(source, PersistedScore::new(ip)));
        }
    }

    pub fn restore_scores(&self, scores: impl IntoIterator<Item = PersistedScore>) {
        let _updates = self.updates.lock().expect("CDN update lock");
        for score in scores {
            self.records
                .entry(score.ip)
                .or_insert_with(|| NodeRecord::new(CdnNodeSource::History, score));
        }
    }

    pub fn score_version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn scores(&self) -> Vec<PersistedScore> {
        let _updates = self.updates.lock().expect("CDN update lock");
        self.records
            .iter()
            .filter(|entry| entry.score.last_checked_at_ms.is_some())
            .map(|entry| entry.score.clone())
            .collect()
    }

    pub fn select_node(&self, kind: RouteKind) -> Option<Arc<PrewarmedNode>> {
        if kind != RouteKind::ReadQuery || !self.is_enabled() {
            return None;
        }
        let active = self.active.load();
        if active.is_empty() {
            return None;
        }
        let selected = self.cursor.fetch_add(1, Ordering::Relaxed) % active.len();
        Some(active[selected].clone())
    }

    pub fn select_read_node(&self) -> Option<Arc<PrewarmedNode>> {
        self.select_node(RouteKind::ReadQuery)
    }

    pub fn has_prewarmed_nodes(&self) -> bool {
        !self.active.load().is_empty()
    }

    pub fn is_read_node_active(&self, node: &Arc<PrewarmedNode>) -> bool {
        self.is_enabled()
            && self
                .active
                .load()
                .iter()
                .any(|active| Arc::ptr_eq(active, node))
    }

    pub fn status(&self) -> CdnPoolStatus {
        let _updates = self.updates.lock().expect("CDN update lock");
        let now = now();
        let mut nodes: Vec<_> = self
            .records
            .iter()
            .map(|entry| (entry.score.rank(), entry.snapshot(now)))
            .collect();
        nodes.sort_unstable_by(|left, right| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| left.1.ip.cmp(&right.1.ip))
        });
        let nodes: Vec<_> = nodes.into_iter().map(|(_, node)| node).collect();
        let count = |health| nodes.iter().filter(|node| node.health == health).count() as u32;
        let prewarmed = count(CdnNodeHealth::Prewarmed);
        let enabled = self.is_enabled();
        CdnPoolStatus {
            enabled,
            total_candidates: nodes.len() as u32,
            healthy_count: count(CdnNodeHealth::Healthy) + prewarmed,
            prewarmed_count: prewarmed,
            cooling_down_count: count(CdnNodeHealth::CoolingDown),
            active_top_n: if enabled { prewarmed } else { 0 },
            write_route_policy: "sticky_direct".into(),
            nodes,
        }
    }

    pub fn report_query_result(&self, ip: IpAddr, outcome: QueryFeedback) {
        let _updates = self.updates.lock().expect("CDN update lock");
        let Some(mut node) = self.records.get_mut(&ip) else {
            return;
        };
        if node.score.circuit_until_ms.is_some() {
            return; // An older in-flight read cannot close or extend an open circuit.
        }
        self.apply(&mut node, outcome, now());
        drop(node);
        self.publish_top();
    }

    pub fn reset_breakers(&self) {
        let _updates = self.updates.lock().expect("CDN update lock");
        for mut node in self.records.iter_mut() {
            node.score.circuit_until_ms = None;
            node.score.consecutive_failures = 0;
            node.score.cooldown_level = 0;
            node.revision += 1;
            if node.client.is_none() {
                node.tested = false;
            }
        }
        self.version.fetch_add(1, Ordering::Release);
        self.publish_top();
    }

    pub async fn probe_all(
        &self,
        target: &ProbeTarget,
        gate: Option<Arc<dyn RequestGate>>,
    ) -> CdnProbeReport {
        self.run_probes(target, gate, true).await
    }

    pub async fn probe_due_nodes(
        &self,
        target: &ProbeTarget,
        gate: Option<Arc<dyn RequestGate>>,
    ) -> CdnProbeReport {
        self.run_probes(target, gate, false).await
    }

    pub fn has_due_nodes(&self) -> bool {
        let now = now();
        self.records
            .iter()
            .any(|node| self.is_due(&node, now, false))
    }

    fn is_due(&self, node: &NodeRecord, now: i64, all: bool) -> bool {
        if let Some(until) = node.score.circuit_until_ms {
            return now >= until;
        }
        all || !node.tested
            || (node.client.is_none()
                && node.score.last_checked_at_ms.is_some_and(|at| {
                    let available = self.active.load().len() < self.options.top_n;
                    (available || node.last_error.is_some())
                        && now.saturating_sub(at) >= self.options.cooldowns[0].as_millis() as i64
                }))
    }

    async fn run_probes(
        &self,
        target: &ProbeTarget,
        gate: Option<Arc<dyn RequestGate>>,
        all: bool,
    ) -> CdnProbeReport {
        let _batch = self.probes.lock().await;
        let started = Instant::now();
        let at = now();
        let mut nodes: Vec<_> = self
            .records
            .iter()
            .filter(|node| self.is_due(node, at, all))
            .map(|node| (node.score.ip, node.revision, node.score.rank()))
            .collect();
        nodes.sort_unstable_by(|left, right| {
            left.2
                .total_cmp(&right.2)
                .then_with(|| left.0.cmp(&right.0))
        });
        let mut nodes = nodes.into_iter();
        let mut pending = JoinSet::new();
        let mut report = CdnProbeReport::default();
        loop {
            while pending.len() < 4 && (all || self.is_enabled()) {
                let Some((ip, revision, _)) = nodes.next() else {
                    break;
                };
                let target = target.clone();
                let gate = gate.clone();
                pending.spawn(async move {
                    let (result, client) = probe_node(ip, &target, gate.as_deref()).await;
                    (ip, revision, result, client)
                });
            }
            let Some(result) = pending.join_next().await else {
                break;
            };
            let Ok((ip, revision, outcome, client)) = result else {
                continue;
            };
            report.probed += 1;
            match outcome {
                ProbeOutcome::Healthy { .. } => report.healthy += 1,
                ProbeOutcome::RateLimited { .. } => {
                    report.failed += 1;
                    report.rate_limited += 1;
                }
                _ => report.failed += 1,
            }
            let _updates = self.updates.lock().expect("CDN update lock");
            if let Some(mut node) = self.records.get_mut(&ip)
                && node.revision == revision
            {
                node.client = client.map(Arc::new);
                self.apply(&mut node, outcome, now());
            }
            self.publish_top();
        }
        report.prewarmed = self.active.load().len() as u32;
        report.elapsed_ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        report
    }

    fn apply(&self, node: &mut NodeRecord, outcome: ProbeOutcome, now: i64) {
        node.tested = true;
        node.score.last_checked_at_ms = Some(now);
        node.revision += 1;
        match outcome {
            ProbeOutcome::Healthy { latency_ms } => {
                let latency = f64::from(latency_ms.max(1));
                node.score.ewma_ms = Some(
                    node.score
                        .ewma_ms
                        .map_or(latency, |old| 0.7 * old + 0.3 * latency),
                );
                node.score.success_count = node.score.success_count.saturating_add(1);
                node.score.consecutive_failures = 0;
                node.score.cooldown_level = 0;
                node.score.circuit_until_ms = None;
                node.last_error = None;
            }
            failure => {
                let rate_limited = matches!(failure, ProbeOutcome::RateLimited { .. });
                node.last_error = Some(match failure {
                    ProbeOutcome::RateLimited { status } => format!("HTTP {status}"),
                    ProbeOutcome::DirtyResponse(reason) | ProbeOutcome::TransportError(reason) => {
                        reason.into()
                    }
                    ProbeOutcome::Healthy { .. } => unreachable!(),
                });
                node.score.fail_count = node.score.fail_count.saturating_add(1);
                node.score.consecutive_failures = node.score.consecutive_failures.saturating_add(1);
                if rate_limited
                    || node.score.consecutive_failures >= 2
                    || node.score.circuit_until_ms.is_some()
                {
                    let level = node.score.cooldown_level.min(3) as usize;
                    let cooldown = i64::try_from(self.options.cooldowns[level].as_millis())
                        .unwrap_or(i64::MAX);
                    node.score.circuit_until_ms = Some(now.saturating_add(cooldown));
                    node.score.cooldown_level = (node.score.cooldown_level + 1).min(3);
                    node.client = None;
                }
            }
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    fn publish_top(&self) {
        let mut ranked: Vec<_> = self
            .records
            .iter()
            .filter_map(|node| Some((node.score.rank(), node.client.as_ref()?.clone())))
            .collect();
        ranked.sort_unstable_by(|left, right| {
            left.0
                .total_cmp(&right.0)
                .then_with(|| left.1.ip.cmp(&right.1.ip))
        });
        for (_, node) in ranked.iter().skip(self.options.top_n) {
            if let Some(mut record) = self.records.get_mut(&node.ip) {
                record.client = None;
            }
        }
        let ranked: Vec<_> = ranked
            .into_iter()
            .take(self.options.top_n)
            .map(|(_, node)| node)
            .collect();
        let current = self.active.load();
        if current.len() != ranked.len()
            || current
                .iter()
                .zip(&ranked)
                .any(|(left, right)| !Arc::ptr_eq(left, right))
        {
            self.active.store(Arc::new(ranked));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn successive_failed_recovery_probes_step_up_to_the_cooldown_limit() {
        let pool = CdnPool::new(PoolOptions::default());
        let ip = IpAddr::from(Ipv4Addr::LOCALHOST);
        let mut node = NodeRecord::new(CdnNodeSource::Seed, PersistedScore::new(ip));
        let mut at = 1_000;
        for seconds in [30, 60, 120, 300, 300] {
            pool.apply(&mut node, ProbeOutcome::RateLimited { status: 403 }, at);
            assert_eq!(node.score.circuit_until_ms, Some(at + seconds * 1_000));
            at += seconds * 1_000;
        }
        pool.apply(&mut node, ProbeOutcome::Healthy { latency_ms: 10 }, at);
        assert_eq!(node.score.circuit_until_ms, None);
        assert_eq!(node.score.cooldown_level, 0);
    }

    #[test]
    fn ranks_by_ewma_and_publishes_only_top_nodes_in_round_robin_order() {
        let pool = CdnPool::new(PoolOptions {
            top_n: 2,
            ..Default::default()
        });
        let first = IpAddr::from(Ipv4Addr::new(127, 0, 0, 1));
        let second = IpAddr::from(Ipv4Addr::new(127, 0, 0, 2));
        let third = IpAddr::from(Ipv4Addr::new(127, 0, 0, 3));
        let origin = Url::parse("http://rail.test").unwrap().origin();
        for (ip, latency_ms) in [(first, 150), (second, 90), (third, 10)] {
            let mut node = NodeRecord::new(CdnNodeSource::Seed, PersistedScore::new(ip));
            node.client = Some(Arc::new(PrewarmedNode::new(
                ip,
                Client::new(),
                origin.clone(),
            )));
            pool.apply(&mut node, ProbeOutcome::Healthy { latency_ms }, now());
            pool.records.insert(ip, node);
        }
        pool.publish_top();
        assert!(pool.select_read_node().is_none());
        pool.set_enabled(true);
        let selected = pool.select_read_node().unwrap();
        assert_eq!(selected.ip, third);
        assert!(pool.is_read_node_active(&selected));
        assert_eq!(pool.select_read_node().unwrap().ip, second);
        assert_eq!(pool.select_read_node().unwrap().ip, third);
        assert_eq!(pool.status().nodes[2].health, CdnNodeHealth::Healthy);
        pool.report_query_result(third, ProbeOutcome::Healthy { latency_ms: 30 });
        assert_eq!(pool.status().nodes[0].ewma_ms, Some(16.0));
        pool.report_query_result(third, ProbeOutcome::RateLimited { status: 429 });
        assert_eq!(pool.select_read_node().unwrap().ip, second);
        assert!(!pool.is_read_node_active(&selected));
        assert_eq!(pool.status().active_top_n, 1);
    }
}
