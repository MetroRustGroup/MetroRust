use crate::youtube::playback::playback_event::{PlaybackEventKind, PlaybackEventLevel};
use crate::youtube::playback::playback_event_log::shared_playback_event_log;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InnerTubeLogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct InnerTubeLogEvent {
    pub level: InnerTubeLogLevel,
    pub tag: String,
    pub message: String,
    pub media_id: Option<String>,
    pub details: BTreeMap<String, String>,
}

pub trait InnerTubeLogger: Send + Sync {
    fn log(&self, event: InnerTubeLogEvent);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopInnerTubeLogger;

impl InnerTubeLogger for NoopInnerTubeLogger {
    fn log(&self, _event: InnerTubeLogEvent) {}
}

#[derive(Debug, Default, Clone, Copy)]
pub struct MetrolistInnerTubeLogger;

impl InnerTubeLogger for MetrolistInnerTubeLogger {
    fn log(&self, event: InnerTubeLogEvent) {
        let log = shared_playback_event_log();
        if event.tag.to_ascii_lowercase().contains("sabr") {
            let level = match event.level {
                InnerTubeLogLevel::Debug => PlaybackEventLevel::Debug,
                InnerTubeLogLevel::Info => PlaybackEventLevel::Info,
                InnerTubeLogLevel::Warn => PlaybackEventLevel::Warn,
                InnerTubeLogLevel::Error => PlaybackEventLevel::Error,
            };
            log.record(
                level,
                PlaybackEventKind::Sabr,
                &event.message,
                event.media_id.as_deref(),
                None,
                None,
                event.details,
                None,
            );
            return;
        }

        let level = match event.level {
            InnerTubeLogLevel::Debug => PlaybackEventLevel::Debug,
            InnerTubeLogLevel::Info => PlaybackEventLevel::Info,
            InnerTubeLogLevel::Warn => PlaybackEventLevel::Warn,
            InnerTubeLogLevel::Error => PlaybackEventLevel::Error,
        };
        let mut details = event.details;
        if let Some(media_id) = event.media_id {
            details.entry("videoId".to_string()).or_insert(media_id);
        }
        log.capture_yt_logger(level, &event.tag, &event.message, details);
    }
}
