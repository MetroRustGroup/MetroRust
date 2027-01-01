use crate::youtube::playback::playback_event::PlaybackEventLevel;
use crate::youtube::playback::playback_event_log::shared_playback_event_log;
use std::collections::BTreeMap;
use std::error::Error;

pub struct YtLogger;

impl YtLogger {
    pub fn d(tag: &str, message: &str) {
        shared_playback_event_log().capture_yt_logger(
            PlaybackEventLevel::Debug,
            tag,
            message,
            BTreeMap::new(),
        );
    }

    pub fn w(tag: &str, message: &str) {
        shared_playback_event_log().capture_yt_logger(
            PlaybackEventLevel::Warn,
            tag,
            message,
            BTreeMap::new(),
        );
    }

    pub fn e(tag: &str, message: &str, error: Option<&(dyn Error + 'static)>) {
        let mut details = BTreeMap::new();
        if let Some(err) = error {
            details.insert("error".to_string(), err.to_string());
        }
        shared_playback_event_log().capture_yt_logger(
            PlaybackEventLevel::Error,
            tag,
            message,
            details,
        );
    }
}
