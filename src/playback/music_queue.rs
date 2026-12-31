use crate::model::models::SongItem;
use crate::playback::spread_shuffle::{
    ShuffleKeys, insert_spread, spread_shuffled_indices,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicQueueEntry {
    pub key: u64,
    pub song: SongItem,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MusicQueueState {
    pub entries: Vec<MusicQueueEntry>,
    pub current_index: isize,
    pub playback_queue_size: usize,
    pub has_queue_continuation: bool,
}

impl MusicQueueState {
    pub fn current_song(&self) -> Option<&SongItem> {
        if self.current_index >= 0 {
            self.entries.get(self.current_index as usize).map(|e| &e.song)
        } else {
            None
        }
    }

    /// Returns a promoted copy (marked manually added) if `index` is an upcoming recommended song.
    pub fn promoted_suggestion(&self, index: usize) -> Option<SongItem> {
        let cur = self.current_index.max(-1);
        if (index as isize) <= cur {
            return None;
        }
        let song = &self.entries.get(index)?.song;
        if song.is_recommended {
            Some(song.as_manually_added_queue_item())
        } else {
            None
        }
    }

    /// Computes insertion index for `addToQueue`: either right after manually queued songs,
    /// or right before recommendation-generated items (`before_upcoming = false`).
    pub fn add_to_queue_index(&self, before_upcoming: bool) -> usize {
        let start = (self.current_index + 1).max(0) as usize;
        if start >= self.entries.len() {
            return self.entries.len();
        }
        if before_upcoming {
            let mut idx = start;
            while idx < self.entries.len() && self.entries[idx].song.is_manually_added {
                idx += 1;
            }
            idx
        } else {
            let mut idx = start;
            while idx < self.entries.len() && !self.entries[idx].song.is_recommended {
                idx += 1;
            }
            idx
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedQueueItem {
    pub index: usize,
    pub song: SongItem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRemoval {
    pub items: Vec<IndexedQueueItem>,
    pub was_shuffled: bool,
    pub previous_current_index: isize,
    pub current_index_after_removal: isize,
    pub undo_identity: u64,
    pub auto_advanced_entry_key: Option<u64>,
    pub canonical_indices: Vec<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MusicQueueSnapshot {
    pub is_shuffled: bool,
    #[serde(default)]
    pub recommendations_songs_only: bool,
    pub current_index: isize,
    pub displayed_items: Vec<SongItem>,
    pub original_items: Vec<SongItem>,
    pub original_indices: Vec<usize>,
    #[serde(skip)]
    pub displayed_entry_keys: Vec<u64>,
    #[serde(skip)]
    pub undo_identity: u64,
}

impl MusicQueueSnapshot {
    pub fn for_restore(&self, remember_shuffle: bool) -> Self {
        let n = self.displayed_items.len();
        let mut rebuilt_indices = rebuild_original_indices(
            &self.displayed_items,
            &self.original_items,
            &self.original_indices,
        );

        let clamped_current = if n == 0 {
            -1
        } else {
            self.current_index.clamp(0, n as isize - 1)
        };

        if !remember_shuffle && self.is_shuffled && n > 0 {
            let cur_usize = clamped_current.max(0) as usize;
            let prefix_end = (cur_usize + 1).min(n);

            // Move current prefix + manually queued songs ahead of remaining canonical order
            let mut prefix_set = HashSet::new();
            let mut ordered_disp = Vec::with_capacity(n);

            for d_idx in 0..prefix_end {
                ordered_disp.push(d_idx);
                prefix_set.insert(d_idx);
            }
            for d_idx in prefix_end..n {
                if self.displayed_items[d_idx].is_manually_added {
                    ordered_disp.push(d_idx);
                    prefix_set.insert(d_idx);
                }
            }

            // Remaining items in canonical order
            let mut canon_to_disp: Vec<(usize, usize)> = rebuilt_indices
                .iter()
                .enumerate()
                .map(|(d, &o)| (o, d))
                .collect();
            canon_to_disp.sort_by_key(|&(o, _)| o);
            for (_, d_idx) in canon_to_disp {
                if !prefix_set.contains(&d_idx) {
                    ordered_disp.push(d_idx);
                }
            }

            let new_displayed: Vec<SongItem> = ordered_disp
                .iter()
                .map(|&d| self.displayed_items[d].clone())
                .collect();
            let new_keys: Vec<u64> = if self.displayed_entry_keys.len() == n {
                ordered_disp
                    .iter()
                    .map(|&d| self.displayed_entry_keys[d])
                    .collect()
            } else {
                Vec::new()
            };
            let new_indices: Vec<usize> = (0..new_displayed.len()).collect();

            return Self {
                is_shuffled: false,
                recommendations_songs_only: self.recommendations_songs_only,
                current_index: clamped_current,
                displayed_items: new_displayed.clone(),
                original_items: new_displayed,
                original_indices: new_indices,
                displayed_entry_keys: new_keys,
                undo_identity: self.undo_identity,
            };
        }

        if rebuilt_indices.len() != n {
            rebuilt_indices = (0..n).collect();
        }

        Self {
            is_shuffled: self.is_shuffled && n > 0,
            recommendations_songs_only: self.recommendations_songs_only,
            current_index: clamped_current,
            displayed_items: self.displayed_items.clone(),
            original_items: if self.original_items.len() == n {
                self.original_items.clone()
            } else {
                self.displayed_items.clone()
            },
            original_indices: rebuilt_indices,
            displayed_entry_keys: self.displayed_entry_keys.clone(),
            undo_identity: self.undo_identity,
        }
    }
}

fn rebuild_original_indices(
    displayed: &[SongItem],
    original: &[SongItem],
    existing: &[usize],
) -> Vec<usize> {
    let n = displayed.len();
    if n == 0 {
        return Vec::new();
    }
    if existing.len() == n && original.len() == n {
        let mut seen = vec![false; n];
        let valid = existing
            .iter()
            .enumerate()
            .all(|(d, &o)| o < n && !seen[o] && { seen[o] = true; displayed[d] == original[o] });
        if valid {
            return existing.to_vec();
        }
    }

    if original.len() != n {
        return (0..n).collect();
    }

    // Multiset check and duplicate-safe mapping
    let mut pools: HashMap<&SongItem, Vec<usize>> = HashMap::new();
    for (o_idx, item) in original.iter().enumerate() {
        pools.entry(item).or_default().push(o_idx);
    }
    let mut cursors: HashMap<&SongItem, usize> = HashMap::new();
    let mut mapped = Vec::with_capacity(n);
    for item in displayed {
        let Some(list) = pools.get(item) else {
            return (0..n).collect();
        };
        let c = cursors.entry(item).or_insert(0);
        if *c >= list.len() {
            return (0..n).collect();
        }
        mapped.push(list[*c]);
        *c += 1;
    }
    mapped
}

#[derive(Debug, Clone)]
struct Entry {
    key: u64,
    song: SongItem,
}

pub struct MusicQueue {
    displayed_entries: Vec<Entry>,
    original_entries: Vec<Entry>,
    current_index: isize,
    is_shuffled: bool,
    pub recommendations_songs_only: bool,
    next_entry_key: u64,
    undo_identity: u64,
    next_identity: u64,
}

impl Default for MusicQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicQueue {
    pub fn new() -> Self {
        Self {
            displayed_entries: Vec::new(),
            original_entries: Vec::new(),
            current_index: -1,
            is_shuffled: false,
            recommendations_songs_only: false,
            next_entry_key: 0,
            undo_identity: 1,
            next_identity: 2,
        }
    }

    fn alloc_key(&mut self) -> u64 {
        let k = self.next_entry_key;
        self.next_entry_key += 1;
        k
    }

    fn bump_identity(&mut self) {
        self.undo_identity = self.next_identity;
        self.next_identity += 1;
    }

    pub fn is_shuffled(&self) -> bool {
        self.is_shuffled
    }

    pub fn current_index(&self) -> isize {
        self.current_index
    }

    pub fn len(&self) -> usize {
        self.displayed_entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.displayed_entries.is_empty()
    }

    pub fn items(&self) -> Vec<MusicQueueEntry> {
        self.displayed_entries
            .iter()
            .map(|e| MusicQueueEntry {
                key: e.key,
                song: e.song.clone(),
            })
            .collect()
    }

    pub fn songs(&self) -> Vec<SongItem> {
        self.displayed_entries.iter().map(|e| e.song.clone()).collect()
    }

    pub fn state(&self) -> MusicQueueState {
        let entries = self.items();
        let size = entries.len();
        MusicQueueState {
            entries,
            current_index: self.current_index,
            playback_queue_size: size,
            has_queue_continuation: false,
        }
    }

    pub fn snapshot(&self) -> MusicQueueSnapshot {
        let n = self.displayed_entries.len();
        let key_to_orig: HashMap<u64, usize> = self
            .original_entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.key, i))
            .collect();
        let original_indices: Vec<usize> = self
            .displayed_entries
            .iter()
            .enumerate()
            .map(|(d, e)| *key_to_orig.get(&e.key).unwrap_or(&d))
            .collect();

        MusicQueueSnapshot {
            is_shuffled: self.is_shuffled,
            recommendations_songs_only: self.recommendations_songs_only,
            current_index: self.current_index,
            displayed_items: self.displayed_entries.iter().map(|e| e.song.clone()).collect(),
            original_items: self.original_entries.iter().map(|e| e.song.clone()).collect(),
            original_indices: if original_indices.len() == n {
                original_indices
            } else {
                (0..n).collect()
            },
            displayed_entry_keys: self.displayed_entries.iter().map(|e| e.key).collect(),
            undo_identity: self.undo_identity,
        }
    }

    pub fn current_item(&self) -> Option<&SongItem> {
        if self.current_index >= 0 {
            self.displayed_entries
                .get(self.current_index as usize)
                .map(|e| &e.song)
        } else {
            None
        }
    }

    pub fn current_key(&self) -> Option<u64> {
        if self.current_index >= 0 {
            self.displayed_entries
                .get(self.current_index as usize)
                .map(|e| e.key)
        } else {
            None
        }
    }

    pub fn has_previous(&self) -> bool {
        self.current_index > 0 && !self.displayed_entries.is_empty()
    }

    pub fn peek_next(&self) -> Option<&SongItem> {
        let next_idx = self.current_index + 1;
        if next_idx >= 0 {
            self.displayed_entries.get(next_idx as usize).map(|e| &e.song)
        } else {
            None
        }
    }

    pub fn next(&mut self) -> Option<SongItem> {
        let next_idx = self.current_index + 1;
        if next_idx >= 0 && (next_idx as usize) < self.displayed_entries.len() {
            self.current_index = next_idx;
            Some(self.displayed_entries[next_idx as usize].song.clone())
        } else {
            None
        }
    }

    pub fn previous(&mut self) -> Option<SongItem> {
        if self.current_index > 0 && !self.displayed_entries.is_empty() {
            self.current_index -= 1;
            Some(self.displayed_entries[self.current_index as usize].song.clone())
        } else {
            None
        }
    }

    pub fn skip_to(&mut self, index: usize) -> Option<SongItem> {
        if index < self.displayed_entries.len() {
            self.current_index = index as isize;
            Some(self.displayed_entries[index].song.clone())
        } else {
            None
        }
    }

    pub fn set_queue(&mut self, songs: Vec<SongItem>, start_index: isize, shuffle: bool) {
        self.bump_identity();
        self.displayed_entries.clear();
        self.original_entries.clear();

        let mut raw_entries = Vec::new();
        let mut mapped_start: isize = -1;
        for (orig_i, song) in songs.into_iter().enumerate() {
            if song.is_unavailable {
                continue;
            }
            if orig_i as isize == start_index {
                mapped_start = raw_entries.len() as isize;
            }
            let key = self.alloc_key();
            raw_entries.push(Entry { key, song });
        }

        if raw_entries.is_empty() {
            self.current_index = -1;
            self.is_shuffled = false;
            return;
        }

        if mapped_start < 0 {
            mapped_start = start_index.clamp(0, raw_entries.len() as isize - 1);
        }

        self.original_entries = raw_entries.clone();
        self.is_shuffled = shuffle;

        if shuffle && raw_entries.len() > 1 {
            let start_u = mapped_start.max(0) as usize;
            let anchor = raw_entries.remove(start_u);
            let remaining_songs: Vec<SongItem> =
                raw_entries.iter().map(|e| e.song.clone()).collect();
            let order = spread_shuffled_indices(&remaining_songs, Some(&anchor.song), None);
            let mut disp = Vec::with_capacity(order.len() + 1);
            disp.push(anchor);
            for idx in order {
                disp.push(raw_entries[idx].clone());
            }
            self.displayed_entries = disp;
            self.current_index = 0;
        } else {
            self.displayed_entries = raw_entries;
            self.current_index = mapped_start;
        }
    }

    pub fn restore(&mut self, snapshot: &MusicQueueSnapshot, remember_shuffle: bool) {
        let normalized = snapshot.for_restore(remember_shuffle);
        self.bump_identity();
        self.displayed_entries.clear();
        self.original_entries.clear();

        let n = normalized.displayed_items.len();
        if n == 0 {
            self.current_index = -1;
            self.is_shuffled = false;
            self.recommendations_songs_only = normalized.recommendations_songs_only;
            return;
        }

        let keys: Vec<u64> = if normalized.displayed_entry_keys.len() == n {
            let max_k = normalized.displayed_entry_keys.iter().copied().max().unwrap_or(0);
            if max_k >= self.next_entry_key {
                self.next_entry_key = max_k + 1;
            }
            normalized.displayed_entry_keys.clone()
        } else {
            (0..n).map(|_| self.alloc_key()).collect()
        };

        let mut disp = Vec::with_capacity(n);
        let mut orig_slots: Vec<Option<Entry>> = vec![None; n];
        for i in 0..n {
            if normalized.displayed_items[i].is_unavailable {
                continue;
            }
            let entry = Entry {
                key: keys[i],
                song: normalized.displayed_items[i].clone(),
            };
            let o_idx = normalized.original_indices.get(i).copied().unwrap_or(i);
            if o_idx < n && orig_slots[o_idx].is_none() {
                orig_slots[o_idx] = Some(entry.clone());
            }
            disp.push(entry);
        }

        let mut orig: Vec<Entry> = orig_slots.into_iter().flatten().collect();
        if orig.len() != disp.len() {
            orig = disp.clone();
        }

        self.displayed_entries = disp;
        self.original_entries = orig;
        self.is_shuffled = normalized.is_shuffled && !self.displayed_entries.is_empty();
        self.recommendations_songs_only = normalized.recommendations_songs_only;
        self.current_index = if self.displayed_entries.is_empty() {
            -1
        } else {
            normalized
                .current_index
                .clamp(0, self.displayed_entries.len() as isize - 1)
        };
    }

    pub fn sync_queue(
        &mut self,
        songs: Vec<SongItem>,
        target_index: usize,
        persistent_shuffle: bool,
    ) {
        let playable: Vec<SongItem> = songs.into_iter().filter(|s| !s.is_unavailable).collect();
        if playable.is_empty() {
            self.set_queue(Vec::new(), -1, false);
            return;
        }
        let cur_len = self.displayed_entries.len();
        if !self.is_shuffled
            && playable.len() >= cur_len
            && self
                .displayed_entries
                .iter()
                .zip(playable.iter())
                .all(|(e, s)| e.song == *s)
        {
            for tail in playable.into_iter().skip(cur_len) {
                let entry = Entry {
                    key: self.alloc_key(),
                    song: tail,
                };
                self.displayed_entries.push(entry.clone());
                self.original_entries.push(entry);
            }
            let _ = self.skip_to(target_index.min(self.displayed_entries.len().saturating_sub(1)));
        } else {
            self.set_queue(playable, target_index as isize, persistent_shuffle);
        }
    }

    pub fn update_current_duration(
        &mut self,
        expected_song: &SongItem,
        duration_seconds: u64,
    ) -> bool {
        if duration_seconds == 0 || self.current_index < 0 {
            return false;
        }
        let idx = self.current_index as usize;
        let Some(entry) = self.displayed_entries.get_mut(idx) else {
            return false;
        };
        if &entry.song != expected_song
            || entry.song.duration_seconds.is_some_and(|d| d > 0)
        {
            return false;
        }
        entry.song.duration_seconds = Some(duration_seconds);
        let key = entry.key;
        if let Some(orig) = self.original_entries.iter_mut().find(|e| e.key == key) {
            orig.song.duration_seconds = Some(duration_seconds);
        }
        true
    }

    pub fn replace_current(&mut self, song: SongItem) -> Option<SongItem> {
        if self.current_index < 0 {
            return None;
        }
        let idx = self.current_index as usize;
        let entry = self.displayed_entries.get_mut(idx)?;
        let prev = std::mem::replace(&mut entry.song, song.clone());
        let key = entry.key;
        if let Some(orig) = self.original_entries.iter_mut().find(|e| e.key == key) {
            orig.song = song;
        }
        Some(prev)
    }

    pub fn append_page(&mut self, songs: Vec<SongItem>) {
        let playable: Vec<SongItem> = songs.into_iter().filter(|s| !s.is_unavailable).collect();
        if playable.is_empty() {
            return;
        }
        if !self.is_shuffled || self.displayed_entries.is_empty() {
            for s in playable {
                let entry = Entry {
                    key: self.alloc_key(),
                    song: s,
                };
                self.displayed_entries.push(entry.clone());
                self.original_entries.push(entry);
            }
            return;
        }

        let start = (self.current_index + 1).max(0) as usize;
        let mut range_start = start;
        while range_start < self.displayed_entries.len()
            && self.displayed_entries[range_start].song.is_manually_added
        {
            range_start += 1;
        }
        let mut range_end = range_start;
        while range_end < self.displayed_entries.len()
            && !self.displayed_entries[range_end].song.is_recommended
        {
            range_end += 1;
        }

        let mut keys: Vec<ShuffleKeys> = self
            .displayed_entries
            .iter()
            .map(|e| ShuffleKeys::from_song(&e.song))
            .collect();
        let positions = insert_spread(&mut keys, &playable, range_start, range_end, None);

        for (song, pos) in playable.into_iter().zip(positions.into_iter()) {
            let entry = Entry {
                key: self.alloc_key(),
                song,
            };
            let insert_pos = pos.min(self.displayed_entries.len());
            self.displayed_entries.insert(insert_pos, entry.clone());
            self.original_entries.push(entry);
        }
    }

    pub fn add_to_queue(
        &mut self,
        songs: Vec<SongItem>,
        insert_at: usize,
        remove_duplicates: bool,
    ) {
        let mut insert_pos = insert_at.min(self.displayed_entries.len());
        let playable: Vec<SongItem> = songs.into_iter().filter(|s| !s.is_unavailable).collect();
        if playable.is_empty() {
            return;
        }

        if remove_duplicates {
            let ids: HashSet<String> = playable.iter().map(|s| s.id.clone()).collect();
            let mut removed_before = 0usize;
            let cur_key = self.current_key();
            let mut idx = 0usize;
            while idx < self.displayed_entries.len() {
                let is_cur = cur_key == Some(self.displayed_entries[idx].key);
                if !is_cur && ids.contains(&self.displayed_entries[idx].song.id) {
                    let removed = self.displayed_entries.remove(idx);
                    self.original_entries.retain(|e| e.key != removed.key);
                    if idx < insert_pos {
                        removed_before += 1;
                    }
                    if (idx as isize) < self.current_index {
                        self.current_index -= 1;
                    }
                } else {
                    idx += 1;
                }
            }
            insert_pos = insert_pos.saturating_sub(removed_before);
        }

        let new_entries: Vec<Entry> = playable
            .into_iter()
            .map(|song| Entry {
                key: self.alloc_key(),
                song,
            })
            .collect();

        for (offset, entry) in new_entries.iter().enumerate() {
            let pos = (insert_pos + offset).min(self.displayed_entries.len());
            self.displayed_entries.insert(pos, entry.clone());
        }

        if self.is_shuffled {
            // Keep canonical order aligned behind current item
            let cur_key = self.current_key();
            let orig_insert = cur_key
                .and_then(|k| self.original_entries.iter().position(|e| e.key == k))
                .map(|p| p + 1)
                .unwrap_or(self.original_entries.len());
            for (offset, entry) in new_entries.into_iter().enumerate() {
                let pos = (orig_insert + offset).min(self.original_entries.len());
                self.original_entries.insert(pos, entry);
            }
        } else {
            self.original_entries = self.displayed_entries.clone();
        }
    }

    pub fn play_next(&mut self, songs: Vec<SongItem>) {
        let insert_at = (self.current_index + 1).max(0) as usize;
        self.add_to_queue(songs, insert_at, false);
    }

    pub fn move_item(&mut self, from: usize, to: usize, updated_item: Option<SongItem>) -> bool {
        if from >= self.displayed_entries.len() || to >= self.displayed_entries.len() {
            return false;
        }
        let mut entry = self.displayed_entries.remove(from);
        if let Some(new_song) = updated_item.clone() {
            entry.song = new_song;
        }
        let key = entry.key;
        let new_song_clone = entry.song.clone();
        self.displayed_entries.insert(to, entry);

        if self.current_index >= 0 {
            let cur = self.current_index as usize;
            if cur == from {
                self.current_index = to as isize;
            } else if from < cur && to >= cur {
                self.current_index -= 1;
            } else if from > cur && to <= cur {
                self.current_index += 1;
            }
        }

        if !self.is_shuffled {
            self.original_entries = self.displayed_entries.clone();
        } else if let Some(orig) = self.original_entries.iter_mut().find(|e| e.key == key) {
            orig.song = new_song_clone;
        }

        from != to
    }

    pub fn reorder(&mut self, new_order: &[usize]) -> bool {
        let n = self.displayed_entries.len();
        if new_order.len() != n {
            return false;
        }
        let mut seen = vec![false; n];
        let mut is_identity = true;
        for (pos, &idx) in new_order.iter().enumerate() {
            if idx >= n || seen[idx] {
                return false;
            }
            seen[idx] = true;
            if idx != pos {
                is_identity = false;
            }
        }
        if is_identity {
            return false;
        }

        let cur_key = self.current_key();
        self.displayed_entries = new_order
            .iter()
            .map(|&i| self.displayed_entries[i].clone())
            .collect();
        if let Some(ck) = cur_key {
            if let Some(pos) = self.displayed_entries.iter().position(|e| e.key == ck) {
                self.current_index = pos as isize;
            }
        }
        if !self.is_shuffled {
            self.original_entries = self.displayed_entries.clone();
        }
        true
    }

    pub fn update_items(&mut self, updates: &[(usize, SongItem)]) {
        for (idx, song) in updates {
            if let Some(entry) = self.displayed_entries.get_mut(*idx) {
                entry.song = song.clone();
                let key = entry.key;
                if let Some(orig) = self.original_entries.iter_mut().find(|e| e.key == key) {
                    orig.song = song.clone();
                }
            }
        }
    }

    pub fn replace_upcoming_queue(&mut self, upcoming: Vec<SongItem>) {
        let prefix_len = (self.current_index + 1).max(0) as usize;
        let keep_keys: HashSet<u64> = self.displayed_entries[..prefix_len.min(self.displayed_entries.len())]
            .iter()
            .map(|e| e.key)
            .collect();
        self.displayed_entries.truncate(prefix_len);
        self.original_entries.retain(|e| keep_keys.contains(&e.key));

        for song in upcoming.into_iter().filter(|s| !s.is_unavailable) {
            let entry = Entry {
                key: self.alloc_key(),
                song,
            };
            self.displayed_entries.push(entry.clone());
            self.original_entries.push(entry);
        }
    }

    pub fn remove_at(&mut self, index: usize, successor_index: Option<usize>) -> Option<QueueRemoval> {
        if index >= self.displayed_entries.len() {
            return None;
        }
        let prev_current = self.current_index;
        let removed = self.displayed_entries.remove(index);
        let canonical_idx = self
            .original_entries
            .iter()
            .position(|e| e.key == removed.key)
            .unwrap_or(index);
        self.original_entries.retain(|e| e.key != removed.key);

        let mut auto_advanced_key = None;
        if self.displayed_entries.is_empty() {
            self.current_index = -1;
        } else if (index as isize) < self.current_index {
            self.current_index -= 1;
        } else if index as isize == self.current_index {
            let next_cur = successor_index
                .map(|s| if s > index { s - 1 } else { s })
                .unwrap_or(index)
                .min(self.displayed_entries.len() - 1);
            self.current_index = next_cur as isize;
            auto_advanced_key = Some(self.displayed_entries[next_cur].key);
        }

        Some(QueueRemoval {
            items: vec![IndexedQueueItem {
                index,
                song: removed.song,
            }],
            was_shuffled: self.is_shuffled,
            previous_current_index: prev_current,
            current_index_after_removal: self.current_index,
            undo_identity: self.undo_identity,
            auto_advanced_entry_key: auto_advanced_key,
            canonical_indices: vec![canonical_idx],
        })
    }

    pub fn remove_songs(&mut self, song_ids: &HashSet<String>, keep_current: bool) -> Option<QueueRemoval> {
        let prev_current = self.current_index;
        let cur_key = self.current_key();
        let mut removed_items = Vec::new();
        let mut canonical_indices = Vec::new();
        let mut new_disp = Vec::with_capacity(self.displayed_entries.len());

        for (idx, entry) in self.displayed_entries.iter().enumerate() {
            let is_cur = cur_key == Some(entry.key);
            if song_ids.contains(&entry.song.id) && !(keep_current && is_cur) {
                removed_items.push(IndexedQueueItem {
                    index: idx,
                    song: entry.song.clone(),
                });
                let c_idx = self
                    .original_entries
                    .iter()
                    .position(|e| e.key == entry.key)
                    .unwrap_or(idx);
                canonical_indices.push(c_idx);
            } else {
                new_disp.push(entry.clone());
            }
        }

        if removed_items.is_empty() {
            return None;
        }

        let removed_count_before_cur = removed_items
            .iter()
            .filter(|r| (r.index as isize) < prev_current)
            .count();
        let current_was_removed = prev_current >= 0
            && removed_items
                .iter()
                .any(|r| r.index as isize == prev_current);

        let removed_keys: HashSet<u64> = removed_items
            .iter()
            .filter_map(|r| self.displayed_entries.get(r.index).map(|e| e.key))
            .collect();
        self.displayed_entries = new_disp;
        self.original_entries.retain(|e| !removed_keys.contains(&e.key));

        let mut auto_advanced_key = None;
        if self.displayed_entries.is_empty() {
            self.current_index = -1;
        } else if current_was_removed {
            let target = (prev_current as usize)
                .saturating_sub(removed_count_before_cur)
                .min(self.displayed_entries.len() - 1);
            self.current_index = target as isize;
            auto_advanced_key = Some(self.displayed_entries[target].key);
        } else if prev_current >= 0 {
            self.current_index = prev_current - removed_count_before_cur as isize;
        }

        Some(QueueRemoval {
            items: removed_items,
            was_shuffled: self.is_shuffled,
            previous_current_index: prev_current,
            current_index_after_removal: self.current_index,
            undo_identity: self.undo_identity,
            auto_advanced_entry_key: auto_advanced_key,
            canonical_indices,
        })
    }

    pub fn restore_removal(&mut self, removal: &QueueRemoval) -> bool {
        if removal.undo_identity != self.undo_identity || removal.items.is_empty() {
            return false;
        }

        let mut sorted = removal.items.clone();
        sorted.sort_by_key(|item| item.index);
        let cur_key_before = self.current_key();

        for (i, item) in sorted.iter().enumerate() {
            let entry = Entry {
                key: self.alloc_key(),
                song: item.song.clone(),
            };
            let pos = item.index.min(self.displayed_entries.len());
            self.displayed_entries.insert(pos, entry.clone());

            let orig_pos = removal
                .canonical_indices
                .get(i)
                .copied()
                .unwrap_or(pos)
                .min(self.original_entries.len());
            self.original_entries.insert(orig_pos, entry);
        }

        let matches_auto = removal.auto_advanced_entry_key.is_some()
            && removal.auto_advanced_entry_key == cur_key_before;
        if matches_auto || self.current_index == removal.current_index_after_removal {
            self.current_index = removal
                .previous_current_index
                .clamp(0, self.displayed_entries.len() as isize - 1);
        } else if let Some(ck) = cur_key_before {
            if let Some(pos) = self.displayed_entries.iter().position(|e| e.key == ck) {
                self.current_index = pos as isize;
            }
        }
        true
    }

    pub fn restore_removals(&mut self, removals: &[QueueRemoval]) -> bool {
        let mut ok = false;
        for rem in removals.iter().rev() {
            if self.restore_removal(rem) {
                ok = true;
            }
        }
        ok
    }

    pub fn restore_shuffle_mode(&mut self, enabled: bool) {
        self.is_shuffled = enabled;
    }

    pub fn toggle_shuffle(&mut self, preserve_history: bool, legacy_shuffle: bool) {
        if self.is_shuffled {
            self.is_shuffled = false;
            if self.displayed_entries.is_empty() {
                return;
            }
            if legacy_shuffle {
                let cur_key = self.current_key();
                self.displayed_entries = self.original_entries.clone();
                if let Some(ck) = cur_key {
                    self.current_index = self
                        .displayed_entries
                        .iter()
                        .position(|e| e.key == ck)
                        .map(|i| i as isize)
                        .unwrap_or(0);
                }
                return;
            }

            let cur = self.current_index.max(-1) as usize;
            let prefix_end = if self.current_index >= 0 { cur + 1 } else { 0 }.min(self.displayed_entries.len());
            let mut prefix: Vec<Entry> = self.displayed_entries[..prefix_end].to_vec();
            let mut queued_ahead = Vec::new();
            let mut used_keys: HashSet<u64> = prefix.iter().map(|e| e.key).collect();

            for e in &self.displayed_entries[prefix_end..] {
                if e.song.is_manually_added {
                    queued_ahead.push(e.clone());
                    used_keys.insert(e.key);
                }
            }
            let remaining: Vec<Entry> = self
                .original_entries
                .iter()
                .filter(|e| !used_keys.contains(&e.key))
                .cloned()
                .collect();

            prefix.extend(queued_ahead);
            prefix.extend(remaining);
            self.displayed_entries = prefix;
            self.original_entries = self.displayed_entries.clone();
            return;
        }

        // Turning shuffle ON
        self.is_shuffled = true;
        if self.displayed_entries.len() <= 1 {
            return;
        }

        let cur = self.current_index.max(-1);
        let anchor_idx = if cur >= 0 { cur as usize } else { 0 };
        let anchor_song = self.displayed_entries.get(anchor_idx).map(|e| e.song.clone());

        let (prefix, rest) = if preserve_history && cur >= 0 {
            let end = (anchor_idx + 1).min(self.displayed_entries.len());
            (
                self.displayed_entries[..end].to_vec(),
                self.displayed_entries[end..].to_vec(),
            )
        } else if cur >= 0 {
            let mut r = self.displayed_entries.clone();
            let cur_e = r.remove(anchor_idx);
            (vec![cur_e], r)
        } else {
            (Vec::new(), self.displayed_entries.clone())
        };

        let mut queued = Vec::new();
        let mut explicit = Vec::new();
        let mut recs = Vec::new();
        for e in rest {
            if e.song.is_manually_added {
                queued.push(e);
            } else if e.song.is_recommended {
                recs.push(e);
            } else {
                explicit.push(e);
            }
        }

        let q_songs: Vec<SongItem> = queued.iter().map(|e| e.song.clone()).collect();
        let q_order = spread_shuffled_indices(&q_songs, anchor_song.as_ref(), None);
        let shuffled_queued: Vec<Entry> = q_order.into_iter().map(|i| queued[i].clone()).collect();

        let after_explicit = shuffled_queued
            .last()
            .map(|e| &e.song)
            .or(anchor_song.as_ref());
        let e_songs: Vec<SongItem> = explicit.iter().map(|e| e.song.clone()).collect();
        let e_order = spread_shuffled_indices(&e_songs, after_explicit, None);
        let shuffled_explicit: Vec<Entry> = e_order.into_iter().map(|i| explicit[i].clone()).collect();

        let new_cur = if prefix.is_empty() {
            0isize
        } else {
            prefix.len() as isize - 1
        };

        let mut final_disp = prefix;
        final_disp.extend(shuffled_queued);
        final_disp.extend(shuffled_explicit);
        final_disp.extend(recs);

        self.displayed_entries = final_disp;
        self.current_index = new_cur;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str) -> SongItem {
        SongItem {
            id: id.into(),
            title: id.into(),
            artist: format!("Artist {id}"),
            artist_id: None,
            album: None,
            album_id: None,
            duration_seconds: Some(120),
            thumbnail_url: None,
            is_unavailable: false,
            is_recommended: false,
            is_manually_added: false,
            queue_playlist: None,
        }
    }

    #[test]
    fn queue_shuffle_and_undo_restore() {
        let mut q = MusicQueue::new();
        q.set_queue(vec![song("a"), song("b"), song("c"), song("d")], 0, false);
        assert_eq!(q.current_item().unwrap().id, "a");

        q.toggle_shuffle(true, false);
        assert!(q.is_shuffled());
        assert_eq!(q.current_item().unwrap().id, "a");

        let rem = q.remove_at(1, None).unwrap();
        assert_eq!(q.len(), 3);
        assert!(q.restore_removal(&rem));
        assert_eq!(q.len(), 4);
    }
}
