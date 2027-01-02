use thiserror::Error;

/// Errors raised during YouTube authentication, cookie parsing, and account API requests.
#[derive(Debug, Error)]
pub enum AuthError {
    #[error("Cookie cannot be empty")]
    EmptyCookie,
    #[error("Cookie missing SAPISID or __Secure-*PAPISID token")]
    MissingAuthCookie,
    #[error("Missing supported YouTube auth cookie")]
    UnsupportedAuthCookie,
    #[error("YouTube session expired (401). Please sign in again.")]
    SessionExpired,
    #[error("Blocked by offline mode")]
    Offline,
    #[error("YouTube API returned HTTP {status} for {endpoint}")]
    HttpStatus { endpoint: String, status: u16 },
    #[error("YouTube auth request failed: {0}")]
    Request(String),
    #[error("Failed reading or parsing YouTube response: {0}")]
    Response(String),
    #[error("Could not parse YouTube account info from response")]
    MissingAccountProfile,
    #[error("WebView sign-in error: {0}")]
    WebLogin(String),
    #[error("Session storage error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Session serialization error: {0}")]
    Json(#[from] serde_json::Error),
}
