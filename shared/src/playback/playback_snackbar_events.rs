use tokio::sync::broadcast;

#[derive(Debug, Clone)]
pub enum PlaybackSnackbarEvent {
    Message(String),
    ResourceKey(String),
}

pub struct PlaybackSnackbarEvents {
    tx: broadcast::Sender<PlaybackSnackbarEvent>,
}

impl Default for PlaybackSnackbarEvents {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackSnackbarEvents {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(16);
        Self { tx }
    }

    pub fn emit_message(&self, message: impl Into<String>) {
        let _ = self.tx.send(PlaybackSnackbarEvent::Message(message.into()));
    }

    pub fn emit_resource(&self, key: impl Into<String>) {
        let _ = self.tx.send(PlaybackSnackbarEvent::ResourceKey(key.into()));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PlaybackSnackbarEvent> {
        self.tx.subscribe()
    }
}
