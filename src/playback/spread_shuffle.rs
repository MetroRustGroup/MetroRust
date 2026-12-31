use crate::model::models::SongItem;
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

const GAP_JITTER: f64 = 0.4;
const SWAP_DISTANCE: usize = 16;
const INSERT_ATTEMPTS: usize = 6;
const INSERT_DISTANCE: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShuffleKeys {
    pub song_id: String,
    pub artist: Option<String>,
    pub album: Option<String>,
}

impl ShuffleKeys {
    pub fn from_song(song: &SongItem) -> Self {
        let primary_artist = song
            .artist_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                let first = song
                    .artist
                    .split([',', '&', '/', ';'])
                    .next()
                    .unwrap_or("")
                    .trim();
                (!first.is_empty()).then(|| first.to_string())
            });

        let album = song
            .album_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                let alb = song.album.as_deref().map(str::trim).unwrap_or("");
                if alb.is_empty() {
                    None
                } else {
                    Some(format!("{alb}\n{}", primary_artist.as_deref().unwrap_or("")))
                }
            });

        Self {
            song_id: song.id.clone(),
            artist: primary_artist,
            album,
        }
    }

    pub fn related_to(&self, other: &Self) -> bool {
        self.song_id == other.song_id
            || (self.artist.is_some() && self.artist == other.artist)
            || (self.album.is_some() && self.album == other.album)
    }
}

#[derive(Clone)]
pub struct SimpleRng(u64);

impl SimpleRng {
    pub fn from_time() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        Self(nanos ^ 0xA076_1D64_78BD_642F)
    }

    pub fn from_seed(seed: u64) -> Self {
        Self(if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed })
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }

    pub fn gen_range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    pub fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = self.gen_range(i + 1);
            slice.swap(i, j);
        }
    }
}

fn group_key(keys: &ShuffleKeys, level: usize) -> Option<String> {
    match level {
        0 => keys.artist.clone(),
        1 => keys.album.clone(),
        2 => Some(keys.song_id.clone()),
        _ => None,
    }
}

fn spread_indices(
    indices: &[usize],
    keys: &[ShuffleKeys],
    level: usize,
    rng: &mut SimpleRng,
) -> Vec<usize> {
    if indices.len() < 2 {
        return indices.to_vec();
    }
    if level > 2 {
        let mut out = indices.to_vec();
        rng.shuffle(&mut out);
        return out;
    }

    let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
    let mut ungrouped: Vec<usize> = Vec::new();
    for &idx in indices {
        if let Some(k) = group_key(&keys[idx], level) {
            groups.entry(k).or_default().push(idx);
        } else {
            ungrouped.push(idx);
        }
    }

    if groups.len() <= 1 && ungrouped.is_empty() {
        return spread_indices(indices, keys, level + 1, rng);
    }

    let mut buckets: Vec<Vec<usize>> = groups.into_values().collect();
    for u in ungrouped {
        buckets.push(vec![u]);
    }
    rng.shuffle(&mut buckets);

    let mut angled: Vec<(f64, usize)> = Vec::with_capacity(indices.len());
    for bucket in buckets {
        let ordered = spread_indices(&bucket, keys, level + 1, rng);
        let n = ordered.len() as f64;
        let offset = rng.next_f64();
        let step = 1.0 / n;
        for (pos, item_idx) in ordered.into_iter().enumerate() {
            let jitter = (rng.next_f64() * 2.0 - 1.0) * GAP_JITTER * step;
            let angle = (offset + pos as f64 * step + jitter).rem_euclid(1.0);
            angled.push((angle, item_idx));
        }
    }

    angled.sort_by(|a, b| a.0.total_cmp(&b.0));
    angled.into_iter().map(|(_, idx)| idx).collect()
}

fn separate_neighbours(order: &mut Vec<usize>, keys: &[ShuffleKeys]) {
    if order.len() < 3 {
        return;
    }

    let mut artist_counts: HashMap<String, usize> = HashMap::new();
    let mut album_counts: HashMap<String, usize> = HashMap::new();
    for &idx in order.iter() {
        if let Some(a) = &keys[idx].artist {
            *artist_counts.entry(a.clone()).or_insert(0) += 1;
        }
        if let Some(al) = &keys[idx].album {
            *album_counts.entry(al.clone()).or_insert(0) += 1;
        }
    }

    let n = order.len();
    for i in 1..n {
        let prev = &keys[order[i - 1]];
        let cur = &keys[order[i]];
        let same_song = prev.song_id == cur.song_id;
        let artist_clash = prev.artist.is_some()
            && prev.artist == cur.artist
            && prev
                .artist
                .as_ref()
                .and_then(|a| artist_counts.get(a))
                .is_some_and(|&c| c * 2 <= n);
        let album_clash = prev.album.is_some()
            && prev.album == cur.album
            && prev
                .album
                .as_ref()
                .and_then(|al| album_counts.get(al))
                .is_some_and(|&c| c * 2 <= n);

        if !same_song && !artist_clash && !album_clash {
            continue;
        }

        let max_search = if same_song {
            n
        } else {
            (i + 1 + SWAP_DISTANCE).min(n)
        };
        for j in (i + 1)..max_search {
            let cand = &keys[order[j]];
            let next_ok = if j + 1 < n {
                order[i] != order[j + 1] && keys[order[i]].song_id != keys[order[j + 1]].song_id
            } else {
                true
            };
            let prev_ok = cand.song_id != prev.song_id
                && !(prev.artist.is_some() && prev.artist == cand.artist)
                && !(prev.album.is_some() && prev.album == cand.album);
            if prev_ok && next_ok {
                order.swap(i, j);
                break;
            }
        }
    }
}

/// Returns a spread-shuffled permutation of `0..items.len()` (keeping `after` as circular sentinel).
pub fn spread_shuffled_indices(
    items: &[SongItem],
    after: Option<&SongItem>,
    seed: Option<u64>,
) -> Vec<usize> {
    if items.len() < 2 {
        return (0..items.len()).collect();
    }
    let mut rng = match seed {
        Some(s) => SimpleRng::from_seed(s),
        None => SimpleRng::from_time(),
    };

    let mut keys: Vec<ShuffleKeys> = items.iter().map(ShuffleKeys::from_song).collect();
    let sentinel_idx = if let Some(anchor) = after {
        let idx = keys.len();
        keys.push(ShuffleKeys::from_song(anchor));
        Some(idx)
    } else {
        None
    };

    let all_indices: Vec<usize> = (0..keys.len()).collect();
    let mut ordered = spread_indices(&all_indices, &keys, 0, &mut rng);

    if let Some(s_idx) = sentinel_idx {
        if let Some(pos) = ordered.iter().position(|&idx| idx == s_idx) {
            let shift = (pos + 1) % ordered.len();
            ordered.rotate_left(shift);
            ordered.pop();
        }
    }

    separate_neighbours(&mut ordered, &keys);
    ordered
}

/// Inserts `new_items` into `keys` inside `range_start..=range_end` without disturbing existing order.
/// Returns the insertion positions in order (accounting for prior insertions shifting subsequent indices).
pub fn insert_spread(
    keys: &mut Vec<ShuffleKeys>,
    new_items: &[SongItem],
    range_start: usize,
    range_end: usize,
    seed: Option<u64>,
) -> Vec<usize> {
    let mut rng = match seed {
        Some(s) => SimpleRng::from_seed(s),
        None => SimpleRng::from_time(),
    };
    let mut cur_end = range_end.min(keys.len());
    let start = range_start.min(cur_end);
    let mut positions = Vec::with_capacity(new_items.len());

    for item in new_items {
        let item_key = ShuffleKeys::from_song(item);
        let span = cur_end.saturating_sub(start) + 1;
        let mut best_pos = cur_end;
        let mut best_dist = 0usize;

        for _ in 0..INSERT_ATTEMPTS {
            let candidate = start + rng.gen_range(span);
            let mut left_dist = INSERT_DISTANCE;
            for step in 1..=INSERT_DISTANCE {
                if candidate < step {
                    break;
                }
                if keys[candidate - step].related_to(&item_key) {
                    left_dist = step - 1;
                    break;
                }
            }
            let mut right_dist = INSERT_DISTANCE;
            for step in 0..INSERT_DISTANCE {
                if candidate + step >= keys.len() {
                    break;
                }
                if keys[candidate + step].related_to(&item_key) {
                    right_dist = step;
                    break;
                }
            }
            let min_dist = left_dist.min(right_dist);
            if min_dist >= best_dist {
                best_dist = min_dist;
                best_pos = candidate;
            }
            if best_dist >= INSERT_DISTANCE {
                break;
            }
        }

        keys.insert(best_pos, item_key);
        positions.push(best_pos);
        cur_end += 1;
    }

    positions
}

pub fn random_shuffle_start_index(
    items: &[SongItem],
    current_song_id: Option<&str>,
    seed: Option<u64>,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let mut rng = match seed {
        Some(s) => SimpleRng::from_seed(s),
        None => SimpleRng::from_time(),
    };
    if let Some(cid) = current_song_id {
        let candidates: Vec<usize> = items
            .iter()
            .enumerate()
            .filter(|(_, s)| s.id != cid)
            .map(|(i, _)| i)
            .collect();
        if !candidates.is_empty() {
            return Some(candidates[rng.gen_range(candidates.len())]);
        }
    }
    Some(rng.gen_range(items.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(id: &str, artist: &str) -> SongItem {
        SongItem {
            id: id.into(),
            title: id.into(),
            artist: artist.into(),
            artist_id: None,
            album: None,
            album_id: None,
            duration_seconds: Some(180),
            thumbnail_url: None,
            is_unavailable: false,
            is_recommended: false,
            is_manually_added: false,
            queue_playlist: None,
        }
    }

    #[test]
    fn spread_shuffle_separates_same_artist() {
        let items = vec![
            song("1", "A"),
            song("2", "A"),
            song("3", "B"),
            song("4", "B"),
            song("5", "C"),
            song("6", "C"),
        ];
        let order = spread_shuffled_indices(&items, None, Some(42));
        assert_eq!(order.len(), 6);
        for w in order.windows(2) {
            assert_ne!(items[w[0]].artist, items[w[1]].artist);
        }
    }
}
