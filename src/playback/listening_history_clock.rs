pub struct ListeningHistoryClock {
    now_ms: fn() -> u64,
    started_at_ms: Option<u64>,
    accumulated_ms: u64,
    playing: bool,
    history_paused: bool,
    played_ms: Option<Box<dyn Fn() -> u64 + Send + Sync>>,
    last_played_ms: u64,
}

impl ListeningHistoryClock {
    pub fn new(now_ms: fn() -> u64) -> Self {
        Self {
            now_ms,
            started_at_ms: None,
            accumulated_ms: 0,
            playing: false,
            history_paused: false,
            played_ms: None,
            last_played_ms: 0,
        }
    }

    pub fn update(&mut self, playing: bool, history_paused: bool) {
        self.drain_played();
        self.playing = playing;
        self.history_paused = history_paused;
        let now = (self.now_ms)();
        if let Some(start) = self.started_at_ms.take() {
            self.accumulated_ms = self.accumulated_ms.saturating_add(now.saturating_sub(start));
        }
        if playing && !history_paused && self.played_ms.is_none() {
            self.started_at_ms = Some(now);
        }
    }

    pub fn set_history_paused(&mut self, paused: bool) {
        self.update(self.playing, paused);
    }

    pub fn follow_played(&mut self, played_ms: Box<dyn Fn() -> u64 + Send + Sync>) {
        self.update(false, self.history_paused);
        self.last_played_ms = played_ms();
        self.played_ms = Some(played_ms);
    }

    fn drain_played(&mut self) {
        let Some(ref provider) = self.played_ms else {
            return;
        };
        let total_ms = provider();
        if !self.history_paused {
            self.accumulated_ms = self
                .accumulated_ms
                .saturating_add(total_ms.saturating_sub(self.last_played_ms));
        }
        self.last_played_ms = self.last_played_ms.max(total_ms);
    }

    pub fn elapsed_ms(&mut self) -> u64 {
        self.drain_played();
        let active = self
            .started_at_ms
            .map(|start| (self.now_ms)().saturating_sub(start))
            .unwrap_or(0);
        self.accumulated_ms.saturating_add(active)
    }

    pub fn reset(&mut self) {
        self.started_at_ms = None;
        self.accumulated_ms = 0;
        self.playing = false;
        self.played_ms = None;
        self.last_played_ms = 0;
    }
}
