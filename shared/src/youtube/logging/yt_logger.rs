use crate::youtube::playback::playback_event::PlaybackEventLevel;
use crate::youtube::playback::playback_event_log::PlaybackEventLog;
use std::collections::BTreeMap;
use std::error::Error;

pub struct YtLogger;

impl YtLogger {
    pub fn d(event_log: &PlaybackEventLog, tag: &str, message: &str) {
        event_log.capture_yt_logger(
            PlaybackEventLevel::Debug,
            tag,
            message,
            BTreeMap::new(),
        );
    }

    pub fn w(event_log: &PlaybackEventLog, tag: &str, message: &str) {
        event_log.capture_yt_logger(
            PlaybackEventLevel::Warn,
            tag,
            message,
            BTreeMap::new(),
        );
    }

    pub fn e(
        event_log: &PlaybackEventLog,
        tag: &str,
        message: &str,
        error: Option<&(dyn Error + 'static)>,
    ) {
        let mut details = BTreeMap::new();
        if let Some(err) = error {
            details.insert("error".to_string(), err.to_string());
        }
        event_log.capture_yt_logger(
            PlaybackEventLevel::Error,
            tag,
            message,
            details,
        );
    }
}
