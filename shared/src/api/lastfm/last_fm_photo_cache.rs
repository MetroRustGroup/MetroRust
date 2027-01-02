use crate::api::lastfm::last_fm_photo_details::LastFmPhotoDetails;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_ENTRIES: usize = 100;
const TTL: Duration = Duration::from_secs(24 * 60 * 60);

struct CacheEntry {
    details: LastFmPhotoDetails,
    expires_at: Instant,
}

pub struct LastFmPhotoCache {
    entries: Mutex<(HashMap<String, CacheEntry>, VecDeque<String>)>,
}

impl Default for LastFmPhotoCache {
    fn default() -> Self {
        Self::new()
    }
}

impl LastFmPhotoCache {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new((HashMap::new(), VecDeque::new())),
        }
    }

    pub fn peek(&self, url: &str) -> Option<LastFmPhotoDetails> {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.0.get(url).map(|e| e.details.clone())
    }

    pub fn get_fresh(&self, url: &str) -> Option<LastFmPhotoDetails> {
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = guard.0.get(url)?;
        if Instant::now() < entry.expires_at {
            Some(entry.details.clone())
        } else {
            None
        }
    }

    pub fn put(&self, url: &str, details: LastFmPhotoDetails, ttl: Option<Duration>) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while guard.0.len() >= MAX_ENTRIES {
            if let Some(oldest) = guard.1.pop_front() {
                guard.0.remove(&oldest);
            } else {
                break;
            }
        }
        guard.1.retain(|k| k != url);
        guard.1.push_back(url.to_string());
        guard.0.insert(
            url.to_string(),
            CacheEntry {
                details,
                expires_at: Instant::now() + ttl.unwrap_or(TTL),
            },
        );
    }
}
