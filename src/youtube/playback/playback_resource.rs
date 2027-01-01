use crate::model::models::SongItem;
use crate::youtube::playback::playback_tracking_data::{
    PlaybackTrackingData, generate_client_playback_nonce, replace_client_playback_nonce,
};
use crate::youtube::playback::sabr_playback_streams::{SabrBootstrap, SabrTokenSupplier};
use crate::youtube::playback::stream_resolve_exception::StreamDiagnostics;
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct PlaybackResource {
    pub video_id: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub loudness_db: Option<f64>,
    pub expires_at_ms: Option<u64>,
    pub perceptual_loudness_db: Option<f64>,
    pub content_length_bytes: Option<u64>,
    pub itag: Option<i32>,
    pub mime_type: Option<String>,
    pub codecs: Option<String>,
    pub bitrate: Option<i32>,
    pub sample_rate: Option<i32>,
    pub duration_seconds: Option<u64>,
    pub client_name: String,
    pub profile_id: String,
    pub require_bounded_range: bool,
    pub use_range_chunks: bool,
    pub range_chunk_size_bytes: u64,
    pub playback_tracking: Option<PlaybackTrackingData>,
    pub stream_diagnostics: Option<StreamDiagnostics>,
    pub video_url: Option<String>,
    pub video_width: Option<u32>,
    pub video_height: Option<u32>,
    pub video_mime_type: Option<String>,
    pub video_codecs: Option<String>,
    pub video_bitrate: Option<i32>,
    pub video_itag: Option<i32>,
    pub video_content_length_bytes: Option<u64>,
    pub sabr_bootstrap: Option<SabrBootstrap>,
    pub sabr_video_bootstrap: Option<SabrBootstrap>,
    pub available_video_heights: Vec<u32>,
    pub counterpart_source: Option<String>,
    pub music_video_id: Option<String>,
    pub allow_playback_tracking_fallback: bool,
    pub sabr_token_supplier: Option<SabrTokenSupplier>,
    pub on_sabr_attestation_pending: Option<Arc<dyn Fn() + Send + Sync>>,
    pub sabr_video_token_supplier: Option<SabrTokenSupplier>,
    pub on_sabr_video_attestation_pending: Option<Arc<dyn Fn() + Send + Sync>>,
    pub is_live: bool,
    pub playback_tracking_session_fingerprint: Option<String>,
    pub video_headers: Option<BTreeMap<String, String>>,
    pub video_client_name: Option<String>,
    pub video_profile_id: Option<String>,
}

impl std::fmt::Debug for PlaybackResource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaybackResource")
            .field("video_id", &self.video_id)
            .field("client_name", &self.client_name)
            .field("profile_id", &self.profile_id)
            .field("itag", &self.itag)
            .field("mime_type", &self.mime_type)
            .field("is_live", &self.is_live)
            .field("is_sabr", &self.is_sabr())
            .finish()
    }
}

impl PlaybackResource {
    pub fn new(video_id: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            video_id: video_id.into(),
            url: url.into(),
            headers: BTreeMap::new(),
            loudness_db: None,
            expires_at_ms: None,
            perceptual_loudness_db: None,
            content_length_bytes: None,
            itag: None,
            mime_type: None,
            codecs: None,
            bitrate: None,
            sample_rate: None,
            duration_seconds: None,
            client_name: "unknown".to_string(),
            profile_id: "unknown".to_string(),
            require_bounded_range: true,
            use_range_chunks: false,
            range_chunk_size_bytes: 1_048_576,
            playback_tracking: None,
            stream_diagnostics: None,
            video_url: None,
            video_width: None,
            video_height: None,
            video_mime_type: None,
            video_codecs: None,
            video_bitrate: None,
            video_itag: None,
            video_content_length_bytes: None,
            sabr_bootstrap: None,
            sabr_video_bootstrap: None,
            available_video_heights: Vec::new(),
            counterpart_source: None,
            music_video_id: None,
            allow_playback_tracking_fallback: false,
            sabr_token_supplier: None,
            on_sabr_attestation_pending: None,
            sabr_video_token_supplier: None,
            on_sabr_video_attestation_pending: None,
            is_live: false,
            playback_tracking_session_fingerprint: None,
            video_headers: None,
            video_client_name: None,
            video_profile_id: None,
        }
    }

    pub fn network_url(&self) -> Option<&str> {
        let candidate = self
            .sabr_bootstrap
            .as_ref()
            .map(|b| b.server_abr_streaming_url.as_str())
            .unwrap_or(self.url.as_str());
        let lower = candidate.to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            Some(candidate)
        } else {
            None
        }
    }

    pub fn is_sabr(&self) -> bool {
        self.sabr_bootstrap.is_some()
    }

    pub fn is_direct_file(&self) -> bool {
        let mime = self.mime_type.as_deref().unwrap_or("");
        let mime_lower = mime.to_ascii_lowercase();
        let path_part = self.url.split('?').next().unwrap_or(&self.url).to_ascii_lowercase();
        !self.is_sabr()
            && !mime_lower.contains("mpegurl")
            && !mime_lower.contains("dash+xml")
            && !path_part.ends_with(".m3u8")
            && !path_part.ends_with(".mpd")
    }

    pub fn is_muxed_progressive(&self) -> bool {
        self.is_direct_file()
            && self.video_url.is_none()
            && self
                .mime_type
                .as_deref()
                .is_some_and(|m| m.to_ascii_lowercase().starts_with("video/"))
    }

    pub fn has_direct_video(&self) -> bool {
        self.video_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty() && !u.starts_with("sabr-video://"))
    }

    pub fn has_sabr_video(&self) -> bool {
        self.sabr_video_bootstrap
            .as_ref()
            .and_then(|b| b.selected_video_format.as_ref())
            .is_some()
    }

    pub fn has_video(&self) -> bool {
        self.has_direct_video() || self.has_sabr_video()
    }

    pub fn container_hint(&self) -> &'static str {
        let mime = self.mime_type.as_deref().unwrap_or("");
        if mime.to_ascii_lowercase().contains("webm")
            || self.url.contains("mime=audio%2Fwebm")
            || self.url.contains("mime=audio/webm")
        {
            "webm"
        } else {
            "mp4"
        }
    }

    pub fn with_fresh_client_playback_nonce(&self) -> Self {
        self.with_client_playback_nonce(&generate_client_playback_nonce())
    }

    pub fn with_client_playback_nonce(&self, cpn: &str) -> Self {
        let Some(tracking) = &self.playback_tracking else {
            return self.clone();
        };
        let mut next = self.clone();
        next.url = replace_client_playback_nonce(&self.url, cpn);
        next.video_url = self
            .video_url
            .as_deref()
            .map(|u| replace_client_playback_nonce(u, cpn));
        let mut next_tracking = tracking.clone();
        next_tracking.client_playback_nonce = cpn.to_string();
        next.playback_tracking = Some(next_tracking);
        if let Some(ref mut sabr) = next.sabr_bootstrap {
            sabr.server_abr_streaming_url =
                replace_client_playback_nonce(&sabr.server_abr_streaming_url, cpn);
        }
        next
    }

    pub fn has_same_sabr_audio(&self, other: &Self) -> bool {
        let (Some(first), Some(second)) = (&self.sabr_bootstrap, &other.sabr_bootstrap) else {
            return false;
        };
        first.video_id == second.video_id
            && first.audio_format.last_modified > 0
            && first.audio_format == second.audio_format
            && first.audio_track_id == second.audio_track_id
            && first.is_drc == second.is_drc
            && first.mime_type == second.mime_type
            && first.duration_ms == second.duration_ms
            && first.content_length_bytes.or(self.content_length_bytes)
                == second.content_length_bytes.or(other.content_length_bytes)
    }
}

pub fn matching_live_state(song: &SongItem, resource: &PlaybackResource) -> SongItem {
    let mut copy = song.clone();
    if !resource.is_live
        && copy.duration_seconds.is_none()
        && resource.duration_seconds.is_some_and(|s| s > 0)
    {
        copy.duration_seconds = resource.duration_seconds;
    }
    copy
}

pub fn is_live_stream_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("yt_live_broadcast")
        || lower.contains("/live/1")
        || lower.contains("live=1")
        || lower.contains("/hls_playlist/")
        || lower.contains("/hls_variant/")
}
