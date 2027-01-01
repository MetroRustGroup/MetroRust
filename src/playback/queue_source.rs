use crate::model::models::{QueuePlaylist, SongItem};

pub const QUEUE_SOURCE_ADDED_MANUALLY: &str = "metrolist:queue-source:added-manually";
pub const QUEUE_SOURCE_AUTO_MIX: &str = "metrolist:queue-source:auto-mix";
pub const QUEUE_SOURCE_RECOMMENDED: &str = "metrolist:queue-source:recommended";

pub fn is_recommended_queue_source(source: Option<&str>) -> bool {
    matches!(source, Some(QUEUE_SOURCE_RECOMMENDED) | Some("Recommended"))
}

pub fn is_auto_mix_queue_source(source: Option<&str>) -> bool {
    source == Some(QUEUE_SOURCE_AUTO_MIX)
}

pub fn is_recommendation_generated_queue_source(source: Option<&str>) -> bool {
    is_recommended_queue_source(source) || is_auto_mix_queue_source(source)
}

pub fn queue_playlist(id: Option<&str>, title: Option<&str>) -> Option<QueuePlaylist> {
    let playlist_id = id
        .map(|s| s.strip_prefix("VL").unwrap_or(s))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let name = title.map(str::trim).unwrap_or("").to_string();
    Some(QueuePlaylist {
        id: playlist_id.to_string(),
        title: name,
    })
}

pub fn songs_from_playlist(
    songs: Vec<SongItem>,
    id: Option<&str>,
    title: Option<&str>,
) -> Vec<SongItem> {
    let Some(pl) = queue_playlist(id, title) else {
        return songs;
    };
    songs
        .into_iter()
        .map(|mut s| {
            s.queue_playlist = Some(pl.clone());
            s
        })
        .collect()
}
