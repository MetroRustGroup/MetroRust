use crate::model::models::SongItem;

pub fn playlist_total_duration(
    songs: &[SongItem],
    has_more_songs: bool,
    loaded_song_count: usize,
) -> Option<u64> {
    if has_more_songs || songs.is_empty() || songs.len() != loaded_song_count {
        return None;
    }
    if songs
        .iter()
        .all(|s| s.duration_seconds.is_some_and(|d| d > 0))
    {
        Some(songs.iter().filter_map(|s| s.duration_seconds).sum())
    } else {
        None
    }
}
