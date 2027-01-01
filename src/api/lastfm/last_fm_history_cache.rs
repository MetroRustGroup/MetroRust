use crate::api::lastfm::last_fm::LastFmListen;
use std::sync::Mutex;

#[derive(Default)]
pub struct LastFmHistoryCache {
    user: Option<String>,
    since_ms: u64,
    until_ms: u64,
    listens: Vec<LastFmListen>,
}

impl LastFmHistoryCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cached_range(&self, user: &str, since_ms: u64, until_ms: u64) -> Option<Vec<LastFmListen>> {
        if self.user.as_deref() != Some(user)
            || since_ms < self.since_ms
            || until_ms > self.until_ms
        {
            return None;
        }
        Some(
            self.listens
                .iter()
                .filter(|l| l.timestamp_ms >= since_ms && l.timestamp_ms <= until_ms)
                .cloned()
                .collect(),
        )
    }

    pub fn store(&mut self, user: &str, since_ms: u64, until_ms: u64, listens: Vec<LastFmListen>) {
        self.user = Some(user.to_string());
        self.since_ms = since_ms;
        self.until_ms = until_ms;
        self.listens = listens;
    }
}

pub static SHARED_LASTFM_HISTORY_CACHE: Mutex<Option<LastFmHistoryCache>> = Mutex::new(None);
