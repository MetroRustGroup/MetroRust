use crate::model::models::SongItem;
use crate::model::video_type::is_video_type;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongEntityRecord {
    pub id: String,
    pub title: String,
    pub duration_seconds: i64,
    pub thumbnail_url: Option<String>,
    pub album_id: Option<String>,
    pub album_name: Option<String>,
    pub explicit: bool,
    pub library_add_token: Option<String>,
    pub library_remove_token: Option<String>,
    pub is_uploaded: bool,
    pub is_local: bool,
    pub is_video: bool,
    pub is_episode: bool,
}

pub fn song_item_to_entity_record(song: &SongItem) -> SongEntityRecord {
    SongEntityRecord {
        id: song.id.clone(),
        title: song.title.clone(),
        duration_seconds: song.duration_seconds.map(|d| d as i64).unwrap_or(-1),
        thumbnail_url: song.thumbnail_url.clone(),
        album_id: song.album_id.clone(),
        album_name: song.album.clone(),
        explicit: song.is_explicit,
        library_add_token: song.library_add_token.clone(),
        library_remove_token: song.library_remove_token.clone(),
        is_uploaded: song.is_uploaded,
        is_local: song.is_local,
        is_video: is_video_type(song.music_video_type.as_deref()),
        is_episode: song.is_podcast(),
    }
}
