#[derive(Debug, Default)]
pub struct MusicVideoSeekLifecycle {
    is_foreground: bool,
    seek_in_flight: bool,
    position_synchronized: bool,
    generation: u64,
}

impl MusicVideoSeekLifecycle {
    pub fn is_foreground(&self) -> bool {
        self.is_foreground
    }

    pub fn seek_in_flight(&self) -> bool {
        self.seek_in_flight
    }

    pub fn position_synchronized(&self) -> bool {
        self.position_synchronized
    }

    pub fn set_foreground(&mut self, foreground: bool) {
        if self.is_foreground == foreground {
            return;
        }
        self.is_foreground = foreground;
        self.invalidate_seek();
    }

    pub fn mark_unsynchronized(&mut self) {
        self.position_synchronized = false;
    }

    pub fn mark_synchronized(&mut self) {
        self.position_synchronized = true;
    }

    pub fn begin_seek(&mut self) -> Option<u64> {
        if !self.is_foreground || self.seek_in_flight {
            return None;
        }
        self.seek_in_flight = true;
        self.position_synchronized = false;
        self.generation += 1;
        Some(self.generation)
    }

    pub fn cancel_seek(&mut self) {
        self.invalidate_seek();
    }

    pub fn complete_seek(
        &mut self,
        completed_generation: u64,
        finished: bool,
        synchronized: bool,
    ) -> bool {
        if completed_generation != self.generation {
            return false;
        }
        self.seek_in_flight = false;
        if !self.is_foreground || !finished {
            return false;
        }
        self.position_synchronized = synchronized;
        true
    }

    pub fn is_current_seek(&self, completed_generation: u64) -> bool {
        completed_generation == self.generation
    }

    fn invalidate_seek(&mut self) {
        self.generation += 1;
        self.seek_in_flight = false;
        self.position_synchronized = false;
    }
}

pub fn is_material_music_video_target_change(
    target_delta_ms: i64,
    expected_playback_advance_ms: i64,
    tolerance_ms: i64,
) -> bool {
    (target_delta_ms - expected_playback_advance_ms).abs() > tolerance_ms
}

pub struct MusicVideoDriftRetryPolicy {
    slow_seek_threshold_ms: u64,
    maximum_slow_seeks: u32,
    consecutive_slow_seeks: u32,
}

impl MusicVideoDriftRetryPolicy {
    pub fn new(slow_seek_threshold_ms: u64, maximum_slow_seeks: u32) -> Self {
        Self {
            slow_seek_threshold_ms,
            maximum_slow_seeks,
            consecutive_slow_seeks: 0,
        }
    }

    pub fn exhausted(&self) -> bool {
        self.consecutive_slow_seeks >= self.maximum_slow_seeks
    }

    pub fn record_seek(&mut self, duration_ms: u64, succeeded: bool) {
        if !succeeded || duration_ms > self.slow_seek_threshold_ms {
            self.consecutive_slow_seeks = self.consecutive_slow_seeks.saturating_add(1);
        } else {
            self.consecutive_slow_seeks = 0;
        }
    }

    pub fn should_retry(&self, is_user_seek: bool) -> bool {
        is_user_seek || !self.exhausted()
    }

    pub fn reset(&mut self) {
        self.consecutive_slow_seeks = 0;
    }
}
