#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepTimerDefaults {
    pub duration_minutes: u32,
    pub finish_current_song: bool,
    pub fade_out: bool,
}

impl Default for SleepTimerDefaults {
    fn default() -> Self {
        Self {
            duration_minutes: 15,
            finish_current_song: false,
            fade_out: false,
        }
    }
}
