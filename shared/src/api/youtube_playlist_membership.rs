use crate::model::models::SongItem;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct PlaylistMembership {
    pub counts: HashMap<String, usize>,
    pub complete: bool,
    pub online: bool,
    pub item_ids: HashMap<String, Option<Vec<String>>>,
}

impl PlaylistMembership {
    pub fn ids(&self) -> HashSet<String> {
        self.counts.keys().cloned().collect()
    }

    pub fn from_songs(songs: &[SongItem], complete: bool, online: bool) -> Self {
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut grouped: HashMap<String, Vec<Option<String>>> = HashMap::new();
        for s in songs {
            *counts.entry(s.id.clone()).or_insert(0) += 1;
            grouped
                .entry(s.id.clone())
                .or_default()
                .push(s.playlist_set_video_id.clone());
        }
        let item_ids = grouped
            .into_iter()
            .map(|(k, vals)| {
                let resolved = if vals.iter().any(Option::is_none) {
                    None
                } else {
                    Some(vals.into_iter().flatten().collect())
                };
                (k, resolved)
            })
            .collect();
        Self {
            counts,
            complete,
            online,
            item_ids,
        }
    }
}

struct CacheEntry {
    revision: u64,
    observed_at: Instant,
    membership: Option<PlaylistMembership>,
}

pub struct YouTubePlaylistMembership {
    entries: Mutex<HashMap<String, CacheEntry>>,
}

impl Default for YouTubePlaylistMembership {
    fn default() -> Self {
        Self::new()
    }
}

impl YouTubePlaylistMembership {
    const TTL: Duration = Duration::from_secs(5 * 60);

    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn cached(&self, playlist_id: &str) -> Option<PlaylistMembership> {
        let key = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let entry = guard.get(key)?;
        if entry.observed_at.elapsed() < Self::TTL {
            entry.membership.clone()
        } else {
            None
        }
    }

    pub fn remember(&self, playlist_id: &str, membership: PlaylistMembership) {
        if !membership.online {
            return;
        }
        let key = playlist_id
            .strip_prefix("VL")
            .unwrap_or(playlist_id)
            .to_string();
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rev = guard.get(&key).map(|e| e.revision + 1).unwrap_or(1);
        guard.insert(
            key,
            CacheEntry {
                revision: rev,
                observed_at: Instant::now(),
                membership: Some(membership),
            },
        );
    }

    pub fn invalidate(&self, playlist_id: &str) {
        let key = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = guard.get_mut(key) {
            entry.revision += 1;
            entry.membership = None;
        }
    }
}
