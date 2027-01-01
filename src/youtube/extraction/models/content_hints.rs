use crate::model::models::SongItem;
use crate::youtube::playback::playback_bandwidth_meter::PlaybackBandwidthMeter;
use crate::youtube::playback::playback_network_state::{
    PlaybackNetworkState, PlaybackNetworkStateStore,
};
use serde::{Deserialize, Serialize};

pub const AUTOMATIC_CLIENT_ID: &str = "automatic";
pub const SABR_FIRST_CLIENT_ID: &str = "sabr_first";
const DEFAULT_DESKTOP_MAX_VIDEO_HEIGHT: u32 = 1080;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AudioQuality {
    #[default]
    Auto,
    High,
    Low,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ContentHints {
    pub is_explicit: Option<bool>,
    pub is_kids_content: Option<bool>,
    pub is_age_restricted: Option<bool>,
    pub is_live: Option<bool>,
    pub is_uploaded: Option<bool>,
    pub is_local: Option<bool>,
    pub endpoint_params: Option<String>,
    pub playback_client_override_id: Option<String>,
    pub sabr_first: bool,
    pub want_video: bool,
    pub max_video_height: Option<u32>,
    pub allow_sabr: bool,
    pub allow_progressive: bool,
}

impl ContentHints {
    pub fn with_stream_capabilities(mut self, allow_progressive: bool, allow_sabr: bool) -> Self {
        self.allow_progressive = allow_progressive;
        self.allow_sabr = allow_sabr;
        self
    }

    pub fn from_song(
        song: &SongItem,
        want_video: Option<bool>,
        devtools_playback_client: Option<&str>,
        max_video_height_override: Option<u32>,
    ) -> Self {
        let client_override = devtools_playback_client
            .filter(|&id| id != AUTOMATIC_CLIENT_ID && id != SABR_FIRST_CLIENT_ID && !id.is_empty())
            .map(ToString::to_string);
        Self {
            is_explicit: None,
            is_kids_content: None,
            is_age_restricted: None,
            is_live: None,
            is_uploaded: Some(false),
            is_local: Some(false),
            endpoint_params: None,
            playback_client_override_id: client_override,
            sabr_first: devtools_playback_client == Some(SABR_FIRST_CLIENT_ID),
            want_video: want_video.unwrap_or(false),
            max_video_height: Some(
                max_video_height_override.unwrap_or_else(|| {
                    automatic_video_max_height(
                        &PlaybackNetworkStateStore::current(),
                        PlaybackBandwidthMeter::estimated_bandwidth_bps(),
                        DEFAULT_DESKTOP_MAX_VIDEO_HEIGHT,
                    )
                }),
            ),
            allow_sabr: true,
            allow_progressive: true,
        }
        .with_song_duration_hint(song)
    }

    fn with_song_duration_hint(self, _song: &SongItem) -> Self {
        self
    }

    pub fn diagnostic_summary(&self) -> String {
        format!(
            "explicit={:?} kids={:?} live={:?} uploaded={:?} wantVideo={} sabrFirst={} override={:?}",
            self.is_explicit,
            self.is_kids_content,
            self.is_live,
            self.is_uploaded,
            self.want_video,
            self.sabr_first,
            self.playback_client_override_id
        )
    }
}

pub fn automatic_video_max_height(
    network_state: &PlaybackNetworkState,
    bandwidth_bps: u64,
    device_max_height: u32,
) -> u32 {
    let is_cellular = network_state.is_cellular
        || network_state.scope.to_ascii_lowercase().contains("cell")
        || !network_state.connected;
    let bandwidth_cap = if bandwidth_bps >= 15_000_000 {
        2160
    } else if bandwidth_bps >= 8_000_000 {
        1440
    } else if bandwidth_bps >= 4_000_000 {
        1080
    } else if bandwidth_bps >= 2_000_000 {
        720
    } else {
        480
    };
    let effective_cap = if is_cellular {
        720.min(bandwidth_cap)
    } else {
        bandwidth_cap
    };
    effective_cap.min(device_max_height)
}
