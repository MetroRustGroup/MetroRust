use crate::api::youtube_repository::AudioStream;
use crate::playback::playback_error::PlaybackEngineError;
use rodio::{Decoder, DeviceSinkBuilder, Player, Source};
use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

#[derive(Clone)]
pub struct AudioHandles {
    pub player: Arc<Player>,
    pub seek_offset_ms: Arc<AtomicU64>,
    pub is_seekable: Arc<AtomicBool>,
}

pub struct AudioOutput {
    player: Arc<Player>,
    seek_offset_ms: Arc<AtomicU64>,
    is_seekable: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl AudioOutput {
    pub fn open() -> Result<Self, PlaybackEngineError> {
        let (player_tx, player_rx) = mpsc::channel::<Result<Arc<Player>, PlaybackEngineError>>();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_flag = Arc::clone(&shutdown);

        let thread = thread::Builder::new()
            .name("metro-audio".into())
            .spawn(move || match DeviceSinkBuilder::open_default_sink() {
                Ok(mut sink_handle) => {
                    sink_handle.log_on_drop(false);
                    let player = Arc::new(Player::connect_new(sink_handle.mixer()));
                    let _ = player_tx.send(Ok(player));

                    while !shutdown_flag.load(Ordering::Acquire) {
                        thread::park();
                    }
                }
                Err(e) => {
                    let _ = player_tx.send(Err(PlaybackEngineError::AudioDevice(e.to_string())));
                }
            })
            .map_err(|e| PlaybackEngineError::AudioDevice(format!("Failed to spawn audio thread: {e}")))?;

        let player = player_rx
            .recv()
            .map_err(|e| PlaybackEngineError::AudioDevice(format!("Audio thread exited during init: {e}")))??;

        Ok(Self {
            player,
            seek_offset_ms: Arc::new(AtomicU64::new(0)),
            is_seekable: Arc::new(AtomicBool::new(false)),
            shutdown,
            thread: Some(thread),
        })
    }

    pub fn handles(&self) -> AudioHandles {
        AudioHandles {
            player: Arc::clone(&self.player),
            seek_offset_ms: Arc::clone(&self.seek_offset_ms),
            is_seekable: Arc::clone(&self.is_seekable),
        }
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) {
        self.player.play();
    }

    pub fn clear(&self) {
        self.player.clear();
        self.seek_offset_ms.store(0, Ordering::Release);
        self.is_seekable.store(false, Ordering::Release);
    }

    pub fn is_seekable(&self) -> bool {
        self.is_seekable.load(Ordering::Acquire)
    }

    pub fn try_seek(&self, pos: Duration) -> Result<(), PlaybackEngineError> {
        if !self.is_seekable() {
            return Err(PlaybackEngineError::AudioSeek(
                "Stream is still buffering".to_string(),
            ));
        }
        self.player
            .try_seek(pos)
            .map_err(|e| PlaybackEngineError::AudioSeek(e.to_string()))?;
        // After a native player seek, rodio reports the absolute position directly
        self.seek_offset_ms.store(0, Ordering::Release);
        Ok(())
    }

    pub fn set_volume(&self, vol: f32) -> f32 {
        let clamped = vol.clamp(0.0, 1.0);
        self.player.set_volume(clamped);
        clamped
    }

    pub fn position(&self) -> Duration {
        let offset = Duration::from_millis(self.seek_offset_ms.load(Ordering::Acquire));
        offset + self.player.get_pos()
    }

    pub fn is_empty(&self) -> bool {
        self.player.empty()
    }
}

impl Drop for AudioOutput {
    fn drop(&mut self) {
        self.player.stop();
        self.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

/// Decodes and starts playback on a blocking thread, aborting if superseded.
/// Returns `Ok(true)` if started, `Ok(false)` if cancelled.
pub async fn load_and_play(
    handles: AudioHandles,
    stream: AudioStream,
    initial_pos: Duration,
    start_paused: bool,
    load_counter: Arc<AtomicU64>,
    expected_id: u64,
) -> Result<bool, PlaybackEngineError> {
    tokio::task::spawn_blocking(move || -> Result<bool, PlaybackEngineError> {
        if load_counter.load(Ordering::Acquire) != expected_id {
            return Ok(false);
        }

        match stream {
            AudioStream::CachedFile {
                path,
                byte_len,
                hint,
            } => {
                let file = File::open(&path)?;
                let mut source = Decoder::builder()
                    .with_data(file)
                    .with_byte_len(byte_len)
                    .with_hint(hint)
                    .with_seekable(true)
                    .build()
                    .map_err(|e| PlaybackEngineError::AudioDecode(e.to_string()))?;

                if initial_pos > Duration::ZERO {
                    source
                        .try_seek(initial_pos)
                        .map_err(|e| PlaybackEngineError::AudioSeek(e.to_string()))?;
                }

                if load_counter.load(Ordering::Acquire) != expected_id {
                    return Ok(false);
                }

                handles.player.pause();
                handles.player.clear();
                handles.player.append(source);
                handles
                    .seek_offset_ms
                    .store(initial_pos.as_millis() as u64, Ordering::Release);
                handles.is_seekable.store(true, Ordering::Release);
                if !start_paused {
                    handles.player.play();
                }
                Ok(true)
            }
            AudioStream::LiveStream { reader, hint, .. } => {
                let source = Decoder::builder()
                    .with_data(reader)
                    .with_hint(hint)
                    .with_seekable(false)
                    .build()
                    .map_err(|e| PlaybackEngineError::AudioDecode(e.to_string()))?;

                if load_counter.load(Ordering::Acquire) != expected_id {
                    return Ok(false);
                }

                handles.player.pause();
                handles.player.clear();
                handles.player.append(source);
                handles.seek_offset_ms.store(0, Ordering::Release);
                handles.is_seekable.store(false, Ordering::Release);
                if !start_paused {
                    handles.player.play();
                }
                Ok(true)
            }
        }
    })
    .await
    .map_err(|e| PlaybackEngineError::AudioDecode(format!("Decoder task failed: {e}")))?
}