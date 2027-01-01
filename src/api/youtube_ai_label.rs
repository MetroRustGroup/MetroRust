use crate::api::youtube_json_decoder::decode_youtube_json;
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::shared_http;
use crate::network::offline_mode_guard::ensure_allowed_by_offline_mode;
use serde_json::{Map, Value, json};
use std::time::Duration;

const LABEL_FIELDS: &str = "currentVideoEndpoint/watchEndpoint/videoId,playerOverlays/playerOverlayRenderer/subtitleBadges/musicInlineBadgeRenderer/onTap/elementsCommand/showActionSheetCommand/listOption/type/componentType/model/musicInfoPanelDetailsModel/infoPanelDetailsViewModel/bodyText/commandRuns/onTap/innertubeCommand/urlEndpoint/url";

pub async fn fetch_youtube_ai_label(video_id: &str, hl: &str, gl: &str) -> Option<bool> {
    if ensure_allowed_by_offline_mode("music.youtube.com").is_err() {
        return None;
    }
    let mut client = serde_json::Map::new();
    client.insert("clientName".to_string(), json!("ANDROID_MUSIC"));
    client.insert("clientVersion".to_string(), json!("9.49.51"));
    if !hl.is_empty() {
        client.insert("hl".to_string(), json!(hl));
    }
    if !gl.is_empty() {
        client.insert("gl".to_string(), json!(gl));
    }
    let body = json!({
        "videoId": video_id,
        "context": { "client": Value::Object(client) }
    });
    let url = format!(
        "https://music.youtube.com/youtubei/v1/next?fields={LABEL_FIELDS}&prettyPrint=false"
    );
    let body_json = serde_json::to_string(&body).ok()?;
    let resp = tokio::time::timeout(
        Duration::from_secs(5),
        shared_http()
            .post(&url)
            .header("content-type", "application/json")
            .body(body_json)
            .send(),
    )
    .await
    .ok()?
    .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = body_as_text_limited(resp, 16 * 1024).await.ok()??;
    let map = decode_youtube_json(&text).ok()?;
    ai_music_label(&map, video_id)
}

pub fn ai_music_label(response: &Map<String, Value>, video_id: &str) -> Option<bool> {
    let current_id = response
        .get("currentVideoEndpoint")
        .and_then(|e| e.pointer("/watchEndpoint/videoId"))
        .and_then(Value::as_str);
    if current_id != Some(video_id) {
        return None;
    }
    let overlay = response
        .get("playerOverlays")
        .and_then(|o| o.get("playerOverlayRenderer"))
        .and_then(Value::as_object)?;
    let Some(badges) = overlay.get("subtitleBadges").and_then(Value::as_array) else {
        return Some(false);
    };
    let found = badges.iter().any(|badge| {
        contains_ai_disclosure_url(badge)
    });
    Some(found)
}

fn contains_ai_disclosure_url(val: &Value) -> bool {
    match val {
        Value::Object(map) => {
            if let Some(url) = map
                .get("urlEndpoint")
                .and_then(|u| u.get("url"))
                .and_then(Value::as_str)
            {
                let trimmed = url.split('?').next().unwrap_or(url);
                let stripped = trimmed.strip_prefix("https:").unwrap_or(trimmed);
                if stripped == "//support.google.com/youtube/answer/15447836" {
                    return true;
                }
            }
            map.values().any(contains_ai_disclosure_url)
        }
        Value::Array(arr) => arr.iter().any(contains_ai_disclosure_url),
        _ => false,
    }
}
