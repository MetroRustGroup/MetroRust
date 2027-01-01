use crate::playback::playback_failure_category::{
    PlaybackFailureCategory, PlaybackFailureClassifier, extract_http_status,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackFailure {
    pub stage: String,
    pub message: String,
    pub source_name: Option<String>,
    pub code: Option<String>,
    pub http_status_code: Option<u16>,
    pub is_reportable: bool,
    pub video_id: Option<String>,
    pub playback_position_ms: u64,
    pub resume_playback: bool,
    pub is_media_source_failure: bool,
    pub should_exclude_playback_profile: bool,
    pub category: PlaybackFailureCategory,
}

impl PlaybackFailure {
    pub fn from_error(
        stage: impl Into<String>,
        message: impl Into<String>,
        video_id: Option<String>,
        playback_position_ms: u64,
    ) -> Self {
        let msg = message.into();
        let http_status_code = extract_http_status(&msg);
        let category = http_status_code
            .map(PlaybackFailureClassifier::from_http_status)
            .filter(|&c| c != PlaybackFailureCategory::Unknown)
            .unwrap_or_else(|| PlaybackFailureClassifier::from_message(&msg));
        Self {
            stage: stage.into(),
            message: msg,
            source_name: None,
            code: None,
            http_status_code,
            is_reportable: true,
            video_id,
            playback_position_ms,
            resume_playback: true,
            is_media_source_failure: !matches!(category, PlaybackFailureCategory::Renderer),
            should_exclude_playback_profile: category == PlaybackFailureCategory::CdnForbidden,
            category,
        }
    }

    pub fn user_summary(&self) -> String {
        match self.category {
            PlaybackFailureCategory::CdnForbidden => "Stream rejected (403 Forbidden)".to_string(),
            PlaybackFailureCategory::UrlExpired => "Stream URL expired".to_string(),
            PlaybackFailureCategory::Token => "Authentication token rejected".to_string(),
            PlaybackFailureCategory::RateLimit => "Rate limited by YouTube".to_string(),
            PlaybackFailureCategory::Timeout => "Connection timed out".to_string(),
            PlaybackFailureCategory::Network => "Network error".to_string(),
            PlaybackFailureCategory::Unavailable => "Track unavailable".to_string(),
            PlaybackFailureCategory::Playability => "Track cannot be played".to_string(),
            PlaybackFailureCategory::Decoder => "Audio decoder error".to_string(),
            PlaybackFailureCategory::Renderer => "Audio output error".to_string(),
            PlaybackFailureCategory::SabrProtocol
            | PlaybackFailureCategory::SabrAttestation
            | PlaybackFailureCategory::Unknown => self.message.clone(),
        }
    }
}
