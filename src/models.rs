use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration: Option<Duration>,
    pub thumbnail_url: Option<String>,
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
    SetLrclibFallback(bool),
    ToggleLike(Track),
    ToggleLikeCurrent,
    ClearHistory,
    PlayQuery(String),
    EnqueueQuery(String),
    PlayTrack(Track),
    EnqueueTrack(Track),
    RemoveFromQueue(usize),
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

#[derive(Debug, Clone)]
pub enum Event {
    HomeLoaded(Vec<Track>),
    LibraryUpdated {
        liked: Vec<Track>,
        history: Vec<Track>,
        speed_dial: Vec<Track>,
    },
    SearchResults {
        query: String,
        tracks: Vec<Track>,
    },
    SearchSuggestions {
        query: String,
        suggestions: Vec<String>,
    },
    AutoplayChanged(bool),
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