use crate::api::lyrics::lyrics_error::LyricsError;
use crate::api::youtube_browse_operations::YouTubeBrowseOperations;
use crate::api::youtube_repository::{ActiveDownload, AudioStream, YouTubeSource, YouTubeSourceDeps};
use crate::auth::account_selection::AccountProfile;
use crate::auth::auth_error::AuthError;
use crate::auth::auth_manager;
use crate::auth::youtube_session::{WebLoginHooks, YouTubeAuthSession, session_cookie_summary};
use crate::auth::youtube_sync_state::YouTubeSyncState;
use crate::db::history_store::{LocalLibrary, StatisticsPeriod};
use crate::model::metro_easter_egg::MetroEasterEggState;
use crate::model::models::{
    AuthStatusInfo, Chip, Command, Event, HomeSection, LyricsData, PlaybackStatus, SongItem, Track,
};
use crate::model::repeat_mode::RepeatMode;
use crate::network::http_client_provider::HttpClientProvider;
use crate::playback::audio_output::{self as audio, AudioOutput};
use crate::playback::home_feed_loader::{
    home_seed_ids, spawn_home_chip_load, spawn_home_load, spawn_open_home_item,
};
use crate::playback::music_queue::MusicQueue;
use crate::playback::playback_error::PlaybackEngineError;
use crate::playback::playback_failure::PlaybackFailure;
use crate::playback::playback_failure_auto_skip::{
    PlaybackFailureSkipBudget, should_skip_after_playback_failure,
};
use crate::playback::queue_checkpoint_persistence::{
    QueueCheckpointPersistence, QueueStateInput, write_queue_file,
};
use crate::playback::queue_enqueue::enqueue_songs;
use crate::playback::queue_undo::QueueUndo;
use crate::playback::search_and_sync::{spawn_search, spawn_suggestions, spawn_youtube_sync};
use crate::repository::home_feed_cache::HomeFeedCache;
use crate::repository::lyrics_repository::{LyricsRepository, RepositoryConfig, to_ui_lyrics_data};
use crate::youtube::playback::playback_bandwidth_meter::PlaybackBandwidthMeter;
use crate::youtube::playback::playback_event::PlaybackEventKind;
use crate::youtube::playback::playback_event_log::PlaybackEventLog;
use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};

const MAX_HISTORY: usize = 50;
const DEFAULT_HISTORY_DISPLAY: usize = 100;
const DEFAULT_SPEED_DIAL_LIMIT: usize = 44;
const RADIO_LOW_WATERMARK: usize = 3;
const RADIO_BATCH_SIZE: usize = 15;
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

pub(crate) enum SearchAction {
    Display,
    PlayTop,
    EnqueueTop,
}

pub(crate) enum InternalEvent {
    HomeDone(Vec<Track>),
    HomePageDone {
        chips: Vec<Chip>,
        sections: Vec<HomeSection>,
        selected_chip: Option<String>,
    },
    HomeSectionBrowseDone {
        request_id: u64,
        title: String,
        sections: Vec<HomeSection>,
    },
    QueueTracksReady {
        tracks: Vec<Track>,
        shuffle: bool,
    },
    HomeFailed(String),
    SearchDone {
        query: String,
        tracks: Vec<Track>,
        action: SearchAction,
    },
    SearchFailed {
        query: String,
        error: String,
    },
    SuggestionsDone {
        suggest_id: u64,
        query: String,
        suggestions: Vec<String>,
    },
    RadioDone {
        radio_id: u64,
        tracks: Vec<Track>,
        continuation: Option<String>,
    },
    RadioFailed {
        radio_id: u64,
        error: String,
    },
    MetadataUpdated {
        load_id: u64,
        track: Track,
    },
    LyricsDone {
        load_id: u64,
        video_id: String,
        result: Result<Option<LyricsData>, LyricsError>,
    },
    DownloadStarted {
        load_id: u64,
        download: ActiveDownload,
    },
    Loaded {
        load_id: u64,
    },
    SeekApplied {
        load_id: u64,
        position: Duration,
        was_paused: bool,
    },
    SeekFailed {
        load_id: u64,
        error: PlaybackEngineError,
    },
    LoadFailed {
        load_id: u64,
        title: String,
        error: PlaybackEngineError,
    },
    YouTubeSyncDone {
        session: YouTubeAuthSession,
        profile: Option<AccountProfile>,
        liked: Vec<Track>,
        history: Vec<Track>,
        error: Option<String>,
    },
    YouTubeWebLoginDone {
        result: Result<YouTubeAuthSession, AuthError>,
    },
}

pub struct EngineHandle {
    pub cmd_tx: mpsc::UnboundedSender<Command>,
    evt_tx: broadcast::Sender<Event>,
}

impl EngineHandle {
    pub fn send(&self, cmd: Command) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.evt_tx.subscribe()
    }
}

#[derive(Clone)]
pub struct PlayerEngineDeps {
    pub http: HttpClientProvider,
    pub network_state: Arc<PlaybackNetworkStateStore>,
    pub bandwidth_meter: Arc<PlaybackBandwidthMeter>,
    pub event_log: Arc<PlaybackEventLog>,
    pub youtube_sync_state: Arc<YouTubeSyncState>,
    pub web_login_hooks: WebLoginHooks,
    pub home_cache: Arc<HomeFeedCache>,
    pub metro_easter_egg: Arc<MetroEasterEggState>,
}

impl PlayerEngineDeps {
    fn youtube_source_deps(&self) -> YouTubeSourceDeps {
        YouTubeSourceDeps {
            http: self.http.clone(),
            network_state: Arc::clone(&self.network_state),
            bandwidth_meter: Arc::clone(&self.bandwidth_meter),
            event_log: Arc::clone(&self.event_log),
        }
    }
}

pub fn start_with_deps(deps: PlayerEngineDeps) -> Result<EngineHandle, PlaybackEngineError> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (evt_tx, _) = broadcast::channel(64);
    let audio = AudioOutput::open()?;

    tokio::spawn(engine_loop(deps, audio, cmd_rx, evt_tx.clone()));

    Ok(EngineHandle { cmd_tx, evt_tx })
}

struct PlayerState {
    deps: PlayerEngineDeps,
    status: PlaybackStatus,
    current: Option<Track>,
    queue: MusicQueue,
    history: Vec<Track>,
    library: LocalLibrary,
    auth_session: Option<YouTubeAuthSession>,
    stats_period: StatisticsPeriod,
    cached_home: Vec<Track>,
    volume: f32,
    autoplay: bool,
    repeat_mode: RepeatMode,
    lrclib_fallback: bool,
    queue_undo: Option<QueueUndo>,
    queue_persistence: QueueCheckpointPersistence,
    radio_seed: Option<String>,
    radio_continuation: Option<String>,
    radio_fetching: bool,
    radio_counter: Arc<AtomicU64>,
    suggest_counter: Arc<AtomicU64>,
    load_counter: Arc<AtomicU64>,
    home_counter: Arc<AtomicU64>,
    selection_id: u64,
    skip_budget: PlaybackFailureSkipBudget,
    active_download: Option<ActiveDownload>,
    is_seeking: bool,
    lyrics_repo: Arc<LyricsRepository>,
    evt_tx: broadcast::Sender<Event>,
}

impl PlayerState {
    fn new(
        deps: PlayerEngineDeps,
        library: LocalLibrary,
        auth_session: Option<YouTubeAuthSession>,
        evt_tx: broadcast::Sender<Event>,
    ) -> Self {
        let lyrics_repo = Arc::new(LyricsRepository::new(deps.http.clone()));
        Self {
            deps,
            status: PlaybackStatus::Stopped,
            current: None,
            queue: MusicQueue::new(),
            history: Vec::new(),
            library,
            auth_session,
            stats_period: StatisticsPeriod::Week,
            cached_home: Vec::new(),
            volume: 1.0,
            autoplay: true,
            repeat_mode: RepeatMode::Off,
            lrclib_fallback: true,
            queue_undo: None,
            queue_persistence: QueueCheckpointPersistence::new(),
            radio_seed: None,
            radio_continuation: None,
            radio_fetching: false,
            radio_counter: Arc::new(AtomicU64::new(0)),
            suggest_counter: Arc::new(AtomicU64::new(0)),
            load_counter: Arc::new(AtomicU64::new(0)),
            home_counter: Arc::new(AtomicU64::new(0)),
            selection_id: 0,
            skip_budget: PlaybackFailureSkipBudget::new(),
            active_download: None,
            is_seeking: false,
            lyrics_repo,
            evt_tx,
        }
    }

    fn emit(&self, evt: Event) {
        let _ = self.evt_tx.send(evt);
    }

    fn upcoming_tracks(&self) -> Vec<Track> {
        let start = (self.queue.current_index() + 1).max(0) as usize;
        self.queue
            .songs()
            .into_iter()
            .skip(start)
            .map(|s| s.to_track())
            .collect()
    }

    fn upcoming_len(&self) -> usize {
        let start = (self.queue.current_index() + 1).max(0) as usize;
        self.queue.len().saturating_sub(start)
    }

    fn sync_queue_with_current(&mut self) {
        let mut songs: Vec<SongItem> = self.history.iter().map(SongItem::from_track).collect();
        let cur_idx = if let Some(curr) = &self.current {
            let idx = songs.len() as isize;
            songs.push(SongItem::from_track(curr));
            idx
        } else {
            -1
        };
        let upcoming: Vec<SongItem> = self.upcoming_tracks().into_iter().map(SongItem::from).collect();
        songs.extend(upcoming);
        let was_shuffled = self.queue.is_shuffled();
        self.queue.set_queue(songs, cur_idx, false);
        self.queue.restore_shuffle_mode(was_shuffled);
    }

    fn emit_queue(&self) {
        self.emit(Event::QueueChanged(self.upcoming_tracks()));
    }

    fn persist_checkpoint(&mut self, position_ms: u64) {
        if self.queue.is_empty() {
            self.queue_persistence.persist(
                None,
                |q| write_queue_file("queue_state.json", q),
                |p| write_queue_file("queue_position.json", p),
            );
            return;
        }
        let input = QueueStateInput {
            snapshot: self.queue.snapshot(),
            position_ms,
            repeat_mode: self.repeat_mode,
            queue_title: None,
            explicit_radio_queue: false,
            radio_seed_song_id: self.radio_seed.clone(),
            radio_playlist_id: None,
            radio_params: None,
            radio_queue_finite: None,
            was_playing: matches!(self.status, PlaybackStatus::Playing | PlaybackStatus::Loading),
        };
        self.queue_persistence.persist(
            Some(&input),
            |q| write_queue_file("queue_state.json", q),
            |p| write_queue_file("queue_position.json", p),
        );
    }

    fn build_speed_dial_tracks(&self) -> Vec<Track> {
        let mut items = self.library.speed_dial_tracks(DEFAULT_SPEED_DIAL_LIMIT);
        if items.len() < DEFAULT_SPEED_DIAL_LIMIT && !self.cached_home.is_empty() {
            let mut seen: HashSet<String> = items.iter().map(|t| t.video_id.clone()).collect();
            for track in &self.cached_home {
                if seen.insert(track.video_id.clone()) {
                    items.push(track.clone());
                    if items.len() >= DEFAULT_SPEED_DIAL_LIMIT {
                        break;
                    }
                }
            }
        }
        items
    }

    fn emit_library(&self) {
        self.emit(Event::LibraryUpdated {
            liked: self.library.liked_tracks(),
            history: self.library.history_tracks(DEFAULT_HISTORY_DISPLAY),
            speed_dial: self.build_speed_dial_tracks(),
        });
        self.emit(Event::StatsUpdated(
            self.library.compute_stats(self.stats_period),
        ));
    }

    fn emit_auth_state(&self, syncing: bool, status_text: String) {
        let info = match &self.auth_session {
            Some(s) => AuthStatusInfo {
                signed_in: true,
                syncing,
                account_name: s.account.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
                account_email: s.account.as_ref().map(|a| a.email.clone()).unwrap_or_default(),
                account_handle: s.account.as_ref().map(|a| a.handle.clone()).unwrap_or_default(),
                status_text,
            },
            None => AuthStatusInfo {
                signed_in: false,
                syncing,
                status_text,
                ..Default::default()
            },
        };
        self.emit(Event::AuthStateChanged(info));
    }

    fn emit_snapshot(&self, audio: &AudioOutput) {
        self.emit_library();
        self.emit_auth_state(false, String::new());
        self.emit(Event::TrackChanged(self.current.clone()));
        self.emit(Event::PlaybackStateChanged(self.status));
        self.emit(Event::VolumeChanged(self.volume));
        self.emit(Event::AutoplayChanged(self.autoplay));
        self.emit(Event::ShuffleChanged(self.queue.is_shuffled()));
        self.emit(Event::RepeatModeChanged(self.repeat_mode));
        self.emit(Event::QueueUndoAvailable(self.queue_undo.is_some()));
        self.emit_queue();
        if let Some(track) = &self.current {
            self.emit(Event::Progress {
                position: audio.position(),
                duration: track.duration,
            });
        }
    }

    fn push_history(&mut self, track: Track) {
        self.history.push(track);
        if self.history.len() > MAX_HISTORY {
            self.history.remove(0);
        }
    }

    fn cancel_pending(&self) -> u64 {
        self.load_counter.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn is_current_load(&self, id: u64) -> bool {
        self.load_counter.load(Ordering::Acquire) == id
    }

    fn cancel_pending_radio(&mut self) -> u64 {
        self.radio_fetching = false;
        self.radio_counter.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn is_current_radio(&self, id: u64) -> bool {
        self.radio_counter.load(Ordering::Acquire) == id
    }

    fn cancel_active_download(&mut self) {
        if let Some(dl) = self.active_download.take() {
            dl.cancel();
        }
    }

    fn prewarm_next(&self, source: &Arc<YouTubeSource>) {
        if let Some(next_song) = self.queue.peek_next() {
            let next_track = next_song.to_track();
            let source = Arc::clone(source);
            tokio::spawn(async move {
                source.prewarm(&next_track).await;
            });
        }
    }

    fn maybe_fetch_radio(
        &mut self,
        source: &Arc<YouTubeSource>,
        internal_tx: &mpsc::UnboundedSender<InternalEvent>,
        force_new_seed: bool,
    ) {
        if !self.autoplay || self.upcoming_len() >= RADIO_LOW_WATERMARK {
            return;
        }
        if self.radio_fetching && !force_new_seed {
            return;
        }

        let Some(current_id) = self.current.as_ref().map(|t| t.video_id.clone()) else {
            return;
        };

        let (seed_id, continuation) = if force_new_seed || self.radio_seed.is_none() {
            self.radio_seed = Some(current_id.clone());
            self.radio_continuation = None;
            (current_id, None)
        } else if let Some(token) = self.radio_continuation.clone() {
            (
                self.radio_seed.clone().unwrap_or_else(|| current_id.clone()),
                Some(token),
            )
        } else {
            self.radio_seed = Some(current_id.clone());
            (current_id, None)
        };

        let radio_id = self.cancel_pending_radio();
        self.radio_fetching = true;

        let source = Arc::clone(source);
        let internal_tx = internal_tx.clone();
        tokio::spawn(async move {
            match source
                .get_radio_tracks(&seed_id, continuation.as_deref(), RADIO_BATCH_SIZE)
                .await
            {
                Ok((tracks, next_token)) => {
                    let _ = internal_tx.send(InternalEvent::RadioDone {
                        radio_id,
                        tracks,
                        continuation: next_token,
                    });
                }
                Err(error) => {
                    let _ = internal_tx.send(InternalEvent::RadioFailed {
                        radio_id,
                        error: error.to_string(),
                    });
                }
            }
        });
    }

    fn stop_playback(&mut self, audio: &AudioOutput, record_history: bool) {
        self.cancel_pending();
        self.cancel_pending_radio();
        self.is_seeking = false;
        self.cancel_active_download();
        audio.clear();
        if let Some(prev) = self.current.take() {
            if record_history
                && matches!(self.status, PlaybackStatus::Playing | PlaybackStatus::Paused)
            {
                self.push_history(prev);
            }
        }
        self.status = PlaybackStatus::Stopped;
        self.emit(Event::TrackChanged(None));
        self.emit(Event::PlaybackStateChanged(PlaybackStatus::Stopped));
    }

    fn fetch_lyrics_for_track(
        &self,
        load_id: u64,
        track: Track,
        source: &Arc<YouTubeSource>,
        internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    ) {
        self.emit(Event::LyricsLoading {
            video_id: track.video_id.clone(),
        });
        let lyrics_source = Arc::clone(source);
        let lyrics_repo = Arc::clone(&self.lyrics_repo);
        let load_counter = Arc::clone(&self.load_counter);
        let tx = internal_tx.clone();
        let allow_lrclib = self.lrclib_fallback;
        let video_id = track.video_id.clone();
        tokio::spawn(async move {
            let cfg = RepositoryConfig {
                enable_lrclib: allow_lrclib,
                ..Default::default()
            };
            let result = lyrics_repo
                .get_lyrics(Some(lyrics_source.innertube()), &track, &cfg, false)
                .await
                .map(|opt| opt.map(|res| to_ui_lyrics_data(&res)));
            if load_counter.load(Ordering::Acquire) == load_id {
                let _ = tx.send(InternalEvent::LyricsDone {
                    load_id,
                    video_id,
                    result,
                });
            }
        });
    }

    fn start_track(
        &mut self,
        track: Track,
        record_history: bool,
        reset_radio: bool,
        source: &Arc<YouTubeSource>,
        audio: &AudioOutput,
        internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    ) {
        if let Some(prev) = self.current.take() {
            if record_history
                && matches!(self.status, PlaybackStatus::Playing | PlaybackStatus::Paused)
            {
                self.push_history(prev);
            }
        }

        let load_id = self.cancel_pending();
        self.is_seeking = false;
        self.cancel_active_download();
        audio.clear();

        self.current = Some(track.clone());
        self.sync_queue_with_current();
        self.status = PlaybackStatus::Loading;
        self.emit(Event::TrackChanged(Some(track.clone())));
        self.emit(Event::PlaybackStateChanged(PlaybackStatus::Loading));
        self.emit(Event::Progress {
            position: Duration::ZERO,
            duration: track.duration,
        });
        self.persist_checkpoint(0);

        if track.artist.is_empty() || track.duration.is_none() {
            let meta_source = Arc::clone(source);
            let meta_track = track.clone();
            let meta_counter = Arc::clone(&self.load_counter);
            let meta_tx = internal_tx.clone();
            tokio::spawn(async move {
                let enriched = meta_source.enrich_track(&meta_track).await;
                if meta_counter.load(Ordering::Acquire) == load_id {
                    let _ = meta_tx.send(InternalEvent::MetadataUpdated {
                        load_id,
                        track: enriched,
                    });
                }
            });
        }

        self.fetch_lyrics_for_track(load_id, track.clone(), source, internal_tx);

        let stream_source = Arc::clone(source);
        let handles = audio.handles();
        let load_counter = Arc::clone(&self.load_counter);
        let internal_tx_bg = internal_tx.clone();
        let video_id = track.video_id.clone();
        let title = track.title.clone();

        tokio::spawn(async move {
            let total_start = Instant::now();
            let stream = match stream_source.open_audio_stream(&video_id).await {
                Ok(s) => s,
                Err(error) => {
                    let _ = internal_tx_bg.send(InternalEvent::LoadFailed {
                        load_id,
                        title,
                        error: error.into(),
                    });
                    return;
                }
            };

            if load_counter.load(Ordering::Acquire) != load_id {
                if let AudioStream::LiveStream { download, .. } = stream {
                    download.cancel();
                }
                return;
            }

            if let AudioStream::LiveStream { download, .. } = &stream {
                let _ = internal_tx_bg.send(InternalEvent::DownloadStarted {
                    load_id,
                    download: download.clone(),
                });
            }

            let decode_start = Instant::now();
            match audio::load_and_play(
                handles,
                stream,
                Duration::ZERO,
                false,
                load_counter,
                load_id,
            )
            .await
            {
                Ok(true) => {
                    tracing::debug!(
                        decode_ms = decode_start.elapsed().as_millis() as u64,
                        total_ms = total_start.elapsed().as_millis() as u64,
                        "time-to-audio"
                    );
                    let _ = internal_tx_bg.send(InternalEvent::Loaded { load_id });
                }
                Ok(false) => {}
                Err(error) => {
                    let _ = internal_tx_bg.send(InternalEvent::LoadFailed {
                        load_id,
                        title,
                        error,
                    });
                }
            }
        });

        self.prewarm_next(source);
        self.maybe_fetch_radio(source, internal_tx, reset_radio);
    }

    fn seek_to(
        &mut self,
        pos: Duration,
        source: &Arc<YouTubeSource>,
        audio: &AudioOutput,
        internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    ) {
        if !matches!(self.status, PlaybackStatus::Playing | PlaybackStatus::Paused) {
            return;
        }
        let Some(track) = self.current.clone() else {
            return;
        };

        let target = match track.duration {
            Some(total) if total > Duration::from_secs(1) => {
                pos.min(total - Duration::from_millis(500))
            }
            _ => pos,
        };

        if audio.is_seekable() {
            match audio.try_seek(target) {
                Ok(()) => {
                    self.emit(Event::Progress {
                        position: target,
                        duration: track.duration,
                    });
                }
                Err(e) => {
                    tracing::error!(error = %e, "Seek failed");
                    self.emit(Event::Error(format!("Seek failed: {e}")));
                }
            }
            return;
        }

        let was_paused = self.status == PlaybackStatus::Paused;
        let load_id = self.cancel_pending();
        self.is_seeking = true;

        self.emit(Event::Progress {
            position: target,
            duration: track.duration,
        });

        let active_dl = self.active_download.clone();

        if active_dl.as_ref().is_none_or(|d| !d.is_ready()) {
            self.emit(Event::PlaybackStateChanged(PlaybackStatus::Loading));
        }

        let handles = audio.handles();
        let load_counter = Arc::clone(&self.load_counter);
        let internal_tx = internal_tx.clone();
        let seek_source = Arc::clone(source);
        let seek_video_id = track.video_id.clone();

        tokio::spawn(async move {
            let t = Instant::now();
            let file_info = if let Some(cached) = seek_source.cached_audio_file_async(&seek_video_id).await {
                Ok(cached)
            } else if let Some(dl) = active_dl {
                dl.wait_ready().await.map_err(PlaybackEngineError::from)
            } else {
                Err(PlaybackEngineError::StreamNotCached)
            };

            if load_counter.load(Ordering::Acquire) != load_id {
                return;
            }

            let (path, byte_len) = match file_info {
                Ok(info) => info,
                Err(error) => {
                    let _ = internal_tx.send(InternalEvent::SeekFailed { load_id, error });
                    return;
                }
            };

            let stream = AudioStream::CachedFile {
                path,
                byte_len,
                hint: "mp4",
            };

            match audio::load_and_play(
                handles,
                stream,
                target,
                was_paused,
                load_counter,
                load_id,
            )
            .await
            {
                Ok(true) => {
                    tracing::debug!(
                        target_ms = target.as_millis() as u64,
                        elapsed_ms = t.elapsed().as_millis() as u64,
                        "seek upgrade completed"
                    );
                    let _ = internal_tx.send(InternalEvent::SeekApplied {
                        load_id,
                        position: target,
                        was_paused,
                    });
                }
                Ok(false) => {}
                Err(error) => {
                    let _ = internal_tx.send(InternalEvent::SeekFailed { load_id, error });
                }
            }
        });
    }

    fn enqueue_or_play(
        &mut self,
        track: Track,
        source: &Arc<YouTubeSource>,
        audio: &AudioOutput,
        internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    ) {
        if self.current.is_none() && self.status == PlaybackStatus::Stopped {
            self.start_track(track, false, true, source, audio, internal_tx);
        } else {
            let was_empty = self.upcoming_len() == 0;
            enqueue_songs(
                &mut self.queue,
                vec![SongItem::from_track(&track)],
                false,
                false,
                false,
            );
            self.emit_queue();
            self.persist_checkpoint(audio.position().as_millis() as u64);
            if was_empty {
                self.prewarm_next(source);
            }
        }
    }

    fn advance_next(
        &mut self,
        source: &Arc<YouTubeSource>,
        audio: &AudioOutput,
        internal_tx: &mpsc::UnboundedSender<InternalEvent>,
        is_auto_end: bool,
    ) {
        if is_auto_end && self.repeat_mode == RepeatMode::One {
            if let Some(curr) = self.current.clone() {
                self.start_track(curr, false, false, source, audio, internal_tx);
                return;
            }
        }

        if let Some(next_song) = self.queue.next() {
            let next_track = next_song.to_track();
            self.emit_queue();
            self.start_track(next_track, true, false, source, audio, internal_tx);
        } else if self.repeat_mode == RepeatMode::All && !self.queue.is_empty() {
            if let Some(first_song) = self.queue.skip_to(0) {
                self.history.clear();
                self.emit_queue();
                self.start_track(first_song.to_track(), false, false, source, audio, internal_tx);
            } else {
                self.stop_playback(audio, true);
            }
        } else {
            self.stop_playback(audio, true);
        }
    }
}

async fn engine_loop(
    deps: PlayerEngineDeps,
    audio: AudioOutput,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    evt_tx: broadcast::Sender<Event>,
) {
    let yt_deps = deps.youtube_source_deps();
    let (library, auth_session) = tokio::task::spawn_blocking(|| {
        (LocalLibrary::load(), YouTubeAuthSession::load())
    })
    .await
    .unwrap_or_else(|_| (LocalLibrary::load(), YouTubeAuthSession::load()));
    let mut state = PlayerState::new(deps, library, auth_session, evt_tx.clone());
    state.emit_library();

    let source = match YouTubeSource::new(yt_deps).await {
        Ok(src) => Arc::new(src),
        Err(err) => {
            let _ = evt_tx.send(Event::Error(err.to_string()));
            // Keep engine alive for local library/cache commands until Quit
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    Command::RequestStatus => state.emit_snapshot(&audio),
                    Command::ToggleLike(t) => {
                        let liked = state.library.toggle_like(&t);
                        state.emit_library();
                        if let Some(session) = state.auth_session.clone() {
                            let http = state.deps.http.clone();
                            let vid = t.video_id.clone();
                            tokio::spawn(async move {
                                let _ = auth_manager::set_like_status(&http, &session, &vid, liked)
                                    .await;
                            });
                        }
                    }
                    Command::ClearHistory => {
                        state.library.clear_history();
                        state.emit_library();
                    }
                    Command::SignInYouTube(raw) => match YouTubeAuthSession::from_cookie(&raw) {
                        Ok(session) => {
                            let _ = session.save_async().await;
                            state.auth_session = Some(session);
                            state.emit_auth_state(false, "Saved session".into());
                        }
                        Err(err) => state.emit_auth_state(false, err.to_string()),
                    },
                    Command::LaunchYouTubeWebLogin => {
                        state.emit_auth_state(false, "Reconnect internet to sign in".into());
                    }
                    Command::SignOutYouTube => {
                        YouTubeAuthSession::clear(
                            &state.deps.web_login_hooks,
                            &state.deps.youtube_sync_state,
                        );
                        state.auth_session = None;
                        state.emit_auth_state(false, "Signed out".into());
                    }
                    Command::SyncYouTubeLibrary => {}
                    Command::SetStatsPeriod(period) => {
                        state.stats_period = period;
                        state.emit(Event::StatsUpdated(state.library.compute_stats(period)));
                    }
                    Command::Quit => {
                        state.stop_playback(&audio, false);
                        let writer = state.library.take_writer();
                        let _ = tokio::task::spawn_blocking(move || {
                            if let Some(w) = writer {
                                w.flush(Duration::from_secs(2));
                            }
                            crate::storage::flush_pending_writes(Duration::from_secs(2));
                        })
                        .await;
                        break;
                    }
                    _ => {
                        let _ = evt_tx.send(Event::Error(
                            "Offline: restart or check connection".to_string(),
                        ));
                    }
                }
            }
            return;
        }
    };

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel();
    let mut tick = tokio::time::interval(Duration::from_millis(500));

    // Automatically validate & sync YouTube library on startup if signed in.
    if let Some(session) = state.auth_session.clone() {
        state.emit_auth_state(true, "Syncing YouTube Music...".into());
        spawn_youtube_sync(&state.deps.http, session, internal_tx.clone());
    } else {
        state.emit_auth_state(false, String::new());
    }

    loop {
        tokio::select! {
            _ = tick.tick() => {
                if state.status == PlaybackStatus::Playing && !state.is_seeking {
                    if audio.is_empty() {
                        state.advance_next(&source, &audio, &internal_tx, true);
                    } else {
                        let pos = audio.position();
                        let cur_load = state.load_counter.load(Ordering::Acquire);
                        state
                            .skip_budget
                            .observe_progress(cur_load, pos.as_millis() as u64);
                        state.emit(Event::Progress {
                            position: pos,
                            duration: state.current.as_ref().and_then(|t| t.duration),
                        });
                    }
                }
            }

            Some(internal) = internal_rx.recv() => {
                match internal {
                    InternalEvent::HomeDone(tracks) => {
                        state.cached_home = tracks.clone();
                        state.emit(Event::HomeLoaded(tracks));
                        state.emit_library();
                    }
                    InternalEvent::HomePageDone {
                        chips,
                        sections,
                        selected_chip,
                    } => {
                        state.emit(Event::HomePageLoaded {
                            chips,
                            sections,
                            selected_chip,
                        });
                    }
                    InternalEvent::HomeSectionBrowseDone {
                        request_id,
                        title,
                        sections,
                    } => {
                        state.emit(Event::HomeSectionBrowseLoaded {
                            request_id,
                            title,
                            sections,
                        });
                    }
                    InternalEvent::QueueTracksReady {
                        mut tracks,
                        shuffle,
                    } => {
                        if tracks.is_empty() {
                            continue;
                        }
                        if shuffle && tracks.len() > 1 {
                            let mut rng = crate::playback::spread_shuffle::SimpleRng::from_time();
                            for i in (1..tracks.len()).rev() {
                                let j = rng.gen_range(i + 1);
                                tracks.swap(i, j);
                            }
                        }
                        let songs: Vec<SongItem> = tracks.iter().map(SongItem::from_track).collect();
                        state.queue.set_queue(songs, 0, false);
                        state.emit_queue();
                        let first = tracks.remove(0);
                        state.selection_id += 1;
                        state.start_track(first, true, false, &source, &audio, &internal_tx);
                    }
                    InternalEvent::HomeFailed(error) => {
                        tracing::error!(error = %error, "Home load failed");
                        state.emit(Event::Error(format!("Home load failed: {error}")));
                    }
                    InternalEvent::SearchDone { query, tracks, action } => match action {
                        SearchAction::Display => {
                            state.emit(Event::SearchResults { query, tracks });
                        }
                        SearchAction::PlayTop => {
                            if let Some(top) = tracks.into_iter().next() {
                                state.selection_id += 1;
                                state.start_track(top, true, true, &source, &audio, &internal_tx);
                            } else {
                                state.emit(Event::Error(format!("No tracks found for '{query}'")));
                            }
                        }
                        SearchAction::EnqueueTop => {
                            if let Some(top) = tracks.into_iter().next() {
                                state.enqueue_or_play(top, &source, &audio, &internal_tx);
                            } else {
                                state.emit(Event::Error(format!("No tracks found for '{query}'")));
                            }
                        }
                    },
                    InternalEvent::SearchFailed { query, error } => {
                        state.emit(Event::Error(format!("Search '{query}' failed: {error}")));
                    }
                    InternalEvent::SuggestionsDone { suggest_id, query, suggestions } => {
                        if state.suggest_counter.load(Ordering::Acquire) == suggest_id {
                            state.emit(Event::SearchSuggestions { query, suggestions });
                        }
                    }
                    InternalEvent::RadioDone { radio_id, tracks, continuation } => {
                        if state.is_current_radio(radio_id) {
                            state.radio_fetching = false;
                            state.radio_continuation = continuation;

                            if state.autoplay {
                                let was_empty = state.upcoming_len() == 0;
                                let mut existing: HashSet<String> = HashSet::new();
                                if let Some(curr) = &state.current {
                                    existing.insert(curr.video_id.clone());
                                }
                                for t in &state.upcoming_tracks() {
                                    existing.insert(t.video_id.clone());
                                }
                                for t in &state.history {
                                    existing.insert(t.video_id.clone());
                                }

                                let new_recs: Vec<SongItem> = tracks
                                    .into_iter()
                                    .filter(|track| existing.insert(track.video_id.clone()))
                                    .map(|track| SongItem::from_track(&track).as_recommended())
                                    .collect();
                                let added = new_recs.len();
                                if added > 0 {
                                    state.queue.append_page(new_recs);
                                    state.emit_queue();
                                    state.persist_checkpoint(audio.position().as_millis() as u64);
                                    if was_empty {
                                        state.prewarm_next(&source);
                                    }
                                }
                            }
                        }
                    }
                    InternalEvent::RadioFailed { radio_id, error } => {
                        if state.is_current_radio(radio_id) {
                            state.radio_fetching = false;
                            tracing::warn!(radio_id, error = %error, "Auto-radio failed");
                        }
                    }
                    InternalEvent::MetadataUpdated { load_id, track } => {
                        if state.is_current_load(load_id) {
                            let had_no_artist = state
                                .current
                                .as_ref()
                                .is_some_and(|t| t.artist.is_empty());
                            state.current = Some(track.clone());
                            if state.library.update_track_metadata(&track) {
                                state.emit_library();
                            }
                            state.emit(Event::TrackChanged(Some(track.clone())));
                            if had_no_artist && !track.artist.is_empty() && state.lrclib_fallback {
                                state.fetch_lyrics_for_track(load_id, track.clone(), &source, &internal_tx);
                            }
                            if matches!(state.status, PlaybackStatus::Playing | PlaybackStatus::Paused)
                                && !state.is_seeking
                            {
                                state.emit(Event::Progress {
                                    position: audio.position(),
                                    duration: track.duration,
                                });
                            }
                        }
                    }
                    InternalEvent::LyricsDone {
                        load_id,
                        video_id,
                        result,
                    } => {
                        if state.is_current_load(load_id) {
                            match result {
                                Ok(lyrics) => {
                                    state.emit(Event::LyricsLoaded {
                                        video_id,
                                        lyrics,
                                        error: None,
                                    });
                                }
                                Err(err) => {
                                    state.emit(Event::LyricsLoaded {
                                        video_id,
                                        lyrics: None,
                                        error: Some(err.to_string()),
                                    });
                                }
                            }
                        }
                    }
                    InternalEvent::DownloadStarted { load_id, download } => {
                        if state.is_current_load(load_id) {
                            state.active_download = Some(download);
                        } else {
                            download.cancel();
                        }
                    }
                    InternalEvent::Loaded { load_id } => {
                        if state.is_current_load(load_id) {
                            state.status = PlaybackStatus::Playing;
                            if let Some(track) = state.current.clone() {
                                state.library.record_play(&track);
                                state.emit_library();
                                state.deps.event_log.info(
                                    PlaybackEventKind::Player,
                                    &format!("Loaded '{}'", track.title),
                                    Some(&track.video_id),
                                    BTreeMap::new(),
                                );
                            }
                            state.emit(Event::PlaybackStateChanged(PlaybackStatus::Playing));
                            state.emit(Event::Progress {
                                position: Duration::ZERO,
                                duration: state.current.as_ref().and_then(|t| t.duration),
                            });
                            state.persist_checkpoint(0);
                        }
                    }
                    InternalEvent::SeekApplied { load_id, position, was_paused } => {
                        if state.is_current_load(load_id) {
                            state.is_seeking = false;
                            state.status = if was_paused {
                                PlaybackStatus::Paused
                            } else {
                                PlaybackStatus::Playing
                            };
                            state.emit(Event::PlaybackStateChanged(state.status));
                            state.emit(Event::Progress {
                                position,
                                duration: state.current.as_ref().and_then(|t| t.duration),
                            });
                        }
                    }
                    InternalEvent::SeekFailed { load_id, error } => {
                        if state.is_current_load(load_id) {
                            state.is_seeking = false;
                            tracing::error!(load_id, error = %error, "Seek failed");
                            state.emit(Event::PlaybackStateChanged(state.status));
                            state.emit(Event::Error(format!("Seek failed: {error}")));
                        }
                    }
                    InternalEvent::YouTubeWebLoginDone { result } => match result {
                        Ok(session) => {
                            let summary = session_cookie_summary(&session.cookie);
                            state.deps.event_log.info(
                                PlaybackEventKind::Sync,
                                &format!("YouTube web sign-in succeeded ({summary})"),
                                None,
                                BTreeMap::new(),
                            );
                            if let Err(err) = session.save_async().await {
                                state.emit_auth_state(false, err.to_string());
                            } else {
                                state.auth_session = Some(session.clone());
                                state.emit_auth_state(true, "Signed in — syncing YouTube Music...".into());
                                spawn_youtube_sync(&state.deps.http, session.clone(), internal_tx.clone());
                                spawn_home_load(
                                    &state.deps.http,
                                    &state.deps.home_cache,
                                    &source,
                                    &internal_tx,
                                    true,
                                    home_seed_ids(&state.library),
                                    Some(session),
                                    &state.home_counter,
                                );
                            }
                        }
                        Err(err) => {
                            state.emit_auth_state(false, err.to_string());
                        }
                    },
                    InternalEvent::YouTubeSyncDone {
                        mut session,
                        profile,
                        liked,
                        history,
                        error,
                    } => {
                        let sync_state = &state.deps.youtube_sync_state;
                        if let Some(p) = profile {
                            session.account = Some(p);
                            let session_to_save = session.clone();
                            tokio::spawn(async move {
                                let _ = session_to_save.save_async().await;
                            });
                            sync_state.succeeded("account_info");
                        }
                        let added_liked = state.library.merge_remote_liked(&liked);
                        let added_hist = state.library.merge_remote_history(&history);
                        if !liked.is_empty() {
                            sync_state.succeeded("liked_songs");
                        }
                        if !history.is_empty() {
                            sync_state.succeeded("history");
                        }
                        state.auth_session = Some(session);
                        if added_liked > 0 || added_hist > 0 {
                            state.emit_library();
                        }
                        let status = if let Some(err) = error {
                            sync_state.failed("library_sync", &err);
                            err
                        } else {
                            format!(
                                "Synced {} liked (+{added_liked}), {} history (+{added_hist})",
                                liked.len(),
                                history.len()
                            )
                        };
                        state.emit_auth_state(false, status);
                    }
                    InternalEvent::LoadFailed { load_id, title, error } => {
                        if state.is_current_load(load_id) {
                            let video_id = state.current.as_ref().map(|t| t.video_id.clone());
                            let error_msg = error.to_string();
                            let failure = PlaybackFailure::from_error(
                                "load",
                                &error_msg,
                                video_id.clone(),
                                0,
                            );
                            let summary = failure.user_summary();
                            tracing::error!(
                                title = %title,
                                category = failure.category.as_str(),
                                error = %error,
                                "Failed to play track"
                            );
                            state.deps.event_log.error(
                                PlaybackEventKind::Player,
                                "PlayerSession",
                                &format!(
                                    "Failed to play '{title}' [{}]: {error}",
                                    failure.category.as_str()
                                ),
                                None,
                            );
                            state.is_seeking = false;
                            state.cancel_active_download();

                            let can_skip = should_skip_after_playback_failure(
                                true,
                                true,
                                true,
                                state.repeat_mode == RepeatMode::One,
                                false,
                            ) && state.queue.peek_next().is_some()
                                && state.skip_budget.try_advance(load_id, state.selection_id);

                            if can_skip {
                                let mut details = BTreeMap::new();
                                details.insert(
                                    "category".to_string(),
                                    failure.category.as_str().to_string(),
                                );
                                details.insert(
                                    "consecutiveSkips".to_string(),
                                    state.skip_budget.consecutive_skips().to_string(),
                                );
                                state.deps.event_log.warn(
                                    PlaybackEventKind::Recovery,
                                    "Auto-skipping track after unrecoverable load failure",
                                    video_id.as_deref(),
                                    details,
                                    None,
                                );
                                state.emit(Event::Error(format!(
                                    "Skipped '{title}': {summary}"
                                )));
                                state.advance_next(&source, &audio, &internal_tx, true);
                            } else {
                                state.status = PlaybackStatus::Stopped;
                                state.emit(Event::PlaybackStateChanged(PlaybackStatus::Stopped));
                                state.emit(Event::Error(format!(
                                    "Failed to play '{title}': {summary}"
                                )));
                            }
                        }
                    }
                }
            }

            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    Command::LoadHome { force_refresh } => {
                        spawn_home_load(
                            &state.deps.http,
                            &state.deps.home_cache,
                            &source,
                            &internal_tx,
                            force_refresh,
                            home_seed_ids(&state.library),
                            state.auth_session.clone(),
                            &state.home_counter,
                        );
                    }
                    Command::LoadHomeChip { chip_title, params } => {
                        spawn_home_chip_load(
                            &state.deps.http,
                            &state.deps.home_cache,
                            &source,
                            &internal_tx,
                            chip_title,
                            params,
                            state.auth_session.clone(),
                            &state.home_counter,
                        );
                    }
                    Command::OpenHomeItem {
                        kind,
                        id,
                        params,
                        title,
                        subtitle,
                        thumbnail_url,
                    } => {
                        if matches!(kind.as_str(), "song" | "video" | "episode") {
                            let track = Track {
                                video_id: id,
                                title,
                                artist: subtitle,
                                duration: None,
                                thumbnail_url,
                            };
                            state.selection_id += 1;
                            state.start_track(track, true, true, &source, &audio, &internal_tx);
                        } else {
                            spawn_open_home_item(
                                &state.deps.http,
                                &source,
                                &internal_tx,
                                kind,
                                id,
                                params,
                                title,
                                state.auth_session.clone(),
                            );
                        }
                    }
                    Command::FetchHomeSectionBrowse {
                        request_id,
                        browse_id,
                        params,
                        title,
                    } => {
                        let tx = internal_tx.clone();
                        let auth = state.auth_session.clone();
                        let http = state.deps.http.clone();
                        tokio::spawn(async move {
                            let sections = match YouTubeBrowseOperations::get_browse(
                                &http,
                                &browse_id,
                                params.as_deref(),
                                auth.as_ref(),
                            )
                            .await
                            {
                                Ok(page) => page.sections,
                                Err(_) => Vec::new(),
                            };
                            let _ = tx.send(InternalEvent::HomeSectionBrowseDone {
                                request_id,
                                title,
                                sections,
                            });
                        });
                    }
                    Command::PlayTracks(mut tracks) => {
                        if let Some(first) = tracks.first().cloned() {
                            let songs: Vec<SongItem> =
                                tracks.iter().map(SongItem::from_track).collect();
                            state.queue.set_queue(songs, 0, false);
                            state.emit_queue();
                            tracks.remove(0);
                            state.selection_id += 1;
                            state.start_track(first, true, false, &source, &audio, &internal_tx);
                        }
                    }
                    Command::ShuffleTracks(mut tracks) => {
                        if let Some(first) = tracks.first().cloned() {
                            let mut rng = crate::playback::spread_shuffle::SimpleRng::from_time();
                            for i in (1..tracks.len()).rev() {
                                let j = rng.gen_range(i + 1);
                                tracks.swap(i, j);
                            }
                            let first = tracks.first().cloned().unwrap_or(first);
                            let songs: Vec<SongItem> =
                                tracks.iter().map(SongItem::from_track).collect();
                            state.queue.set_queue(songs, 0, false);
                            state.emit_queue();
                            state.selection_id += 1;
                            state.start_track(first, true, false, &source, &audio, &internal_tx);
                        }
                    }
                    Command::Search(query) => {
                        state.suggest_counter.fetch_add(1, Ordering::AcqRel);
                        spawn_search(&source, &internal_tx, query, SearchAction::Display);
                    }
                    Command::SearchSuggestions(query) => {
                        spawn_suggestions(&source, &internal_tx, &state.suggest_counter, query);
                    }
                    Command::SetAutoplay(enabled) => {
                        state.autoplay = enabled;
                        state.emit(Event::AutoplayChanged(enabled));
                        if enabled {
                            state.maybe_fetch_radio(&source, &internal_tx, false);
                        } else {
                            state.cancel_pending_radio();
                        }
                    }
                    Command::ToggleShuffle => {
                        state.queue.toggle_shuffle(true, false);
                        let shuffled = state.queue.is_shuffled();
                        state.emit(Event::ShuffleChanged(shuffled));
                        state.emit_queue();
                        state.persist_checkpoint(audio.position().as_millis() as u64);
                        state.prewarm_next(&source);
                        state.deps.event_log.info(
                            PlaybackEventKind::Queue,
                            &format!("Shuffle set to {shuffled}"),
                            None,
                            BTreeMap::new(),
                        );
                    }
                    Command::SetShuffle(enabled) => {
                        if state.queue.is_shuffled() != enabled {
                            state.queue.toggle_shuffle(true, false);
                            state.emit(Event::ShuffleChanged(state.queue.is_shuffled()));
                            state.emit_queue();
                            state.persist_checkpoint(audio.position().as_millis() as u64);
                            state.prewarm_next(&source);
                        }
                    }
                    Command::CycleRepeatMode => {
                        state.repeat_mode = state.repeat_mode.cycle();
                        state.emit(Event::RepeatModeChanged(state.repeat_mode));
                        state.persist_checkpoint(audio.position().as_millis() as u64);
                    }
                    Command::SetRepeatMode(mode) => {
                        state.repeat_mode = mode;
                        state.emit(Event::RepeatModeChanged(mode));
                        state.persist_checkpoint(audio.position().as_millis() as u64);
                    }
                    Command::SetLrclibFallback(enabled) => {
                        state.lrclib_fallback = enabled;
                        state.emit(Event::LrclibFallbackChanged(enabled));
                        if let Some(track) = state.current.clone() {
                            let load_id = state.load_counter.load(Ordering::Acquire);
                            state.fetch_lyrics_for_track(load_id, track, &source, &internal_tx);
                        }
                    }
                    Command::ToggleLike(track) => {
                        let liked = state.library.toggle_like(&track);
                        state.emit_library();
                        if let Some(session) = state.auth_session.clone() {
                            let http = state.deps.http.clone();
                            let vid = track.video_id.clone();
                            tokio::spawn(async move {
                                let _ =
                                    auth_manager::set_like_status(&http, &session, &vid, liked)
                                        .await;
                            });
                        }
                    }
                    Command::ToggleLikeCurrent => {
                        if let Some(track) = state.current.clone() {
                            let liked = state.library.toggle_like(&track);
                            state.emit_library();
                            if let Some(session) = state.auth_session.clone() {
                                let http = state.deps.http.clone();
                                let vid = track.video_id.clone();
                                tokio::spawn(async move {
                                    let _ = auth_manager::set_like_status(
                                        &http, &session, &vid, liked,
                                    )
                                    .await;
                                });
                            }
                        }
                    }
                    Command::SignInYouTube(raw) => match YouTubeAuthSession::from_cookie(&raw) {
                        Ok(session) => {
                            let summary = session_cookie_summary(&session.cookie);
                            state.deps.event_log.info(
                                PlaybackEventKind::Sync,
                                &format!("YouTube sign-in saved ({summary})"),
                                None,
                                BTreeMap::new(),
                            );
                            if let Err(err) = session.save_async().await {
                                state.emit_auth_state(false, err.to_string());
                            } else {
                                state.auth_session = Some(session.clone());
                                state.emit_auth_state(true, "Signing in & syncing...".into());
                                spawn_youtube_sync(&state.deps.http, session.clone(), internal_tx.clone());
                                spawn_home_load(
                                    &state.deps.http,
                                    &state.deps.home_cache,
                                    &source,
                                    &internal_tx,
                                    true,
                                    home_seed_ids(&state.library),
                                    Some(session),
                                    &state.home_counter,
                                );
                            }
                        }
                        Err(err) => {
                            state.emit_auth_state(false, err.to_string());
                        }
                    },
                    Command::LaunchYouTubeWebLogin => {
                        state.emit_auth_state(true, "Opening Google sign-in window...".into());
                        let tx_bg = internal_tx.clone();
                        let hooks = state.deps.web_login_hooks.clone();
                        tokio::spawn(async move {
                            let res =
                                tokio::task::spawn_blocking(move || hooks.launch_webview_login())
                                    .await
                                    .map_err(|e| AuthError::WebLogin(format!("Sign-in task error: {e}")))
                                    .and_then(|r| r)
                                    .and_then(|payload| {
                                        YouTubeAuthSession::from_web_login(
                                            &payload.cookie,
                                            payload.visitor_data,
                                            payload.data_sync_id,
                                            payload.auth_user,
                                        )
                                    });
                            let _ = tx_bg.send(InternalEvent::YouTubeWebLoginDone { result: res });
                        });
                    }
                    Command::SignOutYouTube => {
                        YouTubeAuthSession::clear(
                            &state.deps.web_login_hooks,
                            &state.deps.youtube_sync_state,
                        );
                        state.auth_session = None;
                        state.emit_auth_state(false, "Signed out".into());
                        spawn_home_load(
                            &state.deps.http,
                            &state.deps.home_cache,
                            &source,
                            &internal_tx,
                            true,
                            home_seed_ids(&state.library),
                            None,
                            &state.home_counter,
                        );
                    }
                    Command::SyncYouTubeLibrary => {
                        if let Some(session) = state.auth_session.clone() {
                            state.emit_auth_state(true, "Syncing YouTube Music...".into());
                            spawn_youtube_sync(&state.deps.http, session, internal_tx.clone());
                        } else {
                            state.emit_auth_state(false, "Sign in first to sync".into());
                        }
                    }
                    Command::ClearHistory => {
                        state.library.clear_history();
                        state.emit_library();
                    }
                    Command::SetStatsPeriod(period) => {
                        state.stats_period = period;
                        state.emit(Event::StatsUpdated(state.library.compute_stats(period)));
                    }
                    Command::PlayQuery(query) => {
                        spawn_search(&source, &internal_tx, query, SearchAction::PlayTop);
                    }
                    Command::EnqueueQuery(query) => {
                        spawn_search(&source, &internal_tx, query, SearchAction::EnqueueTop);
                    }
                    Command::PlayTrack(track) => {
                        state.selection_id += 1;
                        state.start_track(track, true, true, &source, &audio, &internal_tx);
                    }
                    Command::PlayNext(track) => {
                        if state.current.is_none() && state.status == PlaybackStatus::Stopped {
                            state.selection_id += 1;
                            state.start_track(track, false, true, &source, &audio, &internal_tx);
                        } else {
                            state.queue.play_next(vec![SongItem::from_track(&track)]);
                            state.emit_queue();
                            state.persist_checkpoint(audio.position().as_millis() as u64);
                            state.prewarm_next(&source);
                        }
                    }
                    Command::EnqueueTrack(track) => {
                        state.enqueue_or_play(track, &source, &audio, &internal_tx);
                    }
                    Command::MoveQueueItem { from, to } => {
                        let base = (state.queue.current_index() + 1).max(0) as usize;
                        if state.queue.move_item(base + from, base + to, None) {
                            state.emit_queue();
                            state.persist_checkpoint(audio.position().as_millis() as u64);
                            if from == 0 || to == 0 {
                                state.prewarm_next(&source);
                            }
                        }
                    }
                    Command::RemoveFromQueue(idx) => {
                        let base = (state.queue.current_index() + 1).max(0) as usize;
                        let before = state.queue.snapshot();
                        if let Some(removal) = state.queue.remove_at(base + idx, None) {
                            let after = state.queue.snapshot();
                            let prev_undo = state.queue_undo.take();
                            state.queue_undo = Some(QueueUndo::append(
                                prev_undo,
                                before,
                                after,
                                removal,
                                None,
                                None,
                                None,
                            ));
                            state.emit(Event::QueueUndoAvailable(true));
                            state.emit_queue();
                            state.persist_checkpoint(audio.position().as_millis() as u64);
                            if idx == 0 {
                                state.prewarm_next(&source);
                            }
                        }
                    }
                    Command::UndoQueueRemoval => {
                        if let Some(undo) = state.queue_undo.take() {
                            if state.queue.restore_removals(&undo.removals) {
                                state.emit(Event::QueueUndoAvailable(false));
                                state.emit_queue();
                                state.persist_checkpoint(audio.position().as_millis() as u64);
                                state.prewarm_next(&source);
                            }
                        }
                    }
                    Command::ClearQueue => {
                        state.cancel_pending_radio();
                        state.radio_continuation = None;
                        state.queue_undo = None;
                        state.emit(Event::QueueUndoAvailable(false));
                        state.queue.replace_upcoming_queue(Vec::new());
                        state.emit_queue();
                        state.persist_checkpoint(audio.position().as_millis() as u64);
                    }
                    Command::Pause => {
                        if state.status == PlaybackStatus::Playing {
                            audio.pause();
                            state.status = PlaybackStatus::Paused;
                            state.emit(Event::PlaybackStateChanged(PlaybackStatus::Paused));
                        }
                    }
                    Command::Resume => {
                        if state.status == PlaybackStatus::Paused {
                            audio.resume();
                            state.status = PlaybackStatus::Playing;
                            state.emit(Event::PlaybackStateChanged(PlaybackStatus::Playing));
                        }
                    }
                    Command::TogglePause => match state.status {
                        PlaybackStatus::Playing => {
                            audio.pause();
                            state.status = PlaybackStatus::Paused;
                            state.emit(Event::PlaybackStateChanged(PlaybackStatus::Paused));
                        }
                        PlaybackStatus::Paused => {
                            audio.resume();
                            state.status = PlaybackStatus::Playing;
                            state.emit(Event::PlaybackStateChanged(PlaybackStatus::Playing));
                        }
                        PlaybackStatus::Stopped | PlaybackStatus::Loading => {}
                    },
                    Command::Next => {
                        state.advance_next(&source, &audio, &internal_tx, false);
                    }
                    Command::Previous => {
                        if matches!(state.status, PlaybackStatus::Playing | PlaybackStatus::Paused)
                            && audio.position() > RESTART_THRESHOLD
                        {
                            state.seek_to(Duration::ZERO, &source, &audio, &internal_tx);
                        } else if let Some(prev_track) = state.history.pop() {
                            if let Some(curr) = state.current.take() {
                                if matches!(state.status, PlaybackStatus::Playing | PlaybackStatus::Paused) {
                                    let insert_at = (state.queue.current_index() + 1).max(0) as usize;
                                    state.queue.add_to_queue(
                                        vec![SongItem::from_track(&curr)],
                                        insert_at,
                                        false,
                                    );
                                    state.emit_queue();
                                }
                            }
                            state.deps.metro_easter_egg.mark_skip(
                                Some(&prev_track.video_id),
                            );
                            state.start_track(prev_track, false, false, &source, &audio, &internal_tx);
                        } else if matches!(state.status, PlaybackStatus::Playing | PlaybackStatus::Paused) {
                            state.seek_to(Duration::ZERO, &source, &audio, &internal_tx);
                        }
                    }
                    Command::Seek(pos) => {
                        state.seek_to(pos, &source, &audio, &internal_tx);
                    }
                    Command::SetVolume(vol) => {
                        let clamped = audio.set_volume(vol);
                        state.volume = clamped;
                        state.emit(Event::VolumeChanged(clamped));
                    }
                    Command::RequestStatus => {
                        state.emit_snapshot(&audio);
                    }
                    Command::Quit => {
                        state.stop_playback(&audio, false);
                        let writer = state.library.take_writer();
                        let _ = tokio::task::spawn_blocking(move || {
                            if let Some(w) = writer {
                                w.flush(Duration::from_secs(2));
                            }
                            crate::storage::flush_pending_writes(Duration::from_secs(2));
                        })
                        .await;
                        break;
                    }
                }
            }
        }
    }
}