use std::fmt;

#[derive(Debug, Clone)]
pub struct PlaylistNotFoundError {
    pub playlist_id: String,
}

impl PlaylistNotFoundError {
    pub fn new(playlist_id: impl Into<String>) -> Self {
        Self {
            playlist_id: playlist_id.into(),
        }
    }
}

impl fmt::Display for PlaylistNotFoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Playlist not found: {}", self.playlist_id)
    }
}

impl std::error::Error for PlaylistNotFoundError {}
