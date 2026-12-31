use crate::model::models::Track;
use crate::network::http_client_provider::shared_http;
use crate::playback::playback_failure::PlaybackFailure;
use crate::playback::playback_recovery_policy::{
    PlaybackRecoveryAction, PlaybackRecoveryBudget, PlaybackRecoveryPolicy,
};
use crate::youtube::playback::playback_event::PlaybackEventKind;
use crate::youtube::playback::playback_event_log::shared_playback_event_log;
use crate::youtube::strategy::client_health_tracker::ClientHealthTracker;
use innertube_rs::constants::clients;
use innertube_rs::models::music::{MusicHomeItem, MusicSearchFilter, MusicTrackItem};
use innertube_rs::{
    FormatFilter, FormatType, GetVideoInfoOptions, Innertube, QualityPreference,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, RwLock, oneshot};

const PREFETCH_BYTES: u64 = 32 * 1024;
const URL_EXPIRY_MARGIN_SECS: u64 = 300;
const FALLBACK_URL_TTL_SECS: u64 = 1800;
const MAX_CACHE_ENTRIES: usize = 128;
const MAX_CACHED_AUDIO_FILES: usize = 50;

static PART_NONCE: AtomicU64 = AtomicU64::new(1);

fn audio_cache_dir() -> PathBuf {
    crate::storage::app_cache_dir().join("audio")
}

fn audio_cache_path_with_ext(video_id: &str, ext: &str) -> Option<PathBuf> {
    if video_id.is_empty()
        || !video_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some(audio_cache_dir().join(format!("{video_id}.{ext}")))
}

fn prune_audio_cache() {
    let dir = audio_cache_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("m4a" | "webm")
            ) {
                return None;
            }
            let modified = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((path, modified))
        })
        .collect();

    if files.len() <= MAX_CACHED_AUDIO_FILES {
        return;
    }
    files.sort_by_key(|(_, mtime)| *mtime);
    let remove_count = files.len() - MAX_CACHED_AUDIO_FILES;
    for (path, _) in files.into_iter().take(remove_count) {
        let _ = fs::remove_file(path);
    }
}

struct DownloadState {
    written: u64,
    total: Option<u64>,
    done: bool,
    cancelled: bool,
    error: Option<String>,
}

struct DownloadInner {
    state: Mutex<DownloadState>,
    condvar: Condvar,
    done_notify: Notify,
    final_path: PathBuf,
}

#[derive(Clone)]
pub struct ActiveDownload {
    inner: Arc<DownloadInner>,
}

impl ActiveDownload {
    pub fn cancel(&self) {
        if let Ok(mut guard) = self.inner.state.lock() {
            guard.cancelled = true;
        }
        self.inner.condvar.notify_all();
        self.inner.done_notify.notify_waiters();
    }

    pub fn is_ready(&self) -> bool {
        self.inner
            .state
            .lock()
            .map(|g| g.done && g.error.is_none() && !g.cancelled)
            .unwrap_or(false)
    }

    pub async fn wait_ready(&self) -> Result<(PathBuf, u64), String> {
        loop {
            let notified = self.inner.done_notify.notified();
            {
                let guard = self
                    .inner
                    .state
                    .lock()
                    .map_err(|_| "Download state poisoned".to_string())?;
                if guard.done {
                    let len = fs::metadata(&self.inner.final_path)
                        .map(|m| m.len())
                        .unwrap_or(guard.written);
                    return Ok((self.inner.final_path.clone(), len));
                }
                if let Some(err) = &guard.error {
                    return Err(err.clone());
                }
                if guard.cancelled {
                    return Err("Download cancelled".into());
                }
            }
            notified.await;
        }
    }
}

pub struct StreamingFileReader {
    file: File,
    pos: u64,
    inner: Arc<DownloadInner>,
}

impl Read for StreamingFileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        let available = {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| io::Error::other("Download state poisoned"))?;

            loop {
                if guard.cancelled {
                    return Ok(0);
                }
                if guard.written > self.pos {
                    break guard.written - self.pos;
                }
                if guard.done {
                    return Ok(0);
                }
                if let Some(err) = &guard.error {
                    return Err(io::Error::other(err.clone()));
                }
                let (next_guard, _) = self
                    .inner
                    .condvar
                    .wait_timeout(guard, Duration::from_millis(250))
                    .map_err(|_| io::Error::other("Download condvar poisoned"))?;
                guard = next_guard;
            }
        };

        let to_read = buf.len().min(available as usize);
        let n = self.file.read(&mut buf[..to_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for StreamingFileReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => self
                .pos
                .checked_add_signed(delta)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Negative seek"))?,
            SeekFrom::End(delta) => {
                let total = self
                    .inner
                    .state
                    .lock()
                    .ok()
                    .and_then(|g| g.total)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::Unsupported, "Unknown stream length")
                    })?;
                total
                    .checked_add_signed(delta)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Negative seek"))?
            }
        };
        let new_pos = self.file.seek(SeekFrom::Start(target))?;
        self.pos = new_pos;
        Ok(new_pos)
    }
}

pub enum AudioStream {
    /// Complete local cache file: opens and seeks in ~2–10 ms.
    CachedFile {
        path: PathBuf,
        byte_len: u64,
        hint: &'static str,
    },
    /// Live streaming into the local cache: starts in ~200 ms and upgrades cleanly on seek.
    LiveStream {
        reader: StreamingFileReader,
        download: ActiveDownload,
        hint: &'static str,
    },
}

#[derive(Clone)]
struct CachedUrl {
    url: String,
    expires_at_secs: u64,
    client_name: &'static str,
    hint: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamClientProfile {
    client_name: &'static str,
    container: Option<&'static str>,
}

impl StreamClientProfile {
    fn is_tokenless(self) -> bool {
        !matches!(self.client_name, "WEB" | "WEB_REMIX" | "YTMUSIC")
    }
}

/// Ordered InnerTube player client + container profiles.
/// Tokenless unblocked clients (`VISIONOS`, `IOS`, `ANDROID_VR`, `ANDROID`) are ordered first;
/// `ClientHealthTracker` dynamically promotes the fastest working client on subsequent tracks.
const STREAM_PROFILES: &[StreamClientProfile] = &[
    StreamClientProfile {
        client_name: "VISIONOS",
        container: Some("mp4"),
    },
    StreamClientProfile {
        client_name: "IOS",
        container: Some("mp4"),
    },
    StreamClientProfile {
        client_name: "ANDROID_VR",
        container: Some("mp4"),
    },
    StreamClientProfile {
        client_name: "ANDROID",
        container: Some("mp4"),
    },
    StreamClientProfile {
        client_name: "VISIONOS",
        container: Some("webm"),
    },
    StreamClientProfile {
        client_name: "WEB",
        container: None,
    },
];

pub struct YouTubeSource {
    yt: Innertube,
    home_cache: RwLock<Option<Vec<Track>>>,
    search_cache: RwLock<HashMap<String, Vec<Track>>>,
    suggestions_cache: RwLock<HashMap<String, Vec<String>>>,
    url_cache: RwLock<HashMap<String, CachedUrl>>,
    meta_cache: RwLock<HashMap<String, Track>>,
    health_tracker: ClientHealthTracker,
}

impl YouTubeSource {
    pub async fn new() -> Result<Self, String> {
        let t = Instant::now();
        let yt = Innertube::new()
            .await
            .map_err(|e| format!("InnerTube init failed: {e}"))?;
        eprintln!("[perf] innertube init: {}ms", t.elapsed().as_millis());

        let _ = fs::create_dir_all(audio_cache_dir());

        Ok(Self {
            yt,
            home_cache: RwLock::new(None),
            search_cache: RwLock::new(HashMap::new()),
            suggestions_cache: RwLock::new(HashMap::new()),
            url_cache: RwLock::new(HashMap::new()),
            meta_cache: RwLock::new(HashMap::new()),
            health_tracker: ClientHealthTracker::new(),
        })
    }

    pub fn innertube(&self) -> &Innertube {
        &self.yt
    }

    pub fn cached_audio_file(&self, video_id: &str) -> Option<(PathBuf, u64)> {
        let (path, len, _) = self.cached_audio_file_with_hint(video_id)?;
        Some((path, len))
    }

    pub fn cached_audio_file_with_hint(
        &self,
        video_id: &str,
    ) -> Option<(PathBuf, u64, &'static str)> {
        for (ext, hint) in [("m4a", "mp4"), ("webm", "webm")] {
            if let Some(path) = audio_cache_path_with_ext(video_id, ext)
                && let Ok(meta) = fs::metadata(&path)
                && meta.len() >= crate::playback::audio_cache_reuse::MIN_REUSABLE_CACHED_AUDIO_BYTES
            {
                return Some((path, meta.len(), hint));
            }
        }
        None
    }

    pub async fn get_home_suggestions(
        &self,
        force_refresh: bool,
        seed_ids: Vec<String>,
    ) -> Result<Vec<Track>, String> {
        if !force_refresh {
            if let Some(cached) = self.home_cache.read().await.as_ref() {
                if !cached.is_empty() {
                    eprintln!("[perf] ytm home: 0ms (cache hit, {} tracks)", cached.len());
                    return Ok(cached.clone());
                }
            }
        }

        let t = Instant::now();

        // Fetch Home (+ continuations), Explore, and up to 2 personalized Radio seeds in parallel
        let home_fut = async {
            let mut shelf_tracks = Vec::new();
            let mut home_ok = false;
            match self.yt.music().get_home().await {
                Ok(feed) => {
                    home_ok = true;
                    let mut token = feed.continuation_token.clone();
                    for shelf in feed.shelves {
                        for item in shelf.tracks {
                            shelf_tracks.push(item);
                        }
                        for item in shelf.items {
                            if let MusicHomeItem::Track(track) = item {
                                shelf_tracks.push(track);
                            }
                        }
                    }
                    // Follow up to 2 continuation pages for a richer feed
                    for _ in 0..2 {
                        let Some(cont) = token else { break };
                        match self.yt.music().get_home_continuation(&cont).await {
                            Ok(next_feed) => {
                                token = next_feed.continuation_token;
                                for shelf in next_feed.shelves {
                                    for item in shelf.tracks {
                                        shelf_tracks.push(item);
                                    }
                                    for item in shelf.items {
                                        if let MusicHomeItem::Track(track) = item {
                                            shelf_tracks.push(track);
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                eprintln!("[warn] ytm get_home_continuation failed: {e}");
                                break;
                            }
                        }
                    }
                }
                Err(e) => {
                    eprintln!("[warn] ytm get_home failed: {e}");
                }
            }
            (home_ok, shelf_tracks)
        };

        let explore_fut = async { self.yt.music().get_explore().await };

        let seed0 = seed_ids.first().cloned();
        let seed1 = seed_ids.get(1).cloned();
        let radio0_fut = async {
            match seed0 {
                Some(id) => self.get_radio_tracks(&id, None, 20).await.ok().map(|(t, _)| t),
                None => None,
            }
        };
        let radio1_fut = async {
            match seed1 {
                Some(id) => self.get_radio_tracks(&id, None, 20).await.ok().map(|(t, _)| t),
                None => None,
            }
        };

        let ((home_ok, home_items), explore_res, radio0, radio1) =
            tokio::join!(home_fut, explore_fut, radio0_fut, radio1_fut);

        let mut seen: HashSet<String> = seed_ids.iter().cloned().collect();
        let mut tracks = Vec::new();

        // 1. Blend personalized radio picks first (interleaved from seeds)
        let r0 = radio0.unwrap_or_default();
        let r1 = radio1.unwrap_or_default();
        let max_r = r0.len().max(r1.len());
        for i in 0..max_r {
            if let Some(t) = r0.get(i) {
                if !t.video_id.is_empty() && !t.title.is_empty() && seen.insert(t.video_id.clone()) {
                    tracks.push(t.clone());
                }
            }
            if let Some(t) = r1.get(i) {
                if !t.video_id.is_empty() && !t.title.is_empty() && seen.insert(t.video_id.clone()) {
                    tracks.push(t.clone());
                }
            }
        }

        // 2. Add YouTube Music Home shelves + continuations
        for item in home_items {
            push_unique_track(&mut tracks, &mut seen, item);
        }

        // 3. Add Explore top songs & top videos
        let explore_ok = match explore_res {
            Ok(explore) => {
                for item in explore.top_songs {
                    push_unique_track(&mut tracks, &mut seen, item);
                }
                for item in explore.top_videos {
                    push_unique_track(&mut tracks, &mut seen, item);
                }
                true
            }
            Err(e) => {
                eprintln!("[warn] ytm get_explore failed: {e}");
                false
            }
        };

        if tracks.is_empty() && !home_ok && !explore_ok {
            return Err("YouTube Music home suggestions failed".to_string());
        }

        eprintln!(
            "[perf] ytm advanced home feed ({} tracks): {}ms",
            tracks.len(),
            t.elapsed().as_millis()
        );

        *self.home_cache.write().await = Some(tracks.clone());
        Ok(tracks)
    }

    pub async fn get_search_suggestions(
        &self,
        input: &str,
        limit: usize,
    ) -> Result<Vec<String>, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let key = trimmed.to_lowercase();
        if let Some(cached) = self.suggestions_cache.read().await.get(&key) {
            return Ok(cached.iter().take(limit).cloned().collect());
        }

        let t = Instant::now();
        let res = self
            .yt
            .music()
            .get_search_suggestions(trimmed)
            .await
            .map_err(|e| format!("Search suggestions failed: {e}"))?;

        let raw: Vec<String> = if !res.suggestions.is_empty() {
            res.suggestions
        } else {
            res.items.into_iter().map(|item| item.text).collect()
        };

        let mut seen = HashSet::new();
        let suggestions: Vec<String> = raw
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && seen.insert(s.to_lowercase()))
            .take(limit)
            .collect();

        eprintln!(
            "[perf] ytm suggestions '{}' ({}): {}ms",
            trimmed,
            suggestions.len(),
            t.elapsed().as_millis()
        );

        let mut cache = self.suggestions_cache.write().await;
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, suggestions.clone());

        Ok(suggestions)
    }

    pub async fn get_radio_tracks(
        &self,
        video_id: &str,
        continuation: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<Track>, Option<String>), String> {
        let t = Instant::now();
        let page = self
            .yt
            .music()
            .get_radio_page(video_id, continuation)
            .await
            .map_err(|e| format!("YouTube Music radio failed: {e}"))?;

        let mut seen = HashSet::new();
        seen.insert(video_id.to_string());

        let mut tracks = Vec::new();
        for item in page.tracks {
            push_unique_track(&mut tracks, &mut seen, item);
            if tracks.len() >= limit {
                break;
            }
        }

        eprintln!(
            "[perf] ytm radio [{}] ({} tracks): {}ms",
            video_id,
            tracks.len(),
            t.elapsed().as_millis()
        );

        Ok((tracks, page.continuation_token))
    }

    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, String> {
        let key = query.trim().to_lowercase();
        if let Some(cached) = self.search_cache.read().await.get(&key) {
            eprintln!("[perf] ytm search '{query}': 0ms (cache hit)");
            return Ok(cached.iter().take(limit).cloned().collect());
        }

        let t = Instant::now();
        let results = self
            .yt
            .music()
            .search(query, Some(MusicSearchFilter::Songs))
            .await
            .map_err(|e| format!("YouTube Music search failed: {e}"))?;

        let items = if !results.songs.is_empty() {
            results.songs
        } else {
            results.videos
        };

        let tracks: Vec<Track> = items
            .into_iter()
            .filter(|item| !item.video_id.is_empty())
            .map(track_from_music_item)
            .take(limit)
            .collect();

        eprintln!("[perf] ytm search '{query}': {}ms", t.elapsed().as_millis());

        let mut cache = self.search_cache.write().await;
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(key, tracks.clone());

        Ok(tracks)
    }

    pub async fn enrich_track(&self, track: &Track) -> Track {
        if let Some(cached) = self.meta_cache.read().await.get(&track.video_id) {
            return cached.clone();
        }

        let mut enriched = track.clone();
        if let Ok(info) = self.yt.get_video_info(&track.video_id).await {
            if let Some(details) = info.video_details {
                let title = details.title.to_string();
                if !title.is_empty() && enriched.title.is_empty() {
                    enriched.title = title;
                }
                if enriched.artist.is_empty() {
                    enriched.artist = details.author.to_string();
                }
                if enriched.duration.is_none() {
                    enriched.duration = details
                        .length_seconds
                        .to_string()
                        .parse::<u64>()
                        .ok()
                        .filter(|&secs| secs > 0)
                        .map(Duration::from_secs);
                }
            }
        }

        let mut cache = self.meta_cache.write().await;
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(track.video_id.clone(), enriched.clone());

        enriched
    }

    pub async fn prewarm(&self, track: &Track) {
        if self.cached_audio_file(&track.video_id).is_some() {
            return;
        }
        let _ = self.resolve_stream_url(&track.video_id).await;
    }

    pub async fn open_audio_stream(&self, video_id: &str) -> Result<AudioStream, String> {
        if let Some((path, byte_len, hint)) = self.cached_audio_file_with_hint(video_id) {
            eprintln!("[perf] disk cache hit [{video_id}] ({hint}): 0ms");
            return Ok(AudioStream::CachedFile {
                path,
                byte_len,
                hint,
            });
        }

        let ordered_profiles =
            self.health_tracker
                .order_candidates(STREAM_PROFILES, now_unix_millis(), |p| p.client_name);
        let mut profile_idx = 0usize;
        let mut budget = PlaybackRecoveryBudget::starting(now_unix_millis());
        let mut attempt = 0u32;
        let mut current_stream: Option<(String, &'static str, &'static str)> = None;

        loop {
            attempt += 1;
            let profile = ordered_profiles[profile_idx.min(ordered_profiles.len() - 1)];

            let (stream_url, client_name, hint) = match current_stream.take() {
                Some(cached) => cached,
                None => match self
                    .resolve_stream_url_for_profile(video_id, profile, profile_idx == 0)
                    .await
                {
                    Ok((resolved, _from_cache)) => resolved,
                    Err(err) => {
                        let now_ms = now_unix_millis();
                        let failure = PlaybackFailure::from_error(
                            "resolve_stream",
                            &err,
                            Some(video_id.to_string()),
                            0,
                        );
                        self.health_tracker.record_failure(
                            profile.client_name,
                            failure.category,
                            now_ms,
                        );
                        let decision = PlaybackRecoveryPolicy::decide(
                            failure.category,
                            budget,
                            now_ms,
                            profile.is_tokenless(),
                        );
                        budget = decision.budget;
                        if decision.action == PlaybackRecoveryAction::None {
                            return Err(err);
                        }
                        let switched_profile = profile_idx + 1 < ordered_profiles.len();
                        if switched_profile {
                            profile_idx += 1;
                        }
                        let mut details = BTreeMap::new();
                        details.insert("attempt".to_string(), attempt.to_string());
                        details.insert("client".to_string(), profile.client_name.to_string());
                        details.insert("category".to_string(), failure.category.as_str().to_string());
                        details.insert("action".to_string(), format!("{:?}", decision.action));
                        shared_playback_event_log().warn(
                            PlaybackEventKind::Recovery,
                            "Retrying stream resolution with fallback client profile",
                            Some(video_id),
                            details,
                            None,
                        );
                        if !switched_profile {
                            tokio::time::sleep(Duration::from_millis(350)).await;
                        }
                        continue;
                    }
                },
            };

            match self
                .connect_stream(video_id, &stream_url, client_name, hint)
                .await
            {
                Ok(stream) => {
                    self.health_tracker
                        .record_success(client_name, now_unix_millis());
                    return Ok(stream);
                }
                Err(err) => {
                    let now_ms = now_unix_millis();
                    let failure = PlaybackFailure::from_error(
                        "connect_stream",
                        &err,
                        Some(video_id.to_string()),
                        0,
                    );
                    self.health_tracker
                        .record_failure(client_name, failure.category, now_ms);
                    let decision = PlaybackRecoveryPolicy::decide(
                        failure.category,
                        budget,
                        now_ms,
                        profile.is_tokenless(),
                    );
                    budget = decision.budget;

                    let mut details = BTreeMap::new();
                    details.insert("attempt".to_string(), attempt.to_string());
                    details.insert("client".to_string(), client_name.to_string());
                    details.insert("category".to_string(), failure.category.as_str().to_string());
                    details.insert("action".to_string(), format!("{:?}", decision.action));
                    if let Some(code) = failure.http_status_code {
                        details.insert("httpStatus".to_string(), code.to_string());
                    }

                    if decision.action == PlaybackRecoveryAction::None {
                        shared_playback_event_log().error(
                            PlaybackEventKind::Stream,
                            "YouTubeSource",
                            &format!("Audio stream exhausted retries: {err}"),
                            None,
                        );
                        return Err(err);
                    }

                    shared_playback_event_log().warn(
                        PlaybackEventKind::Recovery,
                        "Recovering failed audio stream connection",
                        Some(video_id),
                        details,
                        None,
                    );

                    match decision.action {
                        PlaybackRecoveryAction::RetrySameUrl => {
                            current_stream = Some((stream_url, client_name, hint));
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                        PlaybackRecoveryAction::RefreshUrl
                        | PlaybackRecoveryAction::ReloadPlayerConfig
                        | PlaybackRecoveryAction::RetryClient
                        | PlaybackRecoveryAction::InvalidateNetwork
                        | PlaybackRecoveryAction::RefreshToken
                        | PlaybackRecoveryAction::RebuildRenderer => {
                            self.url_cache.write().await.remove(video_id);
                            let switched_profile = profile_idx + 1 < ordered_profiles.len();
                            if switched_profile {
                                profile_idx += 1;
                            } else {
                                tokio::time::sleep(Duration::from_millis(350)).await;
                            }
                        }
                        PlaybackRecoveryAction::None => return Err(err),
                    }
                }
            }
        }
    }

    async fn resolve_stream_url(&self, video_id: &str) -> Result<(String, bool), String> {
        let ordered =
            self.health_tracker
                .order_candidates(STREAM_PROFILES, now_unix_millis(), |p| p.client_name);
        let profile = ordered.first().copied().unwrap_or(STREAM_PROFILES[0]);
        let ((url, _, _), from_cache) = self
            .resolve_stream_url_for_profile(video_id, profile, true)
            .await?;
        Ok((url, from_cache))
    }

    async fn resolve_stream_url_for_profile(
        &self,
        video_id: &str,
        profile: StreamClientProfile,
        allow_cache: bool,
    ) -> Result<((String, &'static str, &'static str), bool), String> {
        let now = now_unix_secs();
        let now_ms = now_unix_millis();
        if allow_cache {
            if let Some(cached) = self.url_cache.read().await.get(video_id) {
                if now < cached.expires_at_secs
                    && !self.health_tracker.is_cooled_down(cached.client_name, now_ms)
                {
                    eprintln!(
                        "[perf] resolve [{video_id}] ({}): 0ms (cache hit)",
                        cached.client_name
                    );
                    return Ok(((cached.url.clone(), cached.client_name, cached.hint), true));
                }
            }
        }

        let t = Instant::now();
        let filter = FormatFilter {
            format_type: FormatType::AudioOnly,
            quality: QualityPreference::Highest,
            container: profile.container.map(str::to_string),
        };

        let stream_url = if profile.client_name == "WEB" {
            self.yt
                .get_stream_url(video_id, &filter)
                .await
                .map_err(|e| format!("Stream URL error: {e}"))?
        } else {
            let options = GetVideoInfoOptions {
                client: Some(profile.client_name.to_string()),
                ..Default::default()
            };
            let info = self
                .yt
                .get_basic_info(video_id, Some(&options))
                .await
                .map_err(|e| format!("Player info ({}) error: {e}", profile.client_name))?;
            info.get_stream_url(&filter, &self.yt.player.decipherer)
                .map_err(|e| format!("Stream URL ({}) error: {e}", profile.client_name))?
        };

        let hint = infer_container_hint(&stream_url, profile.container);

        eprintln!(
            "[perf] resolve [{video_id}] ({}/{}): {}ms",
            profile.client_name,
            profile.container.unwrap_or("any"),
            t.elapsed().as_millis()
        );

        let expires_at_secs = parse_query_u64(&stream_url, "expire=")
            .map(|exp| exp.saturating_sub(URL_EXPIRY_MARGIN_SECS))
            .unwrap_or_else(|| now + FALLBACK_URL_TTL_SECS);

        if allow_cache {
            let mut cache = self.url_cache.write().await;
            if cache.len() >= MAX_CACHE_ENTRIES {
                cache.clear();
            }
            cache.insert(
                video_id.to_string(),
                CachedUrl {
                    url: stream_url.clone(),
                    expires_at_secs,
                    client_name: profile.client_name,
                    hint,
                },
            );
        }

        Ok(((stream_url, profile.client_name, hint), false))
    }

    async fn connect_stream(
        &self,
        video_id: &str,
        stream_url: &str,
        client_name: &str,
        hint: &'static str,
    ) -> Result<AudioStream, String> {
        let t = Instant::now();
        let headers = stream_request_headers(client_name);
        let mut req = shared_http()
            .get(stream_url)
            .header("range", "bytes=0-")
            .header("user-agent", headers.user_agent);
        if let Some(origin) = headers.origin {
            req = req.header("origin", origin);
        }
        if let Some(referer) = headers.referer {
            req = req.header("referer", referer);
        }
        let mut resp = req
            .send()
            .await
            .map_err(|e| format!("HTTP stream error: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP stream status {}", resp.status()));
        }

        let total = resp
            .content_length()
            .or_else(|| parse_query_u64(stream_url, "clen="));

        let dir = audio_cache_dir();
        fs::create_dir_all(&dir).map_err(|e| format!("Cache dir error: {e}"))?;

        let nonce = PART_NONCE.fetch_add(1, Ordering::Relaxed);
        let ext = if hint == "webm" { "webm" } else { "m4a" };
        let final_path = audio_cache_path_with_ext(video_id, ext)
            .unwrap_or_else(|| dir.join(format!("track_{nonce}.{ext}")));
        let part_path = dir.join(format!("{video_id}.{nonce}.part"));

        let mut writer =
            File::create(&part_path).map_err(|e| format!("Cache file create error: {e}"))?;
        let read_file =
            File::open(&part_path).map_err(|e| format!("Cache file open error: {e}"))?;

        let inner = Arc::new(DownloadInner {
            state: Mutex::new(DownloadState {
                written: 0,
                total,
                done: false,
                cancelled: false,
                error: None,
            }),
            condvar: Condvar::new(),
            done_notify: Notify::new(),
            final_path: final_path.clone(),
        });

        let (prefetch_tx, prefetch_rx) = oneshot::channel::<Result<(), String>>();
        let bg_inner = Arc::clone(&inner);
        let bg_part = part_path.clone();

        tokio::spawn(async move {
            let mut prefetch_tx = Some(prefetch_tx);
            let mut written: u64 = 0;

            loop {
                if bg_inner
                    .state
                    .lock()
                    .map(|g| g.cancelled)
                    .unwrap_or(true)
                {
                    drop(writer);
                    let _ = fs::remove_file(&bg_part);
                    if let Some(tx) = prefetch_tx.take() {
                        let _ = tx.send(Err("Download cancelled".into()));
                    }
                    return;
                }

                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        if let Err(e) = writer.write_all(&chunk) {
                            let msg = format!("Cache write error: {e}");
                            drop(writer);
                            let _ = fs::remove_file(&bg_part);
                            if let Ok(mut g) = bg_inner.state.lock() {
                                g.error = Some(msg.clone());
                            }
                            bg_inner.condvar.notify_all();
                            bg_inner.done_notify.notify_waiters();
                            if let Some(tx) = prefetch_tx.take() {
                                let _ = tx.send(Err(msg));
                            }
                            return;
                        }

                        written += chunk.len() as u64;
                        if let Ok(mut g) = bg_inner.state.lock() {
                            g.written = written;
                        }
                        bg_inner.condvar.notify_all();

                        if written >= PREFETCH_BYTES {
                            if let Some(tx) = prefetch_tx.take() {
                                let _ = tx.send(Ok(()));
                            }
                        }
                    }
                    Ok(None) => {
                        let _ = writer.flush();
                        drop(writer);
                        if let Err(e) = fs::rename(&bg_part, &final_path) {
                            let _ = fs::remove_file(&bg_part);
                            if !final_path.exists() {
                                let msg = format!("Cache finalize error: {e}");
                                if let Ok(mut g) = bg_inner.state.lock() {
                                    g.error = Some(msg.clone());
                                }
                                bg_inner.condvar.notify_all();
                                bg_inner.done_notify.notify_waiters();
                                if let Some(tx) = prefetch_tx.take() {
                                    let _ = tx.send(Err(msg));
                                }
                                return;
                            }
                        }

                        if let Ok(mut g) = bg_inner.state.lock() {
                            g.total = Some(written);
                            g.done = true;
                        }
                        bg_inner.condvar.notify_all();
                        bg_inner.done_notify.notify_waiters();
                        if let Some(tx) = prefetch_tx.take() {
                            let _ = tx.send(Ok(()));
                        }
                        prune_audio_cache();
                        return;
                    }
                    Err(e) => {
                        let msg = format!("Download error: {e}");
                        drop(writer);
                        let _ = fs::remove_file(&bg_part);
                        if let Ok(mut g) = bg_inner.state.lock() {
                            g.error = Some(msg.clone());
                        }
                        bg_inner.condvar.notify_all();
                        bg_inner.done_notify.notify_waiters();
                        if let Some(tx) = prefetch_tx.take() {
                            let _ = tx.send(Err(msg));
                        }
                        return;
                    }
                }
            }
        });

        match prefetch_rx.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err("Stream task exited before prefetch".into()),
        }

        eprintln!(
            "[perf] stream open + {}KB prefetch: {}ms",
            PREFETCH_BYTES / 1024,
            t.elapsed().as_millis()
        );

        let reader = StreamingFileReader {
            file: read_file,
            pos: 0,
            inner: Arc::clone(&inner),
        };

        Ok(AudioStream::LiveStream {
            reader,
            download: ActiveDownload { inner },
            hint,
        })
    }
}

fn push_unique_track(tracks: &mut Vec<Track>, seen: &mut HashSet<String>, item: MusicTrackItem) {
    if !item.video_id.is_empty() && seen.insert(item.video_id.clone()) {
        tracks.push(track_from_music_item(item));
    }
}

fn track_from_music_item(item: MusicTrackItem) -> Track {
    let artist = item
        .artists
        .into_iter()
        .map(|a| a.name)
        .collect::<Vec<_>>()
        .join(", ");

    let duration = item
        .duration_ms
        .filter(|&ms| ms > 0)
        .map(Duration::from_millis)
        .or_else(|| item.duration.as_deref().and_then(parse_duration_str));

    let thumbnail_url = item.thumbnail.map(|url| upscale_thumbnail(&url));

    Track {
        video_id: item.video_id,
        title: item.title,
        artist,
        duration,
        thumbnail_url,
    }
}

fn parse_duration_str(s: &str) -> Option<Duration> {
    let parts: Vec<u64> = s
        .trim()
        .split(':')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;

    let secs = match parts.as_slice() {
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => return None,
    };
    (secs > 0).then(|| Duration::from_secs(secs))
}

fn upscale_thumbnail(url: &str) -> String {
    if let Some((base, _)) = url.split_once("=w") {
        format!("{base}=w544-h544-l90-rj")
    } else {
        url.to_string()
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_query_u64(url: &str, prefix: &str) -> Option<u64> {
    url.split(['?', '&'])
        .find_map(|param| param.strip_prefix(prefix))
        .and_then(|val| val.parse().ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StreamRequestHeaders {
    user_agent: &'static str,
    origin: Option<&'static str>,
    referer: Option<&'static str>,
}

fn stream_request_headers(client_name: &str) -> StreamRequestHeaders {
    match client_name {
        "ANDROID_VR" => StreamRequestHeaders {
            user_agent: clients::ANDROID_VR_USER_AGENT,
            origin: None,
            referer: None,
        },
        "IOS" => StreamRequestHeaders {
            user_agent: clients::IOS_USER_AGENT,
            origin: None,
            referer: None,
        },
        "ANDROID" => StreamRequestHeaders {
            user_agent: clients::ANDROID_USER_AGENT,
            origin: None,
            referer: None,
        },
        "VISIONOS" => StreamRequestHeaders {
            user_agent: clients::VISIONOS_USER_AGENT,
            origin: None,
            referer: None,
        },
        _ => StreamRequestHeaders {
            user_agent: clients::WEB_USER_AGENT,
            origin: Some("https://www.youtube.com"),
            referer: Some("https://www.youtube.com/"),
        },
    }
}

fn infer_container_hint(stream_url: &str, requested: Option<&str>) -> &'static str {
    if stream_url.contains("mime=audio%2Fwebm") || stream_url.contains("mime=audio/webm") {
        "webm"
    } else if requested == Some("webm")
        && !(stream_url.contains("mime=audio%2Fmp4") || stream_url.contains("mime=audio/mp4"))
    {
        "webm"
    } else {
        "mp4"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_request_headers_match_client_profile() {
        let vr = stream_request_headers("ANDROID_VR");
        assert_eq!(vr.user_agent, clients::ANDROID_VR_USER_AGENT);
        assert_eq!(vr.origin, None);

        let ios = stream_request_headers("IOS");
        assert_eq!(ios.user_agent, clients::IOS_USER_AGENT);
        assert_eq!(ios.referer, None);

        let android = stream_request_headers("ANDROID");
        assert_eq!(android.user_agent, clients::ANDROID_USER_AGENT);

        let vision = stream_request_headers("VISIONOS");
        assert_eq!(vision.user_agent, clients::VISIONOS_USER_AGENT);

        let web = stream_request_headers("WEB");
        assert_eq!(web.user_agent, clients::WEB_USER_AGENT);
        assert_eq!(web.origin, Some("https://www.youtube.com"));
        assert_eq!(web.referer, Some("https://www.youtube.com/"));
    }

    #[test]
    fn infer_container_hint_prefers_stream_mime() {
        assert_eq!(
            infer_container_hint("https://rr1---sn.googlevideo.com/videoplayback?mime=audio%2Fwebm", Some("mp4")),
            "webm"
        );
        assert_eq!(
            infer_container_hint("https://rr1---sn.googlevideo.com/videoplayback?mime=audio%2Fmp4", None),
            "mp4"
        );
    }
}