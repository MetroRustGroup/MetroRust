use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserPlaylist {
    pub id: String,
    pub name: String,
    pub thumbnail_url: Option<String>,
    pub song_count: Option<u32>,
    pub author: Option<String>,
    pub is_auto_playlist: bool,
}
