use crate::youtube::playback::playback_network_state::{
    PlaybackNetworkState, PlaybackNetworkStateStore,
};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Scope {
    visitor_data: Option<String>,
    cookie: Option<String>,
    network: PlaybackNetworkState,
}

/// Exponential cooldown for PO-token minting failures, scoped by session and network.
pub struct TokenFailureCooldown {
    started_at: Instant,
    custom_elapsed_ms: Option<fn() -> u64>,
    network_store: Arc<PlaybackNetworkStateStore>,
    custom_network_state: Option<fn() -> PlaybackNetworkState>,
    scope: Option<Scope>,
    until_ms: u64,
    backoff_ms: u64,
}

impl Default for TokenFailureCooldown {
    fn default() -> Self {
        Self::new(Arc::new(PlaybackNetworkStateStore::default()))
    }
}

impl TokenFailureCooldown {
    const INITIAL_BACKOFF_MS: u64 = 30_000;
    const MAX_BACKOFF_MS: u64 = 120_000;

    pub fn new(network_store: Arc<PlaybackNetworkStateStore>) -> Self {
        Self {
            started_at: Instant::now(),
            custom_elapsed_ms: None,
            network_store,
            custom_network_state: None,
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
            started_at: Instant::now(),
            custom_elapsed_ms: Some(elapsed_ms),
            network_store: Arc::new(PlaybackNetworkStateStore::default()),
            custom_network_state: Some(network_state),
            scope: None,
            until_ms: 0,
            backoff_ms: Self::INITIAL_BACKOFF_MS,
        }
    }

    fn elapsed_ms(&self) -> u64 {
        match self.custom_elapsed_ms {
            Some(f) => f(),
            None => self.started_at.elapsed().as_millis() as u64,
        }
    }

    fn current_network(&self) -> PlaybackNetworkState {
        match self.custom_network_state {
            Some(f) => f(),
            None => self.network_store.current(),
        }
    }

    pub fn is_cooling_down(&mut self, visitor_data: Option<&str>, cookie: Option<&str>) -> bool {
        let current = Scope {
            visitor_data: visitor_data.map(ToString::to_string),
            cookie: cookie.map(ToString::to_string),
            network: self.current_network(),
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
        self.elapsed_ms() < self.until_ms
    }

    pub fn record_failure(&mut self, visitor_data: Option<&str>, cookie: Option<&str>) {
        if let Some(prev) = &self.scope {
            if prev.network != self.current_network() {
                self.reset();
                return;
            }
        }
        self.is_cooling_down(visitor_data, cookie);
        self.until_ms = self.elapsed_ms().saturating_add(self.backoff_ms);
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
