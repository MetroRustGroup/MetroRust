use crate::api::continuation_pager::ContinuationBranch;
use crate::model::models::{AlbumItem, PlaylistItem, SongItem, YTItem};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct PlaylistPage {
    pub sections: HashMap<String, Vec<YTItem>>,
    pub pending: Vec<ContinuationBranch>,
    pub seen: HashSet<String>,
    pub album: Option<AlbumItem>,
    pub is_offline: bool,
    pub has_playlist_header: bool,
}

impl PlaylistPage {
    pub fn has_more(&self) -> bool {
        !self.pending.is_empty()
    }

    pub fn songs(&self) -> Vec<SongItem> {
        let mut out = Vec::new();
        for (key, items) in &self.sections {
            if key == "header" {
                continue;
            }
            for item in items {
                if let YTItem::Song(song) = item {
                    out.push(song.clone());
                } else if let YTItem::Episode(ep) = item {
                    out.push(ep.to_song_item(None));
                }
            }
        }
        out
    }

    pub fn is_endless_mix(&self) -> bool {
        self.sections
            .get("header")
            .and_then(|items| items.first())
            .is_some_and(|item| matches!(item, YTItem::Playlist(p) if is_mix_playlist_id(&p.id)))
    }

    pub fn with_album_metadata(mut self) -> Self {
        let Some(album) = &self.album else {
            return self;
        };
        let year = album.year.as_deref().and_then(|y| y.parse::<i32>().ok());
        for (key, items) in &mut self.sections {
            if key == "header" {
                continue;
            }
            for item in items {
                if let YTItem::Song(song) = item {
                    song.album = Some(album.title.clone());
                    song.album_id = Some(album.id.clone());
                    if song.artist.is_empty() {
                        song.artist = album
                            .artists
                            .iter()
                            .map(|a| a.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                    }
                    if song.thumbnail_url.as_deref().is_none_or(str::is_empty) {
                        song.thumbnail_url = album.thumbnail.clone();
                    }
                    song.year = year;
                }
            }
        }
        self
    }
}

pub fn is_mix_playlist_id(id: &str) -> bool {
    let stripped = id.strip_prefix("VL").unwrap_or(id);
    stripped.starts_with("RD")
}

pub fn should_load_playlist_page(last_visible_song_index: usize, loaded_song_count: usize) -> bool {
    if loaded_song_count == 0 {
        return false;
    }
    let threshold = loaded_song_count
        .saturating_sub((loaded_song_count / 4).min(25).max(1));
    last_visible_song_index >= threshold
}

pub fn playlist_header_item(page: &PlaylistPage) -> Option<&PlaylistItem> {
    page.sections
        .get("header")
        .and_then(|items| items.first())
        .and_then(|item| match item {
            YTItem::Playlist(p) => Some(p),
            _ => None,
        })
}
