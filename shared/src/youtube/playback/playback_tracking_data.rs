use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const CPN_ALPHABET: &[u8] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
static CPN_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybackTrackingData {
    pub playback_url: Option<String>,
    pub watchtime_url: Option<String>,
    pub atr_url: Option<String>,
    pub client_playback_nonce: String,
    pub client_name: String,
    pub client_version: String,
}

impl Default for PlaybackTrackingData {
    fn default() -> Self {
        Self {
            playback_url: None,
            watchtime_url: None,
            atr_url: None,
            client_playback_nonce: generate_client_playback_nonce(),
            client_name: String::new(),
            client_version: String::new(),
        }
    }
}

pub fn generate_client_playback_nonce() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = CPN_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut state = nanos ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15);

    let mut out = String::with_capacity(16);
    for _ in 0..16 {
        // SplitMix64 step for fast non-repeating CPN generation
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        out.push(CPN_ALPHABET[(z as usize) & 63] as char);
    }
    out
}

pub fn replace_client_playback_nonce(url: &str, cpn: &str) -> String {
    let Some((base, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let mut replaced = false;
    let mut params = Vec::new();
    for pair in query.split('&') {
        if let Some((k, _)) = pair.split_once('=') {
            if k == "cpn" {
                params.push(format!("cpn={cpn}"));
                replaced = true;
                continue;
            }
        }
        params.push(pair.to_string());
    }
    if !replaced {
        return url.to_string();
    }
    format!("{base}?{}", params.join("&"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_16_char_cpn_and_replaces_query_param() {
        let cpn = generate_client_playback_nonce();
        assert_eq!(cpn.len(), 16);
        let updated = replace_client_playback_nonce(
            "https://rr1.googlevideo.com/videoplayback?itag=251&cpn=oldnonce&mime=audio",
            "newNonce12345678",
        );
        assert_eq!(
            updated,
            "https://rr1.googlevideo.com/videoplayback?itag=251&cpn=newNonce12345678&mime=audio"
        );
    }
}
