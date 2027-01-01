use std::time::{Duration, Instant};

const FADE_DURATION_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SleepTimerState {
    pub is_active: bool,
    pub remaining_ms: Option<u64>,
    pub total_duration_ms: Option<u64>,
    pub stop_after_current_song: bool,
    pub fade_out: bool,
    pub finish_current_song: bool,
    pub is_fade_out_available: bool,
    pub stop_at_end_of_playlist: bool,
    pub gain: f32,
}

impl Default for SleepTimerState {
    fn default() -> Self {
        Self {
            is_active: false,
            remaining_ms: None,
            total_duration_ms: None,
            stop_after_current_song: false,
            fade_out: false,
            finish_current_song: false,
            is_fade_out_available: true,
            stop_at_end_of_playlist: false,
            gain: 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepTimerTickAction {
    None,
    PausePlayback,
}

pub struct SleepTimerController {
    state: SleepTimerState,
    deadline: Option<Instant>,
    fade_duration_ms: Option<u64>,
}

impl Default for SleepTimerController {
    fn default() -> Self {
        Self::new()
    }
}

impl SleepTimerController {
    pub fn new() -> Self {
        Self {
            state: SleepTimerState::default(),
            deadline: None,
            fade_duration_ms: None,
        }
    }

    pub fn state(&self) -> SleepTimerState {
        self.state
    }

    pub fn is_stop_after_current_song(&self) -> bool {
        self.state.stop_after_current_song
    }

    pub fn set_fade_out_available(&mut self, available: bool) {
        self.state.is_fade_out_available = available;
        self.state.fade_out = self.state.fade_out && available;
        if !available {
            self.state.gain = 1.0;
        }
    }

    pub fn start(&mut self, duration_ms: u64, fade_out: bool, finish_current_song: bool) {
        if duration_ms == 0 {
            return;
        }
        self.cancel();
        let now = Instant::now();
        self.deadline = Some(now + Duration::from_millis(duration_ms));
        self.fade_duration_ms = Some(FADE_DURATION_MS.min(duration_ms));
        self.state = SleepTimerState {
            is_active: true,
            remaining_ms: Some(duration_ms),
            total_duration_ms: Some(duration_ms),
            stop_after_current_song: false,
            fade_out: fade_out && self.state.is_fade_out_available,
            finish_current_song,
            is_fade_out_available: self.state.is_fade_out_available,
            stop_at_end_of_playlist: false,
            gain: 1.0,
        };
    }

    pub fn stop_after_current_song(
        &mut self,
        fade_out: bool,
        current_position_ms: u64,
        duration_ms: u64,
        stop_at_end_of_playlist: bool,
    ) {
        self.cancel();
        let remaining = if duration_ms > 0 {
            Some(duration_ms.saturating_sub(current_position_ms))
        } else {
            None
        };
        self.fade_duration_ms = remaining.map(|r| r.clamp(1, FADE_DURATION_MS));
        self.state = SleepTimerState {
            is_active: true,
            remaining_ms: remaining,
            total_duration_ms: remaining,
            stop_after_current_song: true,
            fade_out: fade_out && self.state.is_fade_out_available,
            finish_current_song: false,
            is_fade_out_available: self.state.is_fade_out_available,
            stop_at_end_of_playlist,
            gain: 1.0,
        };
    }

    pub fn tick(&mut self, current_position_ms: u64, duration_ms: u64) -> SleepTimerTickAction {
        if !self.state.is_active {
            return SleepTimerTickAction::None;
        }
        if self.state.stop_after_current_song {
            let remaining = if duration_ms > 0 {
                Some(duration_ms.saturating_sub(current_position_ms))
            } else {
                None
            };
            self.state.remaining_ms = remaining;
            self.update_fade(remaining);
            return SleepTimerTickAction::None;
        }

        let Some(deadline) = self.deadline else {
            return SleepTimerTickAction::None;
        };
        let remaining_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        self.state.remaining_ms = Some(remaining_ms);
        if !self.state.finish_current_song {
            self.update_fade(Some(remaining_ms));
        }
        if remaining_ms == 0 {
            if self.state.finish_current_song {
                let fade = self.state.fade_out;
                self.stop_after_current_song(fade, current_position_ms, duration_ms, false);
                return SleepTimerTickAction::None;
            }
            self.cancel();
            return SleepTimerTickAction::PausePlayback;
        }
        SleepTimerTickAction::None
    }

    pub fn on_end_of_media_item(&mut self) -> SleepTimerTickAction {
        if !self.state.stop_after_current_song {
            return SleepTimerTickAction::None;
        }
        self.cancel();
        SleepTimerTickAction::PausePlayback
    }

    pub fn cancel(&mut self) {
        self.deadline = None;
        self.fade_duration_ms = None;
        self.state = SleepTimerState {
            is_fade_out_available: self.state.is_fade_out_available,
            ..Default::default()
        };
    }

    fn update_fade(&mut self, remaining_ms: Option<u64>) {
        if self.fade_duration_ms.is_none() {
            if let Some(r) = remaining_ms {
                self.fade_duration_ms = Some(r.clamp(1, FADE_DURATION_MS));
            }
        }
        let fade_dur = self.fade_duration_ms.unwrap_or(FADE_DURATION_MS).max(1);
        self.state.gain = match (self.state.fade_out, remaining_ms) {
            (true, Some(r)) if r <= fade_dur => (r as f32 / fade_dur as f32).clamp(0.0, 1.0),
            _ => 1.0,
        };
    }
}
