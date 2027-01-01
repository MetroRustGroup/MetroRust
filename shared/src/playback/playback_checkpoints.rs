use std::time::Duration;

pub const PLAYBACK_CHECKPOINT_INTERVAL_MS: u64 = 30_000;

pub async fn run_playback_checkpoint_loop<F, Fut>(
    mut rx: tokio::sync::watch::Receiver<(bool, bool)>,
    mut checkpoint: F,
) where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    loop {
        checkpoint().await;
        let (is_playing, is_enabled) = *rx.borrow_and_update();
        if is_playing && is_enabled {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(PLAYBACK_CHECKPOINT_INTERVAL_MS)) => {}
                res = rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                }
            }
        } else if rx.changed().await.is_err() {
            break;
        }
    }
}
