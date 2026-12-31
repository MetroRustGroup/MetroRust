use crate::model::repeat_mode::RepeatMode;
use crate::playback::music_queue::MusicQueueSnapshot;
use crate::playback::stored_queue_snapshot::{StoredQueueSnapshot, has_same_structure};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuePlaybackState {
    pub queue: StoredQueueSnapshot,
    pub position_ms: u64,
    pub repeat_mode: RepeatMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_title: Option<String>,
    #[serde(default)]
    pub explicit_radio_queue: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio_seed_song_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio_playlist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio_params: Option<String>,
    #[serde(default)]
    pub radio_queue_finite: bool,
    pub revision: String,
    pub was_playing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuePositionCheckpoint {
    pub revision: String,
    pub position_ms: u64,
    pub current_index: isize,
    pub repeat_mode: RepeatMode,
    pub was_playing: bool,
}

#[derive(Debug, Clone)]
pub struct QueueStateInput {
    pub snapshot: MusicQueueSnapshot,
    pub position_ms: u64,
    pub repeat_mode: RepeatMode,
    pub queue_title: Option<String>,
    pub explicit_radio_queue: bool,
    pub radio_seed_song_id: Option<String>,
    pub radio_playlist_id: Option<String>,
    pub radio_params: Option<String>,
    pub radio_queue_finite: Option<bool>,
    pub was_playing: bool,
}

pub struct QueueCheckpointPersistence {
    last_snapshot: Option<MusicQueueSnapshot>,
    last_state: Option<QueuePlaybackState>,
    last_position: Option<QueuePositionCheckpoint>,
    cleared: bool,
}

impl Default for QueueCheckpointPersistence {
    fn default() -> Self {
        Self::new()
    }
}

impl QueueCheckpointPersistence {
    pub fn new() -> Self {
        Self {
            last_snapshot: None,
            last_state: None,
            last_position: None,
            cleared: false,
        }
    }

    pub fn persist<FQ, FP>(
        &mut self,
        input: Option<&QueueStateInput>,
        mut write_queue: FQ,
        mut write_position: FP,
    ) where
        FQ: FnMut(&str),
        FP: FnMut(&str),
    {
        let Some(input) = input else {
            if !self.cleared {
                write_queue("");
                write_position("");
                self.cleared = true;
            }
            self.last_snapshot = None;
            self.last_state = None;
            self.last_position = None;
            return;
        };

        self.cleared = false;
        let finite = input
            .radio_queue_finite
            .unwrap_or(input.snapshot.displayed_items.len() > 1);

        let needs_queue_write = match (&self.last_snapshot, &self.last_state) {
            (Some(prev_snap), Some(prev_state)) => {
                !has_same_structure(prev_snap, &input.snapshot)
                    || prev_state.queue_title != input.queue_title
                    || prev_state.explicit_radio_queue != input.explicit_radio_queue
                    || prev_state.radio_seed_song_id != input.radio_seed_song_id
                    || prev_state.radio_playlist_id != input.radio_playlist_id
                    || prev_state.radio_params != input.radio_params
                    || prev_state.radio_queue_finite != finite
            }
            _ => true,
        };

        let revision = if needs_queue_write {
            let new_rev = generate_uuid_v4();
            let stored_state = QueuePlaybackState {
                queue: StoredQueueSnapshot::from_snapshot(&input.snapshot),
                position_ms: input.position_ms,
                repeat_mode: input.repeat_mode,
                queue_title: input.queue_title.clone(),
                explicit_radio_queue: input.explicit_radio_queue,
                radio_seed_song_id: input.radio_seed_song_id.clone(),
                radio_playlist_id: input.radio_playlist_id.clone(),
                radio_params: input.radio_params.clone(),
                radio_queue_finite: finite,
                revision: new_rev.clone(),
                was_playing: input.was_playing,
            };
            if let Ok(json) = serde_json::to_string(&stored_state) {
                write_queue(&json);
            }
            self.last_snapshot = Some(input.snapshot.clone());
            self.last_state = Some(stored_state);
            new_rev
        } else {
            self.last_state
                .as_ref()
                .map(|s| s.revision.clone())
                .unwrap_or_else(generate_uuid_v4)
        };

        let checkpoint = QueuePositionCheckpoint {
            revision,
            position_ms: input.position_ms,
            current_index: input.snapshot.current_index,
            repeat_mode: input.repeat_mode,
            was_playing: input.was_playing,
        };

        if self.last_position.as_ref() != Some(&checkpoint) {
            if let Ok(json) = serde_json::to_string(&checkpoint) {
                write_position(&json);
            }
            self.last_position = Some(checkpoint);
        }
    }
}

fn queue_data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("metrorust")
}

pub fn write_queue_file(name: &str, contents: &str) {
    let dir = queue_data_dir();
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(name);
    if contents.is_empty() {
        let _ = fs::remove_file(path);
        return;
    }
    let tmp = dir.join(format!("{name}.tmp"));
    if fs::write(&tmp, contents).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

pub fn load_persisted_queue() -> Option<(MusicQueueSnapshot, QueuePositionCheckpoint)> {
    let dir = queue_data_dir();
    let q_raw = fs::read_to_string(dir.join("queue_state.json")).ok()?;
    let state: QueuePlaybackState = serde_json::from_str(&q_raw).ok()?;
    let pos_raw = fs::read_to_string(dir.join("queue_position.json")).ok();
    let checkpoint = pos_raw
        .and_then(|r| serde_json::from_str::<QueuePositionCheckpoint>(&r).ok())
        .filter(|c| c.revision == state.revision)
        .unwrap_or(QueuePositionCheckpoint {
            revision: state.revision.clone(),
            position_ms: state.position_ms,
            current_index: state.queue.current_index,
            repeat_mode: state.repeat_mode,
            was_playing: state.was_playing,
        });
    let mut snap = state.queue.into_snapshot();
    snap.current_index = checkpoint.current_index;
    Some((snap, checkpoint))
}

fn generate_uuid_v4() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let a = (nanos as u64) ^ 0x517c_c1b7_2722_0a95;
    let b = ((nanos >> 64) as u64) ^ 0x9e37_79b9_7f4a_7c15;
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        (a >> 32) as u32,
        ((a >> 16) & 0xffff) as u16,
        (a & 0x0fff) as u16,
        ((b >> 48) & 0x3fff) | 0x8000,
        b & 0xffff_ffff_ffff
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::models::SongItem;

    fn song(id: &str) -> SongItem {
        SongItem {
            id: id.into(),
            title: id.into(),
            artist: "Artist".into(),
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
    fn incremental_persistence_writes_position_only_on_seek() {
        let mut p = QueueCheckpointPersistence::new();
        let snap = MusicQueueSnapshot {
            is_shuffled: false,
            recommendations_songs_only: false,
            current_index: 0,
            displayed_items: vec![song("1"), song("2")],
            original_items: vec![song("1"), song("2")],
            original_indices: vec![0, 1],
            displayed_entry_keys: vec![0, 1],
            undo_identity: 1,
        };
        let mut q_writes = 0usize;
        let mut p_writes = 0usize;
        let input1 = QueueStateInput {
            snapshot: snap.clone(),
            position_ms: 0,
            repeat_mode: RepeatMode::Off,
            queue_title: None,
            explicit_radio_queue: false,
            radio_seed_song_id: None,
            radio_playlist_id: None,
            radio_params: None,
            radio_queue_finite: None,
            was_playing: true,
        };
        p.persist(Some(&input1), |_| q_writes += 1, |_| p_writes += 1);
        assert_eq!((q_writes, p_writes), (1, 1));

        let mut input2 = input1.clone();
        input2.position_ms = 5000;
        p.persist(Some(&input2), |_| q_writes += 1, |_| p_writes += 1);
        assert_eq!((q_writes, p_writes), (1, 2));
    }
}
