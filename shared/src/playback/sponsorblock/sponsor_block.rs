use crate::model::models::SongItem;
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::HttpClientProvider;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const SPONSOR_BLOCK_CATEGORIES: &[&str] = &["sponsor", "selfpromo", "interaction"];
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_SEGMENTS_PER_VIDEO: usize = 1000;
const MAX_CACHE_ENTRIES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SponsorBlockSegment {
    pub start_ms: u64,
    pub end_ms: u64,
}

pub fn can_skip_podcast_segments(
    song: Option<&SongItem>,
    is_podcast_episode: bool,
    enabled: bool,
) -> bool {
    let Some(s) = song else {
        return false;
    };
    enabled && is_podcast_episode && !s.id.starts_with("local_")
}

pub fn parse_sponsor_block_segments(body: &str, video_id: &str) -> Vec<SponsorBlockSegment> {
    if body.len() > MAX_RESPONSE_BYTES {
        return Vec::new();
    }
    let Ok(Value::Array(videos)) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(video) = videos
        .iter()
        .find(|v| v.get("videoID").and_then(Value::as_str) == Some(video_id))
    else {
        return Vec::new();
    };
    let Some(segments) = video.get("segments").and_then(Value::as_array) else {
        return Vec::new();
    };
    if segments.len() > MAX_SEGMENTS_PER_VIDEO {
        return Vec::new();
    }

    let mut valid: Vec<SponsorBlockSegment> = segments
        .iter()
        .filter_map(|el| {
            let obj = el.as_object()?;
            let cat = obj.get("category")?.as_str()?;
            let action = obj.get("actionType")?.as_str()?;
            if !SPONSOR_BLOCK_CATEGORIES.contains(&cat) || action != "skip" {
                return None;
            }
            let range = obj.get("segment")?.as_array()?;
            if range.len() != 2 {
                return None;
            }
            let start = range[0].as_f64()?;
            let end = range[1].as_f64()?;
            if !start.is_finite()
                || !end.is_finite()
                || start < 0.0
                || end <= start
                || end * 1000.0 >= (u64::MAX / 2) as f64
            {
                return None;
            }
            let seg = SponsorBlockSegment {
                start_ms: (start * 1000.0) as u64,
                end_ms: (end * 1000.0) as u64,
            };
            (seg.end_ms > seg.start_ms).then_some(seg)
        })
        .collect();

    valid.sort_by_key(|s| s.start_ms);

    let mut merged: Vec<SponsorBlockSegment> = Vec::new();
    for seg in valid {
        if let Some(prev) = merged.last_mut() {
            if seg.start_ms <= prev.end_ms {
                prev.end_ms = prev.end_ms.max(seg.end_ms);
                continue;
            }
        }
        merged.push(seg);
    }
    merged
}

pub fn skip_target(
    segments: &[SponsorBlockSegment],
    position_ms: u64,
    duration_ms: u64,
) -> Option<u64> {
    segments
        .iter()
        .find(|s| {
            position_ms >= s.start_ms
                && position_ms < s.end_ms
                && (duration_ms == 0 || s.end_ms <= duration_ms)
        })
        .map(|s| s.end_ms)
}

struct CachedSegments {
    segments: Vec<SponsorBlockSegment>,
    fetched_at: Instant,
}

pub struct SponsorBlockClient {
    http: HttpClientProvider,
    cache: Mutex<(HashMap<String, CachedSegments>, VecDeque<String>)>,
}

impl Default for SponsorBlockClient {
    fn default() -> Self {
        Self::new(HttpClientProvider::standalone())
    }
}

impl SponsorBlockClient {
    pub fn new(http: HttpClientProvider) -> Self {
        Self {
            http,
            cache: Mutex::new((HashMap::new(), VecDeque::new())),
        }
    }

    pub async fn segments(
        &self,
        song: Option<&SongItem>,
        is_podcast_episode: bool,
        enabled: bool,
    ) -> Vec<SponsorBlockSegment> {
        let Some(song_item) = song else {
            return Vec::new();
        };
        if !can_skip_podcast_segments(Some(song_item), is_podcast_episode, enabled) {
            return Vec::new();
        }
        let video_id = &song_item.id;
        let mut guard = self.cache.lock().await;
        if let Some(cached) = guard.0.get(video_id) {
            let ttl = if cached.segments.is_empty() {
                Duration::from_secs(5 * 60)
            } else {
                Duration::from_secs(60 * 60)
            };
            if cached.fetched_at.elapsed() < ttl {
                return cached.segments.clone();
            }
            guard.0.remove(video_id);
            guard.1.retain(|k| k != video_id);
        }

        let segments = self.fetch_segments(video_id).await;
        while guard.0.len() >= MAX_CACHE_ENTRIES {
            if let Some(oldest) = guard.1.pop_front() {
                guard.0.remove(&oldest);
            } else {
                break;
            }
        }
        guard.1.push_back(video_id.clone());
        guard.0.insert(
            video_id.clone(),
            CachedSegments {
                segments: segments.clone(),
                fetched_at: Instant::now(),
            },
        );
        segments
    }

    async fn fetch_segments(&self, video_id: &str) -> Vec<SponsorBlockSegment> {
        if self
            .http
            .offline_guard()
            .ensure_allowed("sponsor.ajay.app")
            .is_err()
        {
            return Vec::new();
        }
        let digest = sha256(video_id.as_bytes());
        let prefix = format!("{:02x}{:02x}", digest[0], digest[1]);
        let url = format!(
            "https://sponsor.ajay.app/api/skipSegments/{prefix}?category=sponsor&category=selfpromo&category=interaction&actionType=skip"
        );
        let resp = match tokio::time::timeout(
            Duration::from_secs(5),
            self.http.client().get(&url).send(),
        )
        .await
        {
            Ok(Ok(r)) => r,
            _ => return Vec::new(),
        };
        if resp.status().as_u16() != 200 {
            return Vec::new();
        }
        match body_as_text_limited(resp, MAX_RESPONSE_BYTES).await {
            Ok(Some(body)) => parse_sponsor_block_segments(&body, video_id),
            _ => Vec::new(),
        }
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_merges_overlapping_sponsor_segments() {
        let body = r#"[
            {"videoID":"abc","segments":[
                {"category":"sponsor","actionType":"skip","segment":[10.0, 20.0]},
                {"category":"selfpromo","actionType":"skip","segment":[18.0, 25.0]},
                {"category":"music_offtopic","actionType":"skip","segment":[30.0, 40.0]}
            ]}
        ]"#;
        let segs = parse_sponsor_block_segments(body, "abc");
        assert_eq!(
            segs,
            vec![SponsorBlockSegment {
                start_ms: 10_000,
                end_ms: 25_000
            }]
        );
        assert_eq!(skip_target(&segs, 15_000, 60_000), Some(25_000));
        assert_eq!(skip_target(&segs, 26_000, 60_000), None);
    }
}
