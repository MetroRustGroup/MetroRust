use crate::auth::account_selection::AccountProfile;
use crate::auth::youtube_session::{
    YouTubeAuthSession, is_expired_youtube_session_response,
};
use crate::model::models::Track;
use crate::network::http_client_provider::HttpClientProvider;
use serde_json::{Value, json};
use std::time::Duration;

const YTM_ORIGIN: &str = "https://music.youtube.com";
const YTM_API_BASE: &str = "https://music.youtube.com/youtubei/v1";
const YTM_CLIENT_VERSION: &str = "1.20260101.01.00";

fn web_remix_context() -> Value {
    json!({
        "client": {
            "clientName": "WEB_REMIX",
            "clientVersion": YTM_CLIENT_VERSION,
            "hl": "en",
            "gl": "US"
        }
    })
}

async fn post_authenticated(
    http: &HttpClientProvider,
    session: &YouTubeAuthSession,
    endpoint: &str,
    mut body: Value,
) -> Result<Value, String> {
    http.offline_guard()
        .ensure_allowed("music.youtube.com")
        .map_err(|e| e.to_string())?;
    let auth_header = session
        .authorization_header(YTM_ORIGIN)
        .ok_or_else(|| "Missing supported YouTube auth cookie".to_string())?;
    if let Some(obj) = body.as_object_mut() {
        obj.insert("context".to_string(), web_remix_context());
    }

    let url = format!("{YTM_API_BASE}/{endpoint}?prettyPrint=false");
    let mut req = http
        .client()
        .post(&url)
        .header("Cookie", &session.cookie)
        .header("Authorization", auth_header)
        .header("Origin", YTM_ORIGIN)
        .header("X-Origin", YTM_ORIGIN)
        .header("Referer", format!("{YTM_ORIGIN}/"))
        .header("X-Goog-AuthUser", session.auth_user_clean())
        .header("Content-Type", "application/json");
    if let Some(visitor) = session.visitor_data.as_deref().filter(|s| !s.is_empty()) {
        req = req.header("X-Goog-Visitor-Id", visitor);
    }

    let payload = serde_json::to_vec(&body)
        .map_err(|e| format!("Failed to encode YouTube request: {e}"))?;
    let resp = req
        .body(payload)
        .send()
        .await
        .map_err(|e| format!("YouTube auth request failed: {e}"))?;
    let status = resp.status().as_u16();
    if is_expired_youtube_session_response(status, true, false) {
        return Err("YouTube session expired (401). Please sign in again.".to_string());
    }
    if !(200..300).contains(&status) {
        return Err(format!("YouTube API returned HTTP {status} for {endpoint}"));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed reading YouTube response: {e}"))?;
    serde_json::from_slice::<Value>(&bytes)
        .map_err(|e| format!("Invalid YouTube JSON response: {e}"))
}

pub async fn fetch_account_info(
    http: &HttpClientProvider,
    session: &YouTubeAuthSession,
) -> Result<AccountProfile, String> {
    let root = post_authenticated(http, session, "account/account_menu", json!({})).await?;
    parse_account_profile(&root)
        .ok_or_else(|| "Could not parse YouTube account info from response".to_string())
}

pub async fn fetch_liked_songs(
    http: &HttpClientProvider,
    session: &YouTubeAuthSession,
    limit: usize,
) -> Result<Vec<Track>, String> {
    let root = post_authenticated(http, session, "browse", json!({ "browseId": "VLLM" })).await?;
    let mut tracks = Vec::new();
    collect_music_list_items(&root, &mut tracks, limit);
    Ok(tracks)
}

pub async fn fetch_remote_history(
    http: &HttpClientProvider,
    session: &YouTubeAuthSession,
    limit: usize,
) -> Result<Vec<Track>, String> {
    let root =
        post_authenticated(http, session, "browse", json!({ "browseId": "FEmusic_history" }))
            .await?;
    let mut tracks = Vec::new();
    collect_music_list_items(&root, &mut tracks, limit);
    Ok(tracks)
}

/// Fetches personalized YouTube Music Home suggestions (`FEmusic_home`) for the signed-in account.
pub async fn fetch_home_feed(
    http: &HttpClientProvider,
    session: &YouTubeAuthSession,
    limit: usize,
) -> Result<Vec<Track>, String> {
    let root =
        post_authenticated(http, session, "browse", json!({ "browseId": "FEmusic_home" })).await?;
    let mut tracks = Vec::new();
    collect_music_list_items(&root, &mut tracks, limit);
    Ok(tracks)
}

pub async fn set_like_status(
    http: &HttpClientProvider,
    session: &YouTubeAuthSession,
    video_id: &str,
    liked: bool,
) -> Result<(), String> {
    let endpoint = if liked { "like/like" } else { "like/removelike" };
    post_authenticated(
        http,
        session,
        endpoint,
        json!({ "target": { "videoId": video_id } }),
    )
    .await?;
    Ok(())
}

fn first_run_text(node: Option<&Value>) -> Option<String> {
    let node = node?;
    if let Some(s) = node.get("simpleText").and_then(Value::as_str) {
        return Some(s.to_string());
    }
    let runs = node.get("runs")?.as_array()?;
    let text = runs
        .iter()
        .filter_map(|r| r.get("text").and_then(Value::as_str))
        .collect::<String>();
    (!text.is_empty()).then_some(text)
}

fn parse_account_profile(root: &Value) -> Option<AccountProfile> {
    fn find_header(v: &Value) -> Option<&Value> {
        match v {
            Value::Object(map) => {
                if let Some(h) = map.get("activeAccountHeaderRenderer") {
                    return Some(h);
                }
                map.values().find_map(find_header)
            }
            Value::Array(arr) => arr.iter().find_map(find_header),
            _ => None,
        }
    }

    let header = find_header(root)?;
    let name = first_run_text(header.get("accountName")).unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let email = first_run_text(header.get("email")).unwrap_or_default();
    let handle = first_run_text(header.get("channelHandle")).unwrap_or_default();
    let thumbnail_url = header
        .pointer("/accountPhoto/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(str::to_string);

    Some(AccountProfile {
        name,
        email,
        handle,
        thumbnail_url,
    })
}

fn collect_music_list_items(v: &Value, out: &mut Vec<Track>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    match v {
        Value::Object(map) => {
            if let Some(renderer) = map.get("musicResponsiveListItemRenderer") {
                if let Some(track) = parse_list_item_track(renderer)
                    && !out.iter().any(|t| t.video_id == track.video_id)
                {
                    out.push(track);
                }
                return;
            }
            if let Some(renderer) = map.get("musicTwoRowItemRenderer") {
                if let Some(track) = parse_two_row_item_track(renderer)
                    && !out.iter().any(|t| t.video_id == track.video_id)
                {
                    out.push(track);
                }
                return;
            }
            for child in map.values() {
                collect_music_list_items(child, out, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        Value::Array(arr) => {
            for child in arr {
                collect_music_list_items(child, out, limit);
                if out.len() >= limit {
                    return;
                }
            }
        }
        _ => {}
    }
}

fn parse_list_item_track(renderer: &Value) -> Option<Track> {
    let video_id = renderer
        .pointer("/playlistItemData/videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            renderer
                .pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })?;
    if video_id.is_empty() {
        return None;
    }

    let cols = renderer.get("flexColumns").and_then(Value::as_array)?;
    let title = first_run_text(
        cols.first()
            .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text")),
    )?;
    let artist_line = first_run_text(
        cols.get(1)
            .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text")),
    )
    .unwrap_or_default();
    let artist = artist_line
        .split('•')
        .next()
        .unwrap_or("")
        .trim()
        .to_string();

    let duration = renderer
        .get("fixedColumns")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| first_run_text(c.pointer("/musicResponsiveListItemFixedColumnRenderer/text")))
        .and_then(|s| parse_duration_str(&s));

    let thumbnail_url = renderer
        .pointer("/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(upscale_yt_thumbnail);

    Some(Track {
        video_id: video_id.to_string(),
        title,
        artist,
        duration,
        thumbnail_url,
    })
}

fn parse_two_row_item_track(renderer: &Value) -> Option<Track> {
    let video_id = renderer
        .pointer("/navigationEndpoint/watchEndpoint/videoId")
        .and_then(Value::as_str)
        .or_else(|| {
            renderer
                .pointer("/thumbnailOverlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        })?;
    if video_id.is_empty() {
        return None;
    }

    let title = first_run_text(renderer.get("title"))?;
    let sub = first_run_text(renderer.get("subtitle")).unwrap_or_default();
    let artist = sub.split('•').next().unwrap_or("").trim().to_string();
    let thumbnail_url = renderer
        .pointer("/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails")
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(upscale_yt_thumbnail);

    Some(Track {
        video_id: video_id.to_string(),
        title,
        artist,
        duration: None,
        thumbnail_url,
    })
}

fn upscale_yt_thumbnail(u: &str) -> String {
    if let Some((base, _)) = u.split_once("=w") {
        format!("{base}=w544-h544-l90-rj")
    } else {
        u.to_string()
    }
}

fn parse_duration_str(s: &str) -> Option<Duration> {
    let parts: Vec<u64> = s
        .trim()
        .split(':')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let secs = match parts.as_slice() {
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => return None,
    };
    (secs > 0).then(|| Duration::from_secs(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_account_profile_and_liked_list_items() {
        let account_json = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "simpleText": "Mayur" },
                                    "email": { "simpleText": "mayur@example.com" },
                                    "channelHandle": { "simpleText": "@mayur" },
                                    "accountPhoto": { "thumbnails": [{ "url": "https://img/a.jpg" }] }
                                }
                            }
                        }
                    }
                }
            }]
        });
        let profile = parse_account_profile(&account_json).unwrap();
        assert_eq!(profile.name, "Mayur");
        assert_eq!(profile.handle, "@mayur");

        let browse_json = json!({
            "contents": [{
                "musicResponsiveListItemRenderer": {
                    "playlistItemData": { "videoId": "abc123" },
                    "flexColumns": [
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Espresso" }] } } },
                        { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Sabrina Carpenter • 2024" }] } } }
                    ],
                    "fixedColumns": [
                        { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "2:55" }] } } }
                    ]
                }
            },
            {
                "musicTwoRowItemRenderer": {
                    "navigationEndpoint": { "watchEndpoint": { "videoId": "xyz789" } },
                    "title": { "runs": [{ "text": "Levitating" }] },
                    "subtitle": { "runs": [{ "text": "Dua Lipa • 2020" }] }
                }
            }]
        });
        let mut tracks = Vec::new();
        collect_music_list_items(&browse_json, &mut tracks, 10);
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "Espresso");
        assert_eq!(tracks[0].artist, "Sabrina Carpenter");
        assert_eq!(tracks[0].duration, Some(Duration::from_secs(175)));
        assert_eq!(tracks[1].title, "Levitating");
        assert_eq!(tracks[1].artist, "Dua Lipa");
    }
}
