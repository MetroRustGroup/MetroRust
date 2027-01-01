use crate::model::playlist_song_sorting::SortDirection;
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistPickerSort {
    CreateDate,
    Name,
    SongCount,
    LastUpdated,
    Library,
    Manual,
}

pub fn sort_by_known_value<T, V: Ord>(
    items: &mut [T],
    direction: SortDirection,
    value: impl Fn(&T) -> Option<V>,
) {
    items.sort_by(|a, b| match (value(a), value(b)) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(va), Some(vb)) => match direction {
            SortDirection::Ascending => va.cmp(&vb),
            SortDirection::Descending => vb.cmp(&va),
        },
    });
}
