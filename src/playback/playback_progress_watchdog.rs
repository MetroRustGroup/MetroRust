const MAX_OBSERVATION_GAP_MS: u64 = 6_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStallAction {
    Recover,
    Finish,
}

pub struct PlaybackProgressWatchdog {
    timeout_ms: u64,
    end_tolerance_ms: u64,
    playback_instance_id: u64,
    position_ms: i64,
    last_progress_at_ms: u64,
    timeout_start_ms: u64,
    last_observed_at_ms: u64,
    reported: bool,
    expecting_progress: bool,
}

impl Default for PlaybackProgressWatchdog {
    fn default() -> Self {
        Self::new(12_000, 2_000)
    }
}

impl PlaybackProgressWatchdog {
    pub fn new(timeout_ms: u64, end_tolerance_ms: u64) -> Self {
        Self {
            timeout_ms,
            end_tolerance_ms,
            playback_instance_id: 0,
            position_ms: -1,
            last_progress_at_ms: 0,
            timeout_start_ms: 0,
            last_observed_at_ms: 0,
            reported: false,
            expecting_progress: false,
        }
    }

    pub fn is_near_end(&self, position_ms: u64, duration_ms: u64) -> bool {
        duration_ms > 0
            && duration_ms.saturating_sub(position_ms) <= self.end_tolerance_ms.min(duration_ms / 2)
    }

    pub fn observe(
        &mut self,
        playback_instance_id: u64,
        position_ms: u64,
        duration_ms: u64,
        expect_progress: bool,
        now_ms: u64,
        defer_timeout: bool,
    ) -> Option<PlaybackStallAction> {
        let suspended_ms = now_ms
            .saturating_sub(self.last_observed_at_ms)
            .saturating_sub(MAX_OBSERVATION_GAP_MS);
        self.last_progress_at_ms = self.last_progress_at_ms.saturating_add(suspended_ms);
        self.timeout_start_ms = self.timeout_start_ms.saturating_add(suspended_ms);
        self.last_observed_at_ms = now_ms;

        let pos_i64 = position_ms as i64;
        if playback_instance_id != self.playback_instance_id
            || pos_i64 != self.position_ms
            || !expect_progress
            || !self.expecting_progress
            || playback_instance_id == 0
        {
            self.playback_instance_id = playback_instance_id;
            self.position_ms = pos_i64;
            self.last_progress_at_ms = now_ms;
            self.timeout_start_ms = now_ms;
            self.reported = false;
            self.expecting_progress = expect_progress;
            return None;
        }

        let near_end = self.is_near_end(position_ms, duration_ms);
        if defer_timeout && !near_end {
            self.timeout_start_ms = now_ms;
            self.reported = false;
            return None;
        }
        if self.reported || now_ms.saturating_sub(self.timeout_start_ms) < self.timeout_ms {
            return None;
        }
        self.reported = true;
        Some(if near_end {
            PlaybackStallAction::Finish
        } else {
            PlaybackStallAction::Recover
        })
    }

    pub fn rearm(&mut self, now_ms: u64) {
        self.last_progress_at_ms = now_ms;
        self.timeout_start_ms = now_ms;
        self.reported = false;
    }

    pub fn stalled_for_ms(&self, now_ms: u64) -> u64 {
        if self.expecting_progress && self.playback_instance_id > 0 {
            now_ms.saturating_sub(self.last_progress_at_ms)
        } else {
            0
        }
    }
}
