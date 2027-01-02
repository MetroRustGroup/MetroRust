use thiserror::Error;

/// Errors raised inside low-level YouTube extraction and InnerTube client utilities.
#[derive(Debug, Error)]
pub enum YouTubeError {
    #[error("PlaybackNetworkState scope must not be blank")]
    EmptyNetworkScope,
    #[error("InnerTube player error: {0}")]
    PlayerInfo(String),
    #[error("InnerTube transcript info error: {0}")]
    TranscriptInfo(String),
    #[error("Caption HTTP request failed: {0}")]
    CaptionRequest(String),
    #[error("Caption HTTP status {status}")]
    CaptionHttpStatus { status: u16 },
    #[error("JSON encode error: {0}")]
    Json(#[from] serde_json::Error),
}
