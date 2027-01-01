use crate::model::models::SongItem;
use crate::playback::spread_shuffle::spread_shuffled_indices;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioQueueChip {
    pub id: String,
    pub title: String,
    pub playlist_id: String,
    pub params: Option<String>,
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioQueuePage {
    pub songs: Vec<SongItem>,
    pub chips: Vec<RadioQueueChip>,
    pub continuation: Option<String>,
}

pub fn select_radio_queue_chip(
    chips: &[RadioQueueChip],
    selected_chip_id: &str,
) -> Vec<RadioQueueChip> {
    chips
        .iter()
        .map(|chip| {
            let mut copy = chip.clone();
            copy.is_selected = chip.id == selected_chip_id;
            copy
        })
        .collect()
}

pub fn vary_radio_recommendations(songs: Vec<SongItem>, classic: bool) -> Vec<SongItem> {
    if classic {
        songs
    } else {
        let indices = spread_shuffled_indices(&songs, None, None);
        indices.into_iter().map(|i| songs[i].clone()).collect()
    }
}

pub fn build_radio_queue_recommendations<F>(
    songs: Vec<SongItem>,
    queued_song_ids: &HashSet<String>,
    generated_queue_source_title: &str,
    mut is_blocked: F,
    songs_only: bool,
) -> Vec<SongItem>
where
    F: FnMut(&SongItem) -> bool,
{
    let mut seen = HashSet::new();
    songs
        .into_iter()
        .filter(|s| !s.id.is_empty())
        .filter(|s| !(songs_only && (s.is_video_song() || s.is_podcast())))
        .filter(|s| !is_blocked(s))
        .filter(|s| !queued_song_ids.contains(&s.id))
        .filter(|s| seen.insert(s.id.clone()))
        .map(|mut s| {
            if s.queue_source_title.is_none() {
                s.queue_source_title = Some(generated_queue_source_title.to_string());
            }
            s
        })
        .collect()
}
