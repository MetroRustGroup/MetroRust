use crate::playback::tokenless_stream_renewal::TokenlessStreamRenewal;
use crate::youtube::playback::playback_resource::PlaybackResource;

pub fn should_attempt_sabr_renewal(
    resource: &PlaybackResource,
    position_ms: u64,
    session_start_ms: u64,
    written_bytes: u64,
) -> bool {
    let Some(bootstrap) = &resource.sabr_bootstrap else {
        return false;
    };
    let expected_bytes = bootstrap.content_length_bytes.or(resource.content_length_bytes);
    TokenlessStreamRenewal::needs_renewal(resource)
        && position_ms.saturating_sub(session_start_ms)
            >= TokenlessStreamRenewal::RENEW_AFTER_MEDIA_MS
        && position_ms < bootstrap.duration_ms
        && expected_bytes != Some(written_bytes)
}
