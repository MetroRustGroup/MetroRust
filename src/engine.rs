use innertube_rs::{FormatFilter, FormatType, Innertube, QualityPreference, SearchResultItem};
use rodio::{Decoder, DeviceSinkBuilder, Player};
use std::collections::VecDeque;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;
use stream_download::http::reqwest::Client as ReqwestClient;
use stream_download::http::{Client, HttpStream, RANGE_HEADER_KEY, format_range_header_bytes};
use stream_download::source::{DecodeError, SourceStream};
use stream_download::storage::temp::TempStorageProvider;
use stream_download::{Settings, StreamDownload};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct Track {
    pub video_id: String,
    pub title: String,
}

#[derive(Debug)]
pub enum Command {
    Add(String),       // Search query -> add top match to queue
    Pause,
    Resume,
    Next,              // Skip to next track in queue
    Seek(Duration),    // Seek to absolute timestamp
    SetVolume(f32),    // 0.0 to 1.0
    Status,            // Request current playback state
    Quit,
}

#[derive(Debug, Clone)]
pub enum Event {
    Queued(Track),
    NowPlaying(Track),
    State(String),
    Error(String),
}

#[derive(Debug)]
struct RangeClient(ReqwestClient);

impl Client for RangeClient {
    type Url = <ReqwestClient as Client>::Url;
    type Headers = <ReqwestClient as Client>::Headers;
    type Response = <ReqwestClient as Client>::Response;
    type Error = <ReqwestClient as Client>::Error;

    fn create() -> Self {
        Self(ReqwestClient::create())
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

pub struct EngineHandle {
    pub cmd_tx: mpsc::UnboundedSender<Command>,
    pub evt_rx: mpsc::UnboundedReceiver<Event>,
}

/// Starts the background audio thread and async engine loop.
pub fn start() -> Result<EngineHandle, Box<dyn Error>> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (evt_tx, evt_rx) = mpsc::unbounded_channel();

    // Dedicated OS thread to keep rodio's DeviceSink alive for the app's lifetime
    let (player_tx, player_rx) = std::sync::mpsc::channel::<Result<Arc<Player>, String>>();
    std::thread::spawn(move || {
        match DeviceSinkBuilder::open_default_sink() {
            Ok(mut sink_handle) => {
                sink_handle.log_on_drop(false);
                let player = Arc::new(Player::connect_new(sink_handle.mixer()));
                let _ = player_tx.send(Ok(player));
                // Park thread so sink_handle stays in scope
                loop {
                    std::thread::park();
                }
            }
            Err(e) => {
                let _ = player_tx.send(Err(e.to_string()));
            }
        }
    });

    let player = player_rx.recv()??;
    tokio::spawn(engine_loop(player, cmd_rx, evt_tx));

    Ok(EngineHandle { cmd_tx, evt_rx })
}

async fn engine_loop(
    player: Arc<Player>,
    mut cmd_rx: mpsc::UnboundedReceiver<Command>,
    evt_tx: mpsc::UnboundedSender<Event>,
) {
    let yt = match Innertube::new().await {
        Ok(yt) => yt,
        Err(e) => {
            let _ = evt_tx.send(Event::Error(format!("InnerTube init failed: {e}")));
            return;
        }
    };

    let mut queue: VecDeque<Track> = VecDeque::new();
    let mut current: Option<Track> = None;
    let mut tick = tokio::time::interval(Duration::from_millis(500));

    loop {
        tokio::select! {
            // Poll playback state to auto-advance when a track finishes
            _ = tick.tick() => {
                if current.is_some() && player.empty() {
                    current = None;
                    if let Some(next_track) = queue.pop_front() {
                        play_track(&yt, &player, &next_track, &evt_tx).await;
                        current = Some(next_track);
                    } else {
                        let _ = evt_tx.send(Event::State("Queue finished.".into()));
                    }
                }
            }

            Some(cmd) = cmd_rx.recv() => {
                match cmd {
                    Command::Add(query) => {
                        match search_top(&yt, &query).await {
                            Ok(track) => {
                                if current.is_none() && player.empty() {
                                    play_track(&yt, &player, &track, &evt_tx).await;
                                    current = Some(track);
                                } else {
                                    let _ = evt_tx.send(Event::Queued(track.clone()));
                                    queue.push_back(track);
                                }
                            }
                            Err(e) => {
                                let _ = evt_tx.send(Event::Error(format!("Search failed: {e}")));
                            }
                        }
                    }
                    Command::Pause => {
                        player.pause();
                        let _ = evt_tx.send(Event::State("Paused".into()));
                    }
                    Command::Resume => {
                        player.play();
                        let _ = evt_tx.send(Event::State("Resumed".into()));
                    }
                    Command::Next => {
                        player.clear();
                        current = None;
                        if let Some(next_track) = queue.pop_front() {
                            play_track(&yt, &player, &next_track, &evt_tx).await;
                            current = Some(next_track);
                        } else {
                            let _ = evt_tx.send(Event::State("Queue is empty.".into()));
                        }
                    }
                    Command::Seek(pos) => {
                        match player.try_seek(pos) {
                            Ok(_) => {
                                let _ = evt_tx.send(Event::State(format!("Seeked to {}s", pos.as_secs())));
                            }
                            Err(e) => {
                                let _ = evt_tx.send(Event::Error(format!("Seek failed: {e}")));
                            }
                        }
                    }
                    Command::SetVolume(vol) => {
                        let clamped = vol.clamp(0.0, 1.5);
                        player.set_volume(clamped);
                        let _ = evt_tx.send(Event::State(format!("Volume: {:.0}%", clamped * 100.0)));
                    }
                    Command::Status => {
                        let title = current.as_ref().map(|t| t.title.as_str()).unwrap_or("Nothing");
                        let state = if player.is_paused() { "Paused" } else { "Playing" };
                        let pos = player.get_pos().as_secs();
                        let vol = (player.volume() * 100.0).round();
                        let _ = evt_tx.send(Event::State(format!(
                            "{state}: {title} | Pos: {pos}s | Vol: {vol:.0}% | Queued: {}",
                            queue.len()
                        )));
                    }
                    Command::Quit => {
                        player.stop();
                        break;
                    }
                }
            }
        }
    }
}

async fn search_top(yt: &Innertube, query: &str) -> Result<Track, Box<dyn Error + Send + Sync>> {
    let results = yt.search(query, None).await?;
    let top = results
        .items
        .into_iter()
        .find_map(|item| match item {
            SearchResultItem::Video(v) => Some(v),
            _ => None,
        })
        .ok_or("No matching tracks found")?;

    Ok(Track {
        video_id: top.video_id,
        title: top.title,
    })
}

async fn play_track(
    yt: &Innertube,
    player: &Arc<Player>,
    track: &Track,
    evt_tx: &mpsc::UnboundedSender<Event>,
) {
    let filter = FormatFilter {
        format_type: FormatType::AudioOnly,
        quality: QualityPreference::Highest,
        container: Some("mp4".to_string()),
    };

    let stream_url = match yt.get_stream_url(&track.video_id, &filter).await {
        Ok(url) => url,
        Err(e) => {
            let _ = evt_tx.send(Event::Error(format!("Stream URL error: {e}")));
            return;
        }
    };

    let byte_len: Option<u64> = stream_url
        .split(['?', '&'])
        .find_map(|param| param.strip_prefix("clen="))
        .and_then(|val| val.parse().ok());

    let parsed_url = match stream_url.parse() {
        Ok(u) => u,
        Err(e) => {
            let _ = evt_tx.send(Event::Error(format!("Invalid URL: {e}")));
            return;
        }
    };

    let stream = match HttpStream::<RangeClient>::create(parsed_url).await {
        Ok(s) => s,
        Err(e) => {
            let _ = evt_tx.send(Event::Error(format!("HTTP stream error: {e}")));
            return;
        }
    };

    let reader = match StreamDownload::from_stream(
        stream,
        TempStorageProvider::new(),
        Settings::default(),
    )
    .await
    {
        Ok(r) => r,
        Err(e) => {
            let msg = e.decode_error().await;
            let _ = evt_tx.send(Event::Error(format!("Download error: {msg}")));
            return;
        }
    };

    let player_clone = Arc::clone(player);
    let decode_res = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut builder = Decoder::builder()
            .with_data(reader)
            .with_hint("mp4")
            .with_seekable(true);

        if let Some(len) = byte_len {
            builder = builder.with_byte_len(len);
        }

        let source = builder.build().map_err(|e| e.to_string())?;
        player_clone.clear();
        player_clone.append(source);
        player_clone.play();
        Ok(())
    })
    .await;

    match decode_res {
        Ok(Ok(())) => {
            let _ = evt_tx.send(Event::NowPlaying(track.clone()));
        }
        Ok(Err(e)) => {
            let _ = evt_tx.send(Event::Error(format!("Decode error: {e}")));
        }
        Err(e) => {
            let _ = evt_tx.send(Event::Error(format!("Decoder task panicked: {e}")));
        }
    }
}