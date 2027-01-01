use crate::model::models::SongItem;
use crate::model::playlist_song_sorting::{
    PlaylistSongSort, SortDirection, filter_for_playlist_search, playlist_lazy_item_keys,
    sorted_for_playlist,
};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct PlaylistPresentationOptions {
    pub sort: PlaylistSongSort,
    pub direction: SortDirection,
    pub reorder: bool,
    pub query: String,
    pub playback_values: HashMap<String, u64>,
}

impl Default for PlaylistPresentationOptions {
    fn default() -> Self {
        Self {
            sort: PlaylistSongSort::Original,
            direction: SortDirection::Ascending,
            reorder: false,
            query: String::new(),
            playback_values: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PlaylistPresentation {
    pub songs: Vec<SongItem>,
    pub keys: Vec<String>,
    pub index_by_key: HashMap<String, usize>,
}

pub fn prepare_playlist_presentation(
    songs: &[SongItem],
    options: &PlaylistPresentationOptions,
) -> PlaylistPresentation {
    let ordered = if options.reorder {
        songs.to_vec()
    } else {
        sorted_for_playlist(
            songs,
            options.sort,
            options.direction,
            SortDirection::Ascending,
            &options.playback_values,
        )
    };
    let displayed = filter_for_playlist_search(&ordered, &options.query);
    let keys = playlist_lazy_item_keys(&displayed);
    let index_by_key = keys
        .iter()
        .enumerate()
        .map(|(i, k)| (k.clone(), i))
        .collect();
    PlaylistPresentation {
        songs: displayed,
        keys,
        index_by_key,
    }
}
