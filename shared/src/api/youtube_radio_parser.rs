use crate::api::continuation_pager::find_continuation_token;
use crate::api::youtube_explicit_badge::{has_explicit_badge, resolve_parsed_music_video_type};
use crate::api::youtube_item_parser::YouTubeItemParser;
use crate::api::youtube_metadata_parsing::parse_duration_seconds;
use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::{SongItem, Track};
use crate::model::radio_queue_page::{RadioQueueChip, RadioQueuePage};
use serde_json::{Map, Value};
use std::time::Duration;

pub struct YouTubeRadioParser;

impl YouTubeRadioParser {
    pub fn parse_radio_queue_response(response: &Map<String, Value>) -> RadioQueuePage {
        let val = Value::Object(response.clone());
        let queue_renderer = val
            .pointer("/contents/singleColumnMusicWatchNextResultsRenderer/tabbedRenderer/watchNextTabbedResultsRenderer/tabs/0/tabRenderer/content/musicQueueRenderer")
            .and_then(Value::as_object);

        let queue_panel = queue_renderer
            .and_then(|q| YouTubeResponseParser::map_pointer(q, "/content/playlistPanelRenderer"))
            .or_else(|| val.pointer("/continuationContents/playlistPanelContinuation"))
            .and_then(Value::as_object);

        let queue_contents = queue_panel
            .and_then(|p| p.get("contents"))
            .and_then(Value::as_array);

        let songs: Vec<SongItem> = queue_contents
            .map(|arr| {
                arr.iter()
                    .filter_map(|el| el.as_object().and_then(Self::parse_playlist_panel_item))
                    .collect()
            })
            .unwrap_or_default();

        let continuations = queue_panel.and_then(|p| p.get("continuations"));
        let continuation = continuations
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().find_map(|c| {
                    c.pointer("/nextRadioContinuationData/continuation")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                })
            })
            .or_else(|| continuations.and_then(find_continuation_token))
            .or_else(|| queue_contents.and_then(|arr| find_continuation_token(&Value::Array(arr.clone()))));

        let chips: Vec<RadioQueueChip> = queue_renderer
            .and_then(|q| {
                YouTubeResponseParser::map_pointer(q, "/subHeaderChipCloud/chipCloudRenderer/chips")
            })
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Self::parse_radio_queue_chip)
                    .collect()
            })
            .unwrap_or_default();

        RadioQueuePage {
            songs,
            chips,
            continuation,
        }
    }

    pub fn parse_radio_response(response: &Map<String, Value>) -> Vec<SongItem> {
        Self::parse_radio_queue_response(response).songs
    }

    fn parse_radio_queue_chip(el: &Value) -> Option<RadioQueueChip> {
        let renderer = el.get("chipCloudChipRenderer").and_then(Value::as_object)?;
        let title = YouTubeResponseParser::map_pointer(renderer, "/text/runs/0/text")
            .and_then(Value::as_str)?
            .to_string();
        let watch_ep = YouTubeResponseParser::map_pointer(
            renderer,
            "/navigationEndpoint/queueUpdateCommand/fetchContentsCommand/watchEndpoint",
        )
        .and_then(Value::as_object)?;
        let playlist_id = watch_ep
            .get("playlistId")
            .and_then(Value::as_str)?
            .to_string();
        let params = watch_ep
            .get("params")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let id = renderer
            .get("uniqueId")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{playlist_id}:{}", params.as_deref().unwrap_or("")));

        Some(RadioQueueChip {
            id,
            title,
            playlist_id,
            params,
            is_selected: renderer
                .get("isSelected")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }

    pub fn parse_playlist_panel_item(item: &Map<String, Value>) -> Option<SongItem> {
        let renderer = item
            .get("playlistPanelVideoRenderer")
            .or_else(|| {
                YouTubeResponseParser::map_pointer(
                    item,
                    "/playlistPanelVideoWrapperRenderer/primaryRenderer/playlistPanelVideoRenderer",
                )
            })
            .and_then(Value::as_object)?;

        let video_id = renderer.get("videoId").and_then(Value::as_str)?.to_string();
        let title = YouTubeResponseParser::map_pointer(renderer, "/title/runs/0/text")
            .and_then(Value::as_str)?
            .to_string();
        let thumbnail = YouTubeResponseParser::map_pointer(renderer, "/thumbnail/thumbnails")
            .and_then(Value::as_array)
            .and_then(|t| t.last())
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(ToString::to_string);

        let long_runs =
            YouTubeResponseParser::map_pointer(renderer, "/longBylineText/runs").and_then(Value::as_array);
        let mut meta = YouTubeItemParser::extract_metadata(long_runs);
        if meta.artists.is_empty() {
            let short_runs = YouTubeResponseParser::map_pointer(renderer, "/shortBylineText/runs")
                .and_then(Value::as_array);
            let short_meta = YouTubeItemParser::extract_metadata(short_runs);
            meta.artists = short_meta.artists;
            if meta.album.is_none() {
                meta.album = short_meta.album;
            }
        }

        let duration_text = YouTubeResponseParser::map_pointer(renderer, "/lengthText/runs/0/text")
            .and_then(Value::as_str);
        let duration_sec = parse_duration_seconds(duration_text);
        let artist_str = meta
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");

        let mut song = SongItem::from_track(&Track {
            video_id,
            title: title.clone(),
            artist: artist_str,
            duration: duration_sec.filter(|&d| d > 0).map(Duration::from_secs),
            thumbnail_url: thumbnail,
        });
        song.artist_id = meta.artists.first().and_then(|a| a.id.clone());
        if let Some((aid, aname)) = meta.album {
            song.album = Some(aname);
            song.album_id = aid;
        }
        song.is_explicit = has_explicit_badge(renderer);
        song.music_video_type =
            resolve_parsed_music_video_type(renderer, Some(item), &title, duration_sec);
        Some(song)
    }
}
