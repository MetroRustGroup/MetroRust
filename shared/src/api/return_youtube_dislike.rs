use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::HttpClientProvider;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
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

pub struct ReturnYouTubeDislike {
    http: HttpClientProvider,
    cache: Mutex<(HashMap<String, VideoVotes>, VecDeque<String>)>,
}

impl ReturnYouTubeDislike {
    pub fn new(http: HttpClientProvider) -> Self {
        Self {
            http,
            cache: Mutex::new((HashMap::new(), VecDeque::new())),
        }
    }

    pub async fn votes(&self, video_id: &str) -> Option<VideoVotes> {
        {
            let guard = self.cache.lock().await;
            if let Some(hit) = guard.0.get(video_id) {
                return Some(hit.clone());
            }
        }

        if self
            .http
            .offline_guard()
            .ensure_allowed("returnyoutubedislikeapi.com")
            .is_err()
        {
            return None;
        }

        let url = format!("https://returnyoutubedislikeapi.com/Votes?videoId={video_id}");
        let resp =
            tokio::time::timeout(Duration::from_secs(5), self.http.client().get(&url).send())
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

        let mut guard = self.cache.lock().await;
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
