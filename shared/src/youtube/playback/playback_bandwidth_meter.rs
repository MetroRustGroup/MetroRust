use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DEFAULT_BROADBAND_BPS: u64 = 20 * 1_000_000;
const DEFAULT_CELLULAR_BPS: u64 = 3 * 1_000_000;
const MIN_SAMPLE_DURATION_MS: u64 = 20;
const MIN_SAMPLE_BYTES: u64 = 8 * 1024;
const ALPHA: f64 = 0.25;
const MAX_RECENT_SAMPLES: usize = 64;
const MIN_RECENT_TRANSFER_MS: u64 = 1_000;

struct RecentSample {
    at: Instant,
    bytes: u64,
    duration_ms: u64,
}

struct MeterState {
    current_estimate_bps: u64,
    sample_count: u64,
    recent_samples: VecDeque<RecentSample>,
}

impl Default for MeterState {
    fn default() -> Self {
        Self {
            current_estimate_bps: DEFAULT_BROADBAND_BPS,
            sample_count: 0,
            recent_samples: VecDeque::with_capacity(MAX_RECENT_SAMPLES),
        }
    }
}

/// Estimates throughput in bits per second using an exponential moving average.
pub struct PlaybackBandwidthMeter {
    inner: Mutex<MeterState>,
    network_state: Arc<PlaybackNetworkStateStore>,
}

impl Default for PlaybackBandwidthMeter {
    fn default() -> Self {
        Self::new(Arc::new(PlaybackNetworkStateStore::default()))
    }
}

impl PlaybackBandwidthMeter {
    pub fn new(network_state: Arc<PlaybackNetworkStateStore>) -> Self {
        Self {
            inner: Mutex::new(MeterState::default()),
            network_state,
        }
    }

    pub fn estimated_bandwidth_bps(&self) -> u64 {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.sample_count == 0 {
            let network = self.network_state.current();
            if network.is_cellular
                || network.scope.to_ascii_lowercase().contains("cell")
                || !network.connected
            {
                DEFAULT_CELLULAR_BPS
            } else {
                DEFAULT_BROADBAND_BPS
            }
        } else {
            guard.current_estimate_bps
        }
    }

    pub fn record_sample(&self, bytes: u64, duration_ms: u64) {
        if bytes < MIN_SAMPLE_BYTES || duration_ms < MIN_SAMPLE_DURATION_MS {
            return;
        }
        let instant_bps = (((bytes as f64) * 8.0 * 1000.0) / (duration_ms as f64))
            .round()
            .max(100_000.0) as u64;

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.sample_count == 0 {
            guard.current_estimate_bps = instant_bps;
        } else {
            guard.current_estimate_bps =
                (ALPHA * (instant_bps as f64) + (1.0 - ALPHA) * (guard.current_estimate_bps as f64))
                    as u64;
        }
        guard.sample_count += 1;
        guard.recent_samples.push_back(RecentSample {
            at: Instant::now(),
            bytes,
            duration_ms,
        });
        if guard.recent_samples.len() > MAX_RECENT_SAMPLES {
            guard.recent_samples.pop_front();
        }
    }

    /// Returns `None` with less than one second of transfer time; unlike EMA, drops stale fast samples.
    pub fn recent_bandwidth_bps(&self, window: Duration) -> Option<u64> {
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        let mut transfer_ms = 0u64;
        let mut total_bytes = 0u64;
        for sample in &guard.recent_samples {
            if now.saturating_duration_since(sample.at) <= window {
                transfer_ms = transfer_ms.saturating_add(sample.duration_ms);
                total_bytes = total_bytes.saturating_add(sample.bytes);
            }
        }
        if transfer_ms < MIN_RECENT_TRANSFER_MS {
            None
        } else {
            Some(total_bytes.saturating_mul(8_000) / transfer_ms)
        }
    }

    pub fn reset(&self, initial_estimate_bps: Option<u64>) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.sample_count = u64::from(initial_estimate_bps.is_some());
        guard.recent_samples.clear();
        guard.current_estimate_bps = initial_estimate_bps.unwrap_or(DEFAULT_BROADBAND_BPS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_ema_and_recent_samples() {
        let meter = PlaybackBandwidthMeter::default();
        meter.reset(None);
        meter.record_sample(1_000_000, 1_000);
        let est = meter.estimated_bandwidth_bps();
        assert_eq!(est, 8_000_000);
        assert_eq!(
            meter.recent_bandwidth_bps(Duration::from_secs(30)),
            Some(8_000_000)
        );
    }
}
