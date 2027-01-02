use thiserror::Error;

/// Errors raised by bounded HTTP transport and payload reading.
#[derive(Debug, Error)]
pub enum NetworkError {
    #[error("Response size cap (max_bytes) must be positive")]
    InvalidBufferLimit,
    #[error("HTTP request failed: {0}")]
    Transport(#[from] stream_download::http::reqwest::Error),
}
