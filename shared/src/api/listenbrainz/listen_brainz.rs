use crate::api::scrobble_api_exception::{ScrobbleApiError, ScrobbleFailureDisposition};
use crate::api::scrobble_http::{parse_retry_after, scrobble_status_disposition};
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::{HttpClientProvider, extract_host};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const DEFAULT_API_ROOT: &str = "https://api.listenbrainz.org/1";
pub const SONOSPHERE_API_ROOT: &str = "https://sonosphere.fm/1";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenBrainzUser {
    pub username: String,
}

pub struct ListenBrainz;

impl ListenBrainz {
    pub fn normalize_api_root(input: &str) -> Option<String> {
        let trimmed = input.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return Some(DEFAULT_API_ROOT.to_string());
        }
        let lower = trimmed.to_ascii_lowercase();
        if !lower.starts_with("https://") && !lower.starts_with("http://") {
            return None;
        }
        let host = extract_host(trimmed);
        if host.is_empty() {
            return None;
        }
        Some(trimmed.to_string())
    }

    pub async fn validate_token(
        http: &HttpClientProvider,
        token: &str,
        api_root: Option<&str>,
    ) -> Result<ListenBrainzUser, ScrobbleApiError> {
        if token.trim().is_empty() {
            return Err(ScrobbleApiError::new(
                "ListenBrainz token is empty",
                ScrobbleFailureDisposition::Authentication,
                None,
                None,
                None,
            ));
        }
        let root = api_root
            .and_then(Self::normalize_api_root)
            .unwrap_or_else(|| DEFAULT_API_ROOT.to_string());
        http.offline_guard()
            .ensure_allowed(extract_host(&root))
            .map_err(|e| {
                ScrobbleApiError::new(
                    e.to_string(),
                    ScrobbleFailureDisposition::Retry,
                    None,
                    None,
                    None,
                )
            })?;
        let resp = http
            .client()
            .get(format!("{root}/validate-token"))
            .header("authorization", format!("Token {token}"))
            .send()
            .await
            .map_err(|e| {
                ScrobbleApiError::new(
                    e.to_string(),
                    ScrobbleFailureDisposition::Retry,
                    None,
                    None,
                    None,
                )
            })?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);
        let text = body_as_text_limited(resp, MAX_RESPONSE_BYTES)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let body = Self::parse_response(status, &text, retry_after.as_deref())?;
        let valid = body.get("valid").and_then(Value::as_bool) == Some(true)
            || body.get("valid").and_then(Value::as_str) == Some("true");
        if !valid {
            return Err(ScrobbleApiError::new(
                "ListenBrainz token is invalid",
                ScrobbleFailureDisposition::Authentication,
                Some(status),
                None,
                None,
            ));
        }
        let username = body
            .get("user_name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                ScrobbleApiError::new(
                    "ListenBrainz response is missing username",
                    ScrobbleFailureDisposition::Permanent,
                    Some(status),
                    None,
                    None,
                )
            })?;
        Ok(ListenBrainzUser {
            username: username.to_string(),
        })
    }

    pub async fn update_now_playing(
        http: &HttpClientProvider,
        token: &str,
        artist: &str,
        track: &str,
        album: Option<&str>,
        duration_secs: Option<u64>,
        api_root: Option<&str>,
    ) -> Result<(), ScrobbleApiError> {
        Self::submit(
            http,
            token,
            "playing_now",
            artist,
            track,
            None,
            album,
            duration_secs,
            api_root,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn scrobble(
        http: &HttpClientProvider,
        token: &str,
        artist: &str,
        track: &str,
        timestamp_secs: u64,
        album: Option<&str>,
        duration_secs: Option<u64>,
        api_root: Option<&str>,
    ) -> Result<(), ScrobbleApiError> {
        Self::submit(
            http,
            token,
            "single",
            artist,
            track,
            Some(timestamp_secs),
            album,
            duration_secs,
            api_root,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn submit(
        http: &HttpClientProvider,
        token: &str,
        listen_type: &str,
        artist: &str,
        track: &str,
        timestamp_secs: Option<u64>,
        album: Option<&str>,
        duration_secs: Option<u64>,
        api_root: Option<&str>,
    ) -> Result<(), ScrobbleApiError> {
        if token.trim().is_empty() {
            return Err(ScrobbleApiError::new(
                "ListenBrainz token is empty",
                ScrobbleFailureDisposition::Authentication,
                None,
                None,
                None,
            ));
        }
        let root = api_root
            .and_then(Self::normalize_api_root)
            .unwrap_or_else(|| DEFAULT_API_ROOT.to_string());
        http.offline_guard()
            .ensure_allowed(extract_host(&root))
            .map_err(|e| {
                ScrobbleApiError::new(
                    e.to_string(),
                    ScrobbleFailureDisposition::Retry,
                    None,
                    None,
                    None,
                )
            })?;

        let mut metadata = serde_json::Map::new();
        metadata.insert("artist_name".to_string(), json!(artist));
        metadata.insert("track_name".to_string(), json!(track));
        if let Some(alb) = album {
            metadata.insert("release_name".to_string(), json!(alb));
        }
        if let Some(dur) = duration_secs {
            metadata.insert(
                "additional_info".to_string(),
                json!({
                    "duration_ms": dur * 1000,
                    "submission_client": "MetroRust",
                }),
            );
        }
        let mut listen = serde_json::Map::new();
        if let Some(ts) = timestamp_secs {
            listen.insert("listened_at".to_string(), json!(ts));
        }
        listen.insert("track_metadata".to_string(), Value::Object(metadata));

        let payload = json!({
            "listen_type": listen_type,
            "payload": [Value::Object(listen)],
        });

        let payload_json = serde_json::to_string(&payload).map_err(|e| {
            ScrobbleApiError::new(
                e.to_string(),
                ScrobbleFailureDisposition::Permanent,
                None,
                None,
                None,
            )
        })?;
        let resp = http
            .client()
            .post(format!("{root}/submit-listens"))
            .header("authorization", format!("Token {token}"))
            .header("content-type", "application/json")
            .body(payload_json)
            .send()
            .await
            .map_err(|e| {
                ScrobbleApiError::new(
                    e.to_string(),
                    ScrobbleFailureDisposition::Retry,
                    None,
                    None,
                    None,
                )
            })?;
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string);
        let text = body_as_text_limited(resp, MAX_RESPONSE_BYTES)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        let body = Self::parse_response(status, &text, retry_after.as_deref())?;
        if body.get("status").and_then(Value::as_str) != Some("ok") {
            return Err(ScrobbleApiError::new(
                "ListenBrainz rejected the listen",
                ScrobbleFailureDisposition::Permanent,
                Some(status),
                None,
                None,
            ));
        }
        Ok(())
    }

    fn parse_response(
        status_code: u16,
        body: &str,
        retry_after: Option<&str>,
    ) -> Result<Value, ScrobbleApiError> {
        let parsed: Value = serde_json::from_str(body).map_err(|_| {
            ScrobbleApiError::new(
                format!("ListenBrainz returned an invalid response (HTTP {status_code})"),
                scrobble_status_disposition(status_code),
                Some(status_code),
                parse_retry_after(retry_after),
                None,
            )
        })?;
        if !(200..300).contains(&status_code) {
            let msg = parsed
                .get("error")
                .or_else(|| parsed.get("message"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("ListenBrainz request failed (HTTP {status_code})"));
            return Err(ScrobbleApiError::new(
                msg,
                scrobble_status_disposition(status_code),
                Some(status_code),
                parse_retry_after(retry_after),
                None,
            ));
        }
        Ok(parsed)
    }
}
