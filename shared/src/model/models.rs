use crate::model::repeat_mode::RepeatMode;
use crate::model::stats::{LibraryStats, StatisticsPeriod};
use crate::model::video_type::{is_live_type, is_official_video_type, is_uploaded_type, is_video_type};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Track {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration: Option<Duration>,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuePlaylist {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistTiny {
    pub id: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumTiny {
    pub id: Option<String>,
    pub name: String,
}

/// Queue-aware track model matching Metrolist `SongItem` metadata semantics.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongItem {
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    #[serde(default)]
    pub is_unavailable: bool,
    #[serde(default)]
    pub is_recommended: bool,
    #[serde(default)]
    pub is_manually_added: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_playlist: Option<QueuePlaylist>,
    #[serde(default)]
    pub is_explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_params: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_add_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_remove_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music_video_type: Option<String>,
    #[serde(default)]
    pub is_uploaded: bool,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_set_video_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_added_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub podcast_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_source_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_count_text: Option<String>,
}

impl SongItem {
    pub fn from_track(track: &Track) -> Self {
        Self {
            id: track.video_id.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            artist_id: None,
            album: None,
            album_id: None,
            duration_seconds: track.duration.map(|d| d.as_secs()),
            thumbnail_url: track.thumbnail_url.clone(),
            is_unavailable: false,
            is_recommended: false,
            is_manually_added: false,
            queue_playlist: None,
            is_explicit: false,
            endpoint_params: None,
            library_add_token: None,
            library_remove_token: None,
            music_video_type: None,
            is_uploaded: false,
            is_local: false,
            playlist_set_video_id: None,
            playlist_added_order: None,
            podcast_id: None,
            year: None,
            queue_source_title: None,
            play_count_text: None,
        }
    }

    pub fn to_track(&self) -> Track {
        Track {
            video_id: self.id.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            duration: self
                .duration_seconds
                .filter(|&s| s > 0)
                .map(Duration::from_secs),
            thumbnail_url: self.thumbnail_url.clone(),
        }
    }

    pub fn as_manually_added_queue_item(&self) -> Self {
        let mut copy = self.clone();
        copy.is_manually_added = true;
        copy.is_recommended = false;
        copy
    }

    pub fn as_recommended(&self) -> Self {
        let mut copy = self.clone();
        copy.is_recommended = true;
        copy.is_manually_added = false;
        copy
    }

    pub fn from_playlist(&self, id: Option<&str>, title: Option<&str>) -> Self {
        let mut copy = self.clone();
        copy.queue_playlist = match (id, title) {
            (Some(i), Some(t)) if !i.is_empty() => Some(QueuePlaylist {
                id: i.to_string(),
                title: t.to_string(),
            }),
            _ => None,
        };
        copy
    }

    pub fn structural_eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.title == other.title
            && self.artist == other.artist
            && self.duration_seconds == other.duration_seconds
            && self.is_recommended == other.is_recommended
            && self.is_manually_added == other.is_manually_added
    }

    pub fn is_video_song(&self) -> bool {
        !self.is_uploaded && is_video_type(self.music_video_type.as_deref())
    }

    pub fn is_live(&self) -> bool {
        is_live_type(self.music_video_type.as_deref())
            && self.duration_seconds.is_none_or(|d| d == 0)
    }

    pub fn is_official_music_video(&self) -> bool {
        is_official_video_type(self.music_video_type.as_deref())
    }

    pub fn is_podcast(&self) -> bool {
        self.podcast_id.as_deref().is_some_and(|p| !p.is_empty())
            || self.music_video_type.as_deref() == Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE")
    }

    pub fn can_switch_to_music_video(&self) -> bool {
        !self.is_video_song()
            && !self.is_uploaded
            && !is_uploaded_type(self.music_video_type.as_deref())
            && !self.is_local
            && !self.id.starts_with("local_")
            && !self.is_podcast()
    }
}

impl From<Track> for SongItem {
    fn from(t: Track) -> Self {
        Self::from_track(&t)
    }
}

impl From<&Track> for SongItem {
    fn from(t: &Track) -> Self {
        Self::from_track(t)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub artists: Vec<ArtistTiny>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub is_explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_type: Option<String>,
    #[serde(default)]
    pub is_new: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime: Option<u64>,
    #[serde(default)]
    pub is_downloaded: bool,
}

pub fn album_total_duration(album: &AlbumItem, songs: &[SongItem]) -> Option<u64> {
    if let Some(d) = album.duration.filter(|&d| d > 0) {
        return Some(d);
    }
    if let Some(count) = album.song_count {
        if !songs.is_empty()
            && songs.len() == count as usize
            && songs.iter().all(|s| s.duration_seconds.is_some_and(|d| d > 0))
        {
            return Some(songs.iter().filter_map(|s| s.duration_seconds).sum());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscribers: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_listeners: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_count: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio_endpoint_params: Option<String>,
    #[serde(default)]
    pub is_subscribed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime: Option<u64>,
    #[serde(default)]
    pub is_blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_count: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_endpoint_params: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub radio_endpoint_params: Option<String>,
    #[serde(default)]
    pub is_editable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub is_local: bool,
    #[serde(default)]
    pub artwork_thumbnails: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodcastItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_count: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodeItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<ArtistTiny>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_date_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_count_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub podcast_id: Option<String>,
    #[serde(default)]
    pub saved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_set_video_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_progress_percent: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playback_position_ms: Option<u64>,
    #[serde(default)]
    pub marked_played: bool,
    #[serde(default)]
    pub is_unavailable: bool,
}

impl EpisodeItem {
    pub fn is_played(&self) -> bool {
        self.marked_played || self.playback_progress_percent.is_some_and(|p| p >= 100)
    }

    pub fn to_song_item(&self, podcast_title: Option<&str>) -> SongItem {
        let mut song = SongItem::from_track(&Track {
            video_id: self.id.clone(),
            title: self.title.clone(),
            artist: self
                .author
                .as_ref()
                .map(|a| a.name.clone())
                .unwrap_or_default(),
            duration: self.duration.filter(|&d| d > 0).map(Duration::from_secs),
            thumbnail_url: self.thumbnail.clone(),
        });
        song.artist_id = self.author.as_ref().and_then(|a| a.id.clone());
        song.album = self.podcast_id.as_ref().map(|_| {
            podcast_title
                .map(ToString::to_string)
                .unwrap_or_else(|| self.author.as_ref().map(|a| a.name.clone()).unwrap_or_default())
        });
        song.album_id = self.podcast_id.clone();
        song.music_video_type = Some("MUSIC_VIDEO_TYPE_PODCAST_EPISODE".to_string());
        song.playlist_set_video_id = self.playlist_set_video_id.clone();
        song.podcast_id = self.podcast_id.clone();
        song.is_unavailable = self.is_unavailable;
        song
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowseItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum YTItem {
    Song(SongItem),
    Album(AlbumItem),
    Artist(ArtistItem),
    Playlist(PlaylistItem),
    Podcast(PodcastItem),
    Episode(EpisodeItem),
    Browse(BrowseItem),
}

impl YTItem {
    pub fn id(&self) -> &str {
        match self {
            Self::Song(s) => &s.id,
            Self::Album(a) => &a.id,
            Self::Artist(a) => &a.id,
            Self::Playlist(p) => &p.id,
            Self::Podcast(p) => &p.id,
            Self::Episode(e) => &e.id,
            Self::Browse(b) => &b.id,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Song(s) => &s.title,
            Self::Album(a) => &a.title,
            Self::Artist(a) => &a.title,
            Self::Playlist(p) => &p.title,
            Self::Podcast(p) => &p.title,
            Self::Episode(e) => &e.title,
            Self::Browse(b) => &b.title,
        }
    }

    pub fn thumbnail(&self) -> Option<&str> {
        match self {
            Self::Song(s) => s.thumbnail_url.as_deref(),
            Self::Album(a) => a.thumbnail.as_deref(),
            Self::Artist(a) => a.thumbnail.as_deref(),
            Self::Playlist(p) => p.thumbnail.as_deref(),
            Self::Podcast(p) => p.thumbnail.as_deref(),
            Self::Episode(e) => e.thumbnail.as_deref(),
            Self::Browse(b) => b.thumbnail.as_deref(),
        }
    }

    pub fn is_podcast(&self) -> bool {
        match self {
            Self::Podcast(_) | Self::Episode(_) => true,
            Self::Browse(b) => is_podcast_browse_id(Some(&b.id)),
            Self::Playlist(p) => is_podcast_browse_id(Some(&p.id)),
            Self::Song(s) => s.is_podcast(),
            _ => false,
        }
    }
}

pub fn is_podcast_browse_id(id: Option<&str>) -> bool {
    let Some(raw) = id else {
        return false;
    };
    raw.starts_with("FEmusic_podcast")
        || raw.starts_with("FEmusic_episode")
        || raw.starts_with("MPSP")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeSection {
    pub title: String,
    pub items: Vec<YTItem>,
    pub subtitle: Option<String>,
    pub browse_id: Option<String>,
    pub params: Option<String>,
    pub is_list_style: bool,
    pub is_category_component: bool,
    pub is_multi_row: bool,
    pub continuation: Option<String>,
    pub has_title: bool,
    pub is_personal: bool,
    pub thumbnail: Option<String>,
    pub header_browse_id: Option<String>,
    pub num_items_per_column: Option<u32>,
    pub is_responsive_list: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumPage {
    pub album: AlbumItem,
    pub songs: Vec<SongItem>,
    pub other_versions: Vec<AlbumItem>,
    pub artist_albums: Vec<AlbumItem>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PodcastPage {
    pub podcast: PodcastItem,
    pub episodes: Vec<EpisodeItem>,
    pub description: Option<String>,
    pub saved: bool,
    pub continuations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistPageResult {
    pub sections: Vec<(String, Vec<YTItem>)>,
    pub section_browse_ids: HashMap<String, (Option<String>, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chip {
    pub title: String,
    pub params: Option<String>,
    pub browse_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomePageData {
    pub chips: Vec<Chip>,
    pub sections: Vec<HomeSection>,
    pub continuation: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowsePageData {
    pub title: Option<String>,
    pub sections: Vec<HomeSection>,
    pub continuation: Option<String>,
    pub visitor_data: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSummary {
    pub title: String,
    pub items: Vec<YTItem>,
    pub is_top_result: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SearchFilter {
    Song,
    Video,
    Album,
    Artist,
    FeaturedPlaylist,
    CommunityPlaylist,
    Podcast,
    Episode,
    Profile,
}

impl SearchFilter {
    pub const fn params_value(self) -> &'static str {
        match self {
            Self::Song => "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D",
            Self::Video => "EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D",
            Self::Album => "EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D",
            Self::Artist => "EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D",
            Self::FeaturedPlaylist => "EgeKAQQoADgBagwQDhAKEAMQBRAJEAQ%3D",
            Self::CommunityPlaylist => "EgeKAQQoAEABagoQAxAEEAoQCRAF",
            Self::Podcast => "EgWKAQJQAWoKEAkQChAFEAMQBA%3D%3D",
            Self::Episode => "EgWKAQJIAWoKEAkQChAFEAMQBA%3D%3D",
            Self::Profile => "EgWKAQJYAWoSEAUQCRADEAQQEBAVEAoQDhAR",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchContinuation {
    pub token: String,
    pub authenticated: bool,
    pub visitor_data: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResultPage {
    pub items: Vec<YTItem>,
    pub continuation: Option<SearchContinuation>,
    pub online_search_failed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchSuggestions {
    pub queries: Vec<String>,
    pub recommended_items: Vec<YTItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    pub text: String,
    pub time_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsData {
    pub lines: Vec<LyricLine>,
    pub is_synced: bool,
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStatus {
    Stopped,
    Loading,
    Playing,
    Paused,
}

#[derive(Debug, Clone)]
pub enum Command {
    LoadHome { force_refresh: bool },
    LoadHomeChip {
        chip_title: Option<String>,
        params: Option<String>,
    },
    OpenHomeItem {
        kind: String,
        id: String,
        params: Option<String>,
        title: String,
        subtitle: String,
        thumbnail_url: Option<String>,
    },
    FetchHomeSectionBrowse {
        request_id: u64,
        browse_id: String,
        params: Option<String>,
        title: String,
    },
    PlayTracks(Vec<Track>),
    ShuffleTracks(Vec<Track>),
    Search(String),
    SearchSuggestions(String),
    SetAutoplay(bool),
    ToggleShuffle,
    SetShuffle(bool),
    CycleRepeatMode,
    SetRepeatMode(RepeatMode),
    SetLrclibFallback(bool),
    ToggleLike(Track),
    ToggleLikeCurrent,
    ClearHistory,
    SignInYouTube(String),
    LaunchYouTubeWebLogin,
    SignOutYouTube,
    SyncYouTubeLibrary,
    SetStatsPeriod(StatisticsPeriod),
    PlayQuery(String),
    EnqueueQuery(String),
    PlayTrack(Track),
    PlayNext(Track),
    EnqueueTrack(Track),
    MoveQueueItem { from: usize, to: usize },
    RemoveFromQueue(usize),
    UndoQueueRemoval,
    ClearQueue,
    Pause,
    Resume,
    TogglePause,
    Next,
    Previous,
    Seek(Duration),
    SetVolume(f32),
    RequestStatus,
    Quit,
}

#[derive(Debug, Clone, Default)]
pub struct AuthStatusInfo {
    pub signed_in: bool,
    pub syncing: bool,
    pub account_name: String,
    pub account_email: String,
    pub account_handle: String,
    pub status_text: String,
}

#[derive(Debug, Clone)]
pub enum Event {
    HomeLoaded(Vec<Track>),
    HomePageLoaded {
        chips: Vec<Chip>,
        sections: Vec<HomeSection>,
        selected_chip: Option<String>,
    },
    HomeSectionBrowseLoaded {
        request_id: u64,
        title: String,
        sections: Vec<HomeSection>,
    },
    LibraryUpdated {
        liked: Vec<Track>,
        history: Vec<Track>,
        speed_dial: Vec<Track>,
    },
    StatsUpdated(LibraryStats),
    AuthStateChanged(AuthStatusInfo),
    SearchResults {
        query: String,
        tracks: Vec<Track>,
    },
    SearchSuggestions {
        query: String,
        suggestions: Vec<String>,
    },
    AutoplayChanged(bool),
    ShuffleChanged(bool),
    RepeatModeChanged(RepeatMode),
    QueueUndoAvailable(bool),
    TrackChanged(Option<Track>),
    PlaybackStateChanged(PlaybackStatus),
    Progress {
        position: Duration,
        duration: Option<Duration>,
    },
    VolumeChanged(f32),
    QueueChanged(Vec<Track>),
    LyricsLoading {
        video_id: String,
    },
    LyricsLoaded {
        video_id: String,
        lyrics: Option<LyricsData>,
        error: Option<String>,
    },
    LrclibFallbackChanged(bool),
    Error(String),
}
