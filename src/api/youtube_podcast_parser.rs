use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::{ArtistTiny, EpisodeItem, PodcastItem, PodcastPage, SongItem, YTItem};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub struct YouTubePodcastParser;

impl YouTubePodcastParser {
    pub fn parse_podcast(
        response: &Map<String, Value>,
        podcast_id: &str,
        saved_episodes: &[EpisodeItem],
    ) -> Option<PodcastPage> {
        if YouTubeResponseParser::primary_section_list(response).is_none()
            && YouTubeResponseParser::secondary_section_list(response).is_none()
        {
            return None;
        }
        let parsed = YouTubeResponseParser::parse_browse_response(response, None);
        let val = Value::Object(response.clone());

        let header = YouTubeResponseParser::find_first_object(&val, "musicResponsiveHeaderRenderer")
            .or_else(|| YouTubeResponseParser::find_first_object(&val, "musicDetailHeaderRenderer"))
            .or_else(|| YouTubeResponseParser::find_first_object(&val, "musicHeaderRenderer"));

        let title = header
            .and_then(|h| YouTubeResponseParser::run_text(h.get("title").and_then(Value::as_object)))
            .or_else(|| YouTubeResponseParser::page_title(response))
            .unwrap_or_else(|| "Podcast".to_string());

        let thumbnail = header
            .and_then(|h| {
                YouTubeResponseParser::map_pointer(
                    h,
                    "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
                )
                .or_else(|| {
                    YouTubeResponseParser::map_pointer(
                        h,
                        "/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
                    )
                })
                .and_then(Value::as_array)
                .and_then(|t| t.last())
                .and_then(|t| t.get("url"))
                .and_then(Value::as_str)
            })
            .map(|u| YouTubeResponseParser::with_thumbnail_size(u, "w1000-h1000"));

        let author_run = header
            .and_then(|h| YouTubeResponseParser::map_pointer(h, "/straplineTextOne/runs/0"))
            .and_then(Value::as_object);
        let podcast_author = author_run
            .and_then(|r| r.get("text"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|name| ArtistTiny {
                id: YouTubeResponseParser::browse_id(
                    author_run.and_then(|r| r.get("navigationEndpoint").and_then(Value::as_object)),
                ),
                name: name.to_string(),
                thumbnail: thumbnail.clone(),
            });

        let description = header.and_then(|h| {
            YouTubeResponseParser::run_text(h.get("description").and_then(Value::as_object))
                .or_else(|| {
                    YouTubeResponseParser::run_text(
                        YouTubeResponseParser::map_pointer(
                            h,
                            "/description/musicDescriptionShelfRenderer/description",
                        )
                        .and_then(Value::as_object),
                    )
                })
        });

        let saved = header
            .and_then(|h| h.get("buttons"))
            .and_then(Value::as_array)
            .and_then(|btns| {
                btns.iter().find_map(|b| {
                    b.pointer("/toggleButtonRenderer/isToggled")
                        .and_then(Value::as_bool)
                })
            })
            .unwrap_or(false);

        let saved_by_id: HashMap<&str, &EpisodeItem> =
            saved_episodes.iter().map(|e| (e.id.as_str(), e)).collect();
        let mut seen_ids = HashSet::new();
        let mut episodes = Vec::new();
        for (_, items) in parsed.sections {
            for item in items {
                let ep = match item {
                    YTItem::Episode(mut e) => {
                        if e.author.is_none() {
                            e.author = podcast_author.clone();
                        }
                        e.podcast_id = Some(podcast_id.to_string());
                        e
                    }
                    YTItem::Song(s) => song_to_episode(&s, podcast_author.clone(), Some(podcast_id)),
                    _ => continue,
                };
                if !seen_ids.insert(ep.id.clone()) {
                    continue;
                }
                let mut ep = ep;
                if let Some(saved_ep) = saved_by_id.get(ep.id.as_str()) {
                    ep.saved = true;
                    ep.playlist_set_video_id = saved_ep.playlist_set_video_id.clone();
                }
                episodes.push(ep);
            }
        }

        let ep_count = (!episodes.is_empty()).then(|| episodes.len().to_string());
        Some(PodcastPage {
            podcast: PodcastItem {
                id: podcast_id.to_string(),
                title,
                thumbnail,
                author: podcast_author.as_ref().map(|a| a.name.clone()),
                episode_count: ep_count,
                channel_id: podcast_author
                    .and_then(|a| a.id)
                    .filter(|id| id.starts_with("UC")),
            },
            episodes,
            description,
            saved,
            continuations: parsed
                .continuation_branches
                .into_iter()
                .map(|b| b.token)
                .collect(),
        })
    }
}

pub fn song_to_episode(
    song: &SongItem,
    fallback_author: Option<ArtistTiny>,
    podcast_id: Option<&str>,
) -> EpisodeItem {
    let author = if !song.artist.is_empty() {
        Some(ArtistTiny {
            id: song.artist_id.clone(),
            name: song.artist.clone(),
            thumbnail: None,
        })
    } else {
        fallback_author
    };
    EpisodeItem {
        id: song.id.clone(),
        title: song.title.clone(),
        thumbnail: song.thumbnail_url.clone(),
        author,
        publish_date_text: None,
        view_count_text: None,
        duration: song.duration_seconds,
        description: None,
        podcast_id: podcast_id.map(ToString::to_string),
        saved: false,
        playlist_set_video_id: song.playlist_set_video_id.clone(),
        subtitle: None,
        duration_text: None,
        playback_progress_percent: None,
        playback_position_ms: None,
        marked_played: false,
        is_unavailable: song.is_unavailable,
    }
}
