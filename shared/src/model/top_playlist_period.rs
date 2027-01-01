#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopPlaylistPeriod {
    AllTime,
    Past24Hours,
    PastWeek,
    PastMonth,
    PastYear,
}

impl TopPlaylistPeriod {
    pub const fn window_millis(self) -> Option<u64> {
        match self {
            Self::AllTime => None,
            Self::Past24Hours => Some(24 * 3_600 * 1_000),
            Self::PastWeek => Some(7 * 24 * 3_600 * 1_000),
            Self::PastMonth => Some(30 * 24 * 3_600 * 1_000),
            Self::PastYear => Some(365 * 24 * 3_600 * 1_000),
        }
    }

    pub fn from_timestamp(self, now_millis: u64) -> u64 {
        self.window_millis()
            .map(|w| now_millis.saturating_sub(w))
            .unwrap_or(0)
    }
}
