use crate::api::api_error::ApiError;
use crate::auth::youtube_session::YouTubeAuthSession;
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::HttpClientProvider;
use serde_json::{Value, json};

pub struct YouTubePlaylistEdits;

impl YouTubePlaylistEdits {
    pub async fn create_playlist(
        http: &HttpClientProvider,
        session: &YouTubeAuthSession,
        title: &str,
        privacy_status: &str,
        video_ids: &[String],
    ) -> Result<String, ApiError> {
        http.offline_guard().ensure_allowed("music.youtube.com")?;
        let auth = session
            .authorization_header("https://music.youtube.com")
            .ok_or(ApiError::MissingAuthorization)?;
        let payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB_REMIX",
                    "clientVersion": "1.20250219.01.00",
                }
            },
            "title": title,
            "privacyStatus": privacy_status,
            "videoIds": video_ids,
        });
        let payload_json = serde_json::to_string(&payload).map_err(|e| ApiError::Codec {
            operation: "Create playlist serialize",
            detail: e.to_string(),
        })?;
        let resp = http
            .client()
            .post("https://music.youtube.com/youtubei/v1/playlist/create")
            .header("authorization", auth)
            .header("cookie", &session.cookie)
            .header("origin", "https://music.youtube.com")
            .header("content-type", "application/json")
            .body(payload_json)
            .send()
            .await
            .map_err(|e| ApiError::HttpTransport {
                operation: "Create playlist",
                detail: e.to_string(),
            })?;
        if !resp.status().is_success() {
            return Err(ApiError::HttpStatus {
                operation: "Create playlist",
                status: resp.status().as_u16(),
            });
        }
        let text = body_as_text_limited(resp, 1024 * 1024)
            .await?
            .ok_or_else(|| ApiError::InvalidResponse {
                operation: "Create playlist",
                detail: "response exceeded byte limit".to_string(),
            })?;
        let body: Value = serde_json::from_str(&text).map_err(|e| ApiError::Codec {
            operation: "Create playlist JSON",
            detail: e.to_string(),
        })?;
        body.get("playlistId")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or_else(|| ApiError::InvalidResponse {
                operation: "Create playlist",
                detail: "missing playlistId".to_string(),
            })
    }

    pub async fn add_to_playlist(
        http: &HttpClientProvider,
        session: &YouTubeAuthSession,
        playlist_id: &str,
        video_ids: &[String],
    ) -> Result<(), ApiError> {
        let actions: Vec<Value> = video_ids
            .iter()
            .map(|id| {
                json!({
                    "action": "ACTION_ADD_VIDEO",
                    "addedVideoId": id,
                })
            })
            .collect();
        Self::edit_playlist(http, session, playlist_id, actions).await
    }

    pub async fn remove_from_playlist(
        http: &HttpClientProvider,
        session: &YouTubeAuthSession,
        playlist_id: &str,
        video_id: &str,
        set_video_id: &str,
    ) -> Result<(), ApiError> {
        let actions = vec![json!({
            "action": "ACTION_REMOVE_VIDEO",
            "removedVideoId": video_id,
            "setVideoId": set_video_id,
        })];
        Self::edit_playlist(http, session, playlist_id, actions).await
    }

    pub async fn move_in_playlist(
        http: &HttpClientProvider,
        session: &YouTubeAuthSession,
        playlist_id: &str,
        set_video_id: &str,
        moved_before_set_video_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let mut action = serde_json::Map::new();
        action.insert("action".to_string(), json!("ACTION_MOVE_VIDEO_BEFORE"));
        action.insert("setVideoId".to_string(), json!(set_video_id));
        if let Some(before) = moved_before_set_video_id {
            action.insert("movedVideoBeforeSetVideoId".to_string(), json!(before));
        }
        Self::edit_playlist(http, session, playlist_id, vec![Value::Object(action)]).await
    }

    pub async fn edit_playlist(
        http: &HttpClientProvider,
        session: &YouTubeAuthSession,
        playlist_id: &str,
        actions: Vec<Value>,
    ) -> Result<(), ApiError> {
        if actions.is_empty() {
            return Ok(());
        }
        http.offline_guard().ensure_allowed("music.youtube.com")?;
        let auth = session
            .authorization_header("https://music.youtube.com")
            .ok_or(ApiError::MissingAuthorization)?;
        let pid = playlist_id.strip_prefix("VL").unwrap_or(playlist_id);
        let payload = json!({
            "context": {
                "client": {
                    "clientName": "WEB_REMIX",
                    "clientVersion": "1.20250219.01.00",
                }
            },
            "playlistId": pid,
            "actions": actions,
        });
        let payload_json = serde_json::to_string(&payload).map_err(|e| ApiError::Codec {
            operation: "Edit playlist serialize",
            detail: e.to_string(),
        })?;
        let resp = http
            .client()
            .post("https://music.youtube.com/youtubei/v1/browse/edit_playlist")
            .header("authorization", auth)
            .header("cookie", &session.cookie)
            .header("origin", "https://music.youtube.com")
            .header("content-type", "application/json")
            .body(payload_json)
            .send()
            .await
            .map_err(|e| ApiError::HttpTransport {
                operation: "Edit playlist",
                detail: e.to_string(),
            })?;
        if !resp.status().is_success() {
            return Err(ApiError::HttpStatus {
                operation: "Edit playlist",
                status: resp.status().as_u16(),
            });
        }
        Ok(())
    }
}
