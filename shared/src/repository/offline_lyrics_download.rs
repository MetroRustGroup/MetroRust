use crate::model::models::SongItem;
use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use std::sync::{Mutex, OnceLock};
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

static STATE_TX: OnceLock<Mutex<watch::Sender<OfflineLyricsDownloadState>>> = OnceLock::new();

fn state_tx() -> &'static Mutex<watch::Sender<OfflineLyricsDownloadState>> {
    STATE_TX.get_or_init(|| Mutex::new(watch::channel(OfflineLyricsDownloadState::Idle).0))
}

pub struct OfflineLyricsDownload;

impl OfflineLyricsDownload {
    pub fn state() -> OfflineLyricsDownloadState {
        state_tx()
            .lock()
            .expect("OfflineLyricsDownload lock poisoned")
            .borrow()
            .clone()
    }

    pub fn subscribe() -> watch::Receiver<OfflineLyricsDownloadState> {
        state_tx()
            .lock()
            .expect("OfflineLyricsDownload lock poisoned")
            .subscribe()
    }

    pub async fn run_for_songs<F, Fut>(songs: Vec<SongItem>, fetch_and_save: F)
    where
        F: Fn(SongItem) -> Fut,
        Fut: std::future::Future<Output = Result<bool, String>>,
    {
        let total = songs.len();
        Self::publish(OfflineLyricsDownloadState::Running {
            checked: 0,
            total: Some(total),
            saved: 0,
        });
        let mut checked = 0usize;
        let mut saved = 0usize;
        for song in songs {
            if !PlaybackNetworkStateStore::current().connected {
                break;
            }
            if let Ok(true) = fetch_and_save(song).await {
                saved += 1;
            }
            checked += 1;
            Self::publish(OfflineLyricsDownloadState::Running {
                checked,
                total: Some(total),
                saved,
            });
        }
        Self::publish(OfflineLyricsDownloadState::Finished { saved });
    }

    pub fn reset() {
        Self::publish(OfflineLyricsDownloadState::Idle);
    }

    fn publish(next: OfflineLyricsDownloadState) {
        let guard = state_tx()
            .lock()
            .expect("OfflineLyricsDownload lock poisoned");
        let _ = guard.send(next);
    }
}
