use std::sync::Arc;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{Duration, sleep};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsEditorSnapshot {
    pub text: String,
    pub recovery_json: String,
    pub is_valid: bool,
}

pub struct LyricsEditorAutosave<S> {
    song_id: String,
    save_fn: Arc<S>,
    pending: Arc<Mutex<Option<LyricsEditorSnapshot>>>,
    timer: Option<JoinHandle<()>>,
    reverted: Arc<Mutex<bool>>,
    failed: Arc<Mutex<bool>>,
}

impl<S, Fut, E> LyricsEditorAutosave<S>
where
    S: Fn(String, String, Option<String>) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = Result<(), E>> + Send + 'static,
    E: Send + 'static,
{
    pub fn new(song_id: impl Into<String>, save_fn: S) -> Self {
        Self {
            song_id: song_id.into(),
            save_fn: Arc::new(save_fn),
            pending: Arc::new(Mutex::new(None)),
            timer: None,
            reverted: Arc::new(Mutex::new(false)),
            failed: Arc::new(Mutex::new(false)),
        }
    }

    pub async fn changed(&mut self, snapshot: LyricsEditorSnapshot) {
        *self.pending.lock().await = Some(snapshot);
        if let Some(handle) = self.timer.take() {
            handle.abort();
        }
        let pending = Arc::clone(&self.pending);
        let reverted = Arc::clone(&self.reverted);
        let failed = Arc::clone(&self.failed);
        let save_fn = Arc::clone(&self.save_fn);
        let song_id = self.song_id.clone();

        self.timer = Some(tokio::spawn(async move {
            sleep(Duration::from_millis(500)).await;
            let _ = flush_inner(&song_id, save_fn.as_ref(), &pending, &reverted, &failed).await;
        }));
    }

    pub async fn flush(&mut self) -> bool {
        if let Some(handle) = self.timer.take() {
            handle.abort();
        }
        flush_inner(
            &self.song_id,
            self.save_fn.as_ref(),
            &self.pending,
            &self.reverted,
            &self.failed,
        )
        .await
    }

    pub async fn has_failed(&self) -> bool {
        *self.failed.lock().await
    }
}

async fn flush_inner<S, Fut, E>(
    song_id: &str,
    save_fn: &S,
    pending: &Mutex<Option<LyricsEditorSnapshot>>,
    reverted: &Mutex<bool>,
    failed: &Mutex<bool>,
) -> bool
where
    S: Fn(String, String, Option<String>) -> Fut,
    Fut: std::future::Future<Output = Result<(), E>>,
{
    if *reverted.lock().await {
        return true;
    }
    let snapshot = {
        let guard = pending.lock().await;
        guard.clone()
    };
    let Some(snap) = snapshot else {
        return true;
    };
    let draft = (!snap.is_valid).then(|| snap.text.clone());
    match save_fn(song_id.to_string(), snap.recovery_json, draft).await {
        Ok(()) => {
            *pending.lock().await = None;
            *failed.lock().await = false;
            true
        }
        Err(_) => {
            *failed.lock().await = true;
            false
        }
    }
}
