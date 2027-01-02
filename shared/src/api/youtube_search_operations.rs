use crate::api::api_error::ApiError;
use crate::api::youtube_json_decoder::decode_youtube_json;
use crate::api::youtube_search_parser::YouTubeSearchParser;
use crate::auth::youtube_session::YouTubeAuthSession;
use crate::model::models::{SearchContinuation, SearchFilter, SearchResultPage};
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::HttpClientProvider;
use serde_json::{Value, json};

const MAX_SEARCH_BYTES: usize = 8 * 1024 * 1024;

pub struct YouTubeSearchOperations;

impl YouTubeSearchOperations {
    pub async fn search(
        http: &HttpClientProvider,
        query: &str,
        filter: Option<SearchFilter>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<SearchResultPage, ApiError> {
        http.offline_guard().ensure_allowed("music.youtube.com")?;
        let mut body = serde_json::Map::new();
        body.insert(
            "context".to_string(),
            json!({
                "client": {
                    "clientName": "WEB_REMIX",
                    "clientVersion": "1.20250219.01.00",
                }
            }),
        );
        body.insert("query".to_string(), json!(query));
        if let Some(f) = filter {
            body.insert("params".to_string(), json!(f.params_value()));
        }

        let body_json = serde_json::to_string(&Value::Object(body)).map_err(|e| ApiError::Codec {
            operation: "Search serialize",
            detail: e.to_string(),
        })?;
        let mut req = http
            .client()
            .post("https://music.youtube.com/youtubei/v1/search")
            .header("origin", "https://music.youtube.com")
            .header("content-type", "application/json")
            .body(body_json);
        if let Some(sess) = session {
            req = req.header("cookie", &sess.cookie);
            if let Some(auth) = sess.authorization_header("https://music.youtube.com") {
                req = req.header("authorization", auth);
            }
        }

        let resp = req.send().await.map_err(|e| ApiError::HttpTransport {
            operation: "Search",
            detail: e.to_string(),
        })?;
        if !resp.status().is_success() {
            return Err(ApiError::HttpStatus {
                operation: "Search",
                status: resp.status().as_u16(),
            });
        }
        let text = body_as_text_limited(resp, MAX_SEARCH_BYTES)
            .await?
            .ok_or_else(|| ApiError::InvalidResponse {
                operation: "Search",
                detail: "response exceeded byte limit".to_string(),
            })?;
        let raw = decode_youtube_json(&text).map_err(|e| ApiError::Codec {
            operation: "Search JSON",
            detail: e.to_string(),
        })?;
        let items = YouTubeSearchParser::parse_search_response(&raw);
        let continuation = crate::api::continuation_pager::find_continuation_token(&Value::Object(raw))
            .map(|token| SearchContinuation {
                token,
                authenticated: session.is_some(),
                visitor_data: None,
            });

        Ok(SearchResultPage {
            items,
            continuation,
            online_search_failed: false,
        })
    }
}
