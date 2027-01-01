use crate::model::models::{ArtistPageResult, SongItem, YTItem};

pub fn without_uncredited_artist_videos(items: Vec<YTItem>, artist_id: &str) -> Vec<YTItem> {
    items
        .into_iter()
        .filter(|item| {
            let YTItem::Song(song) = item else {
                return true;
            };
            if !song.is_video_song() {
                return true;
            }
            match &song.artist_id {
                Some(aid) => aid == artist_id,
                None => true,
            }
        })
        .collect()
}

pub fn pick_artist_top_songs(page: &ArtistPageResult) -> Vec<SongItem> {
    for (_, items) in &page.sections {
        let songs: Vec<SongItem> = items
            .iter()
            .filter_map(|item| match item {
                YTItem::Song(s) if !s.is_video_song() && !s.is_podcast() => Some(s.clone()),
                _ => None,
            })
            .collect();
        if !songs.is_empty() {
            return songs;
        }
    }
    Vec::new()
}
