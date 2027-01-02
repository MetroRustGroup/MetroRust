use crate::api::lastfm::last_fm_history_cache::LastFmHistoryCache;
use crate::api::return_youtube_dislike::ReturnYouTubeDislike;
use crate::api::teal::teal_fm::TealFm;
use crate::auth::youtube_session::WebLoginHooks;
use crate::auth::youtube_sync_state::YouTubeSyncState;
use crate::model::metro_easter_egg::MetroEasterEggState;
use crate::network::http_client_provider::HttpClientProvider;
use crate::network::http_failure_log::HttpEventLogger;
use crate::network::offline_mode_guard::OfflineModeGuard;
use crate::playback::pending_youtube_playback_report_store::PendingYouTubePlaybackReportStore;
use crate::playback::playback_client_stats::PlaybackClientStats;
use crate::playback::playback_snackbar_events::PlaybackSnackbarEvents;
use crate::playback::playback_error::PlaybackEngineError;
use crate::playback::player_session::{EngineHandle, PlayerEngineDeps, start_with_deps};
use crate::repository::home_feed_cache::HomeFeedCache;
use crate::repository::offline_lyrics_download::OfflineLyricsDownload;
use crate::youtube::playback::extraction_cooldown::ExtractionCooldown;
use crate::youtube::playback::metrolist_player_config_repository::MetrolistPlayerConfigRepository;
use crate::youtube::playback::playback_bandwidth_meter::PlaybackBandwidthMeter;
use crate::youtube::playback::playback_event_log::PlaybackEventLog;
use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Explicit dependency container owning all shared application services and runtime caches.
pub struct AppContext {
    pub offline_guard: Arc<OfflineModeGuard>,
    pub event_log: Arc<PlaybackEventLog>,
    pub http: HttpClientProvider,
    pub network_state: Arc<PlaybackNetworkStateStore>,
    pub bandwidth_meter: Arc<PlaybackBandwidthMeter>,
    pub player_config_repo: Arc<MetrolistPlayerConfigRepository>,
    pub extraction_cooldown: Arc<ExtractionCooldown>,
    pub playback_client_stats: Arc<PlaybackClientStats>,
    pub report_store: Arc<PendingYouTubePlaybackReportStore>,
    pub snackbar_events: Arc<PlaybackSnackbarEvents>,
    pub offline_lyrics_download: Arc<OfflineLyricsDownload>,
    pub return_youtube_dislike: Arc<ReturnYouTubeDislike>,
    pub teal_fm: Arc<TealFm>,
    pub youtube_sync_state: Arc<YouTubeSyncState>,
    pub home_cache: Arc<HomeFeedCache>,
    pub metro_easter_egg: Arc<MetroEasterEggState>,
    pub lastfm_history_cache: Mutex<LastFmHistoryCache>,
    pub web_login_hooks: WebLoginHooks,
    pub started_at: Instant,
}

impl Default for AppContext {
    fn default() -> Self {
        Self::new()
    }
}

impl AppContext {
    pub fn new() -> Self {
        Self::with_web_login_hooks(WebLoginHooks::default())
    }

    pub fn with_web_login_hooks(web_login_hooks: WebLoginHooks) -> Self {
        let offline_guard = Arc::new(OfflineModeGuard::new());
        let event_log = Arc::new(PlaybackEventLog::new(true));
        let event_logger: Arc<dyn HttpEventLogger> = Arc::clone(&event_log) as _;
        let http = HttpClientProvider::new(Arc::clone(&offline_guard), event_logger);
        let network_state = Arc::new(PlaybackNetworkStateStore::new(Arc::clone(&offline_guard)));
        let bandwidth_meter = Arc::new(PlaybackBandwidthMeter::new(Arc::clone(&network_state)));
        let player_config_repo = Arc::new(MetrolistPlayerConfigRepository::new());
        let extraction_cooldown = Arc::new(ExtractionCooldown::new());
        let playback_client_stats = Arc::new(PlaybackClientStats::new());
        let report_store = Arc::new(PendingYouTubePlaybackReportStore::new());
        let snackbar_events = Arc::new(PlaybackSnackbarEvents::new());
        let offline_lyrics_download =
            Arc::new(OfflineLyricsDownload::new(Arc::clone(&network_state)));
        let return_youtube_dislike = Arc::new(ReturnYouTubeDislike::new(http.clone()));
        let teal_fm = Arc::new(TealFm::new(http.clone()));
        let youtube_sync_state = Arc::new(YouTubeSyncState::new());
        let home_cache = Arc::new(HomeFeedCache::new());
        let metro_easter_egg = Arc::new(MetroEasterEggState::new());

        Self {
            offline_guard,
            event_log,
            http,
            network_state,
            bandwidth_meter,
            player_config_repo,
            extraction_cooldown,
            playback_client_stats,
            report_store,
            snackbar_events,
            offline_lyrics_download,
            return_youtube_dislike,
            teal_fm,
            youtube_sync_state,
            home_cache,
            metro_easter_egg,
            lastfm_history_cache: Mutex::new(LastFmHistoryCache::new()),
            web_login_hooks,
            started_at: Instant::now(),
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    pub fn engine_deps(&self) -> PlayerEngineDeps {
        PlayerEngineDeps {
            http: self.http.clone(),
            network_state: Arc::clone(&self.network_state),
            bandwidth_meter: Arc::clone(&self.bandwidth_meter),
            event_log: Arc::clone(&self.event_log),
            youtube_sync_state: Arc::clone(&self.youtube_sync_state),
            web_login_hooks: self.web_login_hooks.clone(),
            home_cache: Arc::clone(&self.home_cache),
            metro_easter_egg: Arc::clone(&self.metro_easter_egg),
        }
    }

    pub fn start_engine(&self) -> Result<EngineHandle, PlaybackEngineError> {
        start_with_deps(self.engine_deps())
    }
}
