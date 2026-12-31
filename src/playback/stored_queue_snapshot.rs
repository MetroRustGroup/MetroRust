use crate::model::models::SongItem;
use crate::playback::music_queue::MusicQueueSnapshot;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredQueueSnapshot {
    #[serde(default)]
    pub is_shuffled: bool,
    #[serde(default)]
    pub recommendations_songs_only: bool,
    #[serde(default = "default_neg_one")]
    pub current_index: isize,
    // Compact deduplicated v2 format
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub songs: Option<Vec<SongItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrences: Option<Vec<usize>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_ids: Option<Vec<Option<String>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_titles: Option<Vec<Option<String>>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub original_indices: Vec<usize>,
    // Legacy format fallback
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displayed_items: Option<Vec<SongItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_items: Option<Vec<SongItem>>,
}

fn default_neg_one() -> isize {
    -1
}

impl StoredQueueSnapshot {
    pub fn from_snapshot(snapshot: &MusicQueueSnapshot) -> Self {
        let normalized = snapshot.for_restore(true);
        let mut songs: Vec<SongItem> = Vec::new();
        let mut song_to_idx: HashMap<SongItem, usize> = HashMap::new();
        let mut occurrences: Vec<usize> = Vec::with_capacity(normalized.original_items.len());
        let mut playlist_ids: Vec<Option<String>> = Vec::with_capacity(normalized.original_items.len());
        let mut playlist_titles: Vec<Option<String>> = Vec::with_capacity(normalized.original_items.len());
        let mut has_any_playlist = false;

        for item in &normalized.original_items {
            if let Some(pl) = &item.queue_playlist {
                has_any_playlist = true;
                playlist_ids.push(Some(pl.id.clone()));
                playlist_titles.push(Some(pl.title.clone()));
            } else {
                playlist_ids.push(None);
                playlist_titles.push(None);
            }

            let mut base = item.clone();
            base.queue_playlist = None;
            let idx = if let Some(&existing) = song_to_idx.get(&base) {
                existing
            } else {
                let next = songs.len();
                song_to_idx.insert(base.clone(), next);
                songs.push(base);
                next
            };
            occurrences.push(idx);
        }

        Self {
            is_shuffled: normalized.is_shuffled,
            recommendations_songs_only: normalized.recommendations_songs_only,
            current_index: normalized.current_index,
            songs: Some(songs),
            occurrences: Some(occurrences),
            playlist_ids: has_any_playlist.then_some(playlist_ids),
            playlist_titles: has_any_playlist.then_some(playlist_titles),
            original_indices: normalized.original_indices,
            displayed_items: None,
            original_items: None,
        }
    }

    pub fn into_snapshot(self) -> MusicQueueSnapshot {
        if let (Some(songs), Some(occurrences)) = (self.songs, self.occurrences) {
            let mut original_items = Vec::with_capacity(occurrences.len());
            for (i, &song_idx) in occurrences.iter().enumerate() {
                let Some(base) = songs.get(song_idx) else {
                    continue;
                };
                let pid = self
                    .playlist_ids
                    .as_ref()
                    .and_then(|v| v.get(i))
                    .and_then(|o| o.as_deref());
                let ptitle = self
                    .playlist_titles
                    .as_ref()
                    .and_then(|v| v.get(i))
                    .and_then(|o| o.as_deref());
                original_items.push(base.from_playlist(pid, ptitle));
            }

            let displayed_items: Vec<SongItem> = if self.original_indices.len() == original_items.len() {
                self.original_indices
                    .iter()
                    .filter_map(|&o| original_items.get(o).cloned())
                    .collect()
            } else {
                original_items.clone()
            };

            return MusicQueueSnapshot {
                is_shuffled: self.is_shuffled,
                recommendations_songs_only: self.recommendations_songs_only,
                current_index: self.current_index,
                displayed_items,
                original_items,
                original_indices: self.original_indices,
                displayed_entry_keys: Vec::new(),
                undo_identity: 0,
            };
        }

        let disp = self.displayed_items.unwrap_or_default();
        let orig = self.original_items.unwrap_or_else(|| disp.clone());
        MusicQueueSnapshot {
            is_shuffled: self.is_shuffled,
            recommendations_songs_only: self.recommendations_songs_only,
            current_index: self.current_index,
            displayed_items: disp,
            original_items: orig,
            original_indices: self.original_indices,
            displayed_entry_keys: Vec::new(),
            undo_identity: 0,
        }
    }
}

pub fn has_same_structure(a: &MusicQueueSnapshot, b: &MusicQueueSnapshot) -> bool {
    if std::ptr::eq(a, b) {
        return true;
    }
    a.is_shuffled == b.is_shuffled
        && a.recommendations_songs_only == b.recommendations_songs_only
        && a.displayed_items == b.displayed_items
        && a.original_items == b.original_items
        && a.original_indices == b.original_indices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> SongItem {
        SongItem {
            id: id.into(),
            title: id.into(),
            artist: "Artist".into(),
            artist_id: None,
            album: None,
            album_id: None,
            duration_seconds: Some(200),
            thumbnail_url: None,
            is_unavailable: false,
            is_recommended: false,
            is_manually_added: false,
            queue_playlist: None,
        }
    }

    #[test]
    fn compact_roundtrip_and_structural_equality() {
        let s1 = MusicQueueSnapshot {
            is_shuffled: false,
            recommendations_songs_only: false,
            current_index: 0,
            displayed_items: vec![song("x"), song("x")],
            original_items: vec![song("x"), song("x")],
            original_indices: vec![0, 1],
            displayed_entry_keys: vec![0, 1],
            undo_identity: 1,
        };
        let stored = StoredQueueSnapshot::from_snapshot(&s1);
        assert_eq!(stored.songs.as_ref().unwrap().len(), 1);
        let restored = stored.into_snapshot();
        assert!(has_same_structure(&s1, &restored));
    }
}
