use crate::playback::playback_failure::PlaybackFailure;
use crate::youtube::extraction::models::content_hints::ContentHints;
use crate::youtube::playback::platform_token_provider::TokenProviderCapabilities;
use crate::youtube::playback::playback_error_messages::{
    PlaybackErrorMessages, PlaybackUrlRedaction,
};
use crate::youtube::playback::playback_log_platform::playback_log_platform_details;
use crate::youtube::playback::playback_resource::PlaybackResource;
use crate::youtube::playback::sabr_playback_streams::SabrBootstrap;
use crate::youtube::playback::stream_resolve_exception::{
    StreamDiagnostics, StreamResolveError,
};
use std::collections::{BTreeMap, HashSet};

pub fn presence_label_str(value: Option<&str>) -> String {
    match value {
        Some(v) if !v.trim().is_empty() => format!("present:{}chars", v.len()),
        _ => "missing".to_string(),
    }
}

pub fn presence_label_bytes(bytes: Option<&[u8]>) -> String {
    match bytes {
        Some(b) => format!("present:{}bytes", b.len()),
        None => "missing".to_string(),
    }
}

pub fn playback_environment_snapshot() -> BTreeMap<String, String> {
    playback_log_platform_details()
}

pub fn content_hints_log_details(hints: &ContentHints) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert(
        "explicit".to_string(),
        hints
            .is_explicit
            .map(|b| b.to_string())
            .unwrap_or_else(|| "unknown".to_string()),
    );
    map.insert(
        "kids".to_string(),
        hints
            .is_kids_content
            .map(|b| b.to_string())
            .unwrap_or_else(|| "unknown".to_string()),
    );
    map.insert(
        "ageRestricted".to_string(),
        hints
            .is_age_restricted
            .map(|b| b.to_string())
            .unwrap_or_else(|| "unknown".to_string()),
    );
    map.insert(
        "live".to_string(),
        hints
            .is_live
            .map(|b| b.to_string())
            .unwrap_or_else(|| "unknown".to_string()),
    );
    map.insert(
        "uploaded".to_string(),
        hints
            .is_uploaded
            .map(|b| b.to_string())
            .unwrap_or_else(|| "unknown".to_string()),
    );
    map.insert(
        "local".to_string(),
        hints
            .is_local
            .map(|b| b.to_string())
            .unwrap_or_else(|| "unknown".to_string()),
    );
    map.insert("wantVideo".to_string(), hints.want_video.to_string());
    map.insert("sabrFirst".to_string(), hints.sabr_first.to_string());
    map.insert(
        "maxVideoHeight".to_string(),
        hints
            .max_video_height
            .map(|h| h.to_string())
            .unwrap_or_else(|| "auto".to_string()),
    );
    if let Some(override_id) = hints
        .playback_client_override_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("clientOverride".to_string(), override_id.to_string());
    }
    map.insert(
        "endpointParams".to_string(),
        presence_label_str(hints.endpoint_params.as_deref()),
    );
    map
}

pub fn playback_failure_log_details(failure: &PlaybackFailure) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("failureStage".to_string(), failure.stage.clone());
    map.insert(
        "failureCategory".to_string(),
        failure.category.as_str().to_string(),
    );
    if let Some(source) = failure
        .source_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("failureSource".to_string(), source.to_string());
    }
    if let Some(code) = failure.code.as_deref().filter(|s| !s.trim().is_empty()) {
        map.insert("failureCode".to_string(), code.to_string());
    }
    if let Some(http) = failure.http_status_code {
        map.insert("httpStatus".to_string(), http.to_string());
    }
    map.insert(
        "playbackPositionMs".to_string(),
        failure.playback_position_ms.to_string(),
    );
    map.insert("resumePlayback".to_string(), failure.resume_playback.to_string());
    map.insert(
        "mediaSourceFailure".to_string(),
        failure.is_media_source_failure.to_string(),
    );
    map.insert(
        "excludePlaybackProfile".to_string(),
        failure.should_exclude_playback_profile.to_string(),
    );
    map
}

pub fn stream_diagnostics_log_details(diag: &StreamDiagnostics) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert(
        "authenticatedWatchPage".to_string(),
        diag.used_authenticated_watch_page.to_string(),
    );
    if diag.attempts.is_empty() {
        map.insert("streamAttempts".to_string(), "none".to_string());
        map.insert("userAgentsTried".to_string(), "none".to_string());
        return map;
    }

    let attempts_summary = diag
        .attempts
        .iter()
        .map(|a| {
            format!(
                "{}[{}]={}",
                a.client_name,
                a.profile_id.as_deref().unwrap_or("unknown"),
                a.outcome
            )
        })
        .collect::<Vec<_>>()
        .join(" -> ");
    map.insert("streamAttempts".to_string(), attempts_summary);

    let mut seen_uas = HashSet::new();
    let uas = diag
        .attempts
        .iter()
        .filter(|a| seen_uas.insert((a.client_name.as_str(), a.user_agent.as_str())))
        .map(|a| format!("{}: {}", a.client_name, a.user_agent))
        .collect::<Vec<_>>()
        .join(" | ");
    map.insert("userAgentsTried".to_string(), uas);

    for (idx, attempt) in diag.attempts.iter().enumerate() {
        let prefix = format!("attempt.{}", idx + 1);
        map.insert(format!("{prefix}.client"), attempt.client_name.clone());
        map.insert(
            format!("{prefix}.profile"),
            attempt
                .profile_id
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        );
        map.insert(
            format!("{prefix}.outcome"),
            PlaybackErrorMessages::attempt_outcome(&attempt.outcome),
        );
        map.insert(format!("{prefix}.userAgent"), attempt.user_agent.clone());
    }
    map
}

pub fn sabr_bootstrap_log_details(sabr: &SabrBootstrap) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("sabrItag".to_string(), sabr.audio_format.itag.to_string());
    map.insert(
        "sabrLastModified".to_string(),
        sabr.audio_format.last_modified.to_string(),
    );
    if let Some(xtags) = &sabr.audio_format.xtags {
        map.insert("sabrXtags".to_string(), xtags.clone());
    }
    map.insert("sabrDurationMs".to_string(), sabr.duration_ms.to_string());
    if let Some(clen) = sabr.content_length_bytes {
        map.insert("sabrContentLength".to_string(), clen.to_string());
    }
    map.insert("sabrMime".to_string(), sabr.mime_type.clone());
    map.insert("sabrClientId".to_string(), sabr.client_name.to_string());
    map.insert(
        "sabrClientVersion".to_string(),
        sabr.client_version.clone(),
    );
    map.insert("sabrDrc".to_string(), sabr.is_drc.to_string());
    map.insert(
        "sabrPoToken".to_string(),
        presence_label_bytes(sabr.po_token.as_deref()),
    );
    map.insert(
        "sabrUstreamerConfig".to_string(),
        format!("{}bytes", sabr.video_playback_ustreamer_config.len()),
    );
    map.insert(
        "sabrDiscardVideoItag".to_string(),
        sabr.discard_video_format.itag.to_string(),
    );
    map.insert(
        "sabrDiscardVideoHeight".to_string(),
        sabr.discard_video_height.to_string(),
    );
    if let Some(track_id) = sabr
        .audio_track_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("sabrAudioTrackId".to_string(), track_id.to_string());
    }
    if let Some(ua) = sabr
        .request_user_agent
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("sabrUserAgent".to_string(), ua.to_string());
    }
    if let Some(origin) = sabr
        .request_origin
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        map.insert("sabrOrigin".to_string(), origin.to_string());
    }
    map.insert(
        "sabrUrl".to_string(),
        PlaybackUrlRedaction::redact(&sabr.server_abr_streaming_url),
    );
    map
}

pub fn token_capabilities_log_details(caps: &TokenProviderCapabilities) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let providers = if caps.providers.is_empty() {
        "none".to_string()
    } else {
        caps.providers
            .iter()
            .map(|p| p.as_str())
            .collect::<Vec<_>>()
            .join(",")
    };
    map.insert("poTokenProviders".to_string(), providers);
    map.insert(
        "poTokenUsesWebView".to_string(),
        caps.uses_web_view.to_string(),
    );
    map
}

pub fn stream_resolve_error_diagnostics(error: &StreamResolveError) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert(
        "resolveReason".to_string(),
        error.reason.as_str().to_string(),
    );
    if let Some(status) = error.http_status {
        map.insert("httpStatus".to_string(), status.to_string());
    }
    if let Some(diag) = &error.diagnostics {
        map.extend(stream_diagnostics_log_details(diag));
    }
    map
}

pub fn playback_resource_log_details(resource: &PlaybackResource) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert(
        "transport".to_string(),
        if resource.is_sabr() { "SABR" } else { "Direct" }.to_string(),
    );
    map.insert("client".to_string(), resource.client_name.clone());
    map.insert("profile".to_string(), resource.profile_id.clone());
    if let Some(itag) = resource.itag {
        map.insert("itag".to_string(), itag.to_string());
    }
    if let Some(mime) = &resource.mime_type {
        map.insert("mime".to_string(), mime.clone());
    }
    if let Some(codecs) = &resource.codecs {
        map.insert("codecs".to_string(), codecs.clone());
    }
    if let Some(bitrate) = resource.bitrate {
        map.insert("bitrate".to_string(), bitrate.to_string());
    }
    if let Some(sr) = resource.sample_rate {
        map.insert("sampleRate".to_string(), sr.to_string());
    }
    if let Some(loudness) = resource.loudness_db {
        map.insert("loudnessDb".to_string(), loudness.to_string());
    }
    if let Some(clen) = resource.content_length_bytes {
        map.insert("contentLength".to_string(), clen.to_string());
    }
    map.insert(
        "requireBoundedRange".to_string(),
        resource.require_bounded_range.to_string(),
    );
    map.insert(
        "useRangeChunks".to_string(),
        resource.use_range_chunks.to_string(),
    );
    map.insert(
        "rangeChunkSizeBytes".to_string(),
        resource.range_chunk_size_bytes.to_string(),
    );
    map.insert("url".to_string(), PlaybackUrlRedaction::redact(&resource.url));
    if let Some(host) = PlaybackUrlRedaction::host(&resource.url) {
        map.insert("urlHost".to_string(), host.to_string());
    }
    if !resource.headers.is_empty() {
        map.insert(
            "headerKeys".to_string(),
            resource.headers.keys().cloned().collect::<Vec<_>>().join(","),
        );
    }
    if let Some(ua) = resource.headers.get("User-Agent") {
        map.insert("userAgent".to_string(), ua.clone());
    }
    if let Some(range) = resource.headers.get("Range") {
        map.insert("range".to_string(), range.clone());
    }
    if let Some(origin) = resource.headers.get("Origin") {
        map.insert("originPresent".to_string(), "true".to_string());
        if let Some(host) = PlaybackUrlRedaction::host(origin) {
            map.insert("originHost".to_string(), host.to_string());
        }
    }
    if let Some(referer) = resource.headers.get("Referer") {
        map.insert("refererPresent".to_string(), "true".to_string());
        if let Some(host) = PlaybackUrlRedaction::host(referer) {
            map.insert("refererHost".to_string(), host.to_string());
        }
    }
    if let Some(sabr) = &resource.sabr_bootstrap {
        map.extend(sabr_bootstrap_log_details(sabr));
    }
    if let Some(exp) = resource.expires_at_ms {
        map.insert("expiresAtMs".to_string(), exp.to_string());
    }
    if let Some(diag) = &resource.stream_diagnostics {
        map.extend(stream_diagnostics_log_details(diag));
    }
    map
}
