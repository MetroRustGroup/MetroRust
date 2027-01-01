use crate::model::models::SongItem;
use crate::model::radio_queue_page::{RadioQueuePage, vary_radio_recommendations};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use tokio::sync::Mutex;

pub struct RadioRecommendationHistory {
    recent_ids: Mutex<Vec<String>>,
}

impl Default for RadioRecommendationHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl RadioRecommendationHistory {
    pub fn new() -> Self {
        Self {
            recent_ids: Mutex::new(Vec::new()),
        }
    }

    pub async fn remember(&self, songs: &[SongItem]) {
        let mut seen = HashSet::new();
        let ids: Vec<String> = songs
            .iter()
            .map(|s| &s.id)
            .filter(|id| !id.is_empty() && seen.insert((*id).clone()))
            .cloned()
            .collect();
        if ids.is_empty() {
            return;
        }
        let id_set: HashSet<&String> = ids.iter().collect();
        let mut guard = self.recent_ids.lock().await;
        guard.retain(|existing| !id_set.contains(existing));
        guard.extend(ids);
        if guard.len() > 500 {
            let drop_count = guard.len() - 500;
            guard.drain(0..drop_count);
        }
    }

    pub async fn select<F, Fut>(
        &self,
        first_page: RadioQueuePage,
        classic: bool,
        filter: impl Fn(&[SongItem]) -> Vec<SongItem>,
        is_current: impl Fn() -> bool,
        mut load_more: F,
    ) -> Option<RadioQueuePage>
    where
        F: FnMut(String) -> Fut,
        Fut: Future<Output = Result<RadioQueuePage, String>>,
    {
        if classic {
            let mut seen_continuations = HashSet::new();
            let mut page = first_page.clone();
            let mut continuation = None;
            for page_idx in 0..10 {
                if !is_current() {
                    return None;
                }
                let mut seen_songs = HashSet::new();
                let eligible: Vec<SongItem> = filter(&page.songs)
                    .into_iter()
                    .filter(|s| !s.id.is_empty() && seen_songs.insert(s.id.clone()))
                    .collect();
                continuation = page
                    .continuation
                    .take()
                    .filter(|c| seen_continuations.insert(c.clone()));
                if !eligible.is_empty() {
                    return Some(RadioQueuePage {
                        songs: eligible,
                        chips: first_page.chips,
                        continuation,
                    });
                }
                if page_idx == 9 {
                    break;
                }
                let Some(token) = continuation.clone() else {
                    break;
                };
                match load_more(token).await {
                    Ok(next_page) => page = next_page,
                    Err(_) => break,
                }
            }
            if !is_current() {
                return None;
            }
            return Some(RadioQueuePage {
                songs: Vec::new(),
                chips: first_page.chips,
                continuation,
            });
        }

        let previous: HashMap<String, usize> = {
            let guard = self.recent_ids.lock().await;
            guard
                .iter()
                .enumerate()
                .map(|(i, id)| (id.clone(), i))
                .collect()
        };

        let mut seen_continuations = HashSet::new();
        let mut page = first_page.clone();
        let mut fallback = Vec::new();
        let mut continuation = None;
        let mut repeated_pages = 0;

        for page_idx in 0..10 {
            if !is_current() {
                return None;
            }
            let mut seen_songs = HashSet::new();
            let eligible: Vec<SongItem> = filter(&page.songs)
                .into_iter()
                .filter(|s| !s.id.is_empty() && seen_songs.insert(s.id.clone()))
                .collect();
            let fresh: Vec<SongItem> = eligible
                .iter()
                .filter(|s| !previous.contains_key(&s.id))
                .cloned()
                .collect();
            continuation = page
                .continuation
                .take()
                .filter(|c| seen_continuations.insert(c.clone()));
            if !fresh.is_empty() {
                return Some(RadioQueuePage {
                    songs: vary_radio_recommendations(fresh, false),
                    chips: first_page.chips,
                    continuation,
                });
            }
            if fallback.is_empty() {
                fallback = eligible;
            }
            if !fallback.is_empty() {
                repeated_pages += 1;
            }
            let Some(token) = continuation.clone() else {
                break;
            };
            if repeated_pages == 3 || page_idx == 9 {
                break;
            }
            match load_more(token).await {
                Ok(next_page) => page = next_page,
                Err(_) => break,
            }
        }

        if !is_current() {
            return None;
        }
        let mut sorted_fallback = vary_radio_recommendations(filter(&fallback), false);
        sorted_fallback.sort_by_key(|s| previous.get(&s.id).copied().unwrap_or(0));
        Some(RadioQueuePage {
            songs: sorted_fallback,
            chips: first_page.chips,
            continuation,
        })
    }
}
