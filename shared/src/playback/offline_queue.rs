use crate::model::models::SongItem;

/// Returns the index of the nearest queued song that plays offline (`current_index` may be `None` when no song is selected).
pub fn next_offline_queue_index<F>(
    songs: &[SongItem],
    current_index: Option<usize>,
    repeat_all: bool,
    backward: bool,
    mut is_playable: F,
) -> Option<usize>
where
    F: FnMut(&SongItem) -> bool,
{
    if songs.is_empty() {
        return None;
    }
    let cur = current_index.unwrap_or(0);
    if backward {
        for idx in (0..cur).rev() {
            if is_playable(&songs[idx]) {
                return Some(idx);
            }
        }
        if repeat_all {
            for idx in (cur + 1..songs.len()).rev() {
                if is_playable(&songs[idx]) {
                    return Some(idx);
                }
            }
        }
    } else {
        let start = if current_index.is_some() { cur + 1 } else { 0 };
        for idx in start..songs.len() {
            if is_playable(&songs[idx]) {
                return Some(idx);
            }
        }
        if repeat_all {
            for idx in 0..cur.min(songs.len()) {
                if is_playable(&songs[idx]) {
                    return Some(idx);
                }
            }
        }
    }
    None
}
