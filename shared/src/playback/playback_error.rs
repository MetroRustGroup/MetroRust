use crate::api::api_error::ApiError;
use crate::api::lyrics::lyrics_error::LyricsError;
use crate::auth::auth_error::AuthError;
use thiserror::Error;

/// Errors raised inside the audio playback engine, output device, and Opus/MP4 container pipeline.
#[derive(Debug, Error)]
pub enum PlaybackEngineError {
    #[error("Audio device error: {0}")]
    AudioDevice(String),
    #[error("Audio decode error: {0}")]
    AudioDecode(String),
    #[error("Audio seek error: {0}")]
    AudioSeek(String),
    #[error("Opus container error: {0}")]
    OpusContainer(String),
    #[error("Track is not cached yet")]
    StreamNotCached,
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error(transparent)]
    Lyrics(#[from] LyricsError),
    #[error("Playback I/O error: {0}")]
    Io(#[from] std::io::Error),
}
