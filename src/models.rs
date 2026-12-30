use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration: Option<Duration>,
    pub thumbnail_url: Option<String>,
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
    Error(String),
}