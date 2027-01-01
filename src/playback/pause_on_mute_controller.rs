#[derive(Debug, Default)]
pub struct PauseOnMuteController {
    was_muted: Option<bool>,
    is_paused_by_mute: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MuteVolumeAction {
    None,
    Pause,
    Resume,
}

impl PauseOnMuteController {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_paused_by_mute(&self) -> bool {
        self.is_paused_by_mute
    }

    pub fn reset(&mut self, muted: Option<bool>) {
        self.was_muted = muted;
        self.cancel_resume();
    }

    pub fn cancel_resume(&mut self) {
        self.is_paused_by_mute = false;
    }

    pub fn on_volume_changed(
        &mut self,
        muted: bool,
        enabled: bool,
        playing: bool,
    ) -> MuteVolumeAction {
        let previously_muted = self.was_muted;
        self.was_muted = Some(muted);
        if !enabled || playing {
            self.cancel_resume();
        }
        if !enabled || previously_muted.is_none() || previously_muted == Some(muted) {
            return MuteVolumeAction::None;
        }
        if muted && playing {
            self.is_paused_by_mute = true;
            MuteVolumeAction::Pause
        } else if !muted && self.is_paused_by_mute {
            self.cancel_resume();
            MuteVolumeAction::Resume
        } else {
            MuteVolumeAction::None
        }
    }
}
