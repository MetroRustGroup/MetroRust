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