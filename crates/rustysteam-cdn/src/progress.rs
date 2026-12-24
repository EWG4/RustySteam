//! Progress figures for display.

use std::collections::VecDeque;
use std::time::Duration;
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// Checking what is already on disk.
    #[default]
    Preparing,
    Downloading,
    Paused,
    /// Every chunk is stored; the last files are being verified.
    Verifying,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Progress {
    pub phase: Phase,
    /// Installed size of the content that is in place, including what was there before.
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Received from content servers in this run, i.e. compressed.
    pub bytes_received: u64,
    /// Received per second, averaged over the last few seconds.
    pub speed: u64,
    /// Written to disk per second, i.e. unpacked.
    pub disk_speed: u64,
    pub eta: Option<Duration>,
    /// Chunks being transferred right now.
    pub active: usize,
}

impl Progress {
    /// Between 0 and 1. An empty depot counts as complete.
    pub fn fraction(&self) -> f32 {
        if self.bytes_total == 0 {
            return 1.0;
        }
        (self.bytes_done as f64 / self.bytes_total as f64) as f32
    }
}

const WINDOW: Duration = Duration::from_secs(5);

/// Averages throughput over a sliding window.
#[derive(Debug, Default)]
pub struct SpeedMeter {
    samples: VecDeque<(Instant, u64)>,
    sum: u64,
}

impl SpeedMeter {
    pub fn record(&mut self, now: Instant, amount: u64) {
        self.samples.push_back((now, amount));
        self.sum += amount;
        self.trim(now);
    }

    fn trim(&mut self, now: Instant) {
        while let Some((time, amount)) = self.samples.front()
            && now.duration_since(*time) > WINDOW
        {
            self.sum -= amount;
            self.samples.pop_front();
        }
    }

    /// Units per second.
    pub fn rate(&mut self, now: Instant) -> u64 {
        self.trim(now);
        let Some((oldest, _)) = self.samples.front() else {
            return 0;
        };
        // At least a second, or the first sample would produce an absurd rate.
        let span = now.duration_since(*oldest).max(Duration::from_secs(1));
        (self.sum as f64 / span.as_secs_f64()) as u64
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.sum = 0;
    }
}

/// Time for `remaining` units at `rate` units per second.
pub fn eta(remaining: u64, rate: u64) -> Option<Duration> {
    (rate > 0).then(|| Duration::from_secs(remaining.div_ceil(rate)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_is_a_sliding_average() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut meter = SpeedMeter::default();
        assert_eq!(meter.rate(at(0)), 0);
        for second in 0..5 {
            meter.record(at(second), 100);
        }
        assert_eq!(meter.rate(at(5)), 100);
        assert_eq!(meter.rate(at(8)), 40, "old samples have left the window");
        assert_eq!(meter.rate(at(60)), 0);
        meter.record(at(61), 10);
        meter.clear();
        assert_eq!(meter.rate(at(61)), 0);
    }

    #[test]
    fn eta_and_fraction_handle_zero() {
        assert_eq!(eta(10, 0), None);
        assert_eq!(eta(10, 3), Some(Duration::from_secs(4)));
        assert_eq!(Progress::default().fraction(), 1.0);
    }
}
