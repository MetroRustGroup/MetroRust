use crate::model::models::SongItem;
use crate::model::playlist_song_sorting::{PlaylistSongSort, SortDirection, sorted_for_playlist};
use crate::model::selection_reorder::move_selection;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionSort {
    Newest,
    Oldest,
    Title,
    Artist,
    Size,
    LastUsed,
    MostPlayed,
    Manual,
    Duration,
}

impl CollectionSort {
    pub fn allows_reordering(self) -> bool {
        self == Self::Manual
    }

    pub fn default_direction(self) -> SortDirection {
        if matches!(
            self,
            Self::Title | Self::Artist | Self::Oldest | Self::Manual
        ) {
            SortDirection::Ascending
        } else {
            SortDirection::Descending
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CollectionMeta {
    pub timestamp: u64,
    pub file_size: u64,
    pub last_accessed: Option<u64>,
    pub play_count: u32,
}

pub fn reconcile_cached_custom_order(current_ids: &[String], saved_order: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let distinct_current: Vec<String> = current_ids
        .iter()
        .filter(|id| seen.insert((*id).clone()))
        .cloned()
        .collect();
    if saved_order.is_empty() {
        return distinct_current;
    }
    let current_set: HashSet<&String> = distinct_current.iter().collect();
    let mut retained_set = HashSet::new();
    let mut retained = Vec::new();
    for id in saved_order {
        if current_set.contains(id) && retained_set.insert(id.clone()) {
            retained.push(id.clone());
        }
    }
    let mut result: Vec<String> = distinct_current
        .into_iter()
        .filter(|id| !retained_set.contains(id))
        .collect();
    result.extend(retained);
    result
}

pub fn move_cached_song(
    order: &[String],
    from_song_id: &str,
    to_song_id: &str,
    selected_song_ids: &HashSet<String>,
) -> Vec<String> {
    let Some(from_idx) = order.iter().position(|id| id == from_song_id) else {
        return order.to_vec();
    };
    let Some(to_idx) = order.iter().position(|id| id == to_song_id) else {
        return order.to_vec();
    };
    if from_idx == to_idx {
        return order.to_vec();
    }
    let selected_indices: HashSet<usize> = order
        .iter()
        .enumerate()
        .filter(|(_, id)| selected_song_ids.contains(*id))
        .map(|(i, _)| i)
        .collect();
    move_selection(order, from_idx, to_idx, &selected_indices)
}

pub fn present_collection<F>(
    songs: &[SongItem],
    query: &str,
    sort: CollectionSort,
    direction: SortDirection,
    custom_order: &[String],
    meta: F,
) -> Vec<SongItem>
where
    F: Fn(&SongItem) -> Option<CollectionMeta>,
{
    let term = query.trim().to_lowercase();
    let mut filtered: Vec<SongItem> = if term.is_empty() {
        songs.to_vec()
    } else {
        songs
            .iter()
            .filter(|s| {
                s.title.to_lowercase().contains(&term)
                    || s.artist.to_lowercase().contains(&term)
                    || s.album
                        .as_deref()
                        .is_some_and(|a| a.to_lowercase().contains(&term))
            })
            .cloned()
            .collect()
    };

    if sort == CollectionSort::Manual {
        let ids: Vec<String> = filtered.iter().map(|s| s.id.clone()).collect();
        let positions: HashMap<String, usize> = reconcile_cached_custom_order(&ids, custom_order)
            .into_iter()
            .enumerate()
            .map(|(i, id)| (id, i))
            .collect();
        filtered.sort_by_key(|s| positions.get(&s.id).copied().unwrap_or(usize::MAX));
        return filtered;
    }

    if sort == CollectionSort::Duration {
        return sorted_for_playlist(&filtered, PlaylistSongSort::Duration, direction, SortDirection::Ascending, &HashMap::new());
    }

    match sort {
        CollectionSort::Newest => filtered.sort_by(|a, b| {
            let ta = meta(a).map(|m| m.timestamp).unwrap_or(0);
            let tb = meta(b).map(|m| m.timestamp).unwrap_or(0);
            tb.cmp(&ta)
        }),
        CollectionSort::Oldest => filtered.sort_by(|a, b| {
            let ta = meta(a).map(|m| m.timestamp).unwrap_or(u64::MAX);
            let tb = meta(b).map(|m| m.timestamp).unwrap_or(u64::MAX);
            ta.cmp(&tb)
        }),
        CollectionSort::Title => filtered.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
        CollectionSort::Artist => filtered.sort_by(|a, b| a.artist.to_lowercase().cmp(&b.artist.to_lowercase())),
        CollectionSort::Size => filtered.sort_by(|a, b| {
            let sa = meta(a).map(|m| m.file_size).unwrap_or(0);
            let sb = meta(b).map(|m| m.file_size).unwrap_or(0);
            sb.cmp(&sa)
        }),
        CollectionSort::MostPlayed => filtered.sort_by(|a, b| {
            let pa = meta(a).map(|m| m.play_count).unwrap_or(0);
            let pb = meta(b).map(|m| m.play_count).unwrap_or(0);
            pb.cmp(&pa)
        }),
        CollectionSort::LastUsed => filtered.sort_by(|a, b| {
            let la = meta(a).and_then(|m| m.last_accessed).unwrap_or(0);
            let lb = meta(b).and_then(|m| m.last_accessed).unwrap_or(0);
            lb.cmp(&la)
        }),
        CollectionSort::Manual | CollectionSort::Duration => {}
    }

    if direction != sort.default_direction() {
        filtered.reverse();
    }
    filtered
}
