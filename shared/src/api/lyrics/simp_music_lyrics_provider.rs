use crate::api::lyrics::ku_gou_lyrics_provider::lrc_to_mlx;
use crate::api::lyrics::lyrics_response::{DEFAULT_LYRICS_MAX_BYTES, read_lyrics_text};
use crate::api::lyrics::lyrics_utils::{encode_uri_component, lyrics_timing_kind};
use crate::model::lyrics::{LyricsProviderKind, LyricsResult, LyricsTimingKind};
use crate::network::http_client_provider::HttpClientProvider;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimpMusicResponse {
    #[serde(rename = "type")]
    resp_type: Option<String>,
    data: Option<Vec<SimpMusicTrack>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimpMusicTrack {
    duration: Option<i64>,
    synced_lyrics: Option<String>,
    rich_sync_lyrics: Option<String>,
}

fn strip_noob_credit(raw: &str) -> String {
    raw.lines()
        .filter(|line| {
            let trimmed = line.trim();
            !(trimmed.starts_with('[') && trimmed.contains("Synced by Noob.exe"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn get_lyrics(
    http: &HttpClientProvider,
    video_id: &str,
    duration_ms: Option<i64>,
) -> Result<Option<LyricsResult>, String> {
    if video_id.trim().is_empty() {
        return Ok(None);
    }

    let url = format!(
        "https://api-lyrics.simpmusic.org/v1/{}",
        encode_uri_component(video_id)
    );
    let client = http.client();
    let Some(body) = read_lyrics_text(http, &url, DEFAULT_LYRICS_MAX_BYTES, false, || {
        client
            .get(&url)
            .header("User-Agent", "SimpMusicLyrics/1.0")
            .header("Accept", "application/json")
    })
    .await
    .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };

    if body.trim().is_empty() {
        return Ok(None);
    }

    let parsed: SimpMusicResponse =
        serde_json::from_str(&body).map_err(|e| format!("Invalid SimpMusic JSON: {e}"))?;
    if parsed.resp_type.as_deref() != Some("success") {
        return Ok(None);
    }
    let Some(tracks) = parsed.data else {
        return Ok(None);
    };
    if tracks.is_empty() {
        return Ok(None);
    }

    let target_sec = duration_ms.map(|ms| ms / 1000);
    let selected = if let Some(sec) = target_sec {
        let within: Vec<&SimpMusicTrack> = tracks
            .iter()
            .filter(|t| t.duration.is_some_and(|d| (d - sec).abs() <= 10))
            .collect();
        let pool = if within.is_empty() {
            tracks.iter().collect::<Vec<_>>()
        } else {
            within
        };
        pool.into_iter()
            .min_by_key(|t| t.duration.map(|d| (d - sec).abs()).unwrap_or(i64::MAX))
    } else {
        tracks.first()
    };

    let Some(track) = selected else {
        return Ok(None);
    };
    let raw = track
        .rich_sync_lyrics
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            track
                .synced_lyrics
                .as_deref()
                .filter(|s| !s.trim().is_empty())
        });
    let Some(raw) = raw else {
        return Ok(None);
    };

    let cleaned = strip_noob_credit(raw);
    let Some(mut doc) = lrc_to_mlx(&cleaned, None, None) else {
        return Ok(None);
    };
    doc.source = Some("SimpMusic".to_string());
    let timing_kind = lyrics_timing_kind(&doc.lines);
    Ok(Some(LyricsResult {
        provider: LyricsProviderKind::SimpMusic,
        provider_name: "SimpMusic".to_string(),
        raw_lyrics: cleaned,
        is_synced: timing_kind != LyricsTimingKind::Unsynced,
        timing_kind,
        document: Some(doc),
        songwriters: Vec::new(),
        curator: None,
    }))
}
