use crate::model::models::{SongItem, YTItem};
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaylistSongSort {
    DateAdded,
    Title,
    Artist,
    Album,
    Duration,
    Year,
    #[default]
    Original,
    ListeningTime,
    MostPlayed,
    LastUsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

impl PlaylistSongSort {
    pub fn allows_reordering(self) -> bool {
        self == Self::Original
    }
}

pub fn sorted_for_playlist(
    songs: &[SongItem],
    sort: PlaylistSongSort,
    direction: SortDirection,
    date_added_order: SortDirection,
    playback_values: &HashMap<String, u64>,
) -> Vec<SongItem> {
    let mut out = songs.to_vec();
    match sort {
        PlaylistSongSort::Original => return out,
        PlaylistSongSort::DateAdded => {
            if date_added_order == SortDirection::Ascending
                && out.iter().all(|s| s.playlist_added_order.is_some())
            {
                out.sort_by_key(|s| s.playlist_added_order);
                if direction == SortDirection::Descending {
                    out.reverse();
                }
                return out;
            }
            if direction != date_added_order {
                out.reverse();
            }
            return out;
        }
        PlaylistSongSort::Title => sort_by_nullable(&mut out, direction, |s| Some(s.title.to_lowercase())),
        PlaylistSongSort::Artist => sort_by_nullable(&mut out, direction, |s| Some(s.artist.to_lowercase())),
        PlaylistSongSort::Album => sort_by_nullable(&mut out, direction, |s| s.album.as_ref().map(|a| a.to_lowercase())),
        PlaylistSongSort::Duration => sort_by_nullable(&mut out, direction, |s| s.duration_seconds),
        PlaylistSongSort::Year => sort_by_nullable(&mut out, direction, |s| s.year),
        PlaylistSongSort::LastUsed
        | PlaylistSongSort::MostPlayed
        | PlaylistSongSort::ListeningTime => {
            sort_by_nullable(&mut out, direction, |s| playback_values.get(&s.id).copied())
        }
    }
    out
}

fn sort_by_nullable<T: Ord>(
    songs: &mut [SongItem],
    direction: SortDirection,
    key: impl Fn(&SongItem) -> Option<T>,
) {
    let mut indexed: Vec<(usize, SongItem, Option<T>)> = songs
        .iter()
        .cloned()
        .enumerate()
        .map(|(i, s)| {
            let k = key(&s);
            (i, s, k)
        })
        .collect();
    indexed.sort_by(|a, b| {
        let ord = match (&a.2, &b.2) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(ka), Some(kb)) => match direction {
                SortDirection::Ascending => ka.cmp(kb),
                SortDirection::Descending => kb.cmp(ka),
            },
        };
        ord.then_with(|| a.0.cmp(&b.0))
    });
    for (slot, (_, song, _)) in songs.iter_mut().zip(indexed) {
        *slot = song;
    }
}

pub fn filter_for_playlist_search(songs: &[SongItem], query: &str) -> Vec<SongItem> {
    let term = query.trim().to_lowercase();
    if term.is_empty() {
        return songs.to_vec();
    }
    songs
        .iter()
        .filter(|s| {
            s.title.to_lowercase().contains(&term)
                || s.artist.to_lowercase().contains(&term)
                || s.album
                    .as_deref()
                    .is_some_and(|a| a.to_lowercase().contains(&term))
        })
        .cloned()
        .collect()
}

pub fn playlist_lazy_item_keys(songs: &[SongItem]) -> Vec<String> {
    let mut occurrences: HashMap<String, usize> = HashMap::new();
    songs
        .iter()
        .map(|song| {
            let identity = song
                .playlist_set_video_id
                .as_ref()
                .map(|sv| format!("remote:{sv}"))
                .unwrap_or_else(|| song.id.clone());
            let count = occurrences.entry(identity.clone()).or_insert(0);
            let key = format!("playlist_song:{identity}@{}", *count);
            *count += 1;
            key
        })
        .collect()
}

pub fn yt_item_searchable_text(item: &YTItem) -> String {
    match item {
        YTItem::Song(s) => format!(
            "{} {} {}",
            s.title,
            s.artist,
            s.album.as_deref().unwrap_or("")
        ),
        YTItem::Album(a) => {
            let artists: String = a
                .artists
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            format!("{} {}", a.title, artists)
        }
        YTItem::Artist(a) => a.title.clone(),
        YTItem::Playlist(p) => format!("{} {}", p.title, p.author.as_deref().unwrap_or("")),
        YTItem::Podcast(p) => format!("{} {}", p.title, p.author.as_deref().unwrap_or("")),
        YTItem::Episode(e) => format!(
            "{} {}",
            e.title,
            e.author.as_ref().map(|a| a.name.as_str()).unwrap_or("")
        ),
        YTItem::Browse(b) => format!("{} {}", b.title, b.subtitle.as_deref().unwrap_or("")),
    }
}
