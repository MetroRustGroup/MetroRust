use crate::db::library_db::{
    DbMutation, HistoryEntry, LoadedLibraryState, SqliteWriter, StoredTrack,
    legacy_library_json_path, library_db_path, open_and_load,
};
use crate::model::models::Track;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use crate::model::stats::{ArtistStat, LibraryStats, StatisticsPeriod, TrackStat};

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

pub struct LocalLibrary {
    data: LoadedLibraryState,
    writer: Option<SqliteWriter>,
}

impl LocalLibrary {
    /// Opens `library.db` (migrating any legacy `library.json` once) and loads indexed state.
    pub fn load() -> Self {
        Self::load_at(&library_db_path(), Some(&legacy_library_json_path()))
    }

    /// Opens a specific SQLite library database path, optionally importing a legacy JSON file.
    pub fn load_at(db_path: &Path, legacy_json_path: Option<&Path>) -> Self {
        match open_and_load(db_path, legacy_json_path) {
            Ok((data, conn)) => Self {
                data,
                writer: Some(SqliteWriter::spawn(conn)),
            },
            Err(err) => {
                tracing::error!(
                    error = %err,
                    path = %db_path.display(),
                    "Failed to open SQLite library; falling back to in-memory library"
                );
                Self {
                    data: LoadedLibraryState::default(),
                    writer: None,
                }
            }
        }
    }

    /// Waits up to `timeout` for queued SQLite writes to commit.
    pub fn flush(&self, timeout: Duration) {
        if let Some(writer) = &self.writer {
            writer.flush(timeout);
        }
    }

    pub(crate) fn take_writer(&mut self) -> Option<SqliteWriter> {
        self.writer.take()
    }

    fn emit_mutation(&self, mutation: DbMutation) {
        if let Some(writer) = &self.writer {
            writer.send(mutation);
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

        // Avoid spamming consecutive duplicates when restarting the same song.
        if let Some(first) = self.data.history.first_mut()
            && first.track.video_id == track.video_id
        {
            let sort_order = first.sort_order;
            first.track = stored.clone();
            first.played_at_secs = now;
            self.emit_mutation(DbMutation::RecordPlay {
                track: stored,
                played_at_secs: now,
                sort_order,
                replace_head: true,
            });
            return;
        }

        self.data.min_history_order -= 1;
        let sort_order = self.data.min_history_order;
        self.data.history.insert(
            0,
            HistoryEntry {
                track: stored.clone(),
                played_at_secs: now,
                sort_order,
            },
        );
        self.emit_mutation(DbMutation::RecordPlay {
            track: stored,
            played_at_secs: now,
            sort_order,
            replace_head: false,
        });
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
            let stored = self
                .data
                .tracks
                .get(&track.video_id)
                .cloned()
                .unwrap_or_else(|| StoredTrack::from(track));
            self.emit_mutation(DbMutation::UpdateTrackMetadata { track: stored });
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
            let removed = self.data.liked.remove(pos);
            self.emit_mutation(DbMutation::SetLiked {
                track: removed,
                liked: false,
                sort_order: None,
            });
            false
        } else {
            self.upsert_track(track);
            let stored = self
                .data
                .tracks
                .get(&track.video_id)
                .cloned()
                .unwrap_or_else(|| StoredTrack::from(track));
            self.data.min_liked_order -= 1;
            let sort_order = self.data.min_liked_order;
            self.data.liked.insert(0, stored.clone());
            self.emit_mutation(DbMutation::SetLiked {
                track: stored,
                liked: true,
                sort_order: Some(sort_order),
            });
            true
        }
    }

    pub fn clear_history(&mut self) {
        if !self.data.history.is_empty() {
            self.data.history.clear();
            self.data.min_history_order = 0;
            self.data.max_history_order = 0;
            self.emit_mutation(DbMutation::ClearHistory);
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
            let count = new_items.len() as i64;
            let base_order = self.data.min_liked_order - count;
            self.data.min_liked_order = base_order;
            let db_entries: Vec<(StoredTrack, i64)> = new_items
                .iter()
                .enumerate()
                .map(|(idx, t)| (t.clone(), base_order + idx as i64))
                .collect();

            let mut merged = new_items;
            merged.extend(self.data.liked.drain(..));
            self.data.liked = merged;
            self.emit_mutation(DbMutation::MergeRemoteLiked {
                entries: db_entries,
            });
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
        let mut upserts = Vec::new();
        let mut db_entries = Vec::new();
        for (i, track) in remote.iter().enumerate() {
            if track.video_id.is_empty() {
                continue;
            }
            self.upsert_track(track);
            let stored = StoredTrack::from(track);
            if !existing.contains(&track.video_id) {
                self.data.max_history_order += 1;
                let entry = HistoryEntry {
                    track: stored.clone(),
                    played_at_secs: base_ts.saturating_sub((i as u64 + 1) * 60),
                    sort_order: self.data.max_history_order,
                };
                self.data.history.push(entry.clone());
                db_entries.push(entry);
                added += 1;
            } else {
                upserts.push(stored);
            }
        }
        if added > 0 || !upserts.is_empty() {
            self.emit_mutation(DbMutation::MergeRemoteHistory {
                upserts,
                entries: db_entries,
            });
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
            // ALL time uses cumulative play_counts so older plays beyond history remain accurate.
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

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn unique_temp_dir(label: &str) -> std::path::PathBuf {
        static NONCE: AtomicU64 = AtomicU64::new(1);
        let id = NONCE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "metrorust_sqlite_test_{}_{}_{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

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
        let mut data = LoadedLibraryState::default();
        data.tracks.insert("v1".into(), t1.clone());
        data.play_counts.insert("v1".into(), 5);
        data.history.push(HistoryEntry {
            track: t1,
            played_at_secs: now - 60,
            sort_order: 0,
        });
        let lib = LocalLibrary {
            data,
            writer: None,
        };

        let week = lib.compute_stats(StatisticsPeriod::Week);
        assert_eq!(week.total_plays, 1);
        assert_eq!(week.top_artists[0].name, "Artist One");

        let all = lib.compute_stats(StatisticsPeriod::All);
        assert_eq!(all.total_plays, 5);
        assert_eq!(all.total_time_ms, 900_000);
        assert_eq!(all.unique_tracks, 1);
    }

    #[test]
    fn sqlite_persists_incremental_mutations_and_migrates_legacy_json() {
        let dir = unique_temp_dir("migration");
        let db_path = dir.join("library.db");
        let legacy_path = dir.join("library.json");
        let now = now_unix_secs();

        let legacy_json = serde_json::json!({
            "liked": [{
                "video_id": "v_old",
                "title": "Legacy Liked",
                "artist": "Legacy Artist",
                "duration_ms": 120000,
                "thumbnail_url": null
            }],
            "history": [{
                "track": {
                    "video_id": "v_old",
                    "title": "Legacy Liked",
                    "artist": "Legacy Artist",
                    "duration_ms": 120000,
                    "thumbnail_url": null
                },
                "played_at_secs": now - 120
            }],
            "play_counts": { "v_old": 3 },
            "tracks": {
                "v_old": {
                    "video_id": "v_old",
                    "title": "Legacy Liked",
                    "artist": "Legacy Artist",
                    "duration_ms": 120000,
                    "thumbnail_url": null
                }
            }
        });
        fs::write(&legacy_path, legacy_json.to_string()).unwrap();

        {
            let mut lib = LocalLibrary::load_at(&db_path, Some(&legacy_path));
            assert!(!legacy_path.exists());
            assert!(dir.join("library.json.migrated").exists());
            assert_eq!(lib.liked_tracks().len(), 1);
            assert_eq!(lib.history_tracks(10).len(), 1);

            let new_track = Track {
                video_id: "v_new".into(),
                title: "Fresh Track".into(),
                artist: "Fresh Artist".into(),
                duration: Some(Duration::from_secs(200)),
                thumbnail_url: Some("https://example.com/a.jpg".into()),
            };
            assert!(lib.toggle_like(&new_track));
            lib.record_play(&new_track);
            lib.record_play(&new_track);
            lib.flush(Duration::from_secs(2));
        }

        let reloaded = LocalLibrary::load_at(&db_path, Some(&legacy_path));
        let liked = reloaded.liked_tracks();
        assert_eq!(liked.len(), 2);
        assert_eq!(liked[0].video_id, "v_new");
        assert_eq!(liked[1].video_id, "v_old");

        let history = reloaded.history_tracks(10);
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].video_id, "v_new");
        assert_eq!(history[1].video_id, "v_old");

        let stats_all = reloaded.compute_stats(StatisticsPeriod::All);
        assert_eq!(stats_all.total_plays, 5);
        assert_eq!(stats_all.unique_tracks, 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
