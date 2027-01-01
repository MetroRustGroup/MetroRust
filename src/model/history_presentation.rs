use crate::model::models::{SongItem, Track};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntryUi {
    pub id: String,
    pub song_id: String,
    pub title: String,
    pub artists: String,
    pub album: Option<String>,
    pub thumbnail_url: Option<String>,
    pub played_at: u64,
    pub remote_feedback_token: Option<String>,
    pub play_time_ms: Option<u64>,
    pub remote_date_label: Option<String>,
    pub remote_order: i32,
    pub has_estimated_date: bool,
}

impl HistoryEntryUi {
    pub fn to_song_item(&self) -> SongItem {
        let mut song = SongItem::from_track(&Track {
            video_id: self.song_id.clone(),
            title: self.title.clone(),
            artist: self.artists.clone(),
            duration: None,
            thumbnail_url: self.thumbnail_url.clone(),
        });
        song.album = self.album.clone();
        song
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryDateBucket {
    Today,
    Yesterday,
    ThisWeek,
    LastWeek,
    Month,
}

pub fn history_date_bucket(played_at_ms: u64, now_ms: u64) -> HistoryDateBucket {
    let day_played = played_at_ms / 86_400_000;
    let day_now = now_ms / 86_400_000;
    if day_played >= day_now {
        HistoryDateBucket::Today
    } else if day_played + 1 == day_now {
        HistoryDateBucket::Yesterday
    } else if day_played + 7 > day_now {
        HistoryDateBucket::ThisWeek
    } else if day_played + 14 > day_now {
        HistoryDateBucket::LastWeek
    } else {
        HistoryDateBucket::Month
    }
}

pub fn toggle_displayed_history_selection<T: Eq + std::hash::Hash + Clone>(
    selected: &HashSet<T>,
    displayed: &HashSet<T>,
) -> HashSet<T> {
    if !displayed.is_empty() && displayed.is_subset(selected) {
        HashSet::new()
    } else {
        selected.union(displayed).cloned().collect()
    }
}
