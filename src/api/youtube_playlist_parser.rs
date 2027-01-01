use crate::api::youtube_json_flags::has_playlist_edit_controls;
use crate::api::youtube_response_parser::{ParsedBrowse, YouTubeResponseParser};
use crate::model::models::{PlaylistItem, YTItem};
use crate::model::playlist_sharing::PlaylistSharing;
use crate::model::playlist_editing::is_editable_playlist_id;
use serde_json::{Map, Value};

pub struct YouTubePlaylistParser;

impl YouTubePlaylistParser {
    pub fn custom_cover_playlist_id(url: &str) -> Option<String> {
        let base = url.split(['?', '#']).next().unwrap_or(url);
        let rest = base.strip_prefix("https://i.ytimg.com/pl_c/")?;
        let id = rest.strip_suffix("/studio_square_thumbnail.jpg")?;
        id.starts_with("PL").then(|| id.to_string())
    }

    pub fn microformat_thumbnail(response: &Map<String, Value>) -> Option<String> {
        response
            .get("microformat")
            .and_then(|m| m.pointer("/microformatDataRenderer/thumbnail/thumbnails"))
            .and_then(Value::as_array)
            .and_then(|t| t.last())
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn sharing(page: &Map<String, Value>) -> PlaylistSharing {
        let val = Value::Object(page.clone());
        let privacy = YouTubeResponseParser::find_first_object(&val, "musicPlaylistEditHeaderRenderer")
            .and_then(|h| h.get("privacy"))
            .and_then(Value::as_str);
        PlaylistSharing {
            is_owner: privacy.is_some(),
            is_private: privacy == Some("PRIVATE"),
            collaborators: None,
        }
    }

    pub fn has_playlist_header(response: &Map<String, Value>) -> bool {
        let header = response.get("header").and_then(Value::as_object);
        header.is_some_and(|h| {
            h.contains_key("musicEditablePlaylistDetailHeaderRenderer")
                || h.contains_key("musicDetailHeaderRenderer")
                || h.contains_key("musicResponsiveHeaderRenderer")
        }) || !YouTubeResponseParser::find_all_objects(
            &Value::Object(response.clone()),
            "musicResponsiveHeaderRenderer",
        )
        .is_empty()
    }

    pub fn parse_playlist_sections(
        response: &Map<String, Value>,
        parsed: ParsedBrowse,
        playlist_id: &str,
    ) -> Vec<(String, Vec<YTItem>)> {
        let val = Value::Object(response.clone());
        let headers = YouTubeResponseParser::find_all_objects(&val, "musicResponsiveHeaderRenderer")
            .into_iter()
            .chain(YouTubeResponseParser::find_all_objects(
                &val,
                "musicDetailHeaderRenderer",
            ))
            .collect::<Vec<_>>();

        let microformat = val
            .pointer("/microformat/microformatDataRenderer")
            .and_then(Value::as_object);
        let title = headers
            .iter()
            .find_map(|h| YouTubeResponseParser::text_content(h.get("title")))
            .or_else(|| {
                microformat
                    .and_then(|m| m.get("title"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            });

        let thumbnail = headers
            .iter()
            .find_map(|h| {
                YouTubeResponseParser::map_pointer(
                    h,
                    "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
                )
                .or_else(|| YouTubeResponseParser::map_pointer(h, "/thumbnail/thumbnails"))
                .and_then(Value::as_array)
                .and_then(|t| t.last())
                .and_then(|t| t.get("url"))
                .and_then(Value::as_str)
                .map(ToString::to_string)
            })
            .or_else(|| Self::microformat_thumbnail(response));

        let description = headers
            .iter()
            .find_map(|h| YouTubeResponseParser::text_content(h.get("description")))
            .or_else(|| {
                microformat.and_then(|m| YouTubeResponseParser::text_content(m.get("description")))
            });

        if title.is_none()
            && parsed.sections.iter().all(|(_, v)| v.is_empty())
            && parsed.continuation_branches.is_empty()
        {
            return Vec::new();
        }

        let is_editable =
            is_editable_playlist_id(playlist_id) && has_playlist_edit_controls(&val);
        let playlist_info = PlaylistItem {
            id: playlist_id.to_string(),
            title: title.unwrap_or_else(|| "Playlist".to_string()),
            thumbnail,
            author: None,
            song_count: None,
            play_endpoint_params: None,
            radio_endpoint_params: None,
            is_editable,
            description,
            is_local: false,
            artwork_thumbnails: Vec::new(),
            author_id: None,
            subtitle: None,
        };

        let mut sections = parsed.sections;
        sections.push(("header".to_string(), vec![YTItem::Playlist(playlist_info)]));
        sections
    }
}
