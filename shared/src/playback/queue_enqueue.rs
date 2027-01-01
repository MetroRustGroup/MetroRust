use crate::model::models::SongItem;
use crate::playback::music_queue::MusicQueue;
use std::collections::HashSet;

pub fn deduplicate_keep_last(songs: Vec<SongItem>) -> Vec<SongItem> {
    let mut seen = HashSet::new();
    let mut rev_out = Vec::with_capacity(songs.len());
    for song in songs.into_iter().rev() {
        if seen.insert(song.id.clone()) {
            rev_out.push(song);
        }
    }
    rev_out.reverse();
    rev_out
}

pub fn enqueue_or_start_queue<FStart, FEnqueue>(
    songs: Vec<SongItem>,
    current_song: Option<&SongItem>,
    prevent_duplicates: bool,
    start_queue: FStart,
    enqueue: FEnqueue,
) where
    FStart: FnOnce(Vec<SongItem>, bool),
    FEnqueue: FnOnce(Vec<SongItem>),
{
    if songs.is_empty() {
        return;
    }
    if current_song.is_none() {
        let initial = if prevent_duplicates {
            deduplicate_keep_last(songs)
        } else {
            songs
        };
        start_queue(initial, false);
    } else {
        enqueue(songs);
    }
}

pub fn enqueue_songs(
    queue: &mut MusicQueue,
    songs: Vec<SongItem>,
    play_next: bool,
    before_upcoming: bool,
    prevent_duplicates: bool,
) {
    let playable: Vec<SongItem> = songs.into_iter().filter(|s| !s.is_unavailable).collect();
    if playable.is_empty() {
        return;
    }

    if play_next {
        let marked: Vec<SongItem> = playable
            .into_iter()
            .map(|s| s.as_manually_added_queue_item())
            .collect();
        queue.play_next(marked);
        return;
    }

    let deduped = if prevent_duplicates {
        deduplicate_keep_last(playable)
    } else {
        playable
    };

    let (recommended, selected): (Vec<SongItem>, Vec<SongItem>) =
        deduped.into_iter().partition(|s| s.is_recommended);

    if prevent_duplicates {
        let remove_ids: HashSet<String> = selected
            .iter()
            .chain(recommended.iter())
            .map(|s| s.id.clone())
            .collect();
        if !remove_ids.is_empty() {
            queue.remove_songs(&remove_ids, true);
        }
    }

    if !selected.is_empty() {
        let insert_at = queue.state().add_to_queue_index(before_upcoming);
        let marked: Vec<SongItem> = selected
            .into_iter()
            .map(|s| s.as_manually_added_queue_item())
            .collect();
        queue.add_to_queue(marked, insert_at, false);
    }

    if !recommended.is_empty() {
        let tail = queue.len();
        queue.add_to_queue(recommended, tail, false);
    }
}
