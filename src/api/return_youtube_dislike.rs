use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::shared_http;
use crate::network::offline_mode_guard::ensure_allowed_by_offline_mode;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::Mutex;

const MAX_RESPONSE_BYTES: usize = 16 * 1024;
const MAX_CACHE_ENTRIES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoVotes {
    pub likes: u64,
    pub dislikes: u64,
    pub view_count: u64,
    pub deleted: bool,
}

static VOTE_CACHE: OnceLock<Mutex<(HashMap<String, VideoVotes>, VecDeque<String>)>> = OnceLock::new();

fn cache() -> &'static Mutex<(HashMap<String, VideoVotes>, VecDeque<String>)> {
    VOTE_CACHE.get_or_init(|| Mutex::new((HashMap::new(), VecDeque::new())))
}

pub struct ReturnYouTubeDislike;

impl ReturnYouTubeDislike {
    pub async fn votes(video_id: &str) -> Option<VideoVotes> {
        {
            let guard = cache().lock().await;
            if let Some(hit) = guard.0.get(video_id) {
                return Some(hit.clone());
            }
        }

        if ensure_allowed_by_offline_mode("returnyoutubedislikeapi.com").is_err() {
            return None;
        }

        let url = format!("https://returnyoutubedislikeapi.com/Votes?videoId={video_id}");
        let resp = tokio::time::timeout(Duration::from_secs(5), shared_http().get(&url).send())
            .await
            .ok()?
            .ok()?;
        if resp.status().as_u16() != 200 {
            return None;
        }
        let body = body_as_text_limited(resp, MAX_RESPONSE_BYTES).await.ok()??;
        let votes: VideoVotes = serde_json::from_str(&body).ok()?;
        if votes.deleted || votes.view_count == 0 {
            return None;
        }

        let mut guard = cache().lock().await;
        while guard.0.len() >= MAX_CACHE_ENTRIES {
            if let Some(oldest) = guard.1.pop_front() {
                guard.0.remove(&oldest);
            } else {
                break;
            }
        }
        guard.1.push_back(video_id.to_string());
        guard.0.insert(video_id.to_string(), votes.clone());
        Some(votes)
    }
}
