use crate::model::models::SongItem;
use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

const SHELF_PLAYLIST_TIMEOUT_MS: u64 = 3_000;

/// Queues the whole playlist behind an artist shelf, falling back to the loaded rows when it cannot load quickly.
pub async fn full_artist_shelf_queue<F, Fut>(
    song: &SongItem,
    section_title: &str,
    sections: &HashMap<String, Vec<SongItem>>,
    section_browse_ids: &HashMap<String, (Option<String>, Option<String>)>,
    load_playlist: F,
) -> Vec<SongItem>
where
    F: FnOnce(String) -> Fut,
    Fut: Future<Output = Result<Vec<SongItem>, String>>,
{
    let Some(loaded) = sections
        .get(section_title)
        .filter(|songs| songs.iter().any(|s| s.id == song.id))
        .cloned()
    else {
        return vec![song.clone()];
    };
    let Some(playlist_id) = section_browse_ids
        .get(section_title)
        .and_then(|(id, _)| id.as_deref())
        .filter(|id| id.starts_with("VL"))
        .map(ToString::to_string)
    else {
        return loaded;
    };

    let full = tokio::time::timeout(
        Duration::from_millis(SHELF_PLAYLIST_TIMEOUT_MS),
        load_playlist(playlist_id),
    )
    .await
    .ok()
    .and_then(Result::ok);

    match full {
        Some(songs) if songs.len() > loaded.len() && songs.iter().any(|s| s.id == song.id) => {
            songs
        }
        _ => loaded,
    }
}
