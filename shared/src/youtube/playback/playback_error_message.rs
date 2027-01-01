use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use crate::youtube::playback::stream_resolve_exception::{
    StreamResolveError, StreamResolveReason,
};

pub fn playback_error_key(error: &StreamResolveError, signed_in: bool) -> &'static str {
    if PlaybackNetworkStateStore::is_blocked() {
        return "playback_error_offline_mode";
    }
    match error.reason {
        StreamResolveReason::ExplicitUnsupported => {
            if signed_in {
                "playback_error_explicit_signed_in"
            } else {
                "playback_error_explicit_sign_in"
            }
        }
        StreamResolveReason::NoPlayableStream => "playback_error_no_playable_stream",
        StreamResolveReason::Unavailable => "playback_error_track_unavailable",
        StreamResolveReason::AgeRestricted => "playback_error_age_restricted",
        StreamResolveReason::NoMusicVideo => "playback_error_no_music_video",
        StreamResolveReason::Network => {
            if error.refused_network {
                "playback_error_youtube_blocked"
            } else if error.http_status.is_some() {
                "playback_error_youtube_server"
            } else {
                "playback_error_network"
            }
        }
        StreamResolveReason::Unknown => "playback_error_unknown_resolution",
    }
}

pub fn playback_error_message(error: &StreamResolveError, signed_in: bool) -> String {
    match playback_error_key(error, signed_in) {
        "playback_error_offline_mode" => "Offline mode is enabled.".to_string(),
        "playback_error_explicit_signed_in" => {
            "Explicit content is restricted on this account.".to_string()
        }
        "playback_error_explicit_sign_in" => {
            "Sign in to play this explicit track.".to_string()
        }
        "playback_error_no_playable_stream" => {
            "No playable stream available for this track.".to_string()
        }
        "playback_error_track_unavailable" => "This track is unavailable.".to_string(),
        "playback_error_age_restricted" => "This track is age-restricted.".to_string(),
        "playback_error_no_music_video" => {
            "No music video counterpart found for this track.".to_string()
        }
        "playback_error_youtube_blocked" => {
            "YouTube temporarily refused requests from this network.".to_string()
        }
        "playback_error_youtube_server" => "YouTube returned a server error.".to_string(),
        "playback_error_network" => {
            "Network error while resolving audio stream.".to_string()
        }
        _ => error.message.clone(),
    }
}
