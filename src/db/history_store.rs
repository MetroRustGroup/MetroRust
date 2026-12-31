use crate::model::models::Track;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_STORED_HISTORY: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredTrack {
    video_id: String,
    title: String,
    artist: String,
    duration_ms: Option<u64>,
    thumbnail_url: Option<String>,
}

impl From<&Track> for StoredTrack {
    fn from(t: &Track) -> Self {
        Self {
            video_id: t.video_id.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            duration_ms: t.duration.map(|d| d.as_millis() as u64),
            thumbnail_url: t.thumbnail_url.clone(),
        }
    }
}

impl From<&StoredTrack> for Track {
    fn from(t: &StoredTrack) -> Self {
        Self {
            video_id: t.video_id.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            duration: t.duration_ms.filter(|&ms| ms > 0).map(Duration::from_millis),
            thumbnail_url: t.thumbnail_url.clone(),
        }
    }
}

impl StoredTrack {
    fn merge_from(&mut self, track: &Track) -> bool {
        let mut changed = false;
        if !track.title.is_empty() && self.title != track.title {
            self.title = track.title.clone();
            changed = true;
        }
        if !track.artist.is_empty() && self.artist != track.artist {
            self.artist = track.artist.clone();
            changed = true;
        }
        let dur_ms = track.duration.map(|d| d.as_millis() as u64);
        if dur_ms.is_some() && self.duration_ms != dur_ms {
            self.duration_ms = dur_ms;
            changed = true;
        }
        if track.thumbnail_url.is_some() && self.thumbnail_url != track.thumbnail_url {
            self.thumbnail_url = track.thumbnail_url.clone();
            changed = true;
        }
        changed
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct HistoryEntry {
    track: StoredTrack,
    played_at_secs: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LibraryData {
    #[serde(default)]
    liked: Vec<StoredTrack>,
    #[serde(default)]
    history: Vec<HistoryEntry>,
    #[serde(default)]
    play_counts: HashMap<String, u32>,
    #[serde(default)]
    tracks: HashMap<String, StoredTrack>,
}

pub struct LocalLibrary {
    path: PathBuf,
    data: LibraryData,
}

impl LocalLibrary {
    pub fn load() -> Self {
        let path = library_file_path();
        let data = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<LibraryData>(&raw).ok())
            .unwrap_or_default();

        Self { path, data }
    }

    fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let Ok(json) = serde_json::to_string_pretty(&self.data) else {
            return;
        };
        let tmp_path = self.path.with_extension("json.tmp");
        if fs::write(&tmp_path, json).is_ok() {
            let _ = fs::rename(&tmp_path, &self.path);
        }
    }

    fn upsert_track(&mut self, track: &Track) -> bool {
        if let Some(existing) = self.data.tracks.get_mut(&track.video_id) {
            existing.merge_from(track)
        } else {
            self.data
                .tracks
                .insert(track.video_id.clone(), StoredTrack::from(track));
            true
        }
    }

    pub fn record_play(&mut self, track: &Track) {
        if track.video_id.is_empty() {
            return;
        }

        self.upsert_track(track);
        *self
            .data
            .play_counts
            .entry(track.video_id.clone())
            .or_insert(0) += 1;

        let now = now_unix_secs();
        let stored = self
            .data
            .tracks
            .get(&track.video_id)
            .cloned()
            .unwrap_or_else(|| StoredTrack::from(track));

        // Avoid spamming consecutive duplicates when restarting the same song
        if let Some(first) = self.data.history.first_mut() {
            if first.track.video_id == track.video_id {
                first.track = stored;
                first.played_at_secs = now;
                self.save();
                return;
            }
        }

        self.data.history.insert(
            0,
            HistoryEntry {
                track: stored,
                played_at_secs: now,
            },
        );
        if self.data.history.len() > MAX_STORED_HISTORY {
            self.data.history.truncate(MAX_STORED_HISTORY);
        }
        self.save();
    }

    pub fn update_track_metadata(&mut self, track: &Track) -> bool {
        let mut changed = false;
        if let Some(existing) = self.data.tracks.get_mut(&track.video_id) {
            changed |= existing.merge_from(track);
        }
        for liked in &mut self.data.liked {
            if liked.video_id == track.video_id {
                changed |= liked.merge_from(track);
            }
        }
        for entry in &mut self.data.history {
            if entry.track.video_id == track.video_id {
                changed |= entry.track.merge_from(track);
            }
        }
        if changed {
            self.save();
        }
        changed
    }

    pub fn toggle_like(&mut self, track: &Track) -> bool {
        if let Some(pos) = self
            .data
            .liked
            .iter()
            .position(|t| t.video_id == track.video_id)
        {
            self.data.liked.remove(pos);
            self.save();
            false
        } else {
            self.upsert_track(track);
            let stored = self
                .data
                .tracks
                .get(&track.video_id)
                .cloned()
                .unwrap_or_else(|| StoredTrack::from(track));
            self.data.liked.insert(0, stored);
            self.save();
            true
        }
    }

    pub fn clear_history(&mut self) {
        if !self.data.history.is_empty() {
            self.data.history.clear();
            self.save();
        }
    }

    /// Merges YouTube Music liked songs into local likes while keeping local entries intact.
    pub fn merge_remote_liked(&mut self, remote: &[Track]) -> usize {
        let mut added = 0usize;
        let existing: HashSet<String> = self.data.liked.iter().map(|t| t.video_id.clone()).collect();
        let mut new_items = Vec::new();
        for track in remote {
            if track.video_id.is_empty() {
                continue;
            }
            self.upsert_track(track);
            if !existing.contains(&track.video_id) {
                new_items.push(StoredTrack::from(track));
                added += 1;
            }
        }
        if !new_items.is_empty() {
            let mut merged = new_items;
            merged.extend(self.data.liked.drain(..));
            self.data.liked = merged;
        }
        if added > 0 {
            self.save();
        }
        added
    }

    /// Merges YouTube Music watch history entries not already at the head of local history.
    pub fn merge_remote_history(&mut self, remote: &[Track]) -> usize {
        let existing: HashSet<String> = self
            .data
            .history
            .iter()
            .map(|e| e.track.video_id.clone())
            .collect();
        let base_ts = now_unix_secs();
        let mut added = 0usize;
        for (i, track) in remote.iter().enumerate() {
            if track.video_id.is_empty() {
                continue;
            }
            self.upsert_track(track);
            if !existing.contains(&track.video_id) {
                self.data.history.push(HistoryEntry {
                    track: StoredTrack::from(track),
                    played_at_secs: base_ts.saturating_sub((i as u64 + 1) * 60),
                });
                added += 1;
            }
        }
        if self.data.history.len() > MAX_STORED_HISTORY {
            self.data.history.truncate(MAX_STORED_HISTORY);
        }
        if added > 0 {
            self.save();
        }
        added
    }

    pub fn liked_tracks(&self) -> Vec<Track> {
        self.data.liked.iter().map(Track::from).collect()
    }

    pub fn history_tracks(&self, limit: usize) -> Vec<Track> {
        self.data
            .history
            .iter()
            .take(limit)
            .map(|entry| Track::from(&entry.track))
            .collect()
    }

    /// Ranks your most-played & liked tracks for the Home Speed Dial grid.
    pub fn speed_dial_tracks(&self, limit: usize) -> Vec<Track> {
        let liked_set: HashSet<&str> = self
            .data
            .liked
            .iter()
            .map(|t| t.video_id.as_str())
            .collect();

        let mut last_played: HashMap<&str, u64> = HashMap::new();
        for entry in &self.data.history {
            last_played
                .entry(entry.track.video_id.as_str())
                .or_insert(entry.played_at_secs);
        }

        let mut candidate_ids: HashSet<&str> = HashSet::new();
        for id in self.data.play_counts.keys() {
            candidate_ids.insert(id.as_str());
        }
        for t in &self.data.liked {
            candidate_ids.insert(t.video_id.as_str());
        }

        let mut scored: Vec<(u32, u64, &str)> = candidate_ids
            .into_iter()
            .map(|id| {
                let plays = self.data.play_counts.get(id).copied().unwrap_or(0);
                let liked_bonus = if liked_set.contains(id) { 2 } else { 0 };
                let recency = last_played.get(id).copied().unwrap_or(0);
                (plays + liked_bonus, recency, id)
            })
            .filter(|(score, _, _)| *score > 0)
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| a.2.cmp(b.2)));

        scored
            .into_iter()
            .filter_map(|(_, _, id)| {
                self.data
                    .tracks
                    .get(id)
                    .or_else(|| self.data.liked.iter().find(|t| t.video_id == id))
                    .map(Track::from)
            })
            .take(limit)
            .collect()
    }

    /// Computes period-filtered listening statistics matching Metrolist's `StatisticsScreen`.
    pub fn compute_stats(&self, period: StatisticsPeriod) -> LibraryStats {
        let now = now_unix_secs();
        let cutoff = period.window_secs().map(|w| now.saturating_sub(w));

        let mut track_plays: HashMap<String, u32> = HashMap::new();
        let mut artist_plays: HashMap<String, (u32, u64)> = HashMap::new();
        let mut total_plays: u32 = 0;
        let mut total_time_ms: u64 = 0;

        if cutoff.is_some() {
            for entry in &self.data.history {
                if cutoff.is_some_and(|c| entry.played_at_secs < c) {
                    continue;
                }
                total_plays += 1;
                let dur = entry.track.duration_ms.unwrap_or(0);
                total_time_ms = total_time_ms.saturating_add(dur);
                *track_plays.entry(entry.track.video_id.clone()).or_insert(0) += 1;
                let primary_artist = entry
                    .track
                    .artist
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim();
                if !primary_artist.is_empty() {
                    let slot = artist_plays.entry(primary_artist.to_string()).or_insert((0, 0));
                    slot.0 += 1;
                    slot.1 = slot.1.saturating_add(dur);
                }
            }
        } else {
            // ALL time uses cumulative play_counts so older plays beyond MAX_STORED_HISTORY still count.
            for (id, &plays) in &self.data.play_counts {
                if plays == 0 {
                    continue;
                }
                total_plays += plays;
                track_plays.insert(id.clone(), plays);
                if let Some(t) = self.data.tracks.get(id) {
                    let dur = t.duration_ms.unwrap_or(0);
                    total_time_ms = total_time_ms.saturating_add(dur.saturating_mul(plays as u64));
                    let primary_artist = t.artist.split(',').next().unwrap_or("").trim();
                    if !primary_artist.is_empty() {
                        let slot = artist_plays.entry(primary_artist.to_string()).or_insert((0, 0));
                        slot.0 += plays;
                        slot.1 = slot.1.saturating_add(dur.saturating_mul(plays as u64));
                    }
                }
            }
        }

        let unique_tracks = track_plays.len();
        let artist_count = artist_plays.len();

        let mut top_tracks_raw: Vec<(String, u32)> = track_plays.into_iter().collect();
        top_tracks_raw.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let top_tracks: Vec<TrackStat> = top_tracks_raw
            .into_iter()
            .filter_map(|(id, play_count)| {
                let track = self
                    .data
                    .tracks
                    .get(&id)
                    .or_else(|| self.data.liked.iter().find(|t| t.video_id == id))
                    .map(Track::from)?;
                Some(TrackStat { track, play_count })
            })
            .take(25)
            .collect();

        let mut top_artists_raw: Vec<(String, u32, u64)> = artist_plays
            .into_iter()
            .map(|(name, (plays, ms))| (name, plays, ms))
            .collect();
        top_artists_raw.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let top_artists: Vec<ArtistStat> = top_artists_raw
            .into_iter()
            .take(20)
            .map(|(name, play_count, total_ms)| ArtistStat {
                name,
                play_count,
                total_ms,
            })
            .collect();

        LibraryStats {
            period,
            total_plays,
            total_time_ms,
            artist_count,
            unique_tracks,
            top_tracks,
            top_artists,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatisticsPeriod {
    #[default]
    Week,
    Month,
    ThreeMonths,
    SixMonths,
    Year,
    All,
}

impl StatisticsPeriod {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Week,
            1 => Self::Month,
            2 => Self::ThreeMonths,
            3 => Self::SixMonths,
            4 => Self::Year,
            _ => Self::All,
        }
    }

    pub fn to_index(self) -> i32 {
        match self {
            Self::Week => 0,
            Self::Month => 1,
            Self::ThreeMonths => 2,
            Self::SixMonths => 3,
            Self::Year => 4,
            Self::All => 5,
        }
    }

    pub fn window_secs(self) -> Option<u64> {
        const DAY: u64 = 86_400;
        match self {
            Self::Week => Some(7 * DAY),
            Self::Month => Some(30 * DAY),
            Self::ThreeMonths => Some(90 * DAY),
            Self::SixMonths => Some(180 * DAY),
            Self::Year => Some(365 * DAY),
            Self::All => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrackStat {
    pub track: Track,
    pub play_count: u32,
}

#[derive(Debug, Clone)]
pub struct ArtistStat {
    pub name: String,
    pub play_count: u32,
    pub total_ms: u64,
}

#[derive(Debug, Clone)]
pub struct LibraryStats {
    pub period: StatisticsPeriod,
    pub total_plays: u32,
    pub total_time_ms: u64,
    pub artist_count: usize,
    pub unique_tracks: usize,
    pub top_tracks: Vec<TrackStat>,
    pub top_artists: Vec<ArtistStat>,
}

fn library_file_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        })
        .unwrap_or_else(std::env::temp_dir);
    base.join("metrorust").join("library.json")
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_stats_aggregates_all_time_and_recent_periods() {
        let now = now_unix_secs();
        let t1 = StoredTrack {
            video_id: "v1".into(),
            title: "Song A".into(),
            artist: "Artist One, Guest".into(),
            duration_ms: Some(180_000),
            thumbnail_url: None,
        };
        let mut data = LibraryData::default();
        data.tracks.insert("v1".into(), t1.clone());
        data.play_counts.insert("v1".into(), 5);
        data.history.push(HistoryEntry {
            track: t1,
            played_at_secs: now - 60,
        });
        let lib = LocalLibrary {
            path: std::env::temp_dir().join("metrorust_stats_test.json"),
            data,
        };

        let week = lib.compute_stats(StatisticsPeriod::Week);
        assert_eq!(week.total_plays, 1);
        assert_eq!(week.top_artists[0].name, "Artist One");

        let all = lib.compute_stats(StatisticsPeriod::All);
        assert_eq!(all.total_plays, 5);
        assert_eq!(all.total_time_ms, 900_000);
        assert_eq!(all.unique_tracks, 1);
    }
}