use crate::model::models::SongItem;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuePlaybackRequest {
    pub request_id: u64,
    pub song: SongItem,
    pub position_ms: u64,
    pub resume_playback: bool,
    pub backward: bool,
    pub cast_autoplay: Option<bool>,
}

impl QueuePlaybackRequest {
    pub fn new(request_id: u64, song: SongItem) -> Self {
        Self {
            request_id,
            song,
            position_ms: 0,
            resume_playback: true,
            backward: false,
            cast_autoplay: None,
        }
    }
}
