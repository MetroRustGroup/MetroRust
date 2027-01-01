use crate::api::youtube_item_parser::YouTubeItemParser;
use crate::api::youtube_metadata_parsing::playlist_id_from_canonical_url;
use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::{AlbumItem, ArtistTiny, YTItem};
use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct AlbumHeader {
    pub item: AlbumItem,
    pub description: Option<String>,
}

pub struct YouTubeAlbumParser;

impl YouTubeAlbumParser {
    pub fn parse_album_header(response: &Map<String, Value>, album_id: &str) -> Option<AlbumHeader> {
        let val = Value::Object(response.clone());
        let url_canonical = val
            .pointer("/microformat/microformatDataRenderer/urlCanonical")
            .and_then(Value::as_str);

        let playlist_id = url_canonical
            .and_then(playlist_id_from_canonical_url)
            .or_else(|| {
                val.pointer("/header/musicDetailHeaderRenderer/menu/menuRenderer/topLevelButtons/0/buttonRenderer/navigationEndpoint/watchPlaylistEndpoint/playlistId")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            });

        if playlist_id.is_none() && !album_id.starts_with("FEmusic_library_privately_owned_release") {
            return None;
        }

        let header = val
            .pointer("/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents/0/musicResponsiveHeaderRenderer")
            .or_else(|| val.pointer("/header/musicDetailHeaderRenderer"))
            .or_else(|| val.pointer("/header/musicResponsiveHeaderRenderer"))
            .and_then(Value::as_object)?;

        let title = YouTubeResponseParser::run_text(header.get("title").and_then(Value::as_object))
            .unwrap_or_default();

        let mut artists = Vec::new();
        if let Some(runs) =
            YouTubeResponseParser::map_pointer(header, "/straplineTextOne/runs").and_then(Value::as_array)
        {
            for (i, run) in runs.iter().enumerate() {
                if i % 2 != 0 {
                    continue;
                }
                if let Some(name) = run.get("text").and_then(Value::as_str) {
                    if YouTubeResponseParser::is_metadata_separator(name) {
                        continue;
                    }
                    let id = run
                        .pointer("/navigationEndpoint/browseEndpoint/browseId")
                        .and_then(Value::as_str)
                        .filter(|id| {
                            id.starts_with("UC")
                                || id.starts_with("FEmusic_library_privately_owned_artist")
                        })
                        .map(ToString::to_string);
                    artists.push(ArtistTiny {
                        id,
                        name: name.to_string(),
                        thumbnail: None,
                    });
                }
            }
        }

        let year = YouTubeResponseParser::map_pointer(header, "/subtitle/runs")
            .and_then(Value::as_array)
            .and_then(|r| r.last())
            .and_then(|r| r.get("text"))
            .and_then(Value::as_str)
            .map(ToString::to_string);

        let thumbnail = YouTubeResponseParser::map_pointer(
            header,
            "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        )
        .or_else(|| {
            YouTubeResponseParser::map_pointer(
                header,
                "/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
            )
        })
        .and_then(Value::as_array)
        .and_then(|t| t.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(|u| YouTubeResponseParser::with_thumbnail_size(u, "s0"));

        let description = YouTubeResponseParser::description_runs_to_text_with_urls(
            YouTubeResponseParser::map_pointer(
                header,
                "/description/musicDescriptionShelfRenderer/description/runs",
            )
            .and_then(Value::as_array),
        );

        let song_count = YouTubeResponseParser::map_pointer(header, "/secondSubtitle/runs/0/text")
            .and_then(Value::as_str)
            .and_then(|s| s.split(' ').next())
            .and_then(|s| s.parse::<u32>().ok());

        let item = AlbumItem {
            id: album_id.to_string(),
            title,
            thumbnail,
            artists,
            year,
            playlist_id,
            is_explicit: false,
            item_type: None,
            is_new: false,
            song_count,
            duration: None,
            playtime: None,
            is_downloaded: false,
        };
        Some(AlbumHeader { item, description })
    }

    pub fn parse_album_recommendations(secondary_contents: &[Value]) -> (Vec<AlbumItem>, Vec<AlbumItem>) {
        let mut other_versions = Vec::new();
        let mut artist_albums = Vec::new();

        for section in secondary_contents {
            let Some(shelf) = section
                .get("musicCarouselShelfRenderer")
                .and_then(Value::as_object)
            else {
                continue;
            };
            let items: Vec<AlbumItem> = shelf
                .get("contents")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|el| {
                            el.get("musicTwoRowItemRenderer")
                                .and_then(Value::as_object)
                                .and_then(YouTubeItemParser::parse_item)
                                .and_then(|it| match it {
                                    YTItem::Album(a) => Some(a),
                                    _ => None,
                                })
                        })
                        .collect()
                })
                .unwrap_or_default();

            match shelf.get("itemSize").and_then(Value::as_str) {
                Some("COLLECTION_STYLE_ITEM_SIZE_MEDIUM") => other_versions.extend(items),
                Some("COLLECTION_STYLE_ITEM_SIZE_SMALL") => artist_albums.extend(items),
                _ => {}
            }
        }
        (other_versions, artist_albums)
    }
}
