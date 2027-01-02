use crate::api::api_error::ApiError;
use crate::api::youtube_history_parser::YouTubeHistoryEntry;
use crate::auth::youtube_session::YouTubeAuthSession;
use crate::network::http_client_provider::HttpClientProvider;
use serde_json::json;

#[derive(Debug, Clone)]
pub struct YouTubeHistoryResult {
    pub entries: Vec<YouTubeHistoryEntry>,
    pub complete: bool,
}

pub struct YouTubeHistoryOperations;

impl YouTubeHistoryOperations {
    pub fn is_history_sync_enabled(session: Option<&YouTubeAuthSession>, ytm_sync: bool, pause_listen_history: bool) -> bool {
        session.is_some() && ytm_sync && !pause_listen_history
    }

    pub async fn remove_history_items(
        http: &HttpClientProvider,
        session: &YouTubeAuthSession,
        feedback_tokens: &[String],
    ) -> Result<(), ApiError> {
        let tokens: Vec<&String> = feedback_tokens.iter().filter(|t| !t.is_empty()).collect();
        if tokens.is_empty() {
            return Ok(());
        }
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
            "feedbackTokens": tokens,
        });
        let body_json = serde_json::to_string(&payload).map_err(|e| ApiError::Codec {
            operation: "History payload serialize",
            detail: e.to_string(),
        })?;
        let resp = http
            .client()
            .post("https://music.youtube.com/youtubei/v1/feedback")
            .header("authorization", auth)
            .header("cookie", &session.cookie)
            .header("origin", "https://music.youtube.com")
            .header("content-type", "application/json")
            .body(body_json)
            .send()
            .await
            .map_err(|e| ApiError::HttpTransport {
                operation: "History feedback",
                detail: e.to_string(),
            })?;
        if !resp.status().is_success() {
            return Err(ApiError::HttpStatus {
                operation: "History removal",
                status: resp.status().as_u16(),
            });
        }
        Ok(())
    }
}
