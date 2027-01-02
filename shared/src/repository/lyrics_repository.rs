use crate::api::lyrics::lyrics_client::{LyricsClient, LyricsQuery};
use crate::api::lyrics::lyrics_error::LyricsError;
use crate::api::lyrics::lyrics_utils;
use crate::model::lyrics::{LyricsProviderKind, LyricsResult, LyricsTimingKind, MlxDocument};
use crate::model::models::{LyricLine, LyricsData, Track};
use crate::network::http_client_provider::HttpClientProvider;
use innertube_rs::Innertube;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{RwLock, Semaphore};

pub const PROVIDER_TIMEOUT_MS: u64 = 10_000;
pub const PROVIDER_RESULTS_CONCURRENCY: usize = 12;
pub const NEGATIVE_CACHE_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;
const LYRICS_NOT_FOUND_MARKER: &str = "LYRICS_NOT_FOUND";
const MAX_SONGWRITERS_CACHE: usize = 100;

#[derive(Debug, Clone)]
enum CacheEntry {
    Hit {
        result: LyricsResult,
        lookup_key: String,
    },
    Miss {
        lookup_key: String,
        expires_at_ms: u64,
    },
}

#[derive(Debug, Clone)]
pub struct RepositoryConfig {
    pub preferred_providers: Vec<LyricsProviderKind>,
    pub prefer_word_synced: bool,
    pub enable_lrclib: bool,
    pub is_video_context: bool,
}

impl Default for RepositoryConfig {
    fn default() -> Self {
        Self {
            preferred_providers: vec![
                LyricsProviderKind::BetterLyrics,
                LyricsProviderKind::Unison,
                LyricsProviderKind::SimpMusic,
                LyricsProviderKind::YouTube,
                LyricsProviderKind::LrcLib,
                LyricsProviderKind::KuGou,
            ],
            prefer_word_synced: true,
            enable_lrclib: true,
            is_video_context: false,
        }
    }
}

pub struct LyricsRepository {
    http: HttpClientProvider,
    cache: RwLock<HashMap<String, CacheEntry>>,
    user_stashed: RwLock<HashMap<String, LyricsResult>>,
    songwriters_cache: RwLock<(VecDeque<String>, HashMap<String, Vec<String>>)>,
}

impl Default for LyricsRepository {
    fn default() -> Self {
        Self::new(HttpClientProvider::standalone())
    }
}

impl LyricsRepository {
    pub fn new(http: HttpClientProvider) -> Self {
        Self {
            http,
            cache: RwLock::new(HashMap::new()),
            user_stashed: RwLock::new(HashMap::new()),
            songwriters_cache: RwLock::new((VecDeque::new(), HashMap::new())),
        }
    }

    pub fn automatic_lyrics_providers(config: &RepositoryConfig) -> Vec<LyricsProviderKind> {
        config
            .preferred_providers
            .iter()
            .copied()
            .filter(|&p| p != LyricsProviderKind::Auto && p != LyricsProviderKind::User)
            .filter(|&p| config.enable_lrclib || p != LyricsProviderKind::LrcLib)
            .filter(|&p| config.is_video_context || p != LyricsProviderKind::SimpMusic)
            .collect()
    }

    pub fn usable_provider_lyrics(result: &LyricsResult) -> bool {
        let raw = result.raw_lyrics.trim();
        if raw.is_empty() || raw == LYRICS_NOT_FOUND_MARKER {
            return false;
        }
        if let Some(doc) = &result.document {
            if doc.lines.is_empty() {
                return false;
            }
            let has_non_blank = doc.lines.iter().any(|l| !l.text.trim().is_empty());
            if !has_non_blank {
                return false;
            }
            // Reject obvious placeholder lines
            if doc.lines.iter().all(|l| is_placeholder_line(&l.text)) {
                return false;
            }
        }
        true
    }

    pub fn prefers_lyrics(
        candidate: &LyricsResult,
        existing: &LyricsResult,
        providers_order: &[LyricsProviderKind],
        prefer_word_synced: bool,
    ) -> bool {
        if candidate.provider == LyricsProviderKind::User
            && existing.provider != LyricsProviderKind::User
        {
            return true;
        }
        if existing.provider == LyricsProviderKind::User
            && candidate.provider != LyricsProviderKind::User
        {
            return false;
        }

        if prefer_word_synced {
            let c_word = candidate.timing_kind == LyricsTimingKind::WordSynced;
            let e_word = existing.timing_kind == LyricsTimingKind::WordSynced;
            if c_word != e_word {
                return c_word;
            }
        }

        if candidate.is_synced != existing.is_synced {
            return candidate.is_synced;
        }

        let c_rank = providers_order
            .iter()
            .position(|&p| p == candidate.provider)
            .unwrap_or(usize::MAX);
        let e_rank = providers_order
            .iter()
            .position(|&p| p == existing.provider)
            .unwrap_or(usize::MAX);
        if c_rank != e_rank {
            return c_rank < e_rank;
        }

        timing_rank(candidate.timing_kind) > timing_rank(existing.timing_kind)
    }

    pub async fn get_lyrics(
        &self,
        yt: Option<&Innertube>,
        track: &Track,
        config: &RepositoryConfig,
        skip_cache: bool,
    ) -> Result<Option<LyricsResult>, LyricsError> {
        let lookup_key = serialize_lookup_key(track, config);

        if let Some(user) = self.user_stashed.read().await.get(&track.video_id).cloned() {
            return Ok(Some(user));
        }

        if !skip_cache {
            if let Some(entry) = self.cache.read().await.get(&track.video_id).cloned() {
                match entry {
                    CacheEntry::Hit {
                        result,
                        lookup_key: key,
                    } if key == lookup_key || self.http.offline_guard().is_blocked() => {
                        return Ok(Some(result));
                    }
                    CacheEntry::Miss {
                        lookup_key: key,
                        expires_at_ms,
                    } if key == lookup_key && now_ms() < expires_at_ms => {
                        return Ok(None);
                    }
                    _ => {}
                }
            }
        } else {
            let mut guard = self.cache.write().await;
            if matches!(guard.get(&track.video_id), Some(CacheEntry::Miss { .. })) {
                guard.remove(&track.video_id);
            }
        }

        if self.http.offline_guard().is_blocked() {
            return Ok(None);
        }

        let providers = Self::automatic_lyrics_providers(config);
        if providers.is_empty() {
            return Ok(None);
        }

        let query = LyricsQuery {
            video_id: (!track.video_id.is_empty()).then(|| track.video_id.clone()),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: None,
            duration_ms: track.duration.map(|d| d.as_millis() as i64),
            is_video_context: config.is_video_context,
            single_attempt: false,
        };

        let client = LyricsClient::new(yt, &self.http);
        let mut best: Option<LyricsResult> = None;
        let mut had_failure = false;

        for (idx, &provider) in providers.iter().enumerate() {
            let res = tokio::time::timeout(
                Duration::from_millis(PROVIDER_TIMEOUT_MS),
                client.get_lyrics(provider, &query),
            )
            .await;

            match res {
                Ok(Ok(Some(candidate))) if Self::usable_provider_lyrics(&candidate) => {
                    if !candidate.songwriters.is_empty() {
                        self.record_songwriters(&track.video_id, &candidate.songwriters)
                            .await;
                    }
                    let replace = best.as_ref().is_none_or(|prev| {
                        Self::prefers_lyrics(&candidate, prev, &providers, config.prefer_word_synced)
                    });
                    if replace {
                        best = Some(candidate.clone());
                    }
                    let meets_pref = !config.prefer_word_synced
                        || candidate.timing_kind == LyricsTimingKind::WordSynced;
                    if idx == 0 && meets_pref {
                        break;
                    }
                    if candidate.is_synced && meets_pref {
                        break;
                    }
                }
                Ok(Ok(_)) => {}
                Ok(Err(_)) | Err(_) => {
                    had_failure = true;
                }
            }
        }

        if let Some(ref found) = best {
            self.cache_lyrics_if_unchanged(
                &track.video_id,
                found.clone(),
                &lookup_key,
                &providers,
                config.prefer_word_synced,
            )
            .await;
        } else if !had_failure {
            let mut guard = self.cache.write().await;
            guard.insert(
                track.video_id.clone(),
                CacheEntry::Miss {
                    lookup_key,
                    expires_at_ms: now_ms().saturating_add(NEGATIVE_CACHE_TTL_MS),
                },
            );
        }

        Ok(best)
    }

    pub async fn get_provider_results(
        &self,
        yt: Option<&Innertube>,
        track: &Track,
        config: &RepositoryConfig,
    ) -> Vec<LyricsResult> {
        let providers: Vec<LyricsProviderKind> = [
            LyricsProviderKind::BetterLyrics,
            LyricsProviderKind::Unison,
            LyricsProviderKind::SimpMusic,
            LyricsProviderKind::YouTube,
            LyricsProviderKind::LrcLib,
            LyricsProviderKind::KuGou,
        ]
        .into_iter()
        .filter(|&p| config.enable_lrclib || p != LyricsProviderKind::LrcLib)
        .collect();

        let query = Arc::new(LyricsQuery {
            video_id: (!track.video_id.is_empty()).then(|| track.video_id.clone()),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: None,
            duration_ms: track.duration.map(|d| d.as_millis() as i64),
            is_video_context: config.is_video_context,
            single_attempt: true,
        });

        let sem = Arc::new(Semaphore::new(PROVIDER_RESULTS_CONCURRENCY));
        let mut handles = Vec::new();
        for provider in providers {
            let permit = Arc::clone(&sem);
            let q = Arc::clone(&query);
            let http = self.http.clone();
            handles.push(async move {
                let client = LyricsClient::new(yt, &http);
                let _guard = permit.acquire().await.ok()?;
                tokio::time::timeout(
                    Duration::from_millis(PROVIDER_TIMEOUT_MS),
                    client.get_lyrics_results(provider, &q),
                )
                .await
                .ok()?
                .ok()
            });
        }

        let mut out = Vec::new();
        if let Some(user) = self.user_stashed.read().await.get(&track.video_id).cloned() {
            out.push(user);
        }
        // Run concurrently via futures join
        for provider_res in join_all_results(handles).await {
            for r in provider_res {
                if Self::usable_provider_lyrics(&r) {
                    out.push(r);
                }
            }
        }
        out
    }

    pub async fn select_provider_result(&self, video_id: &str, result: LyricsResult) {
        let mut cache = self.cache.write().await;
        if let Some(CacheEntry::Hit { result: prev, .. }) = cache.get(video_id) {
            if prev.provider == LyricsProviderKind::User
                && result.provider != LyricsProviderKind::User
            {
                self.user_stashed
                    .write()
                    .await
                    .insert(video_id.to_string(), prev.clone());
            }
        }
        cache.insert(
            video_id.to_string(),
            CacheEntry::Hit {
                result,
                lookup_key: "manual".to_string(),
            },
        );
    }

    async fn cache_lyrics_if_unchanged(
        &self,
        video_id: &str,
        candidate: LyricsResult,
        lookup_key: &str,
        providers: &[LyricsProviderKind],
        prefer_word_synced: bool,
    ) {
        let mut cache = self.cache.write().await;
        if let Some(CacheEntry::Hit { result: existing, .. }) = cache.get(video_id) {
            if !Self::prefers_lyrics(&candidate, existing, providers, prefer_word_synced) {
                return;
            }
        }
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(
            video_id.to_string(),
            CacheEntry::Hit {
                result: candidate,
                lookup_key: lookup_key.to_string(),
            },
        );
    }

    async fn record_songwriters(&self, video_id: &str, writers: &[String]) {
        if video_id.is_empty() || writers.is_empty() {
            return;
        }
        let mut guard = self.songwriters_cache.write().await;
        let (order, map) = &mut *guard;
        if !map.contains_key(video_id) {
            if order.len() >= MAX_SONGWRITERS_CACHE {
                if let Some(old) = order.pop_front() {
                    map.remove(&old);
                }
            }
            order.push_back(video_id.to_string());
        }
        map.insert(video_id.to_string(), writers.to_vec());
    }

    /// Strips bundled mismatched translations while preserving user-provided lines.
    pub fn with_usable_translations(doc: &mut MlxDocument, provider: LyricsProviderKind) {
        if provider == LyricsProviderKind::User {
            return;
        }
        for line in &mut doc.lines {
            if let Some(tr) = &line.translation {
                if tr.trim() == line.text.trim() {
                    line.translation = None;
                }
            }
        }
    }
}

async fn join_all_results<F>(futs: Vec<F>) -> Vec<Vec<LyricsResult>>
where
    F: std::future::Future<Output = Option<Vec<LyricsResult>>>,
{
    let mut out = Vec::with_capacity(futs.len());
    for f in futs {
        if let Some(v) = f.await {
            out.push(v);
        }
    }
    out
}

fn timing_rank(kind: LyricsTimingKind) -> u8 {
    match kind {
        LyricsTimingKind::Unsynced => 0,
        LyricsTimingKind::LineSynced => 1,
        LyricsTimingKind::WordSynced => 2,
    }
}

fn is_placeholder_line(text: &str) -> bool {
    let lower = text.trim().trim_end_matches(['.', '!']).to_lowercase();
    let has_prefix = lower.starts_with("test ")
        || lower.starts_with("sample ")
        || lower.starts_with("placeholder ");
    has_prefix && (lower.contains("line") || lower.contains("lyric"))
}

fn serialize_lookup_key(track: &Track, config: &RepositoryConfig) -> String {
    format!(
        "{}|{}|{}|lrclib={}|word={}",
        track.video_id,
        track.title,
        track.artist,
        config.enable_lrclib,
        config.prefer_word_synced
    )
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Converts a `LyricsResult` into MetroRust's UI `LyricsData` payload.
pub fn to_ui_lyrics_data(res: &LyricsResult) -> LyricsData {
    let lines = if let Some(doc) = &res.document {
        doc.lines
            .iter()
            .map(|l| LyricLine {
                text: l.text.clone(),
                time_ms: if res.is_synced { Some(l.time) } else { None },
            })
            .collect()
    } else {
        lyrics_utils::parse_lyrics(&res.raw_lyrics, true)
            .into_iter()
            .map(|l| LyricLine {
                text: l.text,
                time_ms: if res.is_synced { Some(l.time) } else { None },
            })
            .collect()
    };

    let source = match (&res.curator, res.timing_kind) {
        (Some(cur), LyricsTimingKind::WordSynced) => {
            format!("{} • Word-Synced • {}", res.provider_name, cur)
        }
        (Some(cur), LyricsTimingKind::LineSynced) => {
            format!("{} • Synced • {}", res.provider_name, cur)
        }
        (None, LyricsTimingKind::WordSynced) => format!("{} (Word-Synced)", res.provider_name),
        (None, LyricsTimingKind::LineSynced) => format!("{} (Synced)", res.provider_name),
        (Some(cur), LyricsTimingKind::Unsynced) => format!("{} • {}", res.provider_name, cur),
        (None, LyricsTimingKind::Unsynced) => res.provider_name.clone(),
    };

    LyricsData {
        lines,
        is_synced: res.is_synced,
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_ranking_prefers_word_synced_then_synced() {
        let order = vec![
            LyricsProviderKind::BetterLyrics,
            LyricsProviderKind::LrcLib,
            LyricsProviderKind::YouTube,
        ];
        let yt_plain = LyricsResult {
            provider: LyricsProviderKind::YouTube,
            provider_name: "YouTube Music".into(),
            raw_lyrics: "hello".into(),
            document: None,
            is_synced: false,
            timing_kind: LyricsTimingKind::Unsynced,
            songwriters: vec![],
            curator: None,
        };
        let lrclib_word = LyricsResult {
            provider: LyricsProviderKind::LrcLib,
            provider_name: "LRCLIB".into(),
            raw_lyrics: "hello".into(),
            document: None,
            is_synced: true,
            timing_kind: LyricsTimingKind::WordSynced,
            songwriters: vec![],
            curator: None,
        };
        assert!(LyricsRepository::prefers_lyrics(
            &lrclib_word,
            &yt_plain,
            &order,
            true
        ));
    }
}
