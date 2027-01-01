use crate::youtube::playback::sabr_playback_streams::SabrFailureKind;
use crate::youtube::playback::stream_resolve_exception::{
    StreamResolveError, StreamResolveReason,
};
use std::collections::BTreeMap;

pub struct PlaybackErrorMessages;

impl PlaybackErrorMessages {
    pub fn describe(error: &StreamResolveError) -> String {
        let mut parts: Vec<String> = Vec::new();
        let base = if error.refused_network {
            "YouTube is temporarily refusing requests from this network.".to_string()
        } else if error.reason == StreamResolveReason::Network && error.http_status.is_some() {
            "YouTube answered the request for stream data with an error.".to_string()
        } else {
            Self::stream_resolve_reason(error.reason).to_string()
        };
        parts.push(base);

        if let Some(diag) = &error.diagnostics {
            if !diag.attempts.is_empty() {
                let mut counts: BTreeMap<String, usize> = BTreeMap::new();
                for attempt in &diag.attempts {
                    let key = format!(
                        "{}/{}: {}",
                        attempt.client_name,
                        attempt.profile_id.as_deref().unwrap_or("no-profile"),
                        Self::attempt_outcome(&attempt.outcome)
                    );
                    *counts.entry(key).or_default() += 1;
                }
                let summary = counts
                    .into_iter()
                    .map(|(text, count)| {
                        if count == 1 {
                            text
                        } else {
                            format!("{text} (recorded {count} times)")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                parts.push(format!("Client attempts: {summary}"));
            }
        }

        if let Some(status) = error.http_status {
            parts.push(Self::http_status(status));
        }

        parts.join(" ")
    }

    pub fn http_status(code: u16) -> String {
        match code {
            403 => "HTTP 403 Forbidden: YouTube's CDN refused the media request. The URL likely expired, the poToken is missing/invalid, or this client is blocked for the video.".to_string(),
            404 => "HTTP 404 Not Found: the media URL no longer exists.".to_string(),
            410 => "HTTP 410 Gone: the media URL expired and must be resolved again.".to_string(),
            416 => "HTTP 416 Range Not Satisfiable: the player requested a byte range the CDN does not have. This often means the range strategy does not match the stream.".to_string(),
            429 => "HTTP 429 Too Many Requests: YouTube is rate-limiting media downloads.".to_string(),
            500..=599 => format!("HTTP {code}: YouTube's media server failed while serving audio."),
            _ => format!("HTTP {code}: unexpected media-server status."),
        }
    }

    pub fn playability_status(status: Option<&str>) -> String {
        let normalized = status.unwrap_or("").trim().to_ascii_uppercase();
        match normalized.as_str() {
            "OK" => "YouTube marked the player response as playable.".to_string(),
            "UNPLAYABLE" => "YouTube marked this video unplayable for the attempted client.".to_string(),
            "LOGIN_REQUIRED" => "This client needs a signed-in YouTube session.".to_string(),
            "AGE_CHECK_REQUIRED" | "AGE_VERIFICATION_REQUIRED" | "CONTENT_CHECK_REQUIRED" => {
                "YouTube requires age verification before this client can play the video.".to_string()
            }
            "LIVE_STREAM_OFFLINE" => "The live stream is currently offline.".to_string(),
            "ERROR" => "YouTube returned a generic player error for this client.".to_string(),
            "VIDEO_UNAVAILABLE" => "YouTube says this video is unavailable.".to_string(),
            "" => "YouTube did not return a playability status.".to_string(),
            other => format!("YouTube playability status {other}."),
        }
    }

    pub fn sabr_failure_kind(kind: Option<SabrFailureKind>) -> &'static str {
        match kind {
            Some(SabrFailureKind::AttestationRequired) => {
                "SABR attestation required: YouTube refused to send audio until a valid Proof-of-Origin token is attached."
            }
            Some(SabrFailureKind::ReloadPlayer) => {
                "SABR asked the player response to be reloaded before streaming can continue."
            }
            Some(SabrFailureKind::Protocol) => {
                "SABR protocol failure: the UMP stream did not make audio progress or returned an unrecoverable protocol error."
            }
            None => "SABR failure with no classified kind.",
        }
    }

    pub fn attempt_outcome(outcome: &str) -> String {
        if outcome == "playable_response" {
            "returned a playable player response".to_string()
        } else if outcome == "no_playable_response" {
            "returned no playable player response".to_string()
        } else if let Some(rest) = outcome.strip_prefix("playability:") {
            Self::playability_status(Some(rest))
        } else if let Some(rest) = outcome.strip_prefix("request:") {
            format!("InnerTube player request failed ({rest}).")
        } else if let Some(rest) = outcome.strip_prefix("selection:") {
            format!(
                "skipped during client selection: {}",
                rest.replace('+', ", ")
            )
        } else {
            outcome.to_string()
        }
    }

    pub fn stream_resolve_reason(reason: StreamResolveReason) -> &'static str {
        match reason {
            StreamResolveReason::NoPlayableStream => {
                "No playable audio stream was found after trying the available InnerTube clients."
            }
            StreamResolveReason::ExplicitUnsupported => {
                "This explicit track is not playable with the current YouTube session or client set."
            }
            StreamResolveReason::Unavailable => "YouTube reports this track as unavailable.",
            StreamResolveReason::AgeRestricted => {
                "YouTube reports this track as age-restricted."
            }
            StreamResolveReason::NoMusicVideo => {
                "No music video counterpart was found for this track."
            }
            StreamResolveReason::Network => "Could not reach YouTube to fetch stream data.",
            StreamResolveReason::Unknown => "Stream resolution failed for an unknown reason.",
        }
    }
}

pub struct PlaybackUrlRedaction;

impl PlaybackUrlRedaction {
    pub fn host(url: &str) -> Option<&str> {
        let scheme_end = url.find("://")?;
        let rest = &url[scheme_end + 3..];
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let host = &rest[..end];
        (!host.is_empty()).then_some(host)
    }

    pub fn redact(url: &str) -> String {
        format!("<redacted-url:{}chars>", url.len())
    }
}
