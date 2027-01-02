use crate::model::models::Track;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatisticsPeriod {
    #[default]
    Week,
    Month,
    ThreeMonths,
    SixMonths,
    Year,
    All,
}

impl StatisticsPeriod {
    pub fn from_index(idx: i32) -> Self {
        match idx {
            0 => Self::Week,
            1 => Self::Month,
            2 => Self::ThreeMonths,
            3 => Self::SixMonths,
            4 => Self::Year,
            _ => Self::All,
        }
    }

    pub fn to_index(self) -> i32 {
        match self {
            Self::Week => 0,
            Self::Month => 1,
            Self::ThreeMonths => 2,
            Self::SixMonths => 3,
            Self::Year => 4,
            Self::All => 5,
        }
    }

    pub fn window_secs(self) -> Option<u64> {
        const DAY: u64 = 86_400;
        match self {
            Self::Week => Some(7 * DAY),
            Self::Month => Some(30 * DAY),
            Self::ThreeMonths => Some(90 * DAY),
            Self::SixMonths => Some(180 * DAY),
            Self::Year => Some(365 * DAY),
            Self::All => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TrackStat {
    pub track: Track,
    pub play_count: u32,
}

#[derive(Debug, Clone)]
pub struct ArtistStat {
    pub name: String,
    pub play_count: u32,
    pub total_ms: u64,
}

#[derive(Debug, Clone)]
pub struct LibraryStats {
    pub period: StatisticsPeriod,
    pub total_plays: u32,
    pub total_time_ms: u64,
    pub artist_count: usize,
    pub unique_tracks: usize,
    pub top_tracks: Vec<TrackStat>,
    pub top_artists: Vec<ArtistStat>,
}
