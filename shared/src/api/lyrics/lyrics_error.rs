use crate::api::lyrics::lyrics_response::LyricsHttpStatusException;
use crate::network::network_error::NetworkError;
use thiserror::Error;

/// Errors raised during lyrics fetching, XML/TTML parsing, and provider decoding.
#[derive(Debug, Error)]
pub enum LyricsError {
    #[error(transparent)]
    HttpStatus(#[from] LyricsHttpStatusException),
    #[error(transparent)]
    Network(#[from] NetworkError),
    #[error("Blocked by offline mode")]
    Offline,
    #[error("XML parse error: {0}")]
    Xml(String),
    #[error("TTML parse error: {0}")]
    Ttml(String),
    #[error("JSON parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{provider} error: {detail}")]
    Provider { provider: &'static str, detail: String },
}
