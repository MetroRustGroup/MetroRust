use crate::api::lyrics::lyrics_error::LyricsError;
use crate::api::lyrics::lyrics_utils::lyrics_timing_kind;
use crate::api::lyrics::mlx_parser;
use crate::model::lyrics::{
    LyricsProviderKind, LyricsResult, LyricsTimingKind, MlxDocument, MlxLine,
};
use crate::network::bounded_response::{DEFAULT_MAX_RESPONSE_BYTES, body_as_bytes_limited};
use crate::network::http_client_provider::HttpClientProvider;
use innertube_rs::Innertube;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::Duration;

const YOUTUBE_MUSIC_API: &str = "https://music.youtube.com/youtubei/v1";

fn web_remix_context() -> Value {
    json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20250101.01.00",
            "hl": "en",
            "gl": "US"
        }
    })
}

fn android_music_lyrics_context() -> Value {
    json!({
        "client": {
            "clientName": "ANDROID_MUSIC",
            "clientVersion": "8.25.52",
            "androidSdkVersion": 34,
            "osName": "Android",
            "osVersion": "14",
            "hl": "en",
            "gl": "US"
        }
    })
}

async fn post_youtubei(
    http: &HttpClientProvider,
    endpoint: &str,
    body: Value,
) -> Result<Value, LyricsError> {
    http.offline_guard()
        .ensure_allowed("music.youtube.com")
        .map_err(|_| LyricsError::Offline)?;
    let url = format!("{YOUTUBE_MUSIC_API}/{endpoint}?prettyPrint=false");
    let resp = http
        .client()
        .post(&url)
        .header("User-Agent", "Mozilla/5.0 (Linux; Android 14) AppleWebKit/537.36")
        .header("Origin", "https://music.youtube.com")
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| LyricsError::Provider {
            provider: "YouTube Music",
            detail: format!("{endpoint} failed: {e}"),
        })?;

    if !resp.status().is_success() {
        return Err(LyricsError::Provider {
            provider: "YouTube Music",
            detail: format!("{endpoint} HTTP {}", resp.status()),
        });
    }
    let bytes = body_as_bytes_limited(resp, DEFAULT_MAX_RESPONSE_BYTES)
        .await?
        .ok_or_else(|| LyricsError::Provider {
            provider: "YouTube Music",
            detail: "response exceeded limit".to_string(),
        })?;
    Ok(serde_json::from_slice::<Value>(&bytes)?)
}

fn find_lyrics_browse_id(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(id) = map.get("browseId").and_then(Value::as_str) {
                if id.starts_with("MPLYt") {
                    return Some(id.to_string());
                }
            }
            for child in map.values() {
                if let Some(found) = find_lyrics_browse_id(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(found) = find_lyrics_browse_id(item) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_runs_text(val: &Value) -> Option<String> {
    if let Some(s) = val.get("simpleText").and_then(Value::as_str) {
        return Some(s.to_string());
    }
    if let Some(runs) = val.get("runs").and_then(Value::as_array) {
        let mut out = String::new();
        for run in runs {
            if let Some(t) = run.get("text").and_then(Value::as_str) {
                out.push_str(t);
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    None
}

fn collect_timed_lyrics(val: &Value, out: &mut Vec<MlxLine>) {
    match val {
        Value::Object(map) => {
            if let Some(arr) = map.get("timedLyricsData").and_then(Value::as_array) {
                for entry in arr {
                    collect_timed_cue(entry, out);
                }
                return;
            }
            if map.contains_key("lyricLine") && map.contains_key("cueRange") {
                collect_timed_cue(val, out);
                return;
            }
            for v in map.values() {
                collect_timed_lyrics(v, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_timed_lyrics(item, out);
            }
        }
        _ => {}
    }
}

fn collect_timed_cue(obj: &Value, out: &mut Vec<MlxLine>) {
    let Some(text) = obj.get("lyricLine").and_then(Value::as_str) else {
        return;
    };
    let Some(cue) = obj.get("cueRange") else {
        return;
    };
    let start_ms = cue
        .get("startTimeMilliseconds")
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
        })
        .unwrap_or(0);
    let end_ms = cue.get("endTimeMilliseconds").and_then(|v| {
        v.as_u64()
            .or_else(|| v.as_str().and_then(|s| s.parse::<u64>().ok()))
    });

    out.push(MlxLine {
        time: start_ms,
        end_time: end_ms.filter(|&e| e > start_ms),
        text: text.trim().to_string(),
        ..Default::default()
    });
}

fn extract_description_shelf_text(val: &Value) -> Option<String> {
    match val {
        Value::Object(map) => {
            if let Some(shelf) = map.get("musicDescriptionShelfRenderer") {
                if let Some(desc) = shelf.get("description").and_then(extract_runs_text) {
                    if !desc.trim().is_empty() {
                        return Some(desc);
                    }
                }
            }
            for v in map.values() {
                if let Some(found) = extract_description_shelf_text(v) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr {
                if let Some(found) = extract_description_shelf_text(item) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn is_songwriters_title(title: &str) -> bool {
    let lower = title.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    const BLOCKED: &[&str] = &[
        "performer",
        "performed by",
        "producer",
        "produced by",
        "source",
        "label",
        "copyright",
        "released",
    ];
    if BLOCKED.iter().any(|b| lower.contains(b)) {
        return false;
    }
    const ACCEPTED: &[&str] = &[
        "written by",
        "songwriter",
        "writer",
        "composer",
        "lyricist",
        "author",
        "penulis",
        "komposer",
        "texter",
        "komponist",
        "parolier",
        "compositeur",
        "auteur",
        "compositor",
        "autor",
        "autore",
        "compositore",
        "schrijver",
        "tekstschrijver",
        "tekst",
        "muzyka",
        "söz",
        "beste",
        "автор",
        "композитор",
        "كلمات",
        "ألحان",
        "作詞",
        "作曲",
        "작사",
        "작곡",
    ];
    ACCEPTED.iter().any(|a| lower.contains(a))
}

fn collect_dialog_sections(val: &Value, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    match val {
        Value::Object(map) => {
            if let (Some(title_val), Some(sub_val)) = (map.get("title"), map.get("subtitle")) {
                if let (Some(title), Some(sub)) =
                    (extract_runs_text(title_val), extract_runs_text(sub_val))
                {
                    if is_songwriters_title(&title) {
                        for part in sub.split(['\n', ',']) {
                            let clean = part.trim();
                            if !clean.is_empty() && seen.insert(clean.to_string()) {
                                out.push(clean.to_string());
                            }
                        }
                    }
                }
            }
            for v in map.values() {
                collect_dialog_sections(v, out, seen);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_dialog_sections(item, out, seen);
            }
        }
        _ => {}
    }
}

pub fn extract_songwriters(val: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    collect_dialog_sections(val, &mut out, &mut seen);
    out
}

pub async fn get_songwriters(http: &HttpClientProvider, video_id: &str) -> Vec<String> {
    if video_id.trim().is_empty() {
        return Vec::new();
    }
    let body = json!({
        "context": web_remix_context(),
        "browseId": format!("MPTC{video_id}")
    });
    match post_youtubei(http, "browse", body).await {
        Ok(val) => extract_songwriters(&val),
        Err(_) => Vec::new(),
    }
}

pub async fn get_lyrics(
    http: &HttpClientProvider,
    yt: Option<&Innertube>,
    video_id: &str,
) -> Result<Option<LyricsResult>, LyricsError> {
    if video_id.trim().is_empty() {
        return Ok(None);
    }

    // 1. Discover MPLYt* browse ID via watchNext
    let next_body = json!({
        "context": web_remix_context(),
        "videoId": video_id,
        "isAudioOnly": true
    });
    let browse_id = match post_youtubei(http, "next", next_body).await {
        Ok(next_val) => find_lyrics_browse_id(&next_val),
        Err(_) => None,
    };

    if let Some(ref lyrics_id) = browse_id {
        let android_fut = post_youtubei(
            http,
            "browse",
            json!({
                "context": android_music_lyrics_context(),
                "browseId": lyrics_id
            }),
        );
        let writers_fut = get_songwriters(http, video_id);
        let (android_res, songwriters) = tokio::join!(android_fut, writers_fut);

        if let Ok(ref android_val) = android_res {
            let mut timed = Vec::new();
            collect_timed_lyrics(android_val, &mut timed);
            if timed.iter().any(|l| l.time > 0 || l.end_time.is_some_and(|e| e > 0)) {
                let doc = MlxDocument {
                    version: "1.0".to_string(),
                    lines: timed,
                    songwriters: songwriters.clone(),
                    source: Some("YouTube Music".to_string()),
                    ..Default::default()
                };
                let timing_kind = lyrics_timing_kind(&doc.lines);
                let raw = mlx_parser::serialize(&doc);
                return Ok(Some(LyricsResult {
                    provider: LyricsProviderKind::YouTube,
                    provider_name: "YouTube Music".to_string(),
                    raw_lyrics: raw,
                    document: Some(doc),
                    is_synced: timing_kind != LyricsTimingKind::Unsynced,
                    timing_kind,
                    songwriters,
                    curator: None,
                }));
            }

            if let Some(plain) = extract_description_shelf_text(android_val) {
                return Ok(Some(build_plain_youtube_result(plain, songwriters)));
            }
        }

        // Fallback to default WEB_REMIX browse
        if let Ok(web_val) = post_youtubei(
            http,
            "browse",
            json!({
                "context": web_remix_context(),
                "browseId": lyrics_id
            }),
        )
        .await
        {
            if let Some(plain) = extract_description_shelf_text(&web_val) {
                return Ok(Some(build_plain_youtube_result(plain, songwriters)));
            }
        }

        if let Err(err) = android_res {
            // Fall through to innertube-rs fallback below if available
            if yt.is_none() {
                return Err(err);
            }
        }
    }

    // 2. Fallback to innertube-rs yt.music().get_lyrics()
    if let Some(client) = yt {
        match client.music().get_lyrics(video_id).await {
            Ok(yt_lyrics) if !yt_lyrics.lyrics_text.trim().is_empty() => {
                let songwriters = get_songwriters(http, video_id).await;
                return Ok(Some(build_plain_youtube_result(
                    yt_lyrics.lyrics_text,
                    songwriters,
                )));
            }
            Ok(_) => return Ok(None),
            Err(e) => {
                return Err(LyricsError::Provider {
                    provider: "YouTube Music",
                    detail: e.to_string(),
                });
            }
        }
    }

    Ok(None)
}

fn build_plain_youtube_result(plain: String, songwriters: Vec<String>) -> LyricsResult {
    let lines: Vec<MlxLine> = plain
        .lines()
        .map(|l| MlxLine {
            time: 0,
            text: l.trim_end_matches('\r').to_string(),
            ..Default::default()
        })
        .collect();
    let doc = MlxDocument {
        version: "1.0".to_string(),
        lines,
        songwriters: songwriters.clone(),
        source: Some("YouTube Music".to_string()),
        ..Default::default()
    };
    LyricsResult {
        provider: LyricsProviderKind::YouTube,
        provider_name: "YouTube Music".to_string(),
        raw_lyrics: plain,
        document: Some(doc),
        is_synced: false,
        timing_kind: LyricsTimingKind::Unsynced,
        songwriters,
        curator: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songwriter_filter_accepts_and_blocks() {
        assert!(is_songwriters_title("Written by"));
        assert!(is_songwriters_title("作詞・作曲"));
        assert!(!is_songwriters_title("Produced by"));
        assert!(!is_songwriters_title("Performer"));
    }
}
