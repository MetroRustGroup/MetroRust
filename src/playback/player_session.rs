use crate::api::home_cache;
use crate::api::youtube_browse_operations::YouTubeBrowseOperations;
use crate::api::youtube_repository::{ActiveDownload, AudioStream, YouTubeSource};
use crate::auth::account_selection::AccountProfile;
use crate::auth::auth_manager;
use crate::auth::youtube_session::{YouTubeAuthSession, session_cookie_summary};
use crate::auth::youtube_sync_state::shared_youtube_sync_state;
use crate::auth::youtube_webview_login;
use crate::db::history_store::{LocalLibrary, StatisticsPeriod};
use crate::model::home_section_policy::{
    merge_and_deduplicate_home_sections, without_regional_charts,
};
use crate::model::models::{
    AuthStatusInfo, Chip, Command, Event, HomePageData, HomeSection, LyricsData, PlaybackStatus,
    SongItem, Track, YTItem,
};
use crate::model::repeat_mode::RepeatMode;
use crate::playback::audio_output_device::{self as audio, AudioOutput};
use crate::playback::music_queue::MusicQueue;
use crate::playback::playback_failure::PlaybackFailure;
use crate::playback::playback_failure_auto_skip::{
    PlaybackFailureSkipBudget, should_skip_after_playback_failure,
};
use crate::playback::queue_checkpoint_persistence::{
    QueueCheckpointPersistence, QueueStateInput, write_queue_file,
};
use crate::playback::queue_enqueue::enqueue_songs;
use crate::playback::queue_undo::QueueUndo;
use crate::repository::lyrics_repository::{LyricsRepository, RepositoryConfig, to_ui_lyrics_data};
use crate::youtube::playback::playback_event::PlaybackEventKind;
use crate::youtube::playback::playback_event_log::shared_playback_event_log;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};

const MAX_HISTORY: usize = 50;
const DEFAULT_SEARCH_LIMIT: usize = 10;
const DEFAULT_HISTORY_DISPLAY: usize = 100;
const DEFAULT_SPEED_DIAL_LIMIT: usize = 44;
const DEFAULT_SUGGESTIONS_LIMIT: usize = 7;
const SUGGESTION_DEBOUNCE: Duration = Duration::from_millis(180);
const RADIO_LOW_WATERMARK: usize = 3;
const RADIO_BATCH_SIZE: usize = 15;
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

enum SearchAction {
    Display,
    PlayTop,
    EnqueueTop,
}

enum InternalEvent {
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
        result: Result<Option<LyricsData>, String>,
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
        error: String,
    },
    LoadFailed {
        load_id: u64,
        title: String,
        error: String,
    },
    YouTubeSyncDone {
        session: YouTubeAuthSession,
        profile: Option<AccountProfile>,
        liked: Vec<Track>,
        history: Vec<Track>,
        error: Option<String>,
    },
    YouTubeWebLoginDone {
        result: Result<YouTubeAuthSession, String>,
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

pub fn start() -> Result<EngineHandle, String> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (evt_tx, _) = broadcast::channel(64);
    let audio = AudioOutput::open()?;

    tokio::spawn(engine_loop(audio, cmd_rx, evt_tx.clone()));

    Ok(EngineHandle { cmd_tx, evt_tx })
}

struct PlayerState {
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
    fn new(evt_tx: broadcast::Sender<Event>) -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            current: None,
            queue: MusicQueue::new(),
            history: Vec::new(),
            library: LocalLibrary::load(),
            auth_session: YouTubeAuthSession::load(),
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
            lyrics_repo: Arc::new(LyricsRepository::new()),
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
                    let _ = internal_tx.send(InternalEvent::RadioFailed { radio_id, error });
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
                        error,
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
                    eprintln!(
                        "[perf] decode: {}ms | total time-to-audio: {}ms",
                        decode_start.elapsed().as_millis(),
                        total_start.elapsed().as_millis()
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
                    eprintln!("[error] Seek failed: {e}");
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

        let already_cached = source.cached_audio_file(&track.video_id);
        let active_dl = self.active_download.clone();

        if already_cached.is_none() && active_dl.as_ref().is_none_or(|d| !d.is_ready()) {
            self.emit(Event::PlaybackStateChanged(PlaybackStatus::Loading));
        }

        let handles = audio.handles();
        let load_counter = Arc::clone(&self.load_counter);
        let internal_tx = internal_tx.clone();

        tokio::spawn(async move {
            let t = Instant::now();
            let file_info = if let Some(cached) = already_cached {
                Ok(cached)
            } else if let Some(dl) = active_dl {
                dl.wait_ready().await
            } else {
                Err("Track is not cached yet".into())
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
                    eprintln!(
                        "[perf] seek upgrade to {:?}: {}ms",
                        target,
                        t.elapsed().as_millis()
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

fn home_seed_ids(library: &LocalLibrary) -> Vec<String> {
    let mut seeds = Vec::new();
    for t in library
        .speed_dial_tracks(4)
        .into_iter()
        .chain(library.liked_tracks().into_iter().take(4))
        .chain(library.history_tracks(4))
    {
        if !t.video_id.is_empty() && !seeds.contains(&t.video_id) {
            seeds.push(t.video_id);
            if seeds.len() >= 2 {
                break;
            }
        }
    }
    seeds
}

fn normalize_home_sections(sections: Vec<HomeSection>, signed_in: bool) -> Vec<HomeSection> {
    let empty_playlists = HashSet::new();
    let filtered = without_regional_charts(sections, signed_in);
    merge_and_deduplicate_home_sections(filtered, &empty_playlists)
}

fn spawn_home_load(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    force_refresh: bool,
    seed_ids: Vec<String>,
    auth_session: Option<YouTubeAuthSession>,
    home_counter: &Arc<AtomicU64>,
) {
    let generation = home_counter.fetch_add(1, Ordering::AcqRel) + 1;
    let home_counter = Arc::clone(home_counter);
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    tokio::spawn(async move {
        let is_current = || home_counter.load(Ordering::Acquire) == generation;
        let signed_in = auth_session.is_some();
        let session_key = home_cache::home_cache_session_key(auth_session.as_ref());

        // 1. Instant persistent disk/memory cache hit (<5ms startup, works offline)
        let mut had_cached = false;
        if let Some((cached_page, is_stale)) = home_cache::read_cached_home(&session_key) {
            let cached_sections = normalize_home_sections(cached_page.sections.clone(), signed_in);
            if !cached_sections.is_empty() && is_current() {
                had_cached = true;
                let tracks = home_section_tracks(&cached_sections);
                let _ = internal_tx.send(InternalEvent::HomePageDone {
                    chips: cached_page.chips.clone(),
                    sections: cached_sections,
                    selected_chip: None,
                });
                if !tracks.is_empty() {
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                if !force_refresh && !is_stale {
                    return;
                }
            }
        }

        // 2. Launch Explore concurrently so we don't pay serial latency if needed
        let auth_exp = auth_session.clone();
        let explore_handle = tokio::spawn(async move {
            YouTubeBrowseOperations::get_browse("FEmusic_explore", None, auth_exp.as_ref()).await
        });

        // 3. Fetch FEmusic_home page 1 immediately
        let mut chips: Vec<Chip> = Vec::new();
        let mut all_sections: Vec<HomeSection> = Vec::new();
        let mut continuation: Option<String> = None;
        let mut visitor_data: Option<String> = None;
        let mut home_ok = false;

        match YouTubeBrowseOperations::get_home_page(None, None, None, auth_session.as_ref()).await {
            Ok((page, visitor)) => {
                home_ok = true;
                chips = page.chips;
                continuation = page.continuation;
                visitor_data = visitor;
                all_sections = normalize_home_sections(page.sections, signed_in);

                if !is_current() {
                    return;
                }
                // Publish page 1 immediately so Home renders after 1 RTT
                if !all_sections.is_empty() {
                    let tracks = home_section_tracks(&all_sections);
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: chips.clone(),
                        sections: all_sections.clone(),
                        selected_chip: None,
                    });
                    if !tracks.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                    }
                    home_cache::write_cached_home(
                        &session_key,
                        &HomePageData {
                            chips: chips.clone(),
                            sections: all_sections.clone(),
                            continuation: continuation.clone(),
                        },
                    );
                }
            }
            Err(e) => {
                eprintln!("[warn] FEmusic_home initial load failed: {e}");
            }
        }

        // 4. Follow up to 2 continuation pages progressively using visitorData
        for _ in 0..2 {
            let Some(tok) = continuation.take() else {
                break;
            };
            if !is_current() {
                return;
            }
            match YouTubeBrowseOperations::get_home_page(
                None,
                Some(&tok),
                visitor_data.as_deref(),
                auth_session.as_ref(),
            )
            .await
            {
                Ok((next_page, next_visitor)) => {
                    visitor_data = next_visitor.or(visitor_data);
                    continuation = next_page.continuation;
                    if !next_page.sections.is_empty() {
                        all_sections.extend(next_page.sections);
                        all_sections = normalize_home_sections(all_sections, signed_in);
                        if !is_current() {
                            return;
                        }
                        let tracks = home_section_tracks(&all_sections);
                        let _ = internal_tx.send(InternalEvent::HomePageDone {
                            chips: chips.clone(),
                            sections: all_sections.clone(),
                            selected_chip: None,
                        });
                        if !tracks.is_empty() {
                            let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                        }
                        home_cache::write_cached_home(
                            &session_key,
                            &HomePageData {
                                chips: chips.clone(),
                                sections: all_sections.clone(),
                                continuation: continuation.clone(),
                            },
                        );
                    }
                }
                Err(e) => {
                    eprintln!("[warn] FEmusic_home continuation failed: {e}");
                    break;
                }
            }
        }

        // 5. Merge FEmusic_explore sections (e.g. Moods & genres, New releases, Trending) cleanly
        if let Ok(Ok(exp)) = explore_handle.await {
            if !is_current() {
                return;
            }
            if !exp.sections.is_empty() {
                let before_len = all_sections.len();
                all_sections.extend(exp.sections);
                all_sections = normalize_home_sections(all_sections, signed_in);
                if all_sections.len() != before_len || !home_ok {
                    let tracks = home_section_tracks(&all_sections);
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: chips.clone(),
                        sections: all_sections.clone(),
                        selected_chip: None,
                    });
                    if !tracks.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                    }
                    home_cache::write_cached_home(
                        &session_key,
                        &HomePageData {
                            chips: chips.clone(),
                            sections: all_sections.clone(),
                            continuation: continuation.clone(),
                        },
                    );
                }
            }
        }

        if !is_current() {
            return;
        }

        // 6. If sections still have no playable tracks (e.g. total browse outage), run fallback tracks
        let section_tracks = home_section_tracks(&all_sections);
        if section_tracks.is_empty() && !had_cached {
            let fallback = if let Some(session) = auth_session.as_ref()
                && let Ok(tracks) = auth_manager::fetch_home_feed(session, 60).await
                && !tracks.is_empty()
            {
                Ok(tracks)
            } else {
                source.get_home_suggestions(force_refresh, seed_ids).await
            };
            match fallback {
                Ok(tracks) => {
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips,
                        sections: Vec::new(),
                        selected_chip: None,
                    });
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                Err(error) => {
                    let _ = internal_tx.send(InternalEvent::HomeFailed(error));
                }
            }
        } else if !home_ok && all_sections.is_empty() && !had_cached {
            let _ = internal_tx.send(InternalEvent::HomeFailed(
                "Could not load YouTube Music home feed".to_string(),
            ));
        }
    });
}

fn home_section_tracks(sections: &[HomeSection]) -> Vec<Track> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for sec in sections {
        for item in &sec.items {
            if let YTItem::Song(s) = item {
                if !s.id.is_empty() && seen.insert(s.id.clone()) {
                    out.push(s.to_track());
                }
            }
        }
    }
    out
}

fn spawn_home_chip_load(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    chip_title: Option<String>,
    params: Option<String>,
    auth_session: Option<YouTubeAuthSession>,
    home_counter: &Arc<AtomicU64>,
) {
    let clean_params = params.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string);
    if clean_params.is_none() && chip_title.is_none() {
        spawn_home_load(source, internal_tx, false, Vec::new(), auth_session, home_counter);
        return;
    }

    let generation = home_counter.fetch_add(1, Ordering::AcqRel) + 1;
    let home_counter = Arc::clone(home_counter);
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    tokio::spawn(async move {
        let is_current = || home_counter.load(Ordering::Acquire) == generation;
        let signed_in = auth_session.is_some();
        let session_key = home_cache::home_cache_session_key(auth_session.as_ref());

        if let Some(p) = clean_params.as_deref() {
            // 1. Instant cached chip feed hit (<5ms)
            let mut had_cached = false;
            if let Some((cached_page, is_stale)) = home_cache::read_cached_chip(&session_key, p) {
                let cached_sections = normalize_home_sections(cached_page.sections.clone(), signed_in);
                if !cached_sections.is_empty() && is_current() {
                    had_cached = true;
                    let tracks = home_section_tracks(&cached_sections);
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: cached_page.chips,
                        sections: cached_sections,
                        selected_chip: chip_title.clone(),
                    });
                    if !tracks.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                    }
                    if !is_stale {
                        return;
                    }
                }
            }

            // 2. Fetch chip page (+ 1 continuation)
            match YouTubeBrowseOperations::get_home_page(Some(p), None, None, auth_session.as_ref())
                .await
            {
                Ok((page, mut visitor_data)) => {
                    if !is_current() {
                        return;
                    }
                    let chips = page.chips;
                    let mut all_sections = normalize_home_sections(page.sections, signed_in);
                    let mut cont = page.continuation;

                    if !all_sections.is_empty() {
                        let tracks = home_section_tracks(&all_sections);
                        let _ = internal_tx.send(InternalEvent::HomePageDone {
                            chips: chips.clone(),
                            sections: all_sections.clone(),
                            selected_chip: chip_title.clone(),
                        });
                        if !tracks.is_empty() {
                            let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                        }
                    }

                    if let Some(tok) = cont.take() {
                        if let Ok((next_page, next_vis)) = YouTubeBrowseOperations::get_home_page(
                            None,
                            Some(&tok),
                            visitor_data.as_deref(),
                            auth_session.as_ref(),
                        )
                        .await
                        {
                            visitor_data = next_vis.or(visitor_data);
                            let _ = visitor_data;
                            cont = next_page.continuation;
                            if !next_page.sections.is_empty() && is_current() {
                                all_sections.extend(next_page.sections);
                                all_sections = normalize_home_sections(all_sections, signed_in);
                                let tracks = home_section_tracks(&all_sections);
                                let _ = internal_tx.send(InternalEvent::HomePageDone {
                                    chips: chips.clone(),
                                    sections: all_sections.clone(),
                                    selected_chip: chip_title.clone(),
                                });
                                if !tracks.is_empty() {
                                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                                }
                            }
                        }
                    }

                    if !all_sections.is_empty() {
                        home_cache::write_cached_chip(
                            &session_key,
                            p,
                            &HomePageData {
                                chips,
                                sections: all_sections,
                                continuation: cont,
                            },
                        );
                    }
                    return;
                }
                Err(e) => {
                    eprintln!("[warn] Chip load failed: {e}");
                    if had_cached {
                        return;
                    }
                }
            }
        }

        if !is_current() {
            return;
        }
        if let Some(title) = chip_title {
            match source.search(&title, 18).await {
                Ok(tracks) if is_current() => {
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: Vec::new(),
                        sections: Vec::new(),
                        selected_chip: Some(title),
                    });
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                _ => {
                    let _ = internal_tx.send(InternalEvent::HomeFailed(format!(
                        "Could not load '{title}'"
                    )));
                }
            }
        }
    });
}

fn spawn_open_home_item(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    kind: String,
    id: String,
    params: Option<String>,
    title: String,
    auth_session: Option<YouTubeAuthSession>,
) {
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    tokio::spawn(async move {
        let mut tracks: Vec<Track> = Vec::new();
        match kind.as_str() {
            "album" => {
                if let Ok(page) = YouTubeBrowseOperations::get_album(&id, auth_session.as_ref()).await {
                    tracks = page.songs.iter().map(SongItem::to_track).collect();
                }
            }
            "playlist" => {
                if let Ok(sections) =
                    YouTubeBrowseOperations::get_playlist_sections(&id, auth_session.as_ref()).await
                {
                    for (_, items) in sections {
                        for it in items {
                            if let YTItem::Song(s) = it {
                                tracks.push(s.to_track());
                            }
                        }
                    }
                }
            }
            "artist" => {
                if let Ok((radio_tracks, _)) = source.get_radio_tracks(&id, None, 20).await {
                    tracks = radio_tracks;
                } else if let Ok(artist) =
                    YouTubeBrowseOperations::get_artist(&id, auth_session.as_ref()).await
                {
                    for (_, items) in artist.sections {
                        for it in items {
                            if let YTItem::Song(s) = it {
                                tracks.push(s.to_track());
                            }
                        }
                    }
                }
            }
            "podcast" => {
                if let Ok(page) = YouTubeBrowseOperations::get_podcast(&id, auth_session.as_ref()).await {
                    for ep in page.episodes {
                        tracks.push(Track {
                            video_id: ep.id,
                            title: ep.title,
                            artist: ep.author.map(|a| a.name).unwrap_or_else(|| title.clone()),
                            duration: ep.duration.map(Duration::from_secs),
                            thumbnail_url: ep.thumbnail,
                        });
                    }
                }
            }
            _ => {
                if let Ok(page) =
                    YouTubeBrowseOperations::get_browse(&id, params.as_deref(), auth_session.as_ref()).await
                {
                    for sec in page.sections {
                        for it in sec.items {
                            if let YTItem::Song(s) = it {
                                tracks.push(s.to_track());
                            }
                        }
                    }
                }
                if tracks.is_empty() && !title.is_empty() {
                    if let Ok(search_tracks) = source.search(&title, 18).await {
                        tracks = search_tracks;
                    }
                }
            }
        }
        if !tracks.is_empty() {
            let _ = internal_tx.send(InternalEvent::QueueTracksReady {
                tracks,
                shuffle: false,
            });
        } else {
            let _ = internal_tx.send(InternalEvent::HomeFailed(format!(
                "No playable tracks found for '{title}'"
            )));
        }
    });
}

fn spawn_search(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    query: String,
    action: SearchAction,
) {
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    tokio::spawn(async move {
        match source.search(&query, DEFAULT_SEARCH_LIMIT).await {
            Ok(tracks) => {
                let _ = internal_tx.send(InternalEvent::SearchDone {
                    query,
                    tracks,
                    action,
                });
            }
            Err(error) => {
                let _ = internal_tx.send(InternalEvent::SearchFailed { query, error });
            }
        }
    });
}

fn spawn_suggestions(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    suggest_counter: &Arc<AtomicU64>,
    query: String,
) {
    let suggest_id = suggest_counter.fetch_add(1, Ordering::AcqRel) + 1;
    let trimmed = query.trim().to_string();

    if trimmed.is_empty() {
        let _ = internal_tx.send(InternalEvent::SuggestionsDone {
            suggest_id,
            query: String::new(),
            suggestions: Vec::new(),
        });
        return;
    }

    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    let counter = Arc::clone(suggest_counter);

    tokio::spawn(async move {
        tokio::time::sleep(SUGGESTION_DEBOUNCE).await;
        if counter.load(Ordering::Acquire) != suggest_id {
            return;
        }

        if let Ok(suggestions) = source
            .get_search_suggestions(&trimmed, DEFAULT_SUGGESTIONS_LIMIT)
            .await
        {
            if counter.load(Ordering::Acquire) == suggest_id {
                let _ = internal_tx.send(InternalEvent::SuggestionsDone {
                    suggest_id,
                    query: trimmed,
                    suggestions,
                });
            }
        }
    });
}

async fn engine_loop(
    audio: AudioOutput,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    evt_tx: broadcast::Sender<Event>,
) {
    let mut state = PlayerState::new(evt_tx.clone());
    state.emit_library();

    let source = match YouTubeSource::new().await {
        Ok(src) => Arc::new(src),
        Err(err) => {
            let _ = evt_tx.send(Event::Error(err));
            // Keep engine alive for local library/cache commands until Quit
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    Command::RequestStatus => state.emit_snapshot(&audio),
                    Command::ToggleLike(t) => {
                        let liked = state.library.toggle_like(&t);
                        state.emit_library();
                        if let Some(session) = state.auth_session.clone() {
                            let vid = t.video_id.clone();
                            tokio::spawn(async move {
                                let _ = auth_manager::set_like_status(&session, &vid, liked).await;
                            });
                        }
                    }
                    Command::ClearHistory => {
                        state.library.clear_history();
                        state.emit_library();
                    }
                    Command::SignInYouTube(raw) => match YouTubeAuthSession::from_cookie(&raw) {
                        Ok(session) => {
                            let _ = session.save();
                            state.auth_session = Some(session);
                            state.emit_auth_state(false, "Saved session".into());
                        }
                        Err(err) => state.emit_auth_state(false, err),
                    },
                    Command::LaunchYouTubeWebLogin => {
                        state.emit_auth_state(false, "Reconnect internet to sign in".into());
                    }
                    Command::SignOutYouTube => {
                        YouTubeAuthSession::clear();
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
        spawn_youtube_sync(session, internal_tx.clone());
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
                        eprintln!("[error] Home load failed: {error}");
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
                            eprintln!("[warn] Auto-radio failed: {error}");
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
                                        error: Some(err),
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
                                shared_playback_event_log().info(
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
                            eprintln!("[error] Seek failed: {error}");
                            state.emit(Event::PlaybackStateChanged(state.status));
                            state.emit(Event::Error(format!("Seek failed: {error}")));
                        }
                    }
                    InternalEvent::YouTubeWebLoginDone { result } => match result {
                        Ok(session) => {
                            let summary = session_cookie_summary(&session.cookie);
                            shared_playback_event_log().info(
                                PlaybackEventKind::Sync,
                                &format!("YouTube web sign-in succeeded ({summary})"),
                                None,
                                BTreeMap::new(),
                            );
                            if let Err(err) = session.save() {
                                state.emit_auth_state(false, err);
                            } else {
                                state.auth_session = Some(session.clone());
                                state.emit_auth_state(true, "Signed in — syncing YouTube Music...".into());
                                spawn_youtube_sync(session.clone(), internal_tx.clone());
                                spawn_home_load(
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
                            state.emit_auth_state(false, err);
                        }
                    },
                    InternalEvent::YouTubeSyncDone {
                        mut session,
                        profile,
                        liked,
                        history,
                        error,
                    } => {
                        let sync_state = shared_youtube_sync_state();
                        if let Some(p) = profile {
                            session.account = Some(p);
                            let _ = session.save();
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
                            let failure = PlaybackFailure::from_error(
                                "load",
                                &error,
                                video_id.clone(),
                                0,
                            );
                            let summary = failure.user_summary();
                            eprintln!(
                                "[error] Failed to play '{title}' [{}]: {error}",
                                failure.category.as_str()
                            );
                            shared_playback_event_log().error(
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
                                shared_playback_event_log().warn(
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
                        tokio::spawn(async move {
                            let sections = match YouTubeBrowseOperations::get_browse(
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
                        if !tracks.is_empty() {
                            let mut rng = crate::playback::spread_shuffle::SimpleRng::from_time();
                            for i in (1..tracks.len()).rev() {
                                let j = rng.gen_range(i + 1);
                                tracks.swap(i, j);
                            }
                            let first = tracks.first().cloned().unwrap();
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
                        shared_playback_event_log().info(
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
                            let vid = track.video_id.clone();
                            tokio::spawn(async move {
                                let _ = auth_manager::set_like_status(&session, &vid, liked).await;
                            });
                        }
                    }
                    Command::ToggleLikeCurrent => {
                        if let Some(track) = state.current.clone() {
                            let liked = state.library.toggle_like(&track);
                            state.emit_library();
                            if let Some(session) = state.auth_session.clone() {
                                let vid = track.video_id.clone();
                                tokio::spawn(async move {
                                    let _ = auth_manager::set_like_status(&session, &vid, liked).await;
                                });
                            }
                        }
                    }
                    Command::SignInYouTube(raw) => match YouTubeAuthSession::from_cookie(&raw) {
                        Ok(session) => {
                            let summary = session_cookie_summary(&session.cookie);
                            shared_playback_event_log().info(
                                PlaybackEventKind::Sync,
                                &format!("YouTube sign-in saved ({summary})"),
                                None,
                                BTreeMap::new(),
                            );
                            if let Err(err) = session.save() {
                                state.emit_auth_state(false, err);
                            } else {
                                state.auth_session = Some(session.clone());
                                state.emit_auth_state(true, "Signing in & syncing...".into());
                                spawn_youtube_sync(session.clone(), internal_tx.clone());
                                spawn_home_load(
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
                            state.emit_auth_state(false, err);
                        }
                    },
                    Command::LaunchYouTubeWebLogin => {
                        state.emit_auth_state(true, "Opening Google sign-in window...".into());
                        let tx_bg = internal_tx.clone();
                        tokio::spawn(async move {
                            let res = tokio::task::spawn_blocking(youtube_webview_login::launch_webview_login)
                                .await
                                .map_err(|e| format!("Sign-in task error: {e}"))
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
                        YouTubeAuthSession::clear();
                        state.auth_session = None;
                        state.emit_auth_state(false, "Signed out".into());
                        spawn_home_load(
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
                            spawn_youtube_sync(session, internal_tx.clone());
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
                            crate::viewmodels::player_view_model::MetroEasterEggState::mark_skip(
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
                        break;
                    }
                }
            }
        }
    }
}

fn spawn_youtube_sync(
    session: YouTubeAuthSession,
    internal_tx: mpsc::UnboundedSender<InternalEvent>,
) {
    tokio::spawn(async move {
        let (acc_res, liked_res, hist_res) = tokio::join!(
            auth_manager::fetch_account_info(&session),
            auth_manager::fetch_liked_songs(&session, 200),
            auth_manager::fetch_remote_history(&session, 100),
        );

        let mut errs = Vec::new();
        let profile = match acc_res {
            Ok(p) => Some(p),
            Err(e) => {
                errs.push(e);
                None
            }
        };
        let liked = match liked_res {
            Ok(list) => list,
            Err(e) => {
                errs.push(e);
                Vec::new()
            }
        };
        let history = match hist_res {
            Ok(list) => list,
            Err(e) => {
                errs.push(e);
                Vec::new()
            }
        };
        let error = (!errs.is_empty()).then(|| errs.join(" | "));
        let _ = internal_tx.send(InternalEvent::YouTubeSyncDone {
            session,
            profile,
            liked,
            history,
            error,
        });
    });
}