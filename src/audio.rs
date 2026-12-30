use crate::source::AudioStream;
use rodio::{Decoder, DeviceSinkBuilder, Player};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

pub struct AudioOutput {
    player: Arc<Player>,
    shutdown: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl AudioOutput {
    pub fn open() -> Result<Self, String> {
        let (player_tx, player_rx) = mpsc::channel::<Result<Arc<Player>, String>>();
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
                    let _ = player_tx.send(Err(e.to_string()));
                }
            })
            .map_err(|e| format!("Failed to spawn audio thread: {e}"))?;

        let player = player_rx
            .recv()
            .map_err(|e| format!("Audio thread exited during init: {e}"))??;

        Ok(Self {
            player,
            shutdown,
            thread: Some(thread),
        })
    }

    pub fn player_handle(&self) -> Arc<Player> {
        Arc::clone(&self.player)
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) {
        self.player.play();
    }

    pub fn clear(&self) {
        self.player.clear();
    }

    pub fn try_seek(&self, pos: Duration) -> Result<(), String> {
        self.player.try_seek(pos).map_err(|e| e.to_string())
    }

    pub fn set_volume(&self, vol: f32) -> f32 {
        let clamped = vol.clamp(0.0, 1.0);
        self.player.set_volume(clamped);
        clamped
    }

    pub fn position(&self) -> Duration {
        self.player.get_pos()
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

/// Decodes and starts playback on a blocking thread, aborting if a newer load superseded it.
/// Returns `Ok(true)` if started, `Ok(false)` if cancelled.
pub async fn load_and_play(
    player: Arc<Player>,
    stream: AudioStream,
    load_counter: Arc<AtomicU64>,
    expected_id: u64,
) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || -> Result<bool, String> {
        if load_counter.load(Ordering::Acquire) != expected_id {
            return Ok(false);
        }

        let mut builder = Decoder::builder()
            .with_data(stream.reader)
            .with_hint(stream.hint)
            .with_seekable(true);

        if let Some(len) = stream.byte_len {
            builder = builder.with_byte_len(len);
        }

        let source = builder.build().map_err(|e| e.to_string())?;

        if load_counter.load(Ordering::Acquire) != expected_id {
            return Ok(false);
        }

        player.clear();
        player.append(source);
        player.play();
        Ok(true)
    })
    .await
    .map_err(|e| format!("Decoder task failed: {e}"))?
}