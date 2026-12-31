use crate::model::repeat_mode::RepeatMode;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration: Option<Duration>,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuePlaylist {
    pub id: String,
    pub title: String,
}

/// Queue-aware track model matching Metrolist `SongItem` metadata semantics.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongItem {
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub is_unavailable: bool,
    #[serde(default)]
    pub is_recommended: bool,
    #[serde(default)]
    pub is_manually_added: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_playlist: Option<QueuePlaylist>,
}

impl SongItem {
    pub fn from_track(track: &Track) -> Self {
        Self {
            id: track.video_id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            artist_id: None,
            album: None,
            album_id: None,
            duration_seconds: track.duration.map(|d| d.as_secs()),
            thumbnail_url: track.thumbnail_url.clone(),
            is_unavailable: false,
            is_recommended: false,
            is_manually_added: false,
            queue_playlist: None,
        }
    }

    pub fn to_track(&self) -> Track {
        Track {
            video_id: self.id.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            duration: self
                .duration_seconds
                .filter(|&s| s > 0)
                .map(Duration::from_secs),
            thumbnail_url: self.thumbnail_url.clone(),
        }
    }

    pub fn as_manually_added_queue_item(&self) -> Self {
        let mut copy = self.clone();
        copy.is_manually_added = true;
        copy.is_recommended = false;
        copy
    }

    pub fn as_recommended(&self) -> Self {
        let mut copy = self.clone();
        copy.is_recommended = true;
        copy.is_manually_added = false;
        copy
    }

    pub fn from_playlist(&self, id: Option<&str>, title: Option<&str>) -> Self {
        let mut copy = self.clone();
        copy.queue_playlist = match (id, title) {
            (Some(i), Some(t)) if !i.is_empty() => Some(QueuePlaylist {
                id: i.to_string(),
                title: t.to_string(),
            }),
            _ => None,
        };
        copy
    }

    pub fn structural_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.title == other.title
            && self.artist == other.artist
            && self.duration_seconds == other.duration_seconds
            && self.is_recommended == other.is_recommended
            && self.is_manually_added == other.is_manually_added
    }
}

impl From<Track> for SongItem {
    fn from(t: Track) -> Self {
        Self::from_track(&t)
    }
}

impl From<&Track> for SongItem {
    fn from(t: &Track) -> Self {
        Self::from_track(t)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub text: String,
    pub time_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsData {
    pub lines: Vec<LyricLine>,
    pub is_synced: bool,
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Stopped,
    Loading,
    Playing,
    Paused,
}

#[derive(Debug, Clone)]
pub enum Command {
    LoadHome { force_refresh: bool },
    Search(String),
    SearchSuggestions(String),
    SetAutoplay(bool),
    ToggleShuffle,
    SetShuffle(bool),
    CycleRepeatMode,
    SetRepeatMode(RepeatMode),
    SetLrclibFallback(bool),
    ToggleLike(Track),
    ToggleLikeCurrent,
    ClearHistory,
    SignInYouTube(String),
    LaunchYouTubeWebLogin,
    SignOutYouTube,
    SyncYouTubeLibrary,
    SetStatsPeriod(crate::db::history_store::StatisticsPeriod),
    PlayQuery(String),
    EnqueueQuery(String),
    PlayTrack(Track),
    PlayNext(Track),
    EnqueueTrack(Track),
    MoveQueueItem { from: usize, to: usize },
    RemoveFromQueue(usize),
    UndoQueueRemoval,
    ClearQueue,
    Pause,
    Resume,
    TogglePause,
    Next,
    Previous,
    Seek(Duration),
    SetVolume(f32), // 0.0 to 1.0
    RequestStatus,
    Quit,
}

#[derive(Debug, Clone, Default)]
pub struct AuthStatusInfo {
    pub signed_in: bool,
    pub syncing: bool,
    pub account_name: String,
    pub account_email: String,
    pub account_handle: String,
    pub status_text: String,
}

#[derive(Debug, Clone)]
pub enum Event {
    HomeLoaded(Vec<Track>),
    LibraryUpdated {
        liked: Vec<Track>,
        history: Vec<Track>,
        speed_dial: Vec<Track>,
    },
    StatsUpdated(crate::db::history_store::LibraryStats),
    AuthStateChanged(AuthStatusInfo),
    SearchResults {
        query: String,
        tracks: Vec<Track>,
    },
    SearchSuggestions {
        query: String,
        suggestions: Vec<String>,
    },
    AutoplayChanged(bool),
    ShuffleChanged(bool),
    RepeatModeChanged(RepeatMode),
    QueueUndoAvailable(bool),
    TrackChanged(Option<Track>),
    PlaybackStateChanged(PlaybackStatus),
    Progress {
        position: Duration,
        duration: Option<Duration>,
    },
    VolumeChanged(f32),
    QueueChanged(Vec<Track>),
    LyricsLoading {
        video_id: String,
    },
    LyricsLoaded {
        video_id: String,
        lyrics: Option<LyricsData>,
        error: Option<String>,
    },
    LrclibFallbackChanged(bool),
    Error(String),
}
