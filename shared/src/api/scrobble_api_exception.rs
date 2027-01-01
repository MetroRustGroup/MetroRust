use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrobbleFailureDisposition {
    Retry,
    Permanent,
    Authentication,
}

#[derive(Debug, Clone)]
pub struct ScrobbleApiError {
    pub message: String,
    pub disposition: ScrobbleFailureDisposition,
    pub status_code: Option<u16>,
    pub retry_after_ms: Option<u64>,
    pub api_error_code: Option<i32>,
}

impl ScrobbleApiError {
    pub fn new(
        message: impl Into<String>,
        disposition: ScrobbleFailureDisposition,
        status_code: Option<u16>,
        retry_after_ms: Option<u64>,
        api_error_code: Option<i32>,
    ) -> Self {
        Self {
            message: message.into(),
            disposition,
            status_code,
            retry_after_ms,
            api_error_code,
        }
    }

    pub fn retryable(&self) -> bool {
        self.disposition == ScrobbleFailureDisposition::Retry
    }
}

impl fmt::Display for ScrobbleApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ScrobbleApiError {}
