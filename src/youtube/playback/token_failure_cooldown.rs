use crate::youtube::playback::extraction_cooldown::playback_elapsed_ms;
use crate::youtube::playback::playback_network_state::{
    PlaybackNetworkState, PlaybackNetworkStateStore,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Scope {
    visitor_data: Option<String>,
    cookie: Option<String>,
    network: PlaybackNetworkState,
}

/// Exponential cooldown for PO-token minting failures, scoped by session and network.
pub struct TokenFailureCooldown {
    elapsed_ms: fn() -> u64,
    network_state: fn() -> PlaybackNetworkState,
    scope: Option<Scope>,
    until_ms: u64,
    backoff_ms: u64,
}

impl Default for TokenFailureCooldown {
    fn default() -> Self {
        Self::new()
    }
}

impl TokenFailureCooldown {
    const INITIAL_BACKOFF_MS: u64 = 30_000;
    const MAX_BACKOFF_MS: u64 = 120_000;

    pub fn new() -> Self {
        Self {
            elapsed_ms: playback_elapsed_ms,
            network_state: PlaybackNetworkStateStore::current,
            scope: None,
            until_ms: 0,
            backoff_ms: Self::INITIAL_BACKOFF_MS,
        }
    }

    pub fn with_clocks(
        elapsed_ms: fn() -> u64,
        network_state: fn() -> PlaybackNetworkState,
    ) -> Self {
        Self {
            elapsed_ms,
            network_state,
            scope: None,
            until_ms: 0,
            backoff_ms: Self::INITIAL_BACKOFF_MS,
        }
    }

    pub fn is_cooling_down(&mut self, visitor_data: Option<&str>, cookie: Option<&str>) -> bool {
        let current = Scope {
            visitor_data: visitor_data.map(ToString::to_string),
            cookie: cookie.map(ToString::to_string),
            network: (self.network_state)(),
        };
        if let Some(prev) = &self.scope {
            let visitor_changed = match (prev.visitor_data.as_deref(), visitor_data) {
                (Some(a), Some(b)) => a != b,
                _ => false,
            };
            if prev.cookie != current.cookie || prev.network != current.network || visitor_changed {
                self.reset();
            }
        } else {
            self.reset();
        }
        let retained_visitor = current
            .visitor_data
            .or_else(|| self.scope.as_ref().and_then(|s| s.visitor_data.clone()));
        self.scope = Some(Scope {
            visitor_data: retained_visitor,
            cookie: current.cookie,
            network: current.network,
        });
        (self.elapsed_ms)() < self.until_ms
    }

    pub fn record_failure(&mut self, visitor_data: Option<&str>, cookie: Option<&str>) {
        if let Some(prev) = &self.scope {
            if prev.network != (self.network_state)() {
                self.reset();
                return;
            }
        }
        self.is_cooling_down(visitor_data, cookie);
        self.until_ms = (self.elapsed_ms)().saturating_add(self.backoff_ms);
        self.backoff_ms = (self.backoff_ms.saturating_mul(2)).min(Self::MAX_BACKOFF_MS);
    }

    pub fn reset(&mut self) {
        self.scope = None;
        self.until_ms = 0;
        self.backoff_ms = Self::INITIAL_BACKOFF_MS;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NOW: AtomicU64 = AtomicU64::new(1_000);

    fn test_now() -> u64 {
        NOW.load(Ordering::Relaxed)
    }

    fn test_net() -> PlaybackNetworkState {
        PlaybackNetworkState::default()
    }

    #[test]
    fn backs_off_and_resets_on_cookie_change() {
        NOW.store(1_000, Ordering::Relaxed);
        let mut cd = TokenFailureCooldown::with_clocks(test_now, test_net);
        assert!(!cd.is_cooling_down(Some("v1"), Some("c1")));

        cd.record_failure(Some("v1"), Some("c1"));
        assert!(cd.is_cooling_down(Some("v1"), Some("c1")));
        assert!(!cd.is_cooling_down(Some("v1"), Some("c2")));
    }
}
