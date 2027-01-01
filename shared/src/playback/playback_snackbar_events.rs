use std::sync::OnceLock;
use tokio::sync::broadcast;

#[derive(Debug, Clone)]
pub enum PlaybackSnackbarEvent {
    Message(String),
    ResourceKey(String),
}

static SNACKBAR_TX: OnceLock<broadcast::Sender<PlaybackSnackbarEvent>> = OnceLock::new();

fn sender() -> &'static broadcast::Sender<PlaybackSnackbarEvent> {
    SNACKBAR_TX.get_or_init(|| {
        let (tx, _) = broadcast::channel(16);
        tx
    })
}

pub struct PlaybackSnackbarEvents;

impl PlaybackSnackbarEvents {
    pub fn emit_message(message: impl Into<String>) {
        let _ = sender().send(PlaybackSnackbarEvent::Message(message.into()));
    }

    pub fn emit_resource(key: impl Into<String>) {
        let _ = sender().send(PlaybackSnackbarEvent::ResourceKey(key.into()));
    }

    pub fn subscribe() -> broadcast::Receiver<PlaybackSnackbarEvent> {
        sender().subscribe()
    }
}
