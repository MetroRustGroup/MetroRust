pub struct InstantSilenceDetector {
    sample_rate: u64,
    silent_frames: u64,
}

impl InstantSilenceDetector {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1) as u64,
            silent_frames: 0,
        }
    }

    pub fn is_silent(&self) -> bool {
        self.silent_frames >= self.sample_rate * 2
    }

    pub fn frame(&mut self, peak: i32) {
        self.silent_frames = if peak < 256 {
            self.silent_frames.saturating_add(1)
        } else {
            0
        };
    }

    pub fn reset(&mut self) {
        self.silent_frames = 0;
    }
}

pub fn instant_silence_seek_target(position_ms: u64, duration_ms: u64) -> Option<u64> {
    if duration_ms <= 15_000 {
        return None;
    }
    let target = (position_ms + 15_000).min(duration_ms.saturating_sub(500));
    (target > position_ms).then_some(target)
}
