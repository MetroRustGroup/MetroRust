use crate::api::lyrics::lyrics_error::LyricsError;
use crate::auth::auth_error::AuthError;
use crate::network::network_error::NetworkError;
use crate::network::offline_mode_guard::OfflineModeException;
use crate::youtube::playback::stream_resolve_exception::StreamResolveError;
use crate::youtube::youtube_error::YouTubeError;
use thiserror::Error;

/// Errors raised by YouTube Music REST, browse, search, playlist, and audio stream APIs.
#[derive(Debug, Error)]
pub enum ApiError {
    #[error(transparent)]
    Offline(#[from] OfflineModeException),
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error(transparent)]
    Resolve(#[from] StreamResolveError),
    #[error(transparent)]
    Lyrics(#[from] LyricsError),
    #[error(transparent)]
    YouTube(#[from] YouTubeError),
    #[error("{operation} failed with HTTP {status}")]
    HttpStatus { operation: &'static str, status: u16 },
    #[error("{operation} HTTP error: {detail}")]
    HttpTransport { operation: &'static str, detail: String },
    #[error("Missing SAPISID authorization")]
    MissingAuthorization,
    #[error("{operation} encode/decode error: {detail}")]
    Codec { operation: &'static str, detail: String },
    #[error("Invalid {operation} response: {detail}")]
    InvalidResponse { operation: &'static str, detail: String },
    #[error("{operation} failed: {detail}")]
    Client { operation: &'static str, detail: String },
    #[error("Download cancelled")]
    DownloadCancelled,
    #[error("Download state poisoned")]
    DownloadStatePoisoned,
    #[error("Audio stream cache I/O error: {0}")]
    Io(#[from] std::io::Error),
}
