use crate::api::scrobble_api_exception::{ScrobbleApiError, ScrobbleFailureDisposition};
use crate::api::scrobble_http::{encode_form_params, scrobble_status_disposition};
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::HttpClientProvider;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const LASTFM_API_ROOT: &str = "https://ws.audioscrobbler.com/2.0/";
pub const LASTFM_PLACEHOLDER_HASH: &str = "2a96cbd8b46e442fc41c2b86b821562f";
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastFmSession {
    pub name: String,
    pub key: String,
    pub subscriber: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastFmListen {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub timestamp_ms: u64,
    pub thumbnail: Option<String>,
}

pub struct LastFM;

impl LastFM {
    pub fn sign_params(params: &BTreeMap<String, String>, secret: &str) -> String {
        let mut sig_input = String::new();
        for (k, v) in params {
            if k != "format" && k != "callback" {
                sig_input.push_str(k);
                sig_input.push_str(v);
            }
        }
        sig_input.push_str(secret);
        md5_hex(sig_input.as_bytes())
    }

    pub async fn get_mobile_session(
        http: &HttpClientProvider,
        api_key: &str,
        secret: &str,
        username: &str,
        password: &str,
    ) -> Result<LastFmSession, ScrobbleApiError> {
        let mut params = BTreeMap::new();
        params.insert("method".to_string(), "auth.getMobileSession".to_string());
        params.insert("username".to_string(), username.to_string());
        params.insert("password".to_string(), password.to_string());
        params.insert("api_key".to_string(), api_key.to_string());
        let api_sig = Self::sign_params(&params, secret);
        params.insert("api_sig".to_string(), api_sig);
        params.insert("format".to_string(), "json".to_string());

        let val = Self::post_form(http, &params).await?;
        let sess = val.get("session").ok_or_else(|| {
            let code = val.get("error").and_then(Value::as_i64).map(|c| c as i32);
            let msg = val
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Last.fm authentication failed");
            ScrobbleApiError::new(
                msg,
                ScrobbleFailureDisposition::Authentication,
                None,
                None,
                code,
            )
        })?;
        Ok(LastFmSession {
            name: sess
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            key: sess
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            subscriber: sess
                .get("subscriber")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32,
        })
    }

    pub async fn update_now_playing(
        http: &HttpClientProvider,
        api_key: &str,
        secret: &str,
        session_key: &str,
        artist: &str,
        track: &str,
        album: Option<&str>,
        duration_secs: Option<u64>,
    ) -> Result<(), ScrobbleApiError> {
        let mut params = BTreeMap::new();
        params.insert("method".to_string(), "track.updateNowPlaying".to_string());
        params.insert("artist".to_string(), artist.to_string());
        params.insert("track".to_string(), track.to_string());
        if let Some(alb) = album.filter(|s| !s.is_empty()) {
            params.insert("album".to_string(), alb.to_string());
        }
        if let Some(dur) = duration_secs.filter(|&d| d > 0) {
            params.insert("duration".to_string(), dur.to_string());
        }
        params.insert("api_key".to_string(), api_key.to_string());
        params.insert("sk".to_string(), session_key.to_string());
        let api_sig = Self::sign_params(&params, secret);
        params.insert("api_sig".to_string(), api_sig);
        params.insert("format".to_string(), "json".to_string());
        Self::post_form(http, &params).await.map(|_| ())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn scrobble(
        http: &HttpClientProvider,
        api_key: &str,
        secret: &str,
        session_key: &str,
        artist: &str,
        track: &str,
        timestamp_secs: u64,
        album: Option<&str>,
        duration_secs: Option<u64>,
    ) -> Result<(), ScrobbleApiError> {
        let mut params = BTreeMap::new();
        params.insert("method".to_string(), "track.scrobble".to_string());
        params.insert("artist".to_string(), artist.to_string());
        params.insert("track".to_string(), track.to_string());
        params.insert("timestamp".to_string(), timestamp_secs.to_string());
        if let Some(alb) = album.filter(|s| !s.is_empty()) {
            params.insert("album".to_string(), alb.to_string());
        }
        if let Some(dur) = duration_secs.filter(|&d| d > 0) {
            params.insert("duration".to_string(), dur.to_string());
        }
        params.insert("api_key".to_string(), api_key.to_string());
        params.insert("sk".to_string(), session_key.to_string());
        let api_sig = Self::sign_params(&params, secret);
        params.insert("api_sig".to_string(), api_sig);
        params.insert("format".to_string(), "json".to_string());
        Self::post_form(http, &params).await.map(|_| ())
    }

    async fn post_form(
        http: &HttpClientProvider,
        params: &BTreeMap<String, String>,
    ) -> Result<Value, ScrobbleApiError> {
        http.offline_guard()
            .ensure_allowed("ws.audioscrobbler.com")
            .map_err(|e| {
                ScrobbleApiError::new(
                    e.to_string(),
                    ScrobbleFailureDisposition::Retry,
                    None,
                    None,
                    None,
                )
            })?;
        let encoded_form = encode_form_params(params);
        let resp = http
            .client()
            .post(LASTFM_API_ROOT)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(encoded_form)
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
        let text = body_as_text_limited(resp, MAX_RESPONSE_BYTES)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        if !(200..300).contains(&status) {
            return Err(ScrobbleApiError::new(
                format!("Last.fm API failed (HTTP {status})"),
                scrobble_status_disposition(status),
                Some(status),
                None,
                None,
            ));
        }
        serde_json::from_str(&text).map_err(|e| {
            ScrobbleApiError::new(
                format!("Last.fm JSON error: {e}"),
                ScrobbleFailureDisposition::Permanent,
                Some(status),
                None,
                None,
            )
        })
    }
}

fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20, 5,  9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut a0 = 0x67452301u32;
    let mut b0 = 0xefcdab89u32;
    let mut c0 = 0x98badcfeu32;
    let mut d0 = 0x10325476u32;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in chunk.chunks_exact(4).enumerate() {
            m[i] = u32::from_le_bytes([w[0], w[1], w[2], w[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let next_f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(next_f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for word in [a0, b0, c0, d0] {
        for byte in word.to_le_bytes() {
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_matches_rfc1321_vector() {
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }
}
