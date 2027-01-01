use crate::model::playlist_song_sorting::SortDirection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistorySortMode {
    DateListened,
    Title,
    Artist,
    PlayTime,
}

impl HistorySortMode {
    pub fn default_direction(self) -> SortDirection {
        if matches!(self, Self::Title | Self::Artist) {
            SortDirection::Ascending
        } else {
            SortDirection::Descending
        }
    }
}

pub fn filter_and_sort_history<T: Clone>(
    entries: &[T],
    query: &str,
    sort_mode: HistorySortMode,
    direction: SortDirection,
    extract_title: impl Fn(&T) -> &str,
    extract_artists: impl Fn(&T) -> &str,
    extract_album: impl Fn(&T) -> Option<&str>,
    extract_played_at: impl Fn(&T) -> u64,
    extract_play_time_ms: impl Fn(&T) -> Option<u64>,
) -> Vec<T> {
    let term = query.trim().to_lowercase();
    let mut filtered: Vec<T> = if term.is_empty() {
        entries.to_vec()
    } else {
        entries
            .iter()
            .filter(|e| {
                extract_title(e).to_lowercase().contains(&term)
                    || extract_artists(e).to_lowercase().contains(&term)
                    || extract_album(e).is_some_and(|a| a.to_lowercase().contains(&term))
            })
            .cloned()
            .collect()
    };

    match sort_mode {
        HistorySortMode::DateListened => {
            filtered.sort_by(|a, b| extract_played_at(b).cmp(&extract_played_at(a)));
        }
        HistorySortMode::Title => {
            filtered.sort_by(|a, b| {
                extract_title(a)
                    .to_lowercase()
                    .cmp(&extract_title(b).to_lowercase())
            });
        }
        HistorySortMode::Artist => {
            filtered.sort_by(|a, b| {
                extract_artists(a)
                    .to_lowercase()
                    .cmp(&extract_artists(b).to_lowercase())
            });
        }
        HistorySortMode::PlayTime => {
            filtered.sort_by(|a, b| {
                extract_play_time_ms(b)
                    .unwrap_or(0)
                    .cmp(&extract_play_time_ms(a).unwrap_or(0))
            });
        }
    }

    if direction != sort_mode.default_direction() {
        filtered.reverse();
    }
    filtered
}
