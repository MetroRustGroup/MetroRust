use crate::api::youtube_metadata_parsing::parse_duration_seconds;
use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::{ArtistTiny, EpisodeItem};
use serde_json::{Map, Value};

pub struct YouTubePodcastEpisodeParser;

impl YouTubePodcastEpisodeParser {
    pub fn parse_episode(renderer: &Map<String, Value>) -> Option<EpisodeItem> {
        let title = YouTubeResponseParser::run_text(renderer.get("title").and_then(Value::as_object))?;
        let val = Value::Object(renderer.clone());
        let id = YouTubeResponseParser::map_pointer(renderer, "/onTap/watchEndpoint/videoId")
            .and_then(Value::as_str)
            .or_else(|| {
                YouTubeResponseParser::find_first_object(&val, "watchEndpoint")
                    .and_then(|w| w.get("videoId"))
                    .and_then(Value::as_str)
            })?
            .to_string();
        let thumbnail = YouTubeResponseParser::map_pointer(
            renderer,
            "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        )
        .and_then(Value::as_array)
            .and_then(|t| t.last())
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let subtitle =
            YouTubeResponseParser::run_text(renderer.get("subtitle").and_then(Value::as_object));
        let duration = subtitle
            .as_deref()
            .and_then(|s| s.split(['•', '·']).find_map(|p| parse_duration_seconds(Some(p.trim()))));

        Some(EpisodeItem {
            id,
            title,
            thumbnail,
            author: None,
            publish_date_text: None,
            view_count_text: None,
            duration,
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
        })
    }
}

pub fn episode_from_artist(
    id: String,
    title: String,
    author: Option<ArtistTiny>,
    podcast_id: Option<String>,
) -> EpisodeItem {
    EpisodeItem {
        id,
        title,
        thumbnail: None,
        author,
        publish_date_text: None,
        view_count_text: None,
        duration: None,
        description: None,
        podcast_id,
        saved: false,
        playlist_set_video_id: None,
        subtitle: None,
        duration_text: None,
        playback_progress_percent: None,
        playback_position_ms: None,
        marked_played: false,
        is_unavailable: false,
    }
}
