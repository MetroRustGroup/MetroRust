use crate::audio::{self, AudioOutput};
use crate::models::{Command, Event, PlaybackStatus, Track};
use crate::source::{ActiveDownload, AudioStream, YouTubeSource};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc};

const MAX_HISTORY: usize = 50;
const DEFAULT_SEARCH_LIMIT: usize = 10;
const DEFAULT_HOME_LIMIT: usize = 20;
const RESTART_THRESHOLD: Duration = Duration::from_secs(3);

enum SearchAction {
    Display,
    PlayTop,
    EnqueueTop,
}

enum InternalEvent {
    HomeDone(Vec<Track>),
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
    MetadataUpdated {
        load_id: u64,
        track: Track,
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
    queue: VecDeque<Track>,
    history: Vec<Track>,
    volume: f32,
    load_counter: Arc<AtomicU64>,
    active_download: Option<ActiveDownload>,
    is_seeking: bool,
    evt_tx: broadcast::Sender<Event>,
}

impl PlayerState {
    fn new(evt_tx: broadcast::Sender<Event>) -> Self {
        Self {
            status: PlaybackStatus::Stopped,
            current: None,
            queue: VecDeque::new(),
            history: Vec::new(),
            volume: 1.0,
            load_counter: Arc::new(AtomicU64::new(0)),
            active_download: None,
            is_seeking: false,
            evt_tx,
        }
    }

    fn emit(&self, evt: Event) {
        let _ = self.evt_tx.send(evt);
    }

    fn emit_queue(&self) {
        self.emit(Event::QueueChanged(self.queue.iter().cloned().collect()));
    }

    fn emit_snapshot(&self, audio: &AudioOutput) {
        self.emit(Event::TrackChanged(self.current.clone()));
        self.emit(Event::PlaybackStateChanged(self.status));
        self.emit(Event::VolumeChanged(self.volume));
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

    fn cancel_active_download(&mut self) {
        if let Some(dl) = self.active_download.take() {
            dl.cancel();
        }
    }

    fn prewarm_next(&self, source: &Arc<YouTubeSource>) {
        if let Some(next_track) = self.queue.front().cloned() {
            let source = Arc::clone(source);
            tokio::spawn(async move {
                source.prewarm(&next_track).await;
            });
        }
    }

    fn stop_playback(&mut self, audio: &AudioOutput, record_history: bool) {
        self.cancel_pending();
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

    fn start_track(
        &mut self,
        track: Track,
        record_history: bool,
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
        self.status = PlaybackStatus::Loading;
        self.emit(Event::TrackChanged(Some(track.clone())));
        self.emit(Event::PlaybackStateChanged(PlaybackStatus::Loading));
        self.emit(Event::Progress {
            position: Duration::ZERO,
            duration: track.duration,
        });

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

        let stream_source = Arc::clone(source);
        let handles = audio.handles();
        let load_counter = Arc::clone(&self.load_counter);
        let internal_tx = internal_tx.clone();
        let video_id = track.video_id.clone();
        let title = track.title.clone();

        tokio::spawn(async move {
            let total_start = Instant::now();
            let stream = match stream_source.open_audio_stream(&video_id).await {
                Ok(s) => s,
                Err(error) => {
                    let _ = internal_tx.send(InternalEvent::LoadFailed {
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
                let _ = internal_tx.send(InternalEvent::DownloadStarted {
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
                    let _ = internal_tx.send(InternalEvent::Loaded { load_id });
                }
                Ok(false) => {}
                Err(error) => {
                    let _ = internal_tx.send(InternalEvent::LoadFailed {
                        load_id,
                        title,
                        error,
                    });
                }
            }
        });

        self.prewarm_next(source);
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

        // Fast path: already backed by a seekable local file (~2ms)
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

        // Upgrade path: switch from live stream to the cached seekable file
        let was_paused = self.status == PlaybackStatus::Paused;
        let load_id = self.cancel_pending();
        self.is_seeking = true;

        // Keep the UI thumb at the requested position right away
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
            self.start_track(track, false, source, audio, internal_tx);
        } else {
            self.queue.push_back(track);
            self.emit_queue();
            if self.queue.len() == 1 {
                self.prewarm_next(source);
            }
        }
    }
}

fn spawn_home_load(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    force_refresh: bool,
) {
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    tokio::spawn(async move {
        match source
            .get_home_suggestions(force_refresh, DEFAULT_HOME_LIMIT)
            .await
        {
            Ok(tracks) => {
                let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
            }
            Err(error) => {
                let _ = internal_tx.send(InternalEvent::HomeFailed(error));
            }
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

async fn engine_loop(
    audio: AudioOutput,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    evt_tx: broadcast::Sender<Event>,
) {
    let source = match YouTubeSource::new().await {
        Ok(src) => Arc::new(src),
        Err(err) => {
            let _ = evt_tx.send(Event::Error(err));
            return;
        }
    };

    let (internal_tx, mut internal_rx) = mpsc::unbounded_channel();
    let mut state = PlayerState::new(evt_tx);
    let mut tick = tokio::time::interval(Duration::from_millis(500));

    loop {
        tokio::select! {
            _ = tick.tick() => {
                if state.status == PlaybackStatus::Playing && !state.is_seeking {
                    if audio.is_empty() {
                        if let Some(next_track) = state.queue.pop_front() {
                            state.emit_queue();
                            state.start_track(next_track, true, &source, &audio, &internal_tx);
                        } else {
                            state.stop_playback(&audio, true);
                        }
                    } else {
                        state.emit(Event::Progress {
                            position: audio.position(),
                            duration: state.current.as_ref().and_then(|t| t.duration),
                        });
                    }
                }
            }

            Some(internal) = internal_rx.recv() => {
                match internal {
                    InternalEvent::HomeDone(tracks) => {
                        state.emit(Event::HomeLoaded(tracks));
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
                                state.start_track(top, true, &source, &audio, &internal_tx);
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
                    InternalEvent::MetadataUpdated { load_id, track } => {
                        if state.is_current_load(load_id) {
                            state.current = Some(track.clone());
                            state.emit(Event::TrackChanged(Some(track.clone())));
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
                            state.emit(Event::PlaybackStateChanged(PlaybackStatus::Playing));
                            state.emit(Event::Progress {
                                position: Duration::ZERO,
                                duration: state.current.as_ref().and_then(|t| t.duration),
                            });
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
                    InternalEvent::LoadFailed { load_id, title, error } => {
                        if state.is_current_load(load_id) {
                            eprintln!("[error] Failed to play '{title}': {error}");
                            state.is_seeking = false;
                            state.cancel_active_download();
                            state.status = PlaybackStatus::Stopped;
                            state.emit(Event::PlaybackStateChanged(PlaybackStatus::Stopped));
                            state.emit(Event::Error(format!("Failed to play '{title}': {error}")));
                        }
                    }
                }
            }

            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    Command::LoadHome { force_refresh } => {
                        spawn_home_load(&source, &internal_tx, force_refresh);
                    }
                    Command::Search(query) => {
                        spawn_search(&source, &internal_tx, query, SearchAction::Display);
                    }
                    Command::PlayQuery(query) => {
                        spawn_search(&source, &internal_tx, query, SearchAction::PlayTop);
                    }
                    Command::EnqueueQuery(query) => {
                        spawn_search(&source, &internal_tx, query, SearchAction::EnqueueTop);
                    }
                    Command::PlayTrack(track) => {
                        state.start_track(track, true, &source, &audio, &internal_tx);
                    }
                    Command::EnqueueTrack(track) => {
                        state.enqueue_or_play(track, &source, &audio, &internal_tx);
                    }
                    Command::RemoveFromQueue(idx) => {
                        if state.queue.remove(idx).is_some() {
                            state.emit_queue();
                            if idx == 0 {
                                state.prewarm_next(&source);
                            }
                        }
                    }
                    Command::ClearQueue => {
                        state.queue.clear();
                        state.emit_queue();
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
                        if let Some(next_track) = state.queue.pop_front() {
                            state.emit_queue();
                            state.start_track(next_track, true, &source, &audio, &internal_tx);
                        } else {
                            state.stop_playback(&audio, true);
                        }
                    }
                    Command::Previous => {
                        if matches!(state.status, PlaybackStatus::Playing | PlaybackStatus::Paused)
                            && audio.position() > RESTART_THRESHOLD
                        {
                            state.seek_to(Duration::ZERO, &source, &audio, &internal_tx);
                        } else if let Some(prev_track) = state.history.pop() {
                            if let Some(curr) = state.current.take() {
                                if matches!(state.status, PlaybackStatus::Playing | PlaybackStatus::Paused) {
                                    state.queue.push_front(curr);
                                    state.emit_queue();
                                }
                            }
                            state.start_track(prev_track, false, &source, &audio, &internal_tx);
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