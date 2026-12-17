use std::time::{Duration, Instant, SystemTime};

use core_model::{ClockStatus, unix_time_ms};

pub struct MonotonicClock {
    anchor_instant: Instant,
    server_epoch_at_anchor_ms: i64,
    status: ClockStatus,
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self {
            anchor_instant: Instant::now(),
            server_epoch_at_anchor_ms: unix_time_ms(SystemTime::now()),
            status: ClockStatus::default(),
        }
    }
}

impl MonotonicClock {
    pub fn update(&mut self, status: ClockStatus) {
        if status.synced {
            self.anchor_instant = Instant::now();
            self.server_epoch_at_anchor_ms =
                unix_time_ms(SystemTime::now()).saturating_add(status.offset_ms);
            self.status = status;
        }
    }

    pub fn now_server_ms(&self) -> i64 {
        self.server_epoch_at_anchor_ms.saturating_add(
            i64::try_from(self.anchor_instant.elapsed().as_millis()).unwrap_or(i64::MAX),
        )
    }

    pub fn duration_until_server_ms(&self, target_ms: i64) -> Duration {
        Duration::from_millis(
            u64::try_from(target_ms.saturating_sub(self.now_server_ms())).unwrap_or(0),
        )
    }

    pub fn status(&self) -> ClockStatus {
        self.status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimates_time_from_anchor_only_and_clamps_past_targets() {
        let clock = MonotonicClock {
            anchor_instant: Instant::now() - Duration::from_millis(20),
            server_epoch_at_anchor_ms: 1000,
            status: ClockStatus::default(),
        };
        assert!(clock.now_server_ms() >= 1020);
        assert_eq!(clock.duration_until_server_ms(1000), Duration::ZERO);
        assert!(clock.duration_until_server_ms(1100) <= Duration::from_millis(80));
    }
}
