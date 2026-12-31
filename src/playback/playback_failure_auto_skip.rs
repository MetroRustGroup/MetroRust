/// Pure gate matching `PlaybackFailureAutoSkip.shouldSkipAfterPlaybackFailure`.
pub fn should_skip_after_playback_failure(
    auto_skip_next_on_error: bool,
    wants_playback: bool,
    network_connected: bool,
    repeat_one: bool,
    stops_after_current_song: bool,
) -> bool {
    auto_skip_next_on_error
        && wants_playback
        && network_connected
        && !repeat_one
        && !stops_after_current_song
}

/// Stops auto-skipping after 3 failed songs in a row until one plays for 30s or user picks another song.
#[derive(Debug, Default)]
pub struct PlaybackFailureSkipBudget {
    consecutive_skips: u32,
    last_failure_id: Option<u64>,
    last_selection_id: Option<u64>,
    healthy_request_id: Option<u64>,
    progress_request_id: Option<u64>,
    progress_start_ms: u64,
}

impl PlaybackFailureSkipBudget {
    pub const MAX_CONSECUTIVE_SKIPS: u32 = 3;
    pub const HEALTHY_PLAYBACK_RESET_MS: u64 = 30_000;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn can_advance(&self, failure_id: u64, selection_id: u64) -> bool {
        self.last_failure_id != Some(failure_id)
            && (self.last_selection_id != Some(selection_id)
                || self.consecutive_skips < Self::MAX_CONSECUTIVE_SKIPS)
    }

    pub fn try_advance(&mut self, failure_id: u64, selection_id: u64) -> bool {
        if !self.can_advance(failure_id, selection_id) {
            return false;
        }
        if self.last_selection_id != Some(selection_id) {
            self.consecutive_skips = 0;
        }
        self.last_failure_id = Some(failure_id);
        self.last_selection_id = Some(selection_id);
        self.consecutive_skips += 1;
        true
    }

    pub fn observe_progress(&mut self, request_id: u64, position_ms: u64) {
        if self.progress_request_id != Some(request_id) || position_ms < self.progress_start_ms {
            self.progress_request_id = Some(request_id);
            self.progress_start_ms = position_ms;
        }
        if position_ms.saturating_sub(self.progress_start_ms) >= Self::HEALTHY_PLAYBACK_RESET_MS
            && self.healthy_request_id != Some(request_id)
        {
            self.healthy_request_id = Some(request_id);
            self.consecutive_skips = 0;
        }
    }

    pub fn consecutive_skips(&self) -> u32 {
        self.consecutive_skips
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_skip_budget_caps_at_three_and_resets_after_30s_or_new_selection() {
        let mut budget = PlaybackFailureSkipBudget::new();
        assert!(budget.try_advance(1, 10));
        assert!(budget.try_advance(2, 10));
        assert!(budget.try_advance(3, 10));
        assert!(!budget.try_advance(4, 10));

        // Healthy playback resets counter.
        budget.observe_progress(5, 0);
        budget.observe_progress(5, 30_000);
        assert_eq!(budget.consecutive_skips(), 0);
        assert!(budget.try_advance(6, 10));

        // Different user selection resets counter too.
        assert!(budget.try_advance(7, 20));
        assert_eq!(budget.consecutive_skips(), 1);
    }
}
