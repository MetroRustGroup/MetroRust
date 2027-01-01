use crate::model::models::SongItem;
use crate::playback::queue_source::{
    QUEUE_SOURCE_ADDED_MANUALLY, is_recommendation_generated_queue_source,
};

pub fn mixing_queue_origin(
    playlist_id: &str,
    is_original_order: bool,
    search_active: bool,
    shuffled: bool,
) -> Option<String> {
    (!shuffled && !search_active && is_original_order).then(|| playlist_id.to_string())
}

pub fn mixing_queue_origin_matching_order(
    playlist_id: Option<&str>,
    queue: &[SongItem],
    playlist: &[SongItem],
) -> Option<String> {
    let pid = playlist_id?;
    if queue.len() == playlist.len() && queue.iter().zip(playlist).all(|(a, b)| a.id == b.id) {
        Some(pid.to_string())
    } else {
        None
    }
}

pub fn is_mixing_transition<F>(
    origin: Option<&str>,
    shuffled: bool,
    outgoing: Option<&SongItem>,
    _incoming: &SongItem,
    outgoing_source: Option<&str>,
    incoming_source: Option<&str>,
    is_mixed: F,
) -> bool
where
    F: FnOnce(&str) -> bool,
{
    let Some(pid) = origin else {
        return false;
    };
    if shuffled || outgoing.is_none() || !is_mixed(pid) {
        return false;
    }
    is_from_queue_origin(outgoing_source) && is_from_queue_origin(incoming_source)
}

fn is_from_queue_origin(queue_source_title: Option<&str>) -> bool {
    queue_source_title != Some(QUEUE_SOURCE_ADDED_MANUALLY)
        && !is_recommendation_generated_queue_source(queue_source_title)
}
