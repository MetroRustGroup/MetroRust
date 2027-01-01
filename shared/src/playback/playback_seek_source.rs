use crate::youtube::playback::playback_event::PlaybackEventKind;
use crate::youtube::playback::playback_event_log::shared_playback_event_log;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackSeekSource {
    pub name: String,
    pub details: BTreeMap<String, String>,
}

impl Default for PlaybackSeekSource {
    fn default() -> Self {
        Self::other()
    }
}

impl PlaybackSeekSource {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            details: BTreeMap::new(),
        }
    }

    pub fn other() -> Self {
        Self::new("other")
    }

    pub fn log_details(&self) -> BTreeMap<String, String> {
        let mut map = self.details.clone();
        map.insert("seekSource".to_string(), self.name.clone());
        map
    }

    pub fn record(&self, from_position_ms: u64, to_position_ms: u64, video_id: Option<&str>) {
        let mut details = self.log_details();
        details.insert("fromPositionMs".to_string(), from_position_ms.to_string());
        details.insert("toPositionMs".to_string(), to_position_ms.to_string());
        shared_playback_event_log().info(
            PlaybackEventKind::Player,
            "Playback seek requested.",
            video_id,
            details,
        );
    }
}
