pub struct IosPlaybackClock {
    position_ms: u64,
    rate: f32,
}

impl Default for IosPlaybackClock {
    fn default() -> Self {
        Self {
            position_ms: 0,
            rate: 1.0,
        }
    }
}

impl IosPlaybackClock {
    pub fn update(&mut self, position_ms: u64, rate: f32) {
        self.position_ms = position_ms;
        self.rate = rate.max(0.0);
    }

    pub fn position_ms(&self) -> u64 {
        self.position_ms
    }

    pub fn rate(&self) -> f32 {
        self.rate
    }
}
