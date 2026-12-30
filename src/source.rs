use crate::models::Track;
use innertube_rs::models::music::{MusicHomeItem, MusicSearchFilter, MusicTrackItem};
use innertube_rs::{FormatFilter, FormatType, Innertube, QualityPreference};
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use stream_download::http::reqwest::Client as ReqwestClient;
use stream_download::http::{Client, HttpStream, RANGE_HEADER_KEY, format_range_header_bytes};
use stream_download::source::{DecodeError, SourceStream};
use stream_download::storage::temp::TempStorageProvider;
use stream_download::{Settings, StreamDownload};
use tokio::sync::RwLock;

const PREFETCH_BYTES: u64 = 32 * 1024;
const URL_EXPIRY_MARGIN_SECS: u64 = 300;
const FALLBACK_URL_TTL_SECS: u64 = 1800;
const MAX_CACHE_ENTRIES: usize = 128;

static SHARED_HTTP: OnceLock<ReqwestClient> = OnceLock::new();

fn shared_http() -> ReqwestClient {
    SHARED_HTTP
        .get_or_init(|| {
            ReqwestClient::builder()
                .pool_max_idle_per_host(6)
                .tcp_nodelay(true)
                .build()
                .unwrap_or_else(|_| ReqwestClient::create())
        })
        .clone()
}

/// Fetches raw bytes (used by the GUI to download album art over the shared HTTP pool).
pub async fn fetch_bytes(url: &str) -> Option<Vec<u8>> {
    let resp = shared_http().get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.bytes().await.ok().map(|b| b.to_vec())
}

pub struct AudioStream {
    pub reader: StreamDownload<TempStorageProvider>,
    #[allow(dead_code)]
    pub byte_len: Option<u64>,
    pub hint: &'static str,
}

#[derive(Clone)]
struct CachedUrl {
    url: String,
    expires_at_secs: u64,
}

#[derive(Debug)]
struct RangeClient(ReqwestClient);

impl Client for RangeClient {
    type Url = <ReqwestClient as Client>::Url;
    type Headers = <ReqwestClient as Client>::Headers;
    type Response = <ReqwestClient as Client>::Response;
    type Error = <ReqwestClient as Client>::Error;

    fn create() -> Self {
        Self(shared_http())
    }

    async fn get(&self, url: &Self::Url) -> Result<Self::Response, Self::Error> {
        self.0
            .get(url.clone())
            .header(RANGE_HEADER_KEY, format_range_header_bytes(0, None))
            .send()
            .await
    }

    async fn get_range(
        &self,
        url: &Self::Url,
        start: u64,
        end: Option<u64>,
    ) -> Result<Self::Response, Self::Error> {
        self.0
            .get(url.clone())
            .header(RANGE_HEADER_KEY, format_range_header_bytes(start, end))
            .send()
            .await
    }
}

pub struct YouTubeSource {
    yt: Innertube,
    home_cache: RwLock<Option<Vec<Track>>>,
    search_cache: RwLock<HashMap<String, Vec<Track>>>,
    url_cache: RwLock<HashMap<String, CachedUrl>>,
    meta_cache: RwLock<HashMap<String, Track>>,
}

impl YouTubeSource {
    pub async fn get_home_suggestions(
        &self,
        force_refresh: bool,
        limit: usize,
    ) -> Result<Vec<Track>, String> {
        if !force_refresh {
            if let Some(cached) = self.home_cache.read().await.as_ref() {
                eprintln!("[perf] ytm home: 0ms (cache hit)");
                return Ok(cached.iter().take(limit).cloned().collect());
            }
        }

        let t = Instant::now();
        let mut seen = HashSet::new();
        let mut tracks = Vec::new();

        // 1. Pull suggested songs from YouTube Music Home feed
        match self.yt.music().get_home().await {
            Ok(feed) => {
                for shelf in feed.shelves {
                    for item in shelf.tracks {
                        push_unique_track(&mut tracks, &mut seen, item);
                    }
                    for item in shelf.items {
                        if let MusicHomeItem::Track(track) = item {
                            push_unique_track(&mut tracks, &mut seen, track);
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("[warn] ytm get_home failed, falling back to explore: {e}");
            }
        }

        // 2. Top up from Explore top songs when unauthenticated Home has few track items
        if tracks.len() < limit {
            match self.yt.music().get_explore().await {
                Ok(explore) => {
                    for item in explore.top_songs {
                        push_unique_track(&mut tracks, &mut seen, item);
                    }
                    if tracks.len() < limit {
                        for item in explore.top_videos {
                            push_unique_track(&mut tracks, &mut seen, item);
                        }
                    }
                }
                Err(e) if tracks.is_empty() => {
                    return Err(format!("YouTube Music home suggestions failed: {e}"));
                }
                Err(e) => {
                    eprintln!("[warn] ytm get_explore fallback failed: {e}");
                }
            }
        }

        tracks.truncate(limit);
        eprintln!(
            "[perf] ytm home suggestions ({} tracks): {}ms",
            tracks.len(),
            t.elapsed().as_millis()
        );

        *self.home_cache.write().await = Some(tracks.clone());
        Ok(tracks)
    }
    pub async fn new() -> Result<Self, String> {
        let t = Instant::now();
        let yt = Innertube::new()
            .await
            .map_err(|e| format!("InnerTube init failed: {e}"))?;
        eprintln!("[perf] innertube init: {}ms", t.elapsed().as_millis());

        Ok(Self {
            yt,
            home_cache: RwLock::new(None),
            search_cache: RwLock::new(HashMap::new()),
            url_cache: RwLock::new(HashMap::new()),
            meta_cache: RwLock::new(HashMap::new()),
        })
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

    /// Fallback metadata fetch if a track is missing artist or duration.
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
        let _ = self.resolve_stream_url(&track.video_id).await;
    }

    pub async fn open_audio_stream(&self, video_id: &str) -> Result<AudioStream, String> {
        let (stream_url, from_cache) = self.resolve_stream_url(video_id).await?;

        match self.connect_stream(&stream_url).await {
            Ok(stream) => Ok(stream),
            Err(first_err) if from_cache => {
                self.url_cache.write().await.remove(video_id);
                let (fresh_url, _) = self.resolve_stream_url(video_id).await?;
                self.connect_stream(&fresh_url)
                    .await
                    .map_err(|e| format!("{first_err}; retry failed: {e}"))
            }
            Err(err) => Err(err),
        }
    }

    async fn resolve_stream_url(&self, video_id: &str) -> Result<(String, bool), String> {
        let now = now_unix_secs();
        if let Some(cached) = self.url_cache.read().await.get(video_id) {
            if now < cached.expires_at_secs {
                eprintln!("[perf] resolve [{video_id}]: 0ms (cache hit)");
                return Ok((cached.url.clone(), true));
            }
        }

        let t = Instant::now();
        let filter = FormatFilter {
            format_type: FormatType::AudioOnly,
            quality: QualityPreference::Highest,
            container: Some("mp4".to_string()),
        };

        let stream_url = self
            .yt
            .get_stream_url(video_id, &filter)
            .await
            .map_err(|e| format!("Stream URL error: {e}"))?;

        eprintln!("[perf] resolve [{video_id}]: {}ms", t.elapsed().as_millis());

        let expires_at_secs = parse_query_u64(&stream_url, "expire=")
            .map(|exp| exp.saturating_sub(URL_EXPIRY_MARGIN_SECS))
            .unwrap_or_else(|| now + FALLBACK_URL_TTL_SECS);

        let mut cache = self.url_cache.write().await;
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(
            video_id.to_string(),
            CachedUrl {
                url: stream_url.clone(),
                expires_at_secs,
            },
        );

        Ok((stream_url, false))
    }

    async fn connect_stream(&self, stream_url: &str) -> Result<AudioStream, String> {
        let byte_len = parse_query_u64(stream_url, "clen=");
        let parsed_url = stream_url
            .parse()
            .map_err(|e| format!("Invalid stream URL: {e}"))?;

        let t = Instant::now();
        let stream = HttpStream::<RangeClient>::create(parsed_url)
            .await
            .map_err(|e| format!("HTTP stream error: {e}"))?;

        let settings = Settings::default().prefetch_bytes(PREFETCH_BYTES);
        let reader = match StreamDownload::from_stream(
            stream,
            TempStorageProvider::new(),
            settings,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => return Err(format!("Download error: {}", e.decode_error().await)),
        };

        eprintln!(
            "[perf] stream open + {}KB prefetch: {}ms",
            PREFETCH_BYTES / 1024,
            t.elapsed().as_millis()
        );

        Ok(AudioStream {
            reader,
            byte_len,
            hint: "mp4",
        })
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

fn push_unique_track(tracks: &mut Vec<Track>, seen: &mut HashSet<String>, item: MusicTrackItem) {
    if !item.video_id.is_empty() && seen.insert(item.video_id.clone()) {
        tracks.push(track_from_music_item(item));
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

fn parse_query_u64(url: &str, prefix: &str) -> Option<u64> {
    url.split(['?', '&'])
        .find_map(|param| param.strip_prefix(prefix))
        .and_then(|val| val.parse().ok())
}