use crate::youtube::playback::playback_event::{PlaybackEvent, PlaybackEventKind};
use std::collections::BTreeMap;

const MAX_TIMELINE_LINES: usize = 60;
const MAX_TAG_LENGTH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackResolveSummary {
    pub tags: BTreeMap<String, String>,
    pub extras: BTreeMap<String, String>,
}

pub fn playback_resolve_summary(
    events: &[PlaybackEvent],
    video_id: Option<&str>,
    now_ms: u64,
    window_ms: u64,
) -> Option<PlaybackResolveSummary> {
    let min_ts = now_ms.saturating_sub(window_ms);
    let relevant: Vec<&PlaybackEvent> = events
        .iter()
        .filter(|event| {
            event.timestamp_ms >= min_ts
                && matches!(
                    event.kind,
                    PlaybackEventKind::Client
                        | PlaybackEventKind::Token
                        | PlaybackEventKind::Resolve
                )
                && (video_id.is_none()
                    || event.video_id.is_none()
                    || event.video_id.as_deref() == video_id)
        })
        .collect();

    if relevant.is_empty() {
        return None;
    }

    let mut clients = Vec::new();
    for event in &relevant {
        if let Some(c) = event
            .details
            .get("client")
            .map(String::as_str)
            .or(event.client_name.as_deref())
        {
            if !clients.iter().any(|existing| existing == c) {
                clients.push(c.to_string());
            }
        }
    }

    let failures: Vec<String> = relevant
        .iter()
        .filter_map(|event| {
            let client = event
                .details
                .get("client")
                .map(String::as_str)
                .or(event.client_name.as_deref())?;
            if event.message.ends_with("player request failed") {
                let exc = event
                    .details
                    .get("exceptionType")
                    .map(String::as_str)
                    .unwrap_or("request");
                Some(format!("{client}:{exc}"))
            } else if event.details.get("tokenUnavailable").map(String::as_str) == Some("true") {
                Some(format!("{client}:token_unavailable"))
            } else if event.details.get("requestFailure").map(String::as_str) == Some("true") {
                Some(format!("{client}:request_failure"))
            } else {
                None
            }
        })
        .collect();

    let token_events: Vec<&&PlaybackEvent> = relevant
        .iter()
        .filter(|e| e.message.ends_with("token fetch completed"))
        .collect();
    let slowest_token_ms = token_events
        .iter()
        .filter_map(|e| e.details.get("elapsedMs").and_then(|v| v.parse::<u64>().ok()))
        .max();

    let first = relevant.first().map(|e| e.timestamp_ms).unwrap_or(now_ms);
    let last = relevant.last().map(|e| e.timestamp_ms).unwrap_or(now_ms);
    let start_idx = relevant.len().saturating_sub(MAX_TIMELINE_LINES);
    let timeline = relevant[start_idx..]
        .iter()
        .map(|event| {
            let offset = (event.timestamp_ms.saturating_sub(first) / 100) as f64 / 10.0;
            let details = event
                .details
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ");
            format!(
                "+{offset:.1}s {} {} {}",
                event.kind.as_str(),
                event.message,
                details
            )
            .trim()
            .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");

    let mut tags = BTreeMap::new();
    if !clients.is_empty() {
        let joined: String = clients.join(">").chars().take(MAX_TAG_LENGTH).collect();
        tags.insert("playback.clients_tried".to_string(), joined);
    }
    if let Some(last_fail) = failures.last() {
        let truncated: String = last_fail.chars().take(MAX_TAG_LENGTH).collect();
        tags.insert("playback.last_client_failure".to_string(), truncated);
    }
    let token_failures = token_events
        .iter()
        .filter(|e| e.details.get("tokenPresent").map(String::as_str) == Some("false"))
        .count();
    tags.insert(
        "playback.token_failures".to_string(),
        token_failures.to_string(),
    );
    if let Some(slowest) = slowest_token_ms {
        tags.insert("playback.slowest_token".to_string(), duration_bucket(slowest).to_string());
    }
    tags.insert(
        "playback.resolve_span".to_string(),
        duration_bucket(last.saturating_sub(first)).to_string(),
    );

    let mut extras = BTreeMap::new();
    if !failures.is_empty() {
        extras.insert(
            "playback.client_failures".to_string(),
            failures.join(" -> "),
        );
    }
    if let Some(slowest) = slowest_token_ms {
        extras.insert("playback.slowest_token_ms".to_string(), slowest.to_string());
    }
    extras.insert("playback.resolve_timeline".to_string(), timeline);

    Some(PlaybackResolveSummary { tags, extras })
}

fn duration_bucket(ms: u64) -> &'static str {
    if ms < 1_000 {
        "<1s"
    } else if ms < 5_000 {
        "1-5s"
    } else if ms < 15_000 {
        "5-15s"
    } else if ms < 30_000 {
        "15-30s"
    } else {
        ">30s"
    }
}
