use crate::model::models::SongItem;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongCustomMetadataEdit {
    pub song_id: String,
    pub custom_title: Option<String>,
    pub custom_artist: Option<String>,
}

pub fn apply_custom_metadata(song: &SongItem, edit: &SongCustomMetadataEdit) -> SongItem {
    let mut copy = song.clone();
    if let Some(title) = edit.custom_title.as_deref().filter(|s| !s.trim().is_empty()) {
        copy.title = title.to_string();
    }
    if let Some(artist) = edit.custom_artist.as_deref().filter(|s| !s.trim().is_empty()) {
        copy.artist = artist.to_string();
    }
    copy
}
