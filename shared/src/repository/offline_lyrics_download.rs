use crate::model::models::SongItem;
use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum OfflineLyricsDownloadState {
    #[default]
    Idle,
    Running {
        checked: usize,
        total: Option<usize>,
        saved: usize,
    },
    Finished {
        saved: usize,
    },
    Failed,
}

pub struct OfflineLyricsDownload {
    state_tx: Mutex<watch::Sender<OfflineLyricsDownloadState>>,
    network_state: Arc<PlaybackNetworkStateStore>,
}

impl OfflineLyricsDownload {
    pub fn new(network_state: Arc<PlaybackNetworkStateStore>) -> Self {
        let (tx, _) = watch::channel(OfflineLyricsDownloadState::Idle);
        Self {
            state_tx: Mutex::new(tx),
            network_state,
        }
    }

    pub fn state(&self) -> OfflineLyricsDownloadState {
        self.state_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .borrow()
            .clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<OfflineLyricsDownloadState> {
        self.state_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .subscribe()
    }

    pub async fn run_for_songs<F, Fut, E>(&self, songs: Vec<SongItem>, fetch_and_save: F)
    where
        F: Fn(SongItem) -> Fut,
        Fut: std::future::Future<Output = Result<bool, E>>,
    {
        let total = songs.len();
        self.publish(OfflineLyricsDownloadState::Running {
            checked: 0,
            total: Some(total),
            saved: 0,
        });
        let mut checked = 0usize;
        let mut saved = 0usize;
        for song in songs {
            if !self.network_state.current().connected {
                break;
            }
            if let Ok(true) = fetch_and_save(song).await {
                saved += 1;
            }
            checked += 1;
            self.publish(OfflineLyricsDownloadState::Running {
                checked,
                total: Some(total),
                saved,
            });
        }
        self.publish(OfflineLyricsDownloadState::Finished { saved });
    }

    pub fn reset(&self) {
        self.publish(OfflineLyricsDownloadState::Idle);
    }

    fn publish(&self, next: OfflineLyricsDownloadState) {
        let guard = self
            .state_tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = guard.send(next);
    }
}
