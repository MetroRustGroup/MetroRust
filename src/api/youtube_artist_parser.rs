use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::{ArtistItem, ArtistPageResult, YTItem};
use serde_json::{Map, Value};

pub struct YouTubeArtistParser;

impl YouTubeArtistParser {
    pub fn parse_artist_radio_endpoint(response: &Map<String, Value>) -> Option<Map<String, Value>> {
        let h = Self::artist_header(response)?;
        let button = YouTubeResponseParser::map_pointer(h, "/startRadioButton/buttonRenderer")
            .and_then(Value::as_object)?;
        if button.get("isDisabled").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let nav = button.get("navigationEndpoint").and_then(Value::as_object)?;
        nav.get("watchEndpoint")
            .or_else(|| nav.get("watchPlaylistEndpoint"))
            .and_then(Value::as_object)
            .cloned()
    }

    fn artist_header(response: &Map<String, Value>) -> Option<&Map<String, Value>> {
        let header = response.get("header").and_then(Value::as_object);
        if let Some(h) = header {
            for key in [
                "musicImmersiveHeaderRenderer",
                "musicVisualHeaderRenderer",
                "musicHeaderRenderer",
                "musicDetailHeaderRenderer",
                "musicResponsiveHeaderRenderer",
            ] {
                if let Some(obj) = h.get(key).and_then(Value::as_object) {
                    return Some(obj);
                }
            }
        }
        response
            .get("contents")
            .and_then(|c| c.pointer("/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents"))
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find_map(|s| s.get("musicResponsiveHeaderRenderer").and_then(Value::as_object))
            })
    }

    pub fn parse_artist(response: &Map<String, Value>, channel_id: &str) -> ArtistPageResult {
        let mut parsed = YouTubeResponseParser::parse_browse_response(response, None);
        let h = Self::artist_header(response);

        let banner = h.and_then(|hdr| {
            ["thumbnail", "foregroundThumbnail", "backgroundImage"]
                .iter()
                .find_map(|field| {
                    hdr.get(*field)
                        .and_then(|f| f.pointer("/musicThumbnailRenderer/thumbnail/thumbnails"))
                        .and_then(Value::as_array)
                        .and_then(|t| t.last())
                        .and_then(|t| t.get("url"))
                        .and_then(Value::as_str)
                        .map(|u| YouTubeResponseParser::with_thumbnail_size(u, "s0"))
                })
        });

        let sub_btn = h
            .and_then(|hdr| {
                YouTubeResponseParser::map_pointer(hdr, "/subscriptionButton/subscribeButtonRenderer")
            })
            .and_then(Value::as_object);
        let subscribers = sub_btn.and_then(|b| {
            YouTubeResponseParser::run_text(b.get("subscriberCountText").and_then(Value::as_object))
                .or_else(|| {
                    YouTubeResponseParser::run_text(
                        b.get("longSubscriberCountText").and_then(Value::as_object),
                    )
                })
        });
        let is_subscribed = sub_btn
            .and_then(|b| b.get("subscribed"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let description = h.and_then(|hdr| {
            YouTubeResponseParser::description_runs_to_text_with_urls(
                YouTubeResponseParser::map_pointer(hdr, "/description/runs")
                    .and_then(Value::as_array),
            )
        });
        let monthly_listeners = h.and_then(|hdr| {
            YouTubeResponseParser::run_text(hdr.get("monthlyListenerCount").and_then(Value::as_object))
        });

        let title = h
            .and_then(|hdr| YouTubeResponseParser::run_text(hdr.get("title").and_then(Value::as_object)))
            .or_else(|| YouTubeResponseParser::page_title(response))
            .unwrap_or_default();

        let artist_info = ArtistItem {
            id: channel_id.to_string(),
            channel_id: Some(channel_id.to_string()),
            title,
            thumbnail: banner.clone(),
            subscribers,
            banner,
            description,
            monthly_listeners,
            view_count: None,
            radio_endpoint_params: None,
            is_subscribed,
            song_count: None,
            playtime: None,
            is_blocked: false,
        };

        let mut sections = Vec::with_capacity(parsed.sections.len() + 1);
        sections.push(("header".to_string(), vec![YTItem::Artist(artist_info)]));
        sections.append(&mut parsed.sections);

        ArtistPageResult {
            sections,
            section_browse_ids: parsed.section_browse_ids,
        }
    }
}
