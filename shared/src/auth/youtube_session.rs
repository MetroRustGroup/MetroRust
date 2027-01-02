use crate::auth::account_selection::{AccountProfile, sanitize_auth_user, sanitize_data_sync_id};
use crate::auth::auth_error::AuthError;
use crate::auth::youtube_sync_state::YouTubeSyncState;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Deserialize)]
pub struct WebLoginPayload {
    pub cookie: String,
    #[serde(default)]
    pub visitor_data: String,
    #[serde(default)]
    pub data_sync_id: String,
    #[serde(default)]
    pub auth_user: String,
}

pub type LaunchWebLoginFn = fn() -> Result<WebLoginPayload, AuthError>;
pub type ClearWebViewDataFn = fn();

#[derive(Clone, Default)]
pub struct WebLoginHooks {
    launch: Option<LaunchWebLoginFn>,
    clear: Option<ClearWebViewDataFn>,
}

impl WebLoginHooks {
    pub fn new(launch: LaunchWebLoginFn, clear: ClearWebViewDataFn) -> Self {
        Self {
            launch: Some(launch),
            clear: Some(clear),
        }
    }

    pub fn launch_webview_login(&self) -> Result<WebLoginPayload, AuthError> {
        if let Some(hook) = self.launch {
            hook()
        } else {
            Err(AuthError::WebLogin(
                "In-app Google WebView sign-in is not registered on this platform; paste your cookie manually".to_string(),
            ))
        }
    }

    pub fn clear_webview_data(&self) {
        if let Some(hook) = self.clear {
            hook();
        }
    }
}

const SUPPORTED_AUTH_COOKIE_NAMES: [&str; 3] = [
    "SAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PAPISID",
];

pub fn parse_cookie_string(cookie: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in cookie.split(';') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if !key.is_empty() && !val.is_empty() {
            map.insert(key.to_string(), val.to_string());
        }
    }
    map
}

pub fn sanitize_cookie_string(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("Cookie:")
        .or_else(|| trimmed.strip_prefix("cookie:"))
        .unwrap_or(trimmed);
    stripped
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

pub fn supported_youtube_auth_credential(cookie: &str) -> Option<String> {
    let parsed = parse_cookie_string(cookie);
    SUPPORTED_AUTH_COOKIE_NAMES
        .iter()
        .find_map(|name| parsed.get(*name).filter(|v| !v.is_empty()).cloned())
}

pub fn has_supported_youtube_auth_cookie(cookie: &str) -> bool {
    supported_youtube_auth_credential(cookie).is_some()
}

/// Logs cookie presence flags without ever exposing raw cookie values.
pub fn session_cookie_summary(cookie: &str) -> String {
    let parsed = parse_cookie_string(cookie);
    let flags = ["SID", "SAPISID", "__Secure-1PSIDTS", "__Secure-3PSIDTS"]
        .iter()
        .map(|name| format!("{name}={}", parsed.contains_key(*name)))
        .collect::<Vec<_>>()
        .join(" ");
    format!("cookies={} {flags}", parsed.len())
}

pub fn is_expired_youtube_session_response(
    status_code: u16,
    has_authenticated_session: bool,
    forbidden_expires_session: bool,
) -> bool {
    has_authenticated_session
        && (status_code == 401 || (forbidden_expires_session && status_code == 403))
}

/// Computes `SAPISIDHASH <ts>_<sha1(ts + " " + sapisid + " " + origin)>` for YouTube Music auth.
pub fn compute_sapisidhash(sapisid: &str, origin: &str, timestamp_secs: u64) -> String {
    let input = format!("{timestamp_secs} {sapisid} {origin}");
    let hex = sha1_hex(input.as_bytes());
    format!("SAPISIDHASH {timestamp_secs}_{hex}")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct YouTubeAuthSession {
    pub cookie: String,
    #[serde(default = "default_auth_user")]
    pub auth_user: String,
    #[serde(default)]
    pub visitor_data: Option<String>,
    #[serde(default)]
    pub data_sync_id: Option<String>,
    #[serde(default)]
    pub account: Option<AccountProfile>,
}

fn default_auth_user() -> String {
    "0".to_string()
}

impl YouTubeAuthSession {
    pub fn from_cookie(raw_cookie: &str) -> Result<Self, AuthError> {
        let cookie = sanitize_cookie_string(raw_cookie);
        if cookie.trim().is_empty() {
            return Err(AuthError::EmptyCookie);
        }
        if !has_supported_youtube_auth_cookie(&cookie) {
            return Err(AuthError::MissingAuthCookie);
        }
        Ok(Self {
            cookie,
            auth_user: "0".to_string(),
            visitor_data: None,
            data_sync_id: None,
            account: None,
        })
    }

    pub fn from_web_login(
        raw_cookie: &str,
        visitor_data: String,
        data_sync_id: String,
        auth_user: String,
    ) -> Result<Self, AuthError> {
        let mut session = Self::from_cookie(raw_cookie)?;
        session.visitor_data = (!visitor_data.trim().is_empty()).then(|| visitor_data.trim().to_string());
        let cleaned_sync = sanitize_data_sync_id(&data_sync_id);
        session.data_sync_id = (!cleaned_sync.is_empty()).then_some(cleaned_sync);
        session.auth_user = sanitize_auth_user(&auth_user);
        Ok(session)
    }

    pub fn is_signed_in(&self) -> bool {
        has_supported_youtube_auth_cookie(&self.cookie)
    }

    pub fn authorization_header(&self, origin: &str) -> Option<String> {
        let sapisid = supported_youtube_auth_credential(&self.cookie)?;
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Some(compute_sapisidhash(&sapisid, origin, ts))
    }

    pub fn auth_user_clean(&self) -> String {
        sanitize_auth_user(&self.auth_user)
    }

    pub fn load() -> Option<Self> {
        let path = auth_file_path();
        let text = fs::read_to_string(path).ok()?;
        let session: Self = serde_json::from_str(&text).ok()?;
        session.is_signed_in().then_some(session)
    }

    pub fn save(&self) -> Result<(), AuthError> {
        let path = auth_file_path();
        let json = serde_json::to_vec_pretty(self)?;
        crate::storage::write_atomic_sync(&path, &json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub async fn save_async(&self) -> Result<(), AuthError> {
        let session = self.clone();
        tokio::task::spawn_blocking(move || session.save())
            .await
            .map_err(|e| AuthError::WebLogin(format!("Auth save task failed: {e}")))?
    }

    pub fn clear(hooks: &WebLoginHooks, sync_state: &YouTubeSyncState) {
        sync_state.clear();
        hooks.clear_webview_data();
        crate::storage::enqueue_remove_file(auth_file_path());
    }
}

fn auth_file_path() -> PathBuf {
    crate::storage::app_data_dir().join("youtube_auth.json")
}

/// Minimal FIPS 180-4 SHA-1 implementation so SAPISIDHASH needs zero extra crates.
fn sha1_hex(data: &[u8]) -> String {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, slot) in w.iter_mut().take(16).enumerate() {
            let b = &chunk[i * 4..i * 4 + 4];
            *slot = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    format!("{h0:08x}{h1:08x}{h2:08x}{h3:08x}{h4:08x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_matches_fips_vector_and_sapisidhash_format() {
        assert_eq!(
            sha1_hex(b"abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        let h = compute_sapisidhash("test_sid", "https://music.youtube.com", 1_700_000_000);
        assert!(h.starts_with("SAPISIDHASH 1700000000_"));
        assert_eq!(h.len(), "SAPISIDHASH 1700000000_".len() + 40);
    }

    #[test]
    fn cookie_parser_sanitizes_header_and_masks_summary() {
        let cookie = sanitize_cookie_string("Cookie: SID=secret; SAPISID=also_secret;");
        assert!(has_supported_youtube_auth_cookie(&cookie));
        let summary = session_cookie_summary(&cookie);
        assert!(summary.contains("SAPISID=true"));
        assert!(!summary.contains("also_secret"));
    }
}
