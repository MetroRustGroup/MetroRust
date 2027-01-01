use crate::model::models::SongItem;
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::{extract_host, shared_http};
use crate::network::offline_mode_guard::{
    end_when_offline_mode_blocks, ensure_allowed_by_offline_mode,
};
use crate::playback::playback_failure_category::{
    PlaybackFailureCategory, PlaybackFailureClassifier,
};
use crate::youtube::extraction::models::content_hints::{AudioQuality, ContentHints};
use crate::youtube::logging::yt_logger::YtLogger;
use crate::youtube::playback::extraction_cooldown::{
    ExtractionCooldown, is_transient_extraction_http_status, playback_elapsed_ms,
};
use crate::youtube::playback::local_audio_source::LocalAudioSource;
use crate::youtube::playback::platform_token_provider::{PoTokenRequest, TokenProvider};
use crate::youtube::playback::playback_diagnostic_details::{
    content_hints_log_details, playback_resource_log_details, token_capabilities_log_details,
};
use crate::youtube::playback::playback_error_messages::PlaybackErrorMessages;
use crate::youtube::playback::playback_event::PlaybackEventKind;
use crate::youtube::playback::playback_event_log::shared_playback_event_log;
use crate::youtube::playback::playback_network_state::{
    PlaybackNetworkState, PlaybackNetworkStateStore,
};
use crate::youtube::playback::playback_resource::{PlaybackResource, is_live_stream_url};
use crate::youtube::playback::playback_tracking_data::{
    PlaybackTrackingData, generate_client_playback_nonce,
};
use crate::youtube::playback::stream_resolve_exception::{
    StreamAttemptDiagnostic, StreamDiagnostics, StreamResolveError, StreamResolveReason,
};
use crate::youtube::playback::stream_resolver::{ResolveFuture, StreamResolver};
use crate::youtube::playback::web_po_token_health::WebPoTokenHealth;
use crate::youtube::strategy::client_health_tracker::ClientHealthTracker;
use innertube_rs::Innertube;
use innertube_rs::constants::clients;
use innertube_rs::endpoints::player::resolve_stream_url_full;
use innertube_rs::models::format::{FormatFilter, FormatType, QualityPreference, StreamingFormat};
use innertube_rs::models::video::GetVideoInfoOptions;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinSet;

const TAG: &str = "StreamResolver";
const FAILED_PROFILE_TTL_MS: u64 = 120_000;
const FALLBACK_RESOURCE_TTL_MS: u64 = 120_000;
const CACHE_EXPIRY_SAFETY_WINDOW_MS: u64 = 10_000;
const MAX_RESOURCE_CACHE_ENTRIES: usize = 64;
const DEFAULT_RESOLVE_TIMEOUT_MS: u64 = 55_000;
const DIRECT_AUDIO_TIMEOUT_MS: u64 = 5_000;
const PREFERRED_CLIENT_TIMEOUT_MS: u64 = 20_000;
const TOKENLESS_AUDIO_TIMEOUT_MS: u64 = 8_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientProfileManifest {
    pub client_name: &'static str,
    pub profile_id: &'static str,
    pub container: Option<&'static str>,
    pub requires_token: bool,
    pub user_agent: &'static str,
    pub origin: Option<&'static str>,
    pub referer: Option<&'static str>,
}

pub const PLAYBACK_CLIENT_CATALOG: &[ClientProfileManifest] = &[
    ClientProfileManifest {
        client_name: "VISIONOS",
        profile_id: "VISIONOS__nopo",
        container: Some("mp4"),
        requires_token: false,
        user_agent: clients::VISIONOS_USER_AGENT,
        origin: None,
        referer: None,
    },
    ClientProfileManifest {
        client_name: "IOS",
        profile_id: "IOS__nopo",
        container: Some("mp4"),
        requires_token: false,
        user_agent: clients::IOS_USER_AGENT,
        origin: None,
        referer: None,
    },
    ClientProfileManifest {
        client_name: "ANDROID_VR",
        profile_id: "ANDROID_VR__nopo",
        container: Some("mp4"),
        requires_token: false,
        user_agent: clients::ANDROID_VR_USER_AGENT,
        origin: None,
        referer: None,
    },
    ClientProfileManifest {
        client_name: "ANDROID",
        profile_id: "ANDROID__nopo",
        container: Some("mp4"),
        requires_token: false,
        user_agent: clients::ANDROID_USER_AGENT,
        origin: None,
        referer: None,
    },
    ClientProfileManifest {
        client_name: "VISIONOS",
        profile_id: "VISIONOS_WEBM__nopo",
        container: Some("webm"),
        requires_token: false,
        user_agent: clients::VISIONOS_USER_AGENT,
        origin: None,
        referer: None,
    },
    ClientProfileManifest {
        client_name: "WEB",
        profile_id: "WEB__po",
        container: None,
        requires_token: true,
        user_agent: clients::WEB_USER_AGENT,
        origin: Some("https://www.youtube.com"),
        referer: Some("https://www.youtube.com/"),
    },
];

pub fn headers_for_client(client_name: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let profile = PLAYBACK_CLIENT_CATALOG
        .iter()
        .find(|p| p.client_name.eq_ignore_ascii_case(client_name));
    match profile {
        Some(p) => {
            map.insert("User-Agent".to_string(), p.user_agent.to_string());
            if let Some(origin) = p.origin {
                map.insert("Origin".to_string(), origin.to_string());
            }
            if let Some(referer) = p.referer {
                map.insert("Referer".to_string(), referer.to_string());
            }
        }
        None => {
            map.insert("User-Agent".to_string(), clients::WEB_USER_AGENT.to_string());
            map.insert("Origin".to_string(), "https://www.youtube.com".to_string());
            map.insert("Referer".to_string(), "https://www.youtube.com/".to_string());
        }
    }
    map
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    video_id: String,
    hints: ContentHints,
    audio_quality: AudioQuality,
    session_fingerprint: String,
    network_scope: String,
    excluded_profiles: Vec<String>,
    source_duration_seconds: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FailureKey {
    video_id: String,
    session_fingerprint: String,
    network_scope: String,
}

#[derive(Clone)]
struct CachedPlaybackResource {
    resource: PlaybackResource,
    expires_at_ms: u64,
}

#[derive(Clone)]
struct Flight {
    rx: watch::Receiver<Option<Result<PlaybackResource, StreamResolveError>>>,
    generation: u64,
    network_generation: u64,
}

struct ResolverState {
    failed_profiles: HashMap<FailureKey, HashMap<String, u64>>,
    resource_cache: HashMap<CacheKey, CachedPlaybackResource>,
    cache_order: VecDeque<CacheKey>,
    normal_flights: HashMap<CacheKey, Flight>,
    refresh_flights: HashMap<CacheKey, Flight>,
    video_generations: HashMap<String, u64>,
    cooldown_scope: Option<(String, u64)>,
    extraction_cooldown: Arc<ExtractionCooldown>,
    network_generation: u64,
    current_network_scope: String,
    closed: bool,
}

impl ResolverState {
    fn new(network_scope: String) -> Self {
        Self {
            failed_profiles: HashMap::new(),
            resource_cache: HashMap::new(),
            cache_order: VecDeque::new(),
            normal_flights: HashMap::new(),
            refresh_flights: HashMap::new(),
            video_generations: HashMap::new(),
            cooldown_scope: None,
            extraction_cooldown: Arc::new(ExtractionCooldown::new()),
            network_generation: 0,
            current_network_scope: network_scope,
            closed: false,
        }
    }

    fn prune_expired(&mut self, now_ms: u64) {
        self.resource_cache.retain(|_, cached| {
            now_ms < cached.expires_at_ms.saturating_sub(CACHE_EXPIRY_SAFETY_WINDOW_MS)
        });
        self.cache_order
            .retain(|k| self.resource_cache.contains_key(k));

        self.failed_profiles.retain(|_, failures| {
            failures.retain(|_, expires_at| *expires_at > now_ms);
            !failures.is_empty()
        });

        let mut active_ids = HashSet::new();
        for k in self.resource_cache.keys() {
            active_ids.insert(k.video_id.as_str());
        }
        for k in self.normal_flights.keys() {
            active_ids.insert(k.video_id.as_str());
        }
        for k in self.refresh_flights.keys() {
            active_ids.insert(k.video_id.as_str());
        }
        for k in self.failed_profiles.keys() {
            active_ids.insert(k.video_id.as_str());
        }
        let keep: HashSet<String> = active_ids.into_iter().map(ToString::to_string).collect();
        self.video_generations.retain(|vid, _| keep.contains(vid));
    }

    fn insert_cache(&mut self, key: CacheKey, cached: CachedPlaybackResource) {
        if !self.resource_cache.contains_key(&key) {
            while self.resource_cache.len() >= MAX_RESOURCE_CACHE_ENTRIES {
                if let Some(oldest) = self.cache_order.pop_front() {
                    self.resource_cache.remove(&oldest);
                } else {
                    break;
                }
            }
            self.cache_order.push_back(key.clone());
        }
        self.resource_cache.insert(key, cached);
    }

    fn invalidate_video(&mut self, video_id: &str) {
        self.resource_cache.retain(|k, _| k.video_id != video_id);
        self.cache_order.retain(|k| k.video_id != video_id);
        self.normal_flights.retain(|k, _| k.video_id != video_id);
        self.refresh_flights.retain(|k, _| k.video_id != video_id);
        let generation = self.video_generations.entry(video_id.to_string()).or_insert(0);
        *generation += 1;
    }
}

pub struct DefaultStreamResolver {
    yt: Arc<Innertube>,
    token_provider: Option<Arc<dyn TokenProvider>>,
    client_health_tracker: Arc<ClientHealthTracker>,
    player_config_refresh: Option<Arc<dyn Fn() -> ResolveFuture<'static, bool> + Send + Sync>>,
    local_audio_source: Option<Arc<dyn LocalAudioSource>>,
    resolve_timeout_ms: u64,
    state: Mutex<ResolverState>,
}

impl DefaultStreamResolver {
    pub fn new(
        yt: Arc<Innertube>,
        token_provider: Option<Arc<dyn TokenProvider>>,
        client_health_tracker: Arc<ClientHealthTracker>,
        local_audio_source: Option<Arc<dyn LocalAudioSource>>,
    ) -> Self {
        let initial_scope = PlaybackNetworkStateStore::current().connectivity_scope();
        Self {
            yt,
            token_provider,
            client_health_tracker,
            player_config_refresh: None,
            local_audio_source,
            resolve_timeout_ms: DEFAULT_RESOLVE_TIMEOUT_MS,
            state: Mutex::new(ResolverState::new(initial_scope)),
        }
    }

    pub fn with_player_config_refresh(
        mut self,
        cb: Arc<dyn Fn() -> ResolveFuture<'static, bool> + Send + Sync>,
    ) -> Self {
        self.player_config_refresh = Some(cb);
        self
    }

    pub fn with_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.resolve_timeout_ms = timeout_ms.max(1_000);
        self
    }

    pub fn client_health_tracker(&self) -> &Arc<ClientHealthTracker> {
        &self.client_health_tracker
    }

    fn session_fingerprint(&self) -> String {
        let session = &self.yt.session;
        let has_cookie = session.cookie.as_deref().unwrap_or("");
        let has_po = session.po_token.as_deref().unwrap_or("");
        let visitor = session.context.client.visitor_data.as_deref().unwrap_or("");
        let hl = &session.context.client.hl;
        let gl = &session.context.client.gl;
        let raw = format!(
            "{}:{}|{}:{}|{}:{}|{}:{}|{}:{}",
            has_cookie.len(),
            simple_hash_hex(has_cookie),
            has_po.len(),
            simple_hash_hex(has_po),
            visitor.len(),
            visitor,
            hl.len(),
            hl,
            gl.len(),
            gl
        );
        simple_hash_hex(&raw)
    }

    async fn current_extraction_cooldown(&self) -> Arc<ExtractionCooldown> {
        let scope_state = PlaybackNetworkStateStore::current();
        self.invalidate_network_scope(scope_state).await;
        let session_fp = self.session_fingerprint();
        let mut guard = self.state.lock().await;
        let target_scope = (session_fp, guard.network_generation);
        if guard.cooldown_scope.as_ref() != Some(&target_scope) {
            guard.cooldown_scope = Some(target_scope);
            guard.extraction_cooldown = Arc::new(ExtractionCooldown::new());
        }
        Arc::clone(&guard.extraction_cooldown)
    }

    async fn resolve_internal(
        &self,
        video_id: &str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&SongItem>,
        refresh: bool,
        prefer_local: bool,
        excluded_profiles: HashSet<String>,
    ) -> Result<PlaybackResource, StreamResolveError> {
        let timeout = Duration::from_millis(self.resolve_timeout_ms);
        match tokio::time::timeout(
            timeout,
            self.resolve_attempt(
                video_id,
                hints,
                audio_quality,
                source_song,
                refresh,
                prefer_local,
                excluded_profiles,
            ),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => Err(StreamResolveError::new(
                StreamResolveReason::Network,
                "The stream request exceeded its time limit.",
            )),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_attempt(
        &self,
        video_id: &str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&SongItem>,
        refresh: bool,
        prefer_local: bool,
        excluded_profiles: HashSet<String>,
    ) -> Result<PlaybackResource, StreamResolveError> {
        let net_state = PlaybackNetworkStateStore::current();
        if prefer_local
            && (!hints.want_video || !net_state.connected)
            && hints.playback_client_override_id.is_none()
        {
            if let Some(local) = &self.local_audio_source {
                if let Some(res) = local.resolve(video_id, source_song).await {
                    return Ok(res);
                }
            }
        }

        if PlaybackNetworkStateStore::is_blocked() {
            return Err(StreamResolveError::new(
                StreamResolveReason::Network,
                "Offline mode is enabled.",
            ));
        }

        self.invalidate_network_scope(net_state.clone()).await;

        let session_fp = self.session_fingerprint();
        let mut sorted_excluded: Vec<String> = excluded_profiles.iter().cloned().collect();
        sorted_excluded.sort();

        let key = CacheKey {
            video_id: video_id.to_string(),
            hints: hints.clone(),
            audio_quality,
            session_fingerprint: session_fp.clone(),
            network_scope: net_state.connectivity_scope(),
            excluded_profiles: sorted_excluded,
            source_duration_seconds: source_song.and_then(|s| s.duration_seconds).filter(|&d| d > 0),
        };

        let now_ms = now_epoch_ms();
        let (owner_tx, mut flight_rx, flight_gen, flight_net_gen) = {
            let mut guard = self.state.lock().await;
            if guard.closed {
                return Err(StreamResolveError::new(
                    StreamResolveReason::Network,
                    "Stream resolver is closed",
                ));
            }
            guard.prune_expired(now_ms);
            let current_gen = *guard.video_generations.get(video_id).unwrap_or(&0);
            let current_net_gen = guard.network_generation;

            if !refresh {
                if let Some(flight) = guard.refresh_flights.get(&key) {
                    if flight.generation == current_gen
                        && flight.network_generation == current_net_gen
                    {
                        let mut rx = flight.rx.clone();
                        drop(guard);
                        return await_flight(&mut rx).await;
                    }
                }
                if let Some(cached) = guard.resource_cache.get(&key).cloned() {
                    if now_ms < cached.expires_at_ms.saturating_sub(CACHE_EXPIRY_SAFETY_WINDOW_MS) {
                        YtLogger::d(
                            TAG,
                            &format!("resolve cacheHit client={}", cached.resource.client_name),
                        );
                        let mut details = playback_resource_log_details(&cached.resource);
                        details.insert("cacheHit".to_string(), "true".to_string());
                        shared_playback_event_log().info(
                            PlaybackEventKind::Resolve,
                            &format!(
                                "Reused a cached {} stream from {}.",
                                if cached.resource.is_sabr() {
                                    "SABR"
                                } else {
                                    "direct"
                                },
                                cached.resource.client_name
                            ),
                            Some(video_id),
                            details,
                        );
                        return Ok(cached.resource.with_fresh_client_playback_nonce());
                    }
                    guard.resource_cache.remove(&key);
                }
                if let Some(flight) = guard.normal_flights.get(&key) {
                    if flight.generation == current_gen
                        && flight.network_generation == current_net_gen
                    {
                        let mut rx = flight.rx.clone();
                        drop(guard);
                        return await_flight(&mut rx).await;
                    }
                }
            } else {
                guard.invalidate_video(video_id);
            }

            let next_gen = *guard.video_generations.get(video_id).unwrap_or(&0);
            let (tx, rx) = watch::channel(None);
            let flight = Flight {
                rx: rx.clone(),
                generation: next_gen,
                network_generation: current_net_gen,
            };
            if refresh {
                guard.refresh_flights.insert(key.clone(), flight);
            } else {
                guard.normal_flights.insert(key.clone(), flight);
            }
            (tx, rx, next_gen, current_net_gen)
        };

        let cooldown = self.current_extraction_cooldown().await;
        let started_rev = match cooldown.before_request().await {
            Ok(rev) => rev,
            Err(deferred) => {
                let err = StreamResolveError::new(StreamResolveReason::Network, deferred.message)
                    .with_http_status(deferred.status)
                    .with_refused_network(true);
                self.finish_flight(&key, refresh, flight_gen, flight_net_gen, Err(err.clone()), &owner_tx)
                    .await;
                return Err(err);
            }
        };

        let res = self
            .resolve_uncached(
                video_id,
                &hints,
                audio_quality,
                source_song,
                &session_fp,
                &excluded_profiles,
                &cooldown,
            )
            .await;

        match &res {
            Ok(_) => {
                cooldown.record_success(started_rev, true).await;
            }
            Err(err) => {
                if err
                    .http_status
                    .is_some_and(is_transient_extraction_http_status)
                {
                    cooldown
                        .record_transient_resolve_failure(started_rev, err.http_status)
                        .await;
                }
                if err.reason == StreamResolveReason::NoMusicVideo {
                    shared_playback_event_log().debug(
                        PlaybackEventKind::Resolve,
                        &PlaybackErrorMessages::describe(err),
                        Some(video_id),
                        content_hints_log_details(&hints),
                    );
                } else {
                    shared_playback_event_log().error(
                        PlaybackEventKind::Resolve,
                        TAG,
                        &PlaybackErrorMessages::describe(err),
                        Some(err),
                    );
                }
            }
        }

        let mapped = res.map(|r| r.with_fresh_client_playback_nonce());
        self.finish_flight(
            &key,
            refresh,
            flight_gen,
            flight_net_gen,
            mapped.clone(),
            &owner_tx,
        )
        .await;
        let _ = flight_rx.changed().await;
        mapped
    }

    async fn finish_flight(
        &self,
        key: &CacheKey,
        refresh: bool,
        flight_gen: u64,
        flight_net_gen: u64,
        result: Result<PlaybackResource, StreamResolveError>,
        tx: &watch::Sender<Option<Result<PlaybackResource, StreamResolveError>>>,
    ) {
        let now_ms = now_epoch_ms();
        let mut guard = self.state.lock().await;
        if let Ok(ref resource) = result {
            let current_gen = *guard.video_generations.get(&key.video_id).unwrap_or(&0);
            if current_gen == flight_gen
                && guard.network_generation == flight_net_gen
                && key.network_scope == guard.current_network_scope
            {
                let expiry_ms = resource
                    .expires_at_ms
                    .unwrap_or_else(|| now_ms.saturating_add(FALLBACK_RESOURCE_TTL_MS));
                guard.insert_cache(
                    key.clone(),
                    CachedPlaybackResource {
                        resource: resource.clone(),
                        expires_at_ms: expiry_ms,
                    },
                );
            }
        }
        if refresh {
            guard.refresh_flights.remove(key);
        } else {
            guard.normal_flights.remove(key);
        }
        let _ = tx.send(Some(result));
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_uncached(
        &self,
        video_id: &str,
        hints: &ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&SongItem>,
        session_fingerprint: &str,
        excluded_profiles: &HashSet<String>,
        cooldown: &Arc<ExtractionCooldown>,
    ) -> Result<PlaybackResource, StreamResolveError> {
        let start_ms = playback_elapsed_ms();
        let net_scope = PlaybackNetworkStateStore::current().connectivity_scope();
        let failure_key = FailureKey {
            video_id: video_id.to_string(),
            session_fingerprint: session_fingerprint.to_string(),
            network_scope: net_scope,
        };
        let now_ms = now_epoch_ms();
        let recorded_failures: HashSet<String> = {
            let mut guard = self.state.lock().await;
            if let Some(map) = guard.failed_profiles.get_mut(&failure_key) {
                map.retain(|_, exp| *exp > now_ms);
                if map.is_empty() {
                    guard.failed_profiles.remove(&failure_key);
                    HashSet::new()
                } else {
                    map.keys().cloned().collect()
                }
            } else {
                HashSet::new()
            }
        };

        let mut excluded: HashSet<String> = recorded_failures.clone();
        excluded.extend(excluded_profiles.iter().cloned());

        YtLogger::d(
            TAG,
            &format!(
                "resolve start hints={} quality={audio_quality:?}",
                hints.diagnostic_summary()
            ),
        );

        let mut log_details = content_hints_log_details(hints);
        log_details.insert("quality".to_string(), format!("{audio_quality:?}"));
        if !excluded.is_empty() {
            let mut list: Vec<&str> = excluded.iter().map(String::as_str).collect();
            list.sort_unstable();
            log_details.insert("excluded".to_string(), list.join(","));
        }
        if let Some(tp) = &self.token_provider {
            log_details.extend(token_capabilities_log_details(&tp.capabilities()));
        }
        shared_playback_event_log().info(
            PlaybackEventKind::Resolve,
            &format!("Resolving stream for {video_id} at {audio_quality:?}."),
            Some(video_id),
            log_details,
        );

        let po_token = if let Some(tp) = &self.token_provider {
            let req = PoTokenRequest {
                video_id: Some(video_id.to_string()),
                visitor_data: self.yt.session.context.client.visitor_data.clone(),
                cookie: self.yt.session.cookie.clone(),
            };
            tp.get_po_token(&req).await
        } else {
            self.yt.session.po_token.clone()
        };

        // Fast-path tokenless audio when Web PO tokens were recently rejected.
        if WebPoTokenHealth::tokens_rejected()
            && !hints.want_video
            && hints.is_live != Some(true)
            && !hints.sabr_first
            && hints.playback_client_override_id.is_none()
            && !excluded.contains(WebPoTokenHealth::TOKENLESS_AUDIO_PROFILE)
            && !excluded.contains(WebPoTokenHealth::TOKENLESS_AUDIO_CLIENT)
        {
            if let Some(profile) = PLAYBACK_CLIENT_CATALOG
                .iter()
                .find(|p| p.profile_id == WebPoTokenHealth::TOKENLESS_AUDIO_PROFILE)
            {
                if let Ok(Ok(resource)) = tokio::time::timeout(
                    Duration::from_millis(TOKENLESS_AUDIO_TIMEOUT_MS),
                    self.extract_with_profile(
                        video_id,
                        *profile,
                        hints,
                        audio_quality,
                        source_song,
                        po_token.as_deref(),
                        cooldown,
                    ),
                )
                .await
                {
                    let elapsed = playback_elapsed_ms().saturating_sub(start_ms);
                    self.log_resolve_success(video_id, &resource, elapsed, hints);
                    return Ok(resource);
                }
            }
        }

        let candidates = self.select_ordered_candidates(hints, &excluded, po_token.is_some());
        let mut attempts: Vec<StreamAttemptDiagnostic> = Vec::new();
        let mut last_error: Option<StreamResolveError> = None;

        // If a single client override is requested, run only that profile.
        if hints.playback_client_override_id.is_some() {
            for profile in candidates {
                match self
                    .extract_with_profile(
                        video_id,
                        profile,
                        hints,
                        audio_quality,
                        source_song,
                        po_token.as_deref(),
                        cooldown,
                    )
                    .await
                {
                    Ok(mut resource) => {
                        attempts.push(StreamAttemptDiagnostic {
                            client_name: profile.client_name.to_string(),
                            profile_id: Some(profile.profile_id.to_string()),
                            user_agent: profile.user_agent.to_string(),
                            outcome: "playable_response".to_string(),
                        });
                        resource.stream_diagnostics = Some(StreamDiagnostics {
                            attempts,
                            used_authenticated_watch_page: self.yt.session.cookie.is_some(),
                        });
                        let elapsed = playback_elapsed_ms().saturating_sub(start_ms);
                        self.log_resolve_success(video_id, &resource, elapsed, hints);
                        return Ok(resource);
                    }
                    Err(err) => {
                        attempts.push(StreamAttemptDiagnostic {
                            client_name: profile.client_name.to_string(),
                            profile_id: Some(profile.profile_id.to_string()),
                            user_agent: profile.user_agent.to_string(),
                            outcome: format!("request:{}", err.reason.as_str()),
                        });
                        last_error = Some(err);
                    }
                }
            }
        } else if !candidates.is_empty() {
            // Hedged extraction: try the primary client first for up to DIRECT_AUDIO_TIMEOUT_MS,
            // then race remaining healthy candidates in parallel if needed so time-to-audio stays fast.
            let primary = candidates[0];
            let fallbacks = &candidates[1..];

            let primary_fut = self.extract_with_profile(
                video_id,
                primary,
                hints,
                audio_quality,
                source_song,
                po_token.as_deref(),
                cooldown,
            );
            tokio::pin!(primary_fut);

            let primary_early = tokio::time::timeout(
                Duration::from_millis(DIRECT_AUDIO_TIMEOUT_MS),
                &mut primary_fut,
            )
            .await;

            match primary_early {
                Ok(Ok(mut resource)) => {
                    attempts.push(StreamAttemptDiagnostic {
                        client_name: primary.client_name.to_string(),
                        profile_id: Some(primary.profile_id.to_string()),
                        user_agent: primary.user_agent.to_string(),
                        outcome: "playable_response".to_string(),
                    });
                    resource.stream_diagnostics = Some(StreamDiagnostics {
                        attempts,
                        used_authenticated_watch_page: self.yt.session.cookie.is_some(),
                    });
                    let elapsed = playback_elapsed_ms().saturating_sub(start_ms);
                    self.log_resolve_success(video_id, &resource, elapsed, hints);
                    return Ok(resource);
                }
                Ok(Err(err)) => {
                    attempts.push(StreamAttemptDiagnostic {
                        client_name: primary.client_name.to_string(),
                        profile_id: Some(primary.profile_id.to_string()),
                        user_agent: primary.user_agent.to_string(),
                        outcome: format!("request:{}", err.reason.as_str()),
                    });
                    if err.refused_network {
                        return Err(err.with_diagnostics(StreamDiagnostics {
                            attempts,
                            used_authenticated_watch_page: self.yt.session.cookie.is_some(),
                        }));
                    }
                    last_error = Some(err);
                }
                Err(_) => {
                    shared_playback_event_log().warn(
                        PlaybackEventKind::Resolve,
                        "Primary stream extraction is still pending; hedging with fallback clients.",
                        Some(video_id),
                        BTreeMap::from([(
                            "directWaitMs".to_string(),
                            DIRECT_AUDIO_TIMEOUT_MS.to_string(),
                        )]),
                        None,
                    );
                }
            }

            if !fallbacks.is_empty() {
                let mut set: JoinSet<(
                    ClientProfileManifest,
                    Result<PlaybackResource, StreamResolveError>,
                )> = JoinSet::new();
                for &profile in fallbacks.iter().take(3) {
                    let yt = Arc::clone(&self.yt);
                    let vid = video_id.to_string();
                    let h = hints.clone();
                    let pot = po_token.clone();
                    let cd = Arc::clone(cooldown);
                    let dur = source_song.and_then(|s| s.duration_seconds);
                    set.spawn(async move {
                        let res = extract_single_profile(
                            &yt,
                            &vid,
                            profile,
                            &h,
                            audio_quality,
                            dur,
                            pot.as_deref(),
                            &cd,
                        )
                        .await;
                        (profile, res)
                    });
                }

                let race_deadline = tokio::time::sleep(Duration::from_millis(PREFERRED_CLIENT_TIMEOUT_MS));
                tokio::pin!(race_deadline);

                while !set.is_empty() {
                    tokio::select! {
                        _ = &mut race_deadline => {
                            break;
                        }
                        joined = set.join_next() => {
                            match joined {
                                Some(Ok((profile, Ok(mut resource)))) => {
                                    attempts.push(StreamAttemptDiagnostic {
                                        client_name: profile.client_name.to_string(),
                                        profile_id: Some(profile.profile_id.to_string()),
                                        user_agent: profile.user_agent.to_string(),
                                        outcome: "playable_response".to_string(),
                                    });
                                    resource.stream_diagnostics = Some(StreamDiagnostics {
                                        attempts,
                                        used_authenticated_watch_page: self.yt.session.cookie.is_some(),
                                    });
                                    set.abort_all();
                                    let elapsed = playback_elapsed_ms().saturating_sub(start_ms);
                                    self.log_resolve_success(video_id, &resource, elapsed, hints);
                                    return Ok(resource);
                                }
                                Some(Ok((profile, Err(err)))) => {
                                    attempts.push(StreamAttemptDiagnostic {
                                        client_name: profile.client_name.to_string(),
                                        profile_id: Some(profile.profile_id.to_string()),
                                        user_agent: profile.user_agent.to_string(),
                                        outcome: format!("request:{}", err.reason.as_str()),
                                    });
                                    last_error = Some(err);
                                }
                                Some(Err(_)) | None => {}
                            }
                        }
                    }
                }
                set.abort_all();
            }
        }

        // Fallback to Android HLS stream if live or all adaptive clients failed.
        if let Some(mut hls_resource) = self
            .resolve_hls_stream(
                video_id,
                hints.want_video,
                hints.max_video_height,
                source_song.and_then(|s| s.duration_seconds),
            )
            .await
        {
            hls_resource.stream_diagnostics = Some(StreamDiagnostics {
                attempts,
                used_authenticated_watch_page: self.yt.session.cookie.is_some(),
            });
            let elapsed = playback_elapsed_ms().saturating_sub(start_ms);
            self.log_resolve_success(video_id, &hls_resource, elapsed, hints);
            return Ok(hls_resource);
        }

        let mut final_err = last_error.unwrap_or_else(|| {
            StreamResolveError::new(
                if hints.is_explicit == Some(true) {
                    StreamResolveReason::ExplicitUnsupported
                } else {
                    StreamResolveReason::NoPlayableStream
                },
                "No playable stream found for this track.",
            )
        });
        final_err.diagnostics = Some(StreamDiagnostics {
            attempts,
            used_authenticated_watch_page: self.yt.session.cookie.is_some(),
        });
        Err(final_err)
    }

    fn select_ordered_candidates(
        &self,
        hints: &ContentHints,
        excluded: &HashSet<String>,
        has_po_token: bool,
    ) -> Vec<ClientProfileManifest> {
        if let Some(override_id) = &hints.playback_client_override_id {
            let matched: Vec<ClientProfileManifest> = PLAYBACK_CLIENT_CATALOG
                .iter()
                .copied()
                .filter(|p| {
                    p.client_name.eq_ignore_ascii_case(override_id)
                        || p.profile_id.eq_ignore_ascii_case(override_id)
                })
                .collect();
            if !matched.is_empty() {
                return matched;
            }
        }

        let filtered: Vec<ClientProfileManifest> = PLAYBACK_CLIENT_CATALOG
            .iter()
            .copied()
            .filter(|p| {
                !excluded.contains(p.profile_id)
                    && !excluded.contains(p.client_name)
                    && (!p.requires_token || has_po_token || self.yt.session.cookie.is_some())
            })
            .collect();

        let base = if filtered.is_empty() {
            PLAYBACK_CLIENT_CATALOG.to_vec()
        } else {
            filtered
        };

        self.client_health_tracker
            .order_candidates(&base, now_epoch_ms(), |p| p.client_name)
    }

    #[allow(clippy::too_many_arguments)]
    async fn extract_with_profile(
        &self,
        video_id: &str,
        profile: ClientProfileManifest,
        hints: &ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&SongItem>,
        po_token: Option<&str>,
        cooldown: &Arc<ExtractionCooldown>,
    ) -> Result<PlaybackResource, StreamResolveError> {
        extract_single_profile(
            &self.yt,
            video_id,
            profile,
            hints,
            audio_quality,
            source_song.and_then(|s| s.duration_seconds),
            po_token,
            cooldown,
        )
        .await
    }

    async fn resolve_hls_stream(
        &self,
        video_id: &str,
        want_video: bool,
        max_video_height: Option<u32>,
        source_duration_seconds: Option<u64>,
    ) -> Option<PlaybackResource> {
        let options = GetVideoInfoOptions {
            client: Some("ANDROID".to_string()),
            ..Default::default()
        };
        let info = self.yt.get_basic_info(video_id, Some(&options)).await.ok()?;
        let sd = info.player_response.streaming_data.as_ref()?;
        let hls_url = sd
            .hls_manifest_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;

        let duration_seconds = info
            .player_response
            .video_details
            .as_ref()
            .and_then(|d| d.length_seconds.parse::<u64>().ok())
            .filter(|&d| d > 0)
            .or_else(|| source_duration_seconds.filter(|&d| d > 0));
        let is_live = info
            .player_response
            .video_details
            .as_ref()
            .and_then(|d| d.is_live)
            .unwrap_or(false)
            || is_live_stream_url(hls_url);

        let mut resolved_audio_url = hls_url.to_string();
        let mut resolved_video_url = want_video.then(|| hls_url.to_string());
        let mut resolved_width = None;
        let mut resolved_height = None;
        let mut resolved_bitrate = None;

        let host = extract_host(hls_url);
        if ensure_allowed_by_offline_mode(host).is_ok() {
            let req = shared_http()
                .get(hls_url)
                .header("user-agent", clients::ANDROID_USER_AGENT)
                .send();
            if let Ok(Ok(Ok(resp))) = tokio::time::timeout(
                Duration::from_millis(4_000),
                end_when_offline_mode_blocks(req),
            )
            .await
            {
                if resp.status().is_success() {
                    if let Ok(Some(manifest)) = body_as_text_limited(resp, 64 * 1024).await {
                        let variants = parse_hls_master_playlist(hls_url, &manifest);
                        if !variants.is_empty() {
                            let mut sorted = variants;
                            sorted.sort_by(|a, b| {
                                b.height
                                    .cmp(&a.height)
                                    .then_with(|| b.bandwidth.cmp(&a.bandwidth))
                            });
                            let cap = max_video_height.unwrap_or(1080);
                            let chosen_video = sorted
                                .iter()
                                .find(|v| v.height <= cap)
                                .or_else(|| sorted.last())
                                .cloned();
                            let chosen_audio = sorted
                                .iter()
                                .find(|v| (360..=720).contains(&v.height))
                                .cloned()
                                .or_else(|| chosen_video.clone());

                            if let Some(audio_v) = chosen_audio {
                                resolved_audio_url = audio_v.url;
                            }
                            if let Some(video_v) = chosen_video {
                                resolved_video_url = want_video.then_some(video_v.url);
                                resolved_width = (video_v.width > 0).then_some(video_v.width);
                                resolved_height = (video_v.height > 0).then_some(video_v.height);
                                resolved_bitrate =
                                    (video_v.bandwidth > 0).then_some(video_v.bandwidth as i32);
                            }
                        }
                    }
                }
            }
        }

        let mut res = PlaybackResource::new(video_id, resolved_audio_url);
        res.headers = headers_for_client("ANDROID");
        res.mime_type = Some("application/x-mpegURL".to_string());
        res.client_name = "ANDROID".to_string();
        res.profile_id = if is_live {
            "ANDROID_LIVE".to_string()
        } else {
            "ANDROID_HLS".to_string()
        };
        res.duration_seconds = if is_live { None } else { duration_seconds };
        res.is_live = is_live;
        res.require_bounded_range = false;
        res.video_url = resolved_video_url;
        res.video_width = resolved_width;
        res.video_height = resolved_height;
        res.video_bitrate = resolved_bitrate;
        Some(res)
    }

    fn log_resolve_success(
        &self,
        video_id: &str,
        resource: &PlaybackResource,
        elapsed_ms: u64,
        hints: &ContentHints,
    ) {
        YtLogger::d(
            TAG,
            &format!(
                "resolve success client={} profile={} itag={:?} elapsed={}ms",
                resource.client_name, resource.profile_id, resource.itag, elapsed_ms
            ),
        );
        let mut details = playback_resource_log_details(resource);
        details.insert("elapsedMs".to_string(), elapsed_ms.to_string());
        details.extend(content_hints_log_details(hints));
        shared_playback_event_log().info(
            PlaybackEventKind::Resolve,
            &format!(
                "Resolved a {} stream from {} (profile {}{}) in {}ms.",
                if resource.is_sabr() {
                    "SABR"
                } else {
                    "direct"
                },
                resource.client_name,
                resource.profile_id,
                resource
                    .itag
                    .map(|i| format!(", itag {i}"))
                    .unwrap_or_default(),
                elapsed_ms
            ),
            Some(video_id),
            details,
        );
    }
}

#[allow(clippy::too_many_arguments)]
async fn extract_single_profile(
    yt: &Innertube,
    video_id: &str,
    profile: ClientProfileManifest,
    hints: &ContentHints,
    audio_quality: AudioQuality,
    source_duration_seconds: Option<u64>,
    po_token: Option<&str>,
    cooldown: &ExtractionCooldown,
) -> Result<PlaybackResource, StreamResolveError> {
    let quality = match audio_quality {
        AudioQuality::Low => QualityPreference::Lowest,
        AudioQuality::Auto | AudioQuality::High => QualityPreference::Highest,
    };

    let options = GetVideoInfoOptions {
        client: Some(profile.client_name.to_string()),
        po_token: po_token.map(ToString::to_string),
        ..Default::default()
    };

    let info = match yt.get_basic_info(video_id, Some(&options)).await {
        Ok(info) => info,
        Err(err) => {
            let msg = err.to_string();
            let category = PlaybackFailureClassifier::from_message(&msg);
            if msg.contains("429") {
                let _ = cooldown
                    .record_response(429, None, Some(profile.client_name), false)
                    .await;
            }
            let reason = match category {
                PlaybackFailureCategory::Unavailable => StreamResolveReason::Unavailable,
                PlaybackFailureCategory::Playability => StreamResolveReason::NoPlayableStream,
                _ => StreamResolveReason::Network,
            };
            return Err(StreamResolveError::new(
                reason,
                format!("Player info ({}) error: {msg}", profile.client_name),
            ));
        }
    };

    let status = info.player_response.playability_status.status.as_str();
    if !status.eq_ignore_ascii_case("OK") {
        let reason_text = info
            .player_response
            .playability_status
            .reason
            .clone()
            .unwrap_or_else(|| format!("Playability status: {status}"));
        let mapped_reason = match status.to_ascii_uppercase().as_str() {
            "LOGIN_REQUIRED" => StreamResolveReason::AgeRestricted,
            "AGE_CHECK_REQUIRED" | "AGE_VERIFICATION_REQUIRED" | "CONTENT_CHECK_REQUIRED" => {
                StreamResolveReason::AgeRestricted
            }
            "VIDEO_UNAVAILABLE" | "ERROR" => StreamResolveReason::Unavailable,
            _ => StreamResolveReason::NoPlayableStream,
        };
        return Err(StreamResolveError::new(mapped_reason, reason_text));
    }

    let sd = info.player_response.streaming_data.as_ref().ok_or_else(|| {
        StreamResolveError::new(
            StreamResolveReason::NoPlayableStream,
            "Player response returned no streaming data.",
        )
    })?;

    let filter = FormatFilter {
        format_type: FormatType::AudioOnly,
        quality,
        container: profile.container.map(ToString::to_string),
    };

    let selected = pick_audio_format(
        &sd.adaptive_formats,
        &sd.formats,
        &filter,
        hints.allow_progressive,
    )
    .or_else(|| {
        if !hints.allow_progressive {
            pick_audio_format(&sd.adaptive_formats, &sd.formats, &filter, true)
        } else {
            None
        }
    })
    .ok_or_else(|| {
        StreamResolveError::new(
            StreamResolveReason::NoPlayableStream,
            format!("No matching audio format for {}", profile.profile_id),
        )
    })?;

    let stream_url = resolve_stream_url_full(
        selected,
        &yt.player.decipherer,
        po_token,
        None,
    )
    .map_err(|e| {
        StreamResolveError::new(
            StreamResolveReason::NoPlayableStream,
            format!("Stream URL decipher ({}) error: {e}", profile.client_name),
        )
    })?;

    if !uses_original_audio_track(&stream_url, selected.xtags.as_deref()) {
        return Err(StreamResolveError::new(
            StreamResolveReason::NoPlayableStream,
            "Selected audio track is dubbed rather than original.",
        ));
    }

    let now_ms = now_epoch_ms();
    let expires_at_ms = parse_query_u64(&stream_url, "expire=")
        .map(|secs| secs.saturating_mul(1_000))
        .or_else(|| {
            sd.expires_in_seconds
                .as_deref()
                .and_then(|s| s.parse::<u64>().ok())
                .map(|ttl| now_ms.saturating_add(ttl.saturating_mul(1_000)))
        });

    let duration_seconds = info
        .player_response
        .video_details
        .as_ref()
        .and_then(|d| d.length_seconds.parse::<u64>().ok())
        .filter(|&d| d > 0)
        .or_else(|| {
            selected
                .approx_duration_ms
                .as_deref()
                .and_then(|ms| ms.parse::<u64>().ok())
                .map(|ms| ms / 1_000)
                .filter(|&s| s > 0)
        })
        .or_else(|| source_duration_seconds.filter(|&d| d > 0));

    let is_live = info
        .player_response
        .video_details
        .as_ref()
        .and_then(|d| d.is_live)
        .unwrap_or(false)
        || is_live_stream_url(&stream_url);

    let (mime_type, codecs) = split_mime_and_codecs(&selected.mime_type);
    let content_length_bytes = selected
        .content_length
        .as_deref()
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| parse_query_u64(&stream_url, "clen="));
    let sample_rate = selected
        .audio_sample_rate
        .as_deref()
        .and_then(|s| s.parse::<i32>().ok());

    let playback_tracking = info.player_response.playback_tracking.as_ref().map(|pt| {
        PlaybackTrackingData {
            playback_url: pt
                .videostats_playback_url
                .as_ref()
                .and_then(|u| u.base_url.clone()),
            watchtime_url: pt
                .videostats_watchtime_url
                .as_ref()
                .and_then(|u| u.base_url.clone()),
            atr_url: None,
            client_playback_nonce: generate_client_playback_nonce(),
            client_name: profile.client_name.to_string(),
            client_version: String::new(),
        }
    });

    let mut res = PlaybackResource::new(video_id, stream_url);
    res.headers = headers_for_client(profile.client_name);
    res.expires_at_ms = expires_at_ms;
    res.content_length_bytes = content_length_bytes;
    res.itag = Some(selected.itag as i32);
    res.mime_type = Some(mime_type);
    res.codecs = codecs;
    res.bitrate = Some(selected.bitrate as i32);
    res.sample_rate = sample_rate;
    res.duration_seconds = if is_live { None } else { duration_seconds };
    res.is_live = is_live;
    res.client_name = profile.client_name.to_string();
    res.profile_id = profile.profile_id.to_string();
    res.playback_tracking = playback_tracking;

    Ok(res)
}

fn pick_audio_format<'a>(
    adaptive: &'a [StreamingFormat],
    progressive: &'a [StreamingFormat],
    filter: &FormatFilter,
    allow_progressive: bool,
) -> Option<&'a StreamingFormat> {
    let mut candidates: Vec<&'a StreamingFormat> = adaptive
        .iter()
        .filter(|f| f.is_audio_only() && (f.url.is_some() || f.signature_cipher.is_some() || f.cipher.is_some()))
        .collect();

    if let Some(container) = &filter.container {
        let matched: Vec<&'a StreamingFormat> = candidates
            .iter()
            .copied()
            .filter(|f| f.mime_type.contains(container.as_str()))
            .collect();
        if !matched.is_empty() {
            candidates = matched;
        }
    }

    // Prefer original non-dubbed audio tracks when available.
    let originals: Vec<&'a StreamingFormat> =
        candidates.iter().copied().filter(|f| f.is_original()).collect();
    if !originals.is_empty() {
        candidates = originals;
    }

    if candidates.is_empty() && allow_progressive {
        candidates = progressive
            .iter()
            .filter(|f| {
                f.has_audio()
                    && (f.url.is_some() || f.signature_cipher.is_some() || f.cipher.is_some())
            })
            .collect();
    }

    if candidates.is_empty() {
        return None;
    }

    match filter.quality {
        QualityPreference::Highest => candidates.sort_by_key(|f| std::cmp::Reverse(f.bitrate)),
        QualityPreference::Lowest => candidates.sort_by_key(|f| f.bitrate),
    }

    candidates.first().copied()
}

impl StreamResolver for DefaultStreamResolver {
    fn resolve<'a>(
        &'a self,
        video_id: &'a str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&'a SongItem>,
    ) -> ResolveFuture<'a, Result<PlaybackResource, StreamResolveError>> {
        Box::pin(self.resolve_internal(
            video_id,
            hints,
            audio_quality,
            source_song,
            false,
            true,
            HashSet::new(),
        ))
    }

    fn refresh<'a>(
        &'a self,
        video_id: &'a str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&'a SongItem>,
    ) -> ResolveFuture<'a, Result<PlaybackResource, StreamResolveError>> {
        Box::pin(async move {
            YtLogger::d(
                TAG,
                &format!("refresh requested hints={}", hints.diagnostic_summary()),
            );
            self.resolve_internal(
                video_id,
                hints,
                audio_quality,
                source_song,
                true,
                true,
                HashSet::new(),
            )
            .await
        })
    }

    fn resolve_remote<'a>(
        &'a self,
        video_id: &'a str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&'a SongItem>,
        refresh: bool,
        excluded_profiles: HashSet<String>,
    ) -> ResolveFuture<'a, Result<PlaybackResource, StreamResolveError>> {
        Box::pin(self.resolve_internal(
            video_id,
            hints,
            audio_quality,
            source_song,
            refresh,
            false,
            excluded_profiles,
        ))
    }

    fn prewarm<'a>(&'a self, _mint_po_token: bool) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            let start = playback_elapsed_ms();
            let cd = self.current_extraction_cooldown().await;
            if cd.before_request().await.is_err() {
                return;
            }
            if let Some(tp) = &self.token_provider {
                let req = PoTokenRequest {
                    video_id: None,
                    visitor_data: self.yt.session.context.client.visitor_data.clone(),
                    cookie: self.yt.session.cookie.clone(),
                };
                let _ = tp.get_po_token(&req).await;
            }
            YtLogger::d(
                TAG,
                &format!(
                    "prewarm done elapsed={}ms",
                    playback_elapsed_ms().saturating_sub(start)
                ),
            );
        })
    }

    fn clear_playback_failures<'a>(&'a self, video_id: &'a str) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            let mut guard = self.state.lock().await;
            guard.failed_profiles.retain(|k, _| k.video_id != video_id);
            guard.invalidate_video(video_id);
            YtLogger::d(TAG, "playback failure state cleared");
        })
    }

    fn invalidate_network_scope<'a>(
        &'a self,
        state: PlaybackNetworkState,
    ) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            let scope = state.connectivity_scope();
            let mut guard = self.state.lock().await;
            if guard.current_network_scope == scope {
                return;
            }
            guard.current_network_scope = scope;
            guard.network_generation += 1;
            guard.failed_profiles.clear();
            guard.resource_cache.clear();
            guard.cache_order.clear();
            guard.video_generations.clear();
            guard.normal_flights.clear();
            guard.refresh_flights.clear();
        })
    }

    fn reset_extraction_backoff<'a>(&'a self) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            let mut guard = self.state.lock().await;
            guard.extraction_cooldown = Arc::new(ExtractionCooldown::new());
        })
    }

    fn invalidate_attestation<'a>(&'a self) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            if let Some(tp) = &self.token_provider {
                tp.invalidate_attestation().await;
            }
        })
    }

    fn refresh_player_config_after_stream_rejection<'a>(&'a self) -> ResolveFuture<'a, bool> {
        Box::pin(async move {
            self.invalidate_attestation().await;
            let refreshed = if let Some(cb) = &self.player_config_refresh {
                cb().await
            } else {
                false
            };
            let mut guard = self.state.lock().await;
            guard.resource_cache.clear();
            guard.cache_order.clear();
            let active: Vec<String> = guard
                .normal_flights
                .keys()
                .chain(guard.refresh_flights.keys())
                .map(|k| k.video_id.clone())
                .collect();
            for vid in active {
                let generation = guard.video_generations.entry(vid).or_insert(0);
                *generation += 1;
            }
            refreshed
        })
    }

    fn close<'a>(&'a self) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            let mut guard = self.state.lock().await;
            guard.closed = true;
            guard.normal_flights.clear();
            guard.refresh_flights.clear();
        })
    }

    fn report_playback_failure<'a>(
        &'a self,
        video_id: &'a str,
        client_name: Option<&'a str>,
        response_code: Option<u16>,
        profile_id: Option<&'a str>,
        hints: ContentHints,
        category: PlaybackFailureCategory,
    ) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            let effective_category = if category != PlaybackFailureCategory::Unknown {
                category
            } else if let Some(code) = response_code {
                PlaybackFailureClassifier::from_http_status(code)
            } else {
                PlaybackFailureCategory::Unknown
            };

            let untokenized_403 =
                response_code == Some(403) && profile_id.is_some_and(|p| p.ends_with("_nopo"));
            if effective_category == PlaybackFailureCategory::SabrAttestation
                || (response_code == Some(403) && profile_id.is_some_and(|p| p.ends_with("__po")))
            {
                WebPoTokenHealth::record_rejection();
            }

            let mut failure_keys = HashSet::new();
            if effective_category != PlaybackFailureCategory::UrlExpired {
                if let Some(pid) = profile_id.filter(|s| !s.trim().is_empty()) {
                    failure_keys.insert(pid.to_string());
                }
                if (!untokenized_403 && response_code == Some(403)) || failure_keys.is_empty() {
                    if let Some(cn) = client_name.filter(|s| !s.trim().is_empty()) {
                        failure_keys.insert(cn.to_string());
                    }
                }
            }

            let session_fp = self.session_fingerprint();
            let net_scope = PlaybackNetworkStateStore::current().connectivity_scope();
            let expires_at = now_epoch_ms().saturating_add(FAILED_PROFILE_TTL_MS);

            {
                let mut guard = self.state.lock().await;
                guard.invalidate_video(video_id);
                if !failure_keys.is_empty() {
                    let entry = guard
                        .failed_profiles
                        .entry(FailureKey {
                            video_id: video_id.to_string(),
                            session_fingerprint: session_fp,
                            network_scope: net_scope,
                        })
                        .or_default();
                    for key in &failure_keys {
                        entry.insert(key.clone(), expires_at);
                    }
                }
            }

            if effective_category == PlaybackFailureCategory::CdnForbidden && !untokenized_403 {
                self.invalidate_attestation().await;
            }

            if !failure_keys.is_empty() {
                let mut sorted: Vec<&str> = failure_keys.iter().map(String::as_str).collect();
                sorted.sort_unstable();
                let joined = sorted.join(",");
                let mut details = content_hints_log_details(&hints);
                details.insert("excluded".to_string(), joined.clone());
                if let Some(code) = response_code {
                    details.insert("http".to_string(), code.to_string());
                }
                shared_playback_event_log().warn(
                    PlaybackEventKind::Recovery,
                    &format!(
                        "Recorded a playback failure for {video_id} and will skip {joined} for {}s.",
                        FAILED_PROFILE_TTL_MS / 1000
                    ),
                    Some(video_id),
                    details,
                    None,
                );
            }

            if effective_category != PlaybackFailureCategory::UrlExpired {
                if let Some(cn) = client_name {
                    self.client_health_tracker.record_failure(
                        cn,
                        effective_category,
                        now_epoch_ms(),
                    );
                }
            }
        })
    }

    fn report_playback_success<'a>(
        &'a self,
        profile_id: Option<&'a str>,
        _hints: ContentHints,
    ) -> ResolveFuture<'a, ()> {
        Box::pin(async move {
            if let Some(pid) = profile_id {
                let client = PLAYBACK_CLIENT_CATALOG
                    .iter()
                    .find(|p| p.profile_id == pid)
                    .map(|p| p.client_name)
                    .unwrap_or_else(|| pid.split("__").next().unwrap_or(pid));
                self.client_health_tracker
                    .record_success(client, now_epoch_ms());
            }
        })
    }
}

async fn await_flight(
    rx: &mut watch::Receiver<Option<Result<PlaybackResource, StreamResolveError>>>,
) -> Result<PlaybackResource, StreamResolveError> {
    loop {
        if let Some(res) = rx.borrow().clone() {
            return res.map(|r| r.with_fresh_client_playback_nonce());
        }
        if rx.changed().await.is_err() {
            return Err(StreamResolveError::new(
                StreamResolveReason::Network,
                "In-flight stream resolution cancelled.",
            ));
        }
    }
}

pub fn uses_original_audio_track(url: &str, format_tags: Option<&str>) -> bool {
    let mut tags: Vec<String> = Vec::new();
    if let Some((_, query)) = url.split_once('?') {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("xtags=") {
                tags.push(val.to_string());
            }
        }
    }
    if let Some(ft) = format_tags {
        tags.push(ft.to_string());
    }
    let audio_contents: Vec<String> = tags
        .iter()
        .filter_map(|t| audio_content_tag(t))
        .collect();
    audio_contents.is_empty() || audio_contents.iter().all(|c| c == "original")
}

fn audio_content_tag(tags: &str) -> Option<String> {
    for part in tags.split([':', '&']) {
        if let Some(val) = part.strip_prefix("acont=") {
            return Some(val.to_string());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsStreamVariant {
    pub url: String,
    pub bandwidth: u64,
    pub width: u32,
    pub height: u32,
    pub codecs: String,
}

pub fn parse_hls_master_playlist(master_url: &str, content: &str) -> Vec<HlsStreamVariant> {
    let mut variants = Vec::new();
    let mut current_info: Option<&str> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#EXT-X-STREAM-INF:") {
            current_info = Some(trimmed);
        } else if !trimmed.starts_with('#') && !trimmed.is_empty() {
            if let Some(info) = current_info.take() {
                let variant_url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                    trimmed.to_string()
                } else {
                    resolve_hls_variant_url(master_url, trimmed)
                        .unwrap_or_else(|| trimmed.to_string())
                };
                let bandwidth = parse_hls_attr_u64(info, "BANDWIDTH=").unwrap_or(0);
                let (width, height) = parse_hls_resolution(info).unwrap_or((0, 0));
                let codecs = parse_hls_quoted_attr(info, "CODECS=\"").unwrap_or_default();
                variants.push(HlsStreamVariant {
                    url: variant_url,
                    bandwidth,
                    width,
                    height,
                    codecs,
                });
            }
        }
    }
    variants
}

fn resolve_hls_variant_url(master_url: &str, variant: &str) -> Option<String> {
    if variant.starts_with("https://") || variant.starts_with("http://") {
        return Some(variant.to_string());
    }
    let scheme_end = master_url.find("://")?;
    let after_scheme = &master_url[scheme_end + 3..];
    let slash_idx = after_scheme.find('/').unwrap_or(after_scheme.len());
    let origin = &master_url[..scheme_end + 3 + slash_idx];
    if variant.starts_with('/') {
        return Some(format!("{origin}{variant}"));
    }
    let path = &after_scheme[slash_idx..];
    let parent = path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    let joined = format!("{origin}{parent}/{variant}");
    Some(joined)
}

fn parse_hls_attr_u64(info: &str, key: &str) -> Option<u64> {
    let idx = info.find(key)?;
    let rest = &info[idx + key.len()..];
    let end = rest.find(',').unwrap_or(rest.len());
    rest[..end].trim().parse().ok()
}

fn parse_hls_resolution(info: &str) -> Option<(u32, u32)> {
    let idx = info.find("RESOLUTION=")?;
    let rest = &info[idx + 11..];
    let end = rest.find(',').unwrap_or(rest.len());
    let (w, h) = rest[..end].trim().split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

fn parse_hls_quoted_attr(info: &str, key: &str) -> Option<String> {
    let idx = info.find(key)?;
    let rest = &info[idx + key.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn split_mime_and_codecs(raw: &str) -> (String, Option<String>) {
    let mime = raw
        .split(';')
        .next()
        .map(str::trim)
        .unwrap_or(raw)
        .to_string();
    let codecs = raw.find("codecs=\"").and_then(|idx| {
        let rest = &raw[idx + 8..];
        rest.find('"').map(|end| rest[..end].to_string())
    });
    (mime, codecs)
}

fn parse_query_u64(url: &str, prefix: &str) -> Option<u64> {
    url.split(['?', '&'])
        .find_map(|param| param.strip_prefix(prefix))
        .and_then(|val| val.parse().ok())
}

fn simple_hash_hex(input: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hls_master_playlist() {
        let content = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000,RESOLUTION=640x360,CODECS=\"mp4a.40.2\"\nvariant_360.m3u8\n";
        let variants = parse_hls_master_playlist("https://manifest.googlevideo.com/api/manifest/hls_variant/master.m3u8", content);
        assert_eq!(variants.len(), 1);
        assert_eq!(variants[0].height, 360);
        assert_eq!(variants[0].bandwidth, 128000);
        assert_eq!(
            variants[0].url,
            "https://manifest.googlevideo.com/api/manifest/hls_variant/variant_360.m3u8"
        );
    }

    #[test]
    fn detects_dubbed_vs_original_xtags() {
        assert!(uses_original_audio_track(
            "https://rr1.googlevideo.com/videoplayback?itag=251",
            Some("acont=original")
        ));
        assert!(!uses_original_audio_track(
            "https://rr1.googlevideo.com/videoplayback?itag=251",
            Some("acont=dubbed")
        ));
    }
}
