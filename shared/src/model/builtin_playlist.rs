use crate::model::models::PlaylistItem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinPlaylist {
    Liked,
    Downloaded,
    Top,
    Cached,
    Uploaded,
    NewEpisodes,
    SavedEpisodes,
    History,
    Weekly,
    Monthly,
}

impl BuiltinPlaylist {
    pub const ALL: &'static [Self] = &[
        Self::Liked,
        Self::Downloaded,
        Self::Top,
        Self::Cached,
        Self::Uploaded,
        Self::NewEpisodes,
        Self::SavedEpisodes,
        Self::History,
        Self::Weekly,
        Self::Monthly,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Liked => "auto:liked",
            Self::Downloaded => "auto:downloaded",
            Self::Top => "auto:top100",
            Self::Cached => "auto:cached",
            Self::Uploaded => "auto:uploaded",
            Self::NewEpisodes => "auto:podcasts",
            Self::SavedEpisodes => "auto:SE",
            Self::History => "auto:history",
            Self::Weekly => "weekly_most_played",
            Self::Monthly => "monthly_most_played",
        }
    }

    pub const fn collection_type(self) -> Option<&'static str> {
        match self {
            Self::Liked => Some("liked"),
            Self::Downloaded => Some("downloaded"),
            Self::Top => Some("top100"),
            Self::Cached => Some("cached"),
            Self::Uploaded => Some("uploaded"),
            Self::NewEpisodes => Some("podcasts"),
            Self::SavedEpisodes => Some("SE"),
            Self::History => Some("history"),
            Self::Weekly | Self::Monthly => None,
        }
    }

    pub const fn icon(self) -> &'static str {
        match self {
            Self::Liked => "auto_playlist_icon_liked",
            Self::Downloaded => "auto_playlist_icon_downloaded",
            Self::Top | Self::Weekly | Self::Monthly => "auto_playlist_icon_top100",
            Self::Cached => "auto_playlist_icon_cached",
            Self::Uploaded => "auto_playlist_icon_uploaded",
            Self::NewEpisodes => "auto_playlist_icon_podcasts",
            Self::SavedEpisodes => "auto_playlist_icon_episodes",
            Self::History => "auto_playlist_icon_history",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        for &item in Self::ALL {
            if item.id() == id || item.collection_type() == Some(id) {
                return Some(item);
            }
        }
        let stripped = id.strip_prefix("VL").unwrap_or(id);
        if id == "LM" || id == "VLLM" || id.starts_with("LM:") {
            Some(Self::Liked)
        } else if stripped == "RDPN" {
            Some(Self::NewEpisodes)
        } else if stripped == "SE" {
            Some(Self::SavedEpisodes)
        } else {
            None
        }
    }

    pub fn playlist(self, localized_title: &str) -> PlaylistItem {
        PlaylistItem {
            id: self.id().to_string(),
            title: localized_title.to_string(),
            thumbnail: Some(self.icon().to_string()),
            author: None,
            song_count: None,
            play_endpoint_params: None,
            radio_endpoint_params: None,
            is_editable: false,
            description: None,
            is_local: self.collection_type().is_none(),
            artwork_thumbnails: Vec::new(),
            author_id: None,
            subtitle: None,
        }
    }
}

pub fn speed_dial_item_id(id: &str) -> String {
    BuiltinPlaylist::from_id(id)
        .map(|b| b.id().to_string())
        .unwrap_or_else(|| id.to_string())
}
