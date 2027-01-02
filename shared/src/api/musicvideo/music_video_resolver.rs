use crate::api::musicvideo::music_video_counterpart::{
    CounterpartPositionMap, CounterpartResolutionSource, MusicVideoCounterpart,
};
use crate::api::musicvideo::music_video_matcher::MusicVideoMatcher;
use crate::model::models::{SongItem, YTItem};
use std::collections::HashMap;
use std::future::Future;
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub enum MusicVideoResult {
    Found {
        video_id: String,
        position_map: Option<CounterpartPositionMap>,
        source: CounterpartResolutionSource,
        target_song: Option<SongItem>,
    },
    NotFound,
    Error,
}

#[derive(Debug, Clone)]
pub enum MusicTrackResult {
    Found {
        song: SongItem,
        position_map: Option<CounterpartPositionMap>,
        source: CounterpartResolutionSource,
    },
    NotFound,
    Error,
}

pub struct MusicVideoResolver {
    cache: Mutex<HashMap<String, Option<MusicVideoCounterpart>>>,
}

impl Default for MusicVideoResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl MusicVideoResolver {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub async fn evict(&self, song_id: &str) {
        self.cache.lock().await.remove(song_id);
    }

    pub async fn clear(&self) {
        self.cache.lock().await.clear();
    }

    pub async fn resolve_music_video<FL, FLC, FS, FSC, EL, ES>(
        &self,
        song: &SongItem,
        counterpart_lookup: FL,
        search_videos: FS,
    ) -> MusicVideoResult
    where
        FL: FnOnce(&SongItem) -> FLC,
        FLC: Future<Output = Result<Option<MusicVideoCounterpart>, EL>>,
        FS: FnOnce(String) -> FSC,
        FSC: Future<Output = Result<Vec<YTItem>, ES>>,
    {
        if song.is_video_song() {
            return MusicVideoResult::Found {
                video_id: song.id.clone(),
                position_map: None,
                source: CounterpartResolutionSource::Authoritative,
                target_song: Some(song.clone()),
            };
        }

        if let Some(cached) = self.cache.lock().await.get(&song.id).cloned() {
            return match cached {
                Some(cp) => MusicVideoResult::Found {
                    video_id: cp.target_video_id,
                    position_map: cp.position_map,
                    source: CounterpartResolutionSource::Authoritative,
                    target_song: cp.target_song,
                },
                None => MusicVideoResult::NotFound,
            };
        }

        if let Ok(Some(cp)) = counterpart_lookup(song).await {
            self.cache.lock().await.insert(song.id.clone(), Some(cp.clone()));
            return MusicVideoResult::Found {
                video_id: cp.target_video_id,
                position_map: cp.position_map,
                source: CounterpartResolutionSource::Authoritative,
                target_song: cp.target_song,
            };
        }

        let query = format!("{} {}", song.artist, song.title).trim().to_string();
        match search_videos(query).await {
            Ok(items) => {
                if let Some(matched) = MusicVideoMatcher::find_best_match(song, &items) {
                    let cp = MusicVideoCounterpart {
                        source_video_id: song.id.clone(),
                        target_video_id: matched.id.clone(),
                        target_music_video_type: matched.music_video_type.clone(),
                        position_map: None,
                        target_song: Some(matched.clone()),
                    };
                    self.cache.lock().await.insert(song.id.clone(), Some(cp));
                    MusicVideoResult::Found {
                        video_id: matched.id.clone(),
                        position_map: None,
                        source: CounterpartResolutionSource::Heuristic,
                        target_song: Some(matched),
                    }
                } else {
                    self.cache.lock().await.insert(song.id.clone(), None);
                    MusicVideoResult::NotFound
                }
            }
            Err(_) => MusicVideoResult::Error,
        }
    }
}
