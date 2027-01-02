use std::sync::Mutex;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetroSkipEvent {
    pub seq: u64,
    pub backward_destination: Option<String>,
}

/// Thread-safe Rust equivalent of `MetroEasterEggState.kt`.
#[derive(Debug, Default)]
pub struct MetroEasterEggState {
    latest_skip: Mutex<MetroSkipEvent>,
}

impl MetroEasterEggState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_skip(&self, backward_destination: Option<&str>) {
        if let Ok(mut guard) = self.latest_skip.lock() {
            guard.seq = guard.seq.wrapping_add(1);
            guard.backward_destination = backward_destination.map(str::to_string);
        }
    }

    pub fn latest_skip(&self) -> MetroSkipEvent {
        self.latest_skip
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}
