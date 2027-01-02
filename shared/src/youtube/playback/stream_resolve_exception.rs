use crate::model::models::Track;
use crate::playback::playback_failure_category::PlaybackFailureCategory;
use crate::youtube::playback::extraction_cooldown::YouTubeRefusedNetworkError;
use crate::youtube::playback::playback_event::PlaybackEventKind;
use crate::youtube::playback::playback_event_log::PlaybackEventLog;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamResolveReason {
    Network,
    Unavailable,
    ExplicitUnsupported,
    AgeRestricted,
    NoMusicVideo,
    NoPlayableStream,
    Unknown,
}

impl StreamResolveReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Network => "NETWORK",
            Self::Unavailable => "UNAVAILABLE",
            Self::ExplicitUnsupported => "EXPLICIT_UNSUPPORTED",
            Self::AgeRestricted => "AGE_RESTRICTED",
            Self::NoMusicVideo => "NO_MUSIC_VIDEO",
            Self::NoPlayableStream => "NO_PLAYABLE_STREAM",
            Self::Unknown => "UNKNOWN",
        }
    }

    pub fn playback_failure_category(self) -> PlaybackFailureCategory {
        match self {
            Self::Network => PlaybackFailureCategory::Network,
            Self::Unavailable
            | Self::ExplicitUnsupported
            | Self::AgeRestricted
            | Self::NoMusicVideo => PlaybackFailureCategory::Unavailable,
            Self::NoPlayableStream => PlaybackFailureCategory::Playability,
            Self::Unknown => PlaybackFailureCategory::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamAttemptDiagnostic {
    pub client_name: String,
    pub profile_id: Option<String>,
    pub user_agent: String,
    pub outcome: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamDiagnostics {
    pub attempts: Vec<StreamAttemptDiagnostic>,
    pub used_authenticated_watch_page: bool,
}

#[derive(Debug, Clone)]
pub struct StreamResolveError {
    pub reason: StreamResolveReason,
    pub message: String,
    pub http_status: Option<u16>,
    pub refused_network: bool,
    pub diagnostics: Option<StreamDiagnostics>,
    pub cause_summary: Option<String>,
}

impl StreamResolveError {
    pub fn new(reason: StreamResolveReason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            http_status: None,
            refused_network: false,
            diagnostics: None,
            cause_summary: None,
        }
    }

    pub fn with_diagnostics(mut self, diagnostics: StreamDiagnostics) -> Self {
        self.diagnostics = Some(diagnostics);
        self
    }

    pub fn with_http_status(mut self, status: Option<u16>) -> Self {
        self.http_status = status;
        self
    }

    pub fn with_refused_network(mut self, refused: bool) -> Self {
        self.refused_network = refused;
        self
    }

    pub fn from_refused_network(err: &YouTubeRefusedNetworkError) -> Self {
        Self {
            reason: StreamResolveReason::Network,
            message: err.message.clone(),
            http_status: Some(err.status),
            refused_network: true,
            diagnostics: None,
            cause_summary: Some(err.to_string()),
        }
    }

    pub fn playback_failure_category(&self) -> PlaybackFailureCategory {
        self.reason.playback_failure_category()
    }
}

impl fmt::Display for StreamResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for StreamResolveError {}

#[derive(Debug, Clone, Default)]
pub struct PlaybackErrorContext {
    pub stage: String,
    pub video_id: Option<String>,
    pub client_name: Option<String>,
    pub profile_id: Option<String>,
    pub retry_count: Option<u32>,
    pub recovered: Option<bool>,
}

pub fn should_report_playback_failure(
    event_log: &PlaybackEventLog,
    error: &StreamResolveError,
    context: &PlaybackErrorContext,
    track: Option<&Track>,
) -> bool {
    if context.recovered == Some(true) {
        let mut details = BTreeMap::new();
        details.insert("stage".to_string(), context.stage.clone());
        if let Some(retries) = context.retry_count {
            details.insert("retryCount".to_string(), retries.to_string());
        }
        if let Some(client) = &context.client_name {
            details.insert("client".to_string(), client.clone());
        }
        if let Some(profile) = &context.profile_id {
            details.insert("profile".to_string(), profile.clone());
        }
        if let Some(t) = track {
            details.insert("title".to_string(), t.title.clone());
        }
        event_log.debug(
            PlaybackEventKind::Recovery,
            "Playback failure recovered.",
            context.video_id.as_deref(),
            details,
        );
        return false;
    }

    if error.refused_network {
        return false;
    }

    !matches!(
        error.reason,
        StreamResolveReason::Unavailable
            | StreamResolveReason::ExplicitUnsupported
            | StreamResolveReason::AgeRestricted
            | StreamResolveReason::NoMusicVideo
    )
}
