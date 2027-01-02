use crate::api::scrobble_api_exception::{ScrobbleApiError, ScrobbleFailureDisposition};
use crate::api::scrobble_http::{percent_encode, scrobble_status_disposition};
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::{HttpClientProvider, extract_host};
use crate::youtube::playback::playback_event::format_epoch_ms_iso_utc;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::Mutex;

const PLAY_COLLECTION: &str = "fm.teal.feed.play";
const STATUS_COLLECTION: &str = "fm.teal.actor.status";
const MUSIC_SERVICE_URI: &str = "https://music.youtube.com";
const HANDLE_RESOLVER: &str = "https://public.api.bsky.app/xrpc/com.atproto.identity.resolveHandle";
const PLC_DIRECTORY: &str = "https://plc.directory";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TealSession {
    pub did: String,
    pub handle: String,
    pub pds_url: String,
}

pub struct TealFm {
    http: HttpClientProvider,
    token_cache: Mutex<Option<(String, String)>>,
}

impl TealFm {
    pub fn new(http: HttpClientProvider) -> Self {
        Self {
            http,
            token_cache: Mutex::new(None),
        }
    }

    pub async fn login(
        &self,
        identifier: &str,
        app_password: &str,
    ) -> Result<TealSession, ScrobbleApiError> {
        let input = identifier.trim().trim_start_matches('@');
        if input.is_empty() || app_password.trim().is_empty() {
            return Err(ScrobbleApiError::new(
                "teal.fm credentials are empty",
                ScrobbleFailureDisposition::Authentication,
                None,
                None,
                None,
            ));
        }
        let did = if input.starts_with("did:") {
            input.to_string()
        } else {
            self.resolve_handle(input).await?
        };
        let pds_url = self.resolve_pds(&did).await?;
        let (jwt, handle) = self.create_session(&pds_url, &did, app_password).await?;
        let key = format!("{did}:{app_password}");
        if let Ok(mut guard) = self.token_cache.lock() {
            *guard = Some((key, jwt));
        }
        Ok(TealSession {
            did,
            handle: handle.unwrap_or_else(|| input.to_string()),
            pds_url,
        })
    }

    pub async fn scrobble(
        &self,
        session: &TealSession,
        app_password: &str,
        artist: &str,
        track: &str,
        timestamp_secs: u64,
        album: Option<&str>,
        duration_secs: Option<u64>,
    ) -> Result<(), ScrobbleApiError> {
        let played_at = format_epoch_ms_iso_utc(timestamp_secs.saturating_mul(1_000));
        let rkey = format!("m{timestamp_secs:x}");
        let record = Self::play_record(
            Some(PLAY_COLLECTION),
            artist,
            track,
            &played_at,
            album,
            duration_secs,
        )?;
        self.put_record(
            session,
            app_password,
            json!({
                "repo": session.did,
                "collection": PLAY_COLLECTION,
                "rkey": rkey,
                "record": record,
            }),
        )
        .await
    }

    pub async fn update_now_playing(
        &self,
        session: &TealSession,
        app_password: &str,
        artist: &str,
        track: &str,
        album: Option<&str>,
        duration_secs: Option<u64>,
        now_secs: u64,
        remaining_secs: Option<u64>,
    ) -> Result<(), ScrobbleApiError> {
        let now_iso = format_epoch_ms_iso_utc(now_secs.saturating_mul(1_000));
        let exp_secs = now_secs.saturating_add(remaining_secs.filter(|&s| s > 0).unwrap_or(600));
        let exp_iso = format_epoch_ms_iso_utc(exp_secs.saturating_mul(1_000));
        let item = Self::play_record(None, artist, track, &now_iso, album, duration_secs)?;
        self.put_record(
            session,
            app_password,
            json!({
                "repo": session.did,
                "collection": STATUS_COLLECTION,
                "rkey": "self",
                "record": {
                    "$type": STATUS_COLLECTION,
                    "time": now_iso,
                    "expiry": exp_iso,
                    "item": item,
                }
            }),
        )
        .await
    }

    fn play_record(
        record_type: Option<&str>,
        artist: &str,
        track: &str,
        played_at_iso: &str,
        album: Option<&str>,
        duration_secs: Option<u64>,
    ) -> Result<Value, ScrobbleApiError> {
        let track_name = limit_utf8(track, 256);
        if track_name.trim().is_empty() {
            return Err(ScrobbleApiError::new(
                "teal.fm requires a track name",
                ScrobbleFailureDisposition::Permanent,
                None,
                None,
                None,
            ));
        }
        let mut obj = serde_json::Map::new();
        if let Some(t) = record_type {
            obj.insert("$type".to_string(), json!(t));
        }
        obj.insert("trackName".to_string(), json!(track_name));
        let artist_name = limit_utf8(artist, 256);
        let artists = if artist_name.trim().is_empty() {
            Vec::new()
        } else {
            vec![json!({ "artistName": artist_name })]
        };
        obj.insert("artists".to_string(), Value::Array(artists));
        if let Some(dur) = duration_secs.filter(|&d| d > 0) {
            obj.insert("duration".to_string(), json!(dur));
        }
        if let Some(alb) = album.map(|a| limit_utf8(a, 256)).filter(|a| !a.trim().is_empty()) {
            obj.insert("releaseName".to_string(), json!(alb));
        }
        obj.insert("playedTime".to_string(), json!(played_at_iso));
        obj.insert(
            "submissionClientAgent".to_string(),
            json!(format!("metrorust/{}", env!("CARGO_PKG_VERSION"))),
        );
        obj.insert("musicServiceUri".to_string(), json!(MUSIC_SERVICE_URI));
        Ok(Value::Object(obj))
    }

    async fn resolve_handle(&self, handle: &str) -> Result<String, ScrobbleApiError> {
        self.http
            .offline_guard()
            .ensure_allowed(extract_host(HANDLE_RESOLVER))
            .map_err(|e| {
                ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
            })?;
        let url = format!("{HANDLE_RESOLVER}?handle={}", percent_encode(handle));
        let resp = self
            .http
            .client()
            .get(&url)
            .send()
            .await
            .map_err(|e| {
                ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
            })?;
        let status = resp.status().as_u16();
        let text = body_as_text_limited(resp, MAX_RESPONSE_BYTES)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(ScrobbleApiError::new(
                format!("Handle resolve failed (HTTP {status})"),
                scrobble_status_disposition(status),
                Some(status),
                None,
                None,
            ));
        }
        let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        val.get("did")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or_else(|| {
                ScrobbleApiError::new(
                    "Handle resolution did not return a DID",
                    ScrobbleFailureDisposition::Permanent,
                    Some(status),
                    None,
                    None,
                )
            })
    }

    async fn resolve_pds(&self, did: &str) -> Result<String, ScrobbleApiError> {
        self.http
            .offline_guard()
            .ensure_allowed(extract_host(PLC_DIRECTORY))
            .map_err(|e| {
                ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
            })?;
        let url = format!("{PLC_DIRECTORY}/{did}");
        let resp = self.http.client().get(&url).send().await.map_err(|e| {
            ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
        })?;
        let status = resp.status().as_u16();
        let text = body_as_text_limited(resp, MAX_RESPONSE_BYTES)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(ScrobbleApiError::new(
                format!("PDS lookup failed (HTTP {status})"),
                scrobble_status_disposition(status),
                Some(status),
                None,
                None,
            ));
        }
        let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        val.get("service")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().find_map(|s| {
                    if s.get("type").and_then(Value::as_str) == Some("AtprotoPersonalDataServer") {
                        s.get("serviceEndpoint")
                            .and_then(Value::as_str)
                            .map(|ep| ep.trim_end_matches('/').to_string())
                    } else {
                        None
                    }
                })
            })
            .ok_or_else(|| {
                ScrobbleApiError::new(
                    "DID document does not specify a PDS endpoint",
                    ScrobbleFailureDisposition::Permanent,
                    Some(status),
                    None,
                    None,
                )
            })
    }

    async fn create_session(
        &self,
        pds_url: &str,
        did: &str,
        app_password: &str,
    ) -> Result<(String, Option<String>), ScrobbleApiError> {
        self.http
            .offline_guard()
            .ensure_allowed(extract_host(pds_url))
            .map_err(|e| {
                ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
            })?;
        let url = format!("{pds_url}/xrpc/com.atproto.server.createSession");
        let login_body =
            serde_json::to_string(&json!({ "identifier": did, "password": app_password })).map_err(
                |e| {
                    ScrobbleApiError::new(
                        e.to_string(),
                        ScrobbleFailureDisposition::Permanent,
                        None,
                        None,
                        None,
                    )
                },
            )?;
        let resp = self
            .http
            .client()
            .post(&url)
            .header("content-type", "application/json")
            .body(login_body)
            .send()
            .await
            .map_err(|e| {
                ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
            })?;
        let status = resp.status().as_u16();
        let text = body_as_text_limited(resp, MAX_RESPONSE_BYTES)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(ScrobbleApiError::new(
                format!("teal.fm login failed (HTTP {status})"),
                scrobble_status_disposition(status),
                Some(status),
                None,
                None,
            ));
        }
        let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let jwt = val
            .get("accessJwt")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .ok_or_else(|| {
                ScrobbleApiError::new(
                    "teal.fm session missing accessJwt",
                    ScrobbleFailureDisposition::Authentication,
                    Some(status),
                    None,
                    None,
                )
            })?;
        let handle = val
            .get("handle")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        Ok((jwt, handle))
    }

    async fn put_record(
        &self,
        session: &TealSession,
        app_password: &str,
        body: Value,
    ) -> Result<(), ScrobbleApiError> {
        let key = format!("{}:{app_password}", session.did);
        let cached = self
            .token_cache
            .lock()
            .ok()
            .and_then(|g| g.as_ref().filter(|(k, _)| k == &key).map(|(_, t)| t.clone()));
        let jwt = match cached {
            Some(t) => t,
            None => {
                let (fresh, _) = self
                    .create_session(&session.pds_url, &session.did, app_password)
                    .await?;
                if let Ok(mut g) = self.token_cache.lock() {
                    *g = Some((key, fresh.clone()));
                }
                fresh
            }
        };
        self.http
            .offline_guard()
            .ensure_allowed(extract_host(&session.pds_url))
            .map_err(|e| {
                ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
            })?;
        let url = format!("{}/xrpc/com.atproto.repo.putRecord", session.pds_url);
        let body_json = serde_json::to_string(&body).map_err(|e| {
            ScrobbleApiError::new(
                e.to_string(),
                ScrobbleFailureDisposition::Permanent,
                None,
                None,
                None,
            )
        })?;
        let resp = self
            .http
            .client()
            .post(&url)
            .header("authorization", format!("Bearer {jwt}"))
            .header("content-type", "application/json")
            .body(body_json)
            .send()
            .await
            .map_err(|e| {
                ScrobbleApiError::new(e.to_string(), ScrobbleFailureDisposition::Retry, None, None, None)
            })?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(ScrobbleApiError::new(
                format!("teal.fm putRecord failed (HTTP {status})"),
                scrobble_status_disposition(status),
                Some(status),
                None,
                None,
            ));
        }
        Ok(())
    }
}

fn limit_utf8(input: &str, max_bytes: usize) -> String {
    let mut end = 0;
    for (idx, ch) in input.char_indices() {
        let next = idx + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    input[..end].to_string()
}
