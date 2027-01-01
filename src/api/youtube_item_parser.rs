use crate::api::youtube_explicit_badge::{has_explicit_badge, resolve_parsed_music_video_type};
use crate::api::youtube_metadata_parsing::parse_duration_seconds;
use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::{
    AlbumItem, ArtistItem, ArtistTiny, BrowseItem, EpisodeItem, PlaylistItem, PodcastItem,
    SongItem, Track, YTItem,
};
use serde_json::{Map, Value};
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct ExtractedMetadata {
    pub artists: Vec<ArtistTiny>,
    pub album: Option<(Option<String>, String)>,
    pub duration: Option<u64>,
    pub year: Option<i32>,
}

pub struct YouTubeItemParser;

impl YouTubeItemParser {
    pub fn extract_metadata(runs: Option<&Vec<Value>>) -> ExtractedMetadata {
        let mut meta = ExtractedMetadata::default();
        let Some(runs) = runs else {
            return meta;
        };
        for run in runs {
            let Some(obj) = run.as_object() else {
                continue;
            };
            let text = obj
                .get("text")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if text.is_empty() || YouTubeResponseParser::is_metadata_separator(text) {
                continue;
            }
            let browse = YouTubeResponseParser::map_pointer(obj, "/navigationEndpoint/browseEndpoint")
                .and_then(Value::as_object);
            let browse_id = browse.and_then(|b| b.get("browseId")).and_then(Value::as_str);
            let page_type = browse
                .and_then(|b| {
                    YouTubeResponseParser::map_pointer(
                        b,
                        "/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
                    )
                })
                .and_then(Value::as_str);

            if page_type == Some("MUSIC_PAGE_TYPE_ARTIST")
                || browse_id.is_some_and(|id| id.starts_with("UC"))
            {
                meta.artists.push(ArtistTiny {
                    id: browse_id.map(ToString::to_string),
                    name: text.to_string(),
                    thumbnail: None,
                });
            } else if page_type == Some("MUSIC_PAGE_TYPE_ALBUM")
                || browse_id.is_some_and(|id| id.starts_with("MPRE"))
            {
                meta.album = Some((browse_id.map(ToString::to_string), text.to_string()));
            } else if let Some(dur) = parse_duration_seconds(Some(text)) {
                meta.duration = Some(dur);
            } else if text.len() == 4 && text.chars().all(|c| c.is_ascii_digit()) {
                meta.year = text.parse::<i32>().ok();
            } else if meta.artists.is_empty()
                && !text.contains("plays")
                && !text.contains("views")
                && !text.contains("songs")
            {
                meta.artists.push(ArtistTiny {
                    id: browse_id.map(ToString::to_string),
                    name: text.to_string(),
                    thumbnail: None,
                });
            }
        }
        meta
    }

    pub fn parse_item(wrapper: &Map<String, Value>) -> Option<YTItem> {
        if let Some(r) = wrapper
            .get("musicResponsiveListItemRenderer")
            .and_then(Value::as_object)
        {
            return Self::parse_responsive_list_item(r);
        }
        if let Some(r) = wrapper
            .get("musicTwoRowItemRenderer")
            .and_then(Value::as_object)
        {
            return Self::parse_two_row_item(r);
        }
        if let Some(r) = wrapper
            .get("musicMultiRowListItemRenderer")
            .and_then(Value::as_object)
        {
            return Self::parse_multi_row_item(r);
        }
        if let Some(r) = wrapper
            .get("musicNavigationButtonRenderer")
            .and_then(Value::as_object)
        {
            let title = YouTubeResponseParser::run_text(
                r.get("buttonText").and_then(Value::as_object),
            )?;
            let ep = YouTubeResponseParser::map_pointer(r, "/clickCommand/browseEndpoint")
                .and_then(Value::as_object)?;
            let id = ep.get("browseId").and_then(Value::as_str)?.to_string();
            let params = ep
                .get("params")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            return Some(YTItem::Browse(BrowseItem {
                id,
                title,
                thumbnail: None,
                params,
                subtitle: None,
            }));
        }
        if wrapper.contains_key("flexColumns") {
            return Self::parse_responsive_list_item(wrapper);
        }
        if wrapper.contains_key("title") && wrapper.contains_key("navigationEndpoint") {
            return Self::parse_two_row_item(wrapper);
        }
        None
    }

    fn parse_responsive_list_item(renderer: &Map<String, Value>) -> Option<YTItem> {
        let flex_cols = renderer.get("flexColumns").and_then(Value::as_array)?;
        let title_runs = flex_cols
            .first()
            .and_then(|c| c.pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs"))
            .and_then(Value::as_array);
        let title = title_runs
            .and_then(|r| r.first())
            .and_then(|r| r.get("text"))
            .and_then(Value::as_str)?
            .to_string();

        let video_id = YouTubeResponseParser::map_pointer(renderer, "/playlistItemData/videoId")
            .and_then(Value::as_str)
            .or_else(|| {
                YouTubeResponseParser::map_pointer(
                    renderer,
                    "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
                )
                .and_then(Value::as_str)
            })
            .or_else(|| {
                title_runs
                    .and_then(|r| r.first())
                    .and_then(|r| r.pointer("/navigationEndpoint/watchEndpoint/videoId"))
                    .and_then(Value::as_str)
            });

        let thumbnail = Self::extract_thumbnail(renderer);

        if let Some(vid) = video_id {
            let mut all_runs = Vec::new();
            for col in flex_cols.iter().skip(1) {
                if let Some(runs) = col
                    .pointer("/musicResponsiveListItemFlexColumnRenderer/text/runs")
                    .and_then(Value::as_array)
                {
                    all_runs.extend(runs.iter().cloned());
                }
            }
            let meta = Self::extract_metadata(Some(&all_runs));
            let artist_str = meta
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let mut song = SongItem::from_track(&Track {
                video_id: vid.to_string(),
                title: title.clone(),
                artist: artist_str,
                duration: meta.duration.filter(|&d| d > 0).map(Duration::from_secs),
                thumbnail_url: thumbnail,
            });
            song.artist_id = meta.artists.first().and_then(|a| a.id.clone());
            if let Some((aid, aname)) = meta.album {
                song.album = Some(aname);
                song.album_id = aid;
            }
            song.year = meta.year;
            song.is_explicit = has_explicit_badge(renderer);
            song.music_video_type =
                resolve_parsed_music_video_type(renderer, None, &title, meta.duration);
            song.playlist_set_video_id =
                YouTubeResponseParser::map_pointer(renderer, "/playlistItemData/playlistSetVideoId")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            return Some(YTItem::Song(song));
        }

        let browse_id =
            YouTubeResponseParser::map_pointer(renderer, "/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)?;
        Self::item_from_browse_id(browse_id, title, thumbnail, renderer)
    }

    fn parse_two_row_item(renderer: &Map<String, Value>) -> Option<YTItem> {
        let title = YouTubeResponseParser::run_text(renderer.get("title").and_then(Value::as_object))?;
        let thumbnail = Self::extract_thumbnail(renderer);
        let subtitle_runs =
            YouTubeResponseParser::map_pointer(renderer, "/subtitle/runs").and_then(Value::as_array);
        let meta = Self::extract_metadata(subtitle_runs);

        if let Some(vid) =
            YouTubeResponseParser::map_pointer(renderer, "/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
        {
            let artist_str = meta
                .artists
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let mut song = SongItem::from_track(&Track {
                video_id: vid.to_string(),
                title: title.clone(),
                artist: artist_str,
                duration: meta.duration.filter(|&d| d > 0).map(Duration::from_secs),
                thumbnail_url: thumbnail,
            });
            song.artist_id = meta.artists.first().and_then(|a| a.id.clone());
            song.is_explicit = has_explicit_badge(renderer);
            song.music_video_type =
                resolve_parsed_music_video_type(renderer, None, &title, meta.duration);
            return Some(YTItem::Song(song));
        }

        let browse_id =
            YouTubeResponseParser::map_pointer(renderer, "/navigationEndpoint/browseEndpoint/browseId")
                .and_then(Value::as_str)?;
        Self::item_from_browse_id(browse_id, title, thumbnail, renderer)
    }

    fn parse_multi_row_item(renderer: &Map<String, Value>) -> Option<YTItem> {
        let title = YouTubeResponseParser::run_text(renderer.get("title").and_then(Value::as_object))?;
        let thumbnail = Self::extract_thumbnail(renderer);
        let ep_id = YouTubeResponseParser::map_pointer(renderer, "/onTap/watchEndpoint/videoId")
            .and_then(Value::as_str)
            .or_else(|| {
                YouTubeResponseParser::map_pointer(
                    renderer,
                    "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
                )
                .and_then(Value::as_str)
            })?;
        let subtitle =
            YouTubeResponseParser::run_text(renderer.get("subtitle").and_then(Value::as_object));
        Some(YTItem::Episode(EpisodeItem {
            id: ep_id.to_string(),
            title,
            thumbnail,
            author: None,
            publish_date_text: None,
            view_count_text: None,
            duration: None,
            description: YouTubeResponseParser::run_text(
                renderer.get("description").and_then(Value::as_object),
            ),
            podcast_id: None,
            saved: false,
            playlist_set_video_id: None,
            subtitle,
            duration_text: None,
            playback_progress_percent: None,
            playback_position_ms: None,
            marked_played: false,
            is_unavailable: false,
        }))
    }

    fn item_from_browse_id(
        browse_id: &str,
        title: String,
        thumbnail: Option<String>,
        renderer: &Map<String, Value>,
    ) -> Option<YTItem> {
        let subtitle_runs =
            YouTubeResponseParser::map_pointer(renderer, "/subtitle/runs").and_then(Value::as_array);
        let meta = Self::extract_metadata(subtitle_runs);

        if browse_id.starts_with("MPRE") || browse_id.starts_with("OLAK") {
            Some(YTItem::Album(AlbumItem {
                id: browse_id.to_string(),
                title,
                thumbnail,
                artists: meta.artists,
                year: meta.year.map(|y| y.to_string()),
                playlist_id: None,
                is_explicit: has_explicit_badge(renderer),
                item_type: None,
                is_new: false,
                song_count: None,
                duration: None,
                playtime: None,
                is_downloaded: false,
            }))
        } else if browse_id.starts_with("UC") {
            Some(YTItem::Artist(ArtistItem {
                id: browse_id.to_string(),
                title,
                thumbnail,
                subscribers: None,
                banner: None,
                description: None,
                monthly_listeners: None,
                view_count: None,
                radio_endpoint_params: None,
                is_subscribed: false,
                song_count: None,
                playtime: None,
                is_blocked: false,
                channel_id: Some(browse_id.to_string()),
            }))
        } else if browse_id.starts_with("MPSP") {
            Some(YTItem::Podcast(PodcastItem {
                id: browse_id.to_string(),
                title,
                thumbnail,
                author: meta.artists.first().map(|a| a.name.clone()),
                episode_count: None,
                channel_id: meta.artists.first().and_then(|a| a.id.clone()),
            }))
        } else if browse_id.starts_with("VL") || browse_id.starts_with("PL") || browse_id.starts_with("RD") {
            Some(YTItem::Playlist(PlaylistItem {
                id: browse_id.to_string(),
                title,
                thumbnail,
                author: meta.artists.first().map(|a| a.name.clone()),
                song_count: None,
                play_endpoint_params: None,
                radio_endpoint_params: None,
                is_editable: false,
                description: None,
                is_local: false,
                artwork_thumbnails: Vec::new(),
                author_id: meta.artists.first().and_then(|a| a.id.clone()),
                subtitle: YouTubeResponseParser::run_text(
                    renderer.get("subtitle").and_then(Value::as_object),
                ),
            }))
        } else {
            Some(YTItem::Browse(BrowseItem {
                id: browse_id.to_string(),
                title,
                thumbnail,
                params: YouTubeResponseParser::map_pointer(
                    renderer,
                    "/navigationEndpoint/browseEndpoint/params",
                )
                .and_then(Value::as_str)
                .map(ToString::to_string),
                subtitle: YouTubeResponseParser::run_text(
                    renderer.get("subtitle").and_then(Value::as_object),
                ),
            }))
        }
    }

    fn extract_thumbnail(renderer: &Map<String, Value>) -> Option<String> {
        let thumbs = YouTubeResponseParser::map_pointer(
            renderer,
            "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        )
        .or_else(|| {
            YouTubeResponseParser::map_pointer(
                renderer,
                "/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails",
            )
        })
        .or_else(|| {
            YouTubeResponseParser::map_pointer(
                renderer,
                "/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
            )
        })
        .and_then(Value::as_array)?;
        thumbs
            .last()
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }
}
