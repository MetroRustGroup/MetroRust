use crate::network::offline_mode_guard::set_offline_blocked;
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OfflineMode {
    #[default]
    Off,
    WifiOnly,
    NoInternet,
}

impl OfflineMode {
    pub fn blocks(self, network: &PlaybackNetworkState) -> bool {
        match self {
            Self::Off => false,
            Self::WifiOnly => network.is_cellular || network.scope.is_empty(),
            Self::NoInternet => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaybackNetworkState {
    pub scope: String,
    pub connected: bool,
    pub is_cellular: bool,
}

impl Default for PlaybackNetworkState {
    fn default() -> Self {
        Self {
            scope: "desktop".to_string(),
            connected: true,
            is_cellular: false,
        }
    }
}

impl PlaybackNetworkState {
    pub fn new(scope: impl Into<String>, connected: bool, is_cellular: bool) -> Result<Self, String> {
        let scope = scope.into();
        if scope.len() > 128 {
            return Err("Network scope is too long".to_string());
        }
        if scope.chars().any(char::is_whitespace) {
            return Err("Network scope must be normalized".to_string());
        }
        Ok(Self {
            scope,
            connected,
            is_cellular,
        })
    }

    /// Separates stored state per network and by whether that network was validated.
    pub fn connectivity_scope(&self) -> String {
        format!(
            "{}:{}",
            self.scope,
            if self.connected { "validated" } else { "offline" }
        )
    }
}

struct StoreInner {
    device: PlaybackNetworkState,
    offline_mode: OfflineMode,
    state_tx: watch::Sender<PlaybackNetworkState>,
    blocked_tx: watch::Sender<bool>,
}

static NETWORK_STORE: OnceLock<Mutex<StoreInner>> = OnceLock::new();

fn store() -> &'static Mutex<StoreInner> {
    NETWORK_STORE.get_or_init(|| {
        let initial = PlaybackNetworkState::default();
        let (state_tx, _) = watch::channel(initial.clone());
        let (blocked_tx, _) = watch::channel(false);
        Mutex::new(StoreInner {
            device: initial,
            offline_mode: OfflineMode::Off,
            state_tx,
            blocked_tx,
        })
    })
}

/// The network the app may use. While `OfflineMode` forbids the device's network, `current()`
/// reports it as disconnected while `is_blocked()` distinguishes user-configured offline mode.
pub struct PlaybackNetworkStateStore;

impl PlaybackNetworkStateStore {
    pub fn current() -> PlaybackNetworkState {
        store()
            .lock()
            .expect("PlaybackNetworkStateStore lock poisoned")
            .state_tx
            .borrow()
            .clone()
    }

    pub fn is_blocked() -> bool {
        *store()
            .lock()
            .expect("PlaybackNetworkStateStore lock poisoned")
            .blocked_tx
            .borrow()
    }

    pub fn subscribe() -> watch::Receiver<PlaybackNetworkState> {
        store()
            .lock()
            .expect("PlaybackNetworkStateStore lock poisoned")
            .state_tx
            .subscribe()
    }

    pub fn subscribe_blocked() -> watch::Receiver<bool> {
        store()
            .lock()
            .expect("PlaybackNetworkStateStore lock poisoned")
            .blocked_tx
            .subscribe()
    }

    pub fn publish(state: PlaybackNetworkState) {
        let mut guard = store()
            .lock()
            .expect("PlaybackNetworkStateStore lock poisoned");
        guard.device = state;
        Self::update_locked(&mut guard);
    }

    pub fn set_offline_mode(mode: OfflineMode) {
        let mut guard = store()
            .lock()
            .expect("PlaybackNetworkStateStore lock poisoned");
        guard.offline_mode = mode;
        Self::update_locked(&mut guard);
    }

    fn update_locked(guard: &mut StoreInner) {
        let blocked = guard.offline_mode.blocks(&guard.device);
        set_offline_blocked(blocked);
        let _ = guard.blocked_tx.send_if_modified(|cur| {
            if *cur != blocked {
                *cur = blocked;
                true
            } else {
                false
            }
        });
        let next = PlaybackNetworkState {
            scope: guard.device.scope.clone(),
            connected: guard.device.connected && !blocked,
            is_cellular: guard.device.is_cellular,
        };
        let _ = guard.state_tx.send_if_modified(|cur| {
            if *cur != next {
                *cur = next;
                true
            } else {
                false
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connectivity_scope_tracks_validation() {
        let online = PlaybackNetworkState::new("wifi", true, false).unwrap();
        assert_eq!(online.connectivity_scope(), "wifi:validated");
        let offline = PlaybackNetworkState::new("wifi", false, false).unwrap();
        assert_eq!(offline.connectivity_scope(), "wifi:offline");
    }
}
