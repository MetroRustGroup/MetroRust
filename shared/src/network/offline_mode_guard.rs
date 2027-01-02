use std::fmt;
use std::future::Future;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::watch;

/// Error raised when a non-local network request is attempted while offline mode is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfflineModeException;

impl fmt::Display for OfflineModeException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Blocked by offline mode")
    }
}

impl std::error::Error for OfflineModeException {}

impl From<OfflineModeException> for std::io::Error {
    fn from(err: OfflineModeException) -> Self {
        std::io::Error::new(std::io::ErrorKind::NotConnected, err)
    }
}

/// Process-scoped guard tracking user-configured offline mode and notifying active requests.
pub struct OfflineModeGuard {
    blocked: AtomicBool,
    watch_tx: watch::Sender<bool>,
}

impl Default for OfflineModeGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl OfflineModeGuard {
    pub fn new() -> Self {
        let (watch_tx, _) = watch::channel(false);
        Self {
            blocked: AtomicBool::new(false),
            watch_tx,
        }
    }

    /// Returns whether offline mode is currently blocking internet requests.
    pub fn is_blocked(&self) -> bool {
        self.blocked.load(Ordering::Acquire)
    }

    /// Updates offline mode state and notifies all active watchers.
    pub fn set_blocked(&self, blocked: bool) {
        self.blocked.store(blocked, Ordering::Release);
        let _ = self.watch_tx.send(blocked);
    }

    /// Subscribes to reactive offline-mode state changes.
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.watch_tx.subscribe()
    }

    /// Checks synchronously whether a request to `host` is blocked by offline mode.
    pub fn is_host_blocked(&self, host: &str) -> bool {
        self.is_blocked() && !is_local_network_host(host)
    }

    /// Ensures `host` is allowed under current offline-mode settings.
    pub fn ensure_allowed(&self, host: &str) -> Result<(), OfflineModeException> {
        if self.is_host_blocked(host) {
            Err(OfflineModeException)
        } else {
            Ok(())
        }
    }

    /// Suspends until offline mode stops blocking internet access.
    pub async fn await_allows_internet(&self) {
        let mut rx = self.subscribe();
        while *rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    }

    /// Runs `fut` and cancels it immediately with `OfflineModeException` if offline mode activates mid-flight.
    pub async fn end_when_blocked<F, T>(&self, fut: F) -> Result<T, OfflineModeException>
    where
        F: Future<Output = T>,
    {
        if self.is_blocked() {
            return Err(OfflineModeException);
        }

        let mut rx = self.subscribe();
        if *rx.borrow() {
            return Err(OfflineModeException);
        }

        tokio::pin!(fut);
        loop {
            tokio::select! {
                biased;
                changed = rx.changed() => {
                    if changed.is_ok() && *rx.borrow() {
                        return Err(OfflineModeException);
                    }
                }
                res = &mut fut => return Ok(res),
            }
        }
    }
}

/// Returns true if `host` is a local/LAN/mDNS target exempted from offline-mode blocking.
pub fn is_local_network_host(host: &str) -> bool {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return false;
    }
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let lower = unbracketed.to_ascii_lowercase();

    if lower == "localhost" || lower.ends_with(".local") {
        return true;
    }

    if let Ok(ip) = lower.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => {
                v4.is_loopback()
                    || v4.is_private()
                    || v4.is_link_local()
                    || v4.is_unspecified()
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
            }
        };
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_hosts_are_exempted() {
        assert!(is_local_network_host("localhost"));
        assert!(is_local_network_host("speaker.local"));
        assert!(is_local_network_host("127.0.0.1"));
        assert!(is_local_network_host("[::1]"));
        assert!(is_local_network_host("192.168.1.42"));
        assert!(is_local_network_host("10.0.0.5"));
        assert!(!is_local_network_host("music.youtube.com"));
        assert!(!is_local_network_host("lrclib.net"));
    }
}
