use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncFailure {
    pub operation: String,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct YouTubeSyncState {
    pending: Mutex<HashMap<String, SyncFailure>>,
}

impl YouTubeSyncState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn failed(&self, operation: impl Into<String>, message: impl Into<String>) {
        let op = operation.into();
        if let Ok(mut guard) = self.pending.lock() {
            guard.insert(
                op.clone(),
                SyncFailure {
                    operation: op,
                    message: message.into(),
                },
            );
        }
    }

    pub fn succeeded(&self, operation: &str) {
        if let Ok(mut guard) = self.pending.lock() {
            guard.remove(operation);
        }
    }

    pub fn failures(&self) -> Vec<SyncFailure> {
        self.pending
            .lock()
            .map(|g| g.values().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.pending.lock() {
            guard.clear();
        }
    }
}

pub fn shared_youtube_sync_state() -> &'static Arc<YouTubeSyncState> {
    static STATE: OnceLock<Arc<YouTubeSyncState>> = OnceLock::new();
    STATE.get_or_init(|| Arc::new(YouTubeSyncState::new()))
}
