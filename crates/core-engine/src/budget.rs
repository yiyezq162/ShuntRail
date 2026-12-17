use std::{
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use core_12306::{Client12306, RequestGate};
use core_model::{CoreError, TicketQueryParams, TicketQueryResult};

const QUERY_TTL: Duration = Duration::from_millis(250);
type QueryResult = Result<Arc<TicketQueryResult>, CoreError>;
type QueryEntry = Arc<tokio::sync::Mutex<Option<(Instant, QueryResult)>>>;
type QueryKey = (u64, TicketQueryParams);

pub struct RequestBudget {
    min_spacing: Duration,
    timing: Mutex<Timing>,
    queries: Mutex<HashMap<QueryKey, QueryEntry>>,
}

struct Timing {
    next: Instant,
    throttles: u32,
}

impl RequestBudget {
    pub fn new(min_spacing: Duration) -> Self {
        Self {
            min_spacing,
            timing: Mutex::new(Timing {
                next: Instant::now(),
                throttles: 0,
            }),
            queries: Mutex::new(HashMap::new()),
        }
    }

    pub async fn query(
        &self,
        client: &Client12306,
        session_revision: u64,
        params: &TicketQueryParams,
    ) -> Result<Arc<TicketQueryResult>, CoreError> {
        let entry = {
            let mut queries = self.queries.lock().expect("query cache lock");
            queries.retain(|_, entry| {
                Arc::strong_count(entry) > 1
                    || entry.try_lock().map_or(true, |value| {
                        value
                            .as_ref()
                            .is_some_and(|(created, _)| created.elapsed() < QUERY_TTL)
                    })
            });
            queries
                .entry((session_revision, params.clone()))
                .or_default()
                .clone()
        };
        let mut current = entry.lock().await;
        if let Some((created, result)) = current.as_ref()
            && created.elapsed() < QUERY_TTL
        {
            return result.clone();
        }
        let result = client.query_tickets(params).await.map(Arc::new);
        *current = Some((Instant::now(), result.clone()));
        result
    }
}

impl RequestGate for RequestBudget {
    fn acquire(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async move {
            loop {
                let delay = {
                    let mut timing = self.timing.lock().expect("request budget lock");
                    let now = Instant::now();
                    if now >= timing.next {
                        timing.next = now + self.min_spacing;
                        return;
                    }
                    timing.next.saturating_duration_since(now)
                };
                tokio::time::sleep(delay).await;
            }
        })
    }

    fn observe(&self, status: u16) {
        let mut timing = self.timing.lock().expect("request budget lock");
        if matches!(status, 403 | 429) {
            timing.throttles = (timing.throttles + 1).min(5);
            let backoff = Duration::from_millis(250 * (1 << timing.throttles));
            timing.next = timing.next.max(Instant::now() + backoff);
        } else if (200..300).contains(&status) {
            timing.throttles = timing.throttles.saturating_sub(1);
        }
    }
}

pub fn jittered_delay(base_ms: u32, jitter_ms: u32) -> Duration {
    Duration::from_millis(u64::from(base_ms) + u64::from(fastrand::u32(0..=jitter_ms)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_reacts_to_throttling_and_jitter_preserves_minimum_delay() {
        let budget = RequestBudget::new(Duration::from_millis(100));
        budget.observe(429);
        let first = budget.timing.lock().unwrap().next;
        budget.observe(403);
        assert!(budget.timing.lock().unwrap().next > first);
        for _ in 0..16 {
            assert!((250..=300).contains(&jittered_delay(250, 50).as_millis()));
        }
        assert_eq!(jittered_delay(250, 0), Duration::from_millis(250));
    }
}
