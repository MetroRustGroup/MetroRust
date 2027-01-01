use crate::api::youtube_album_parser::YouTubeAlbumParser;
use crate::api::youtube_artist_parser::YouTubeArtistParser;
use crate::api::youtube_json_decoder::decode_youtube_json;
use crate::api::youtube_playlist_parser::YouTubePlaylistParser;
use crate::api::youtube_podcast_parser::YouTubePodcastParser;
use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::auth::youtube_session::YouTubeAuthSession;
use crate::model::models::{
    AlbumPage, ArtistPageResult, BrowsePageData, HomePageData, PodcastPage, SongItem, YTItem,
};
use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::shared_http;
use crate::network::offline_mode_guard::ensure_allowed_by_offline_mode;
use serde_json::{Map, Value, json};

const MAX_BROWSE_BYTES: usize = 8 * 1024 * 1024;

pub struct YouTubeBrowseOperations;

impl YouTubeBrowseOperations {
    pub async fn browse_raw(
        browse_id: Option<&str>,
        params: Option<&str>,
        continuation: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<Map<String, Value>, String> {
        ensure_allowed_by_offline_mode("music.youtube.com").map_err(|e| e.to_string())?;
        let mut body = serde_json::Map::new();
        body.insert(
            "context".to_string(),
            json!({
                "client": {
                    "clientName": "WEB_REMIX",
                    "clientVersion": "1.20260101.01.00",
                    "hl": "en",
                    "gl": "US",
                }
            }),
        );
        if let Some(id) = browse_id {
            body.insert("browseId".to_string(), json!(id));
        }
        if let Some(p) = params {
            body.insert("params".to_string(), json!(p));
        }
        let url = if let Some(tok) = continuation {
            format!("https://music.youtube.com/youtubei/v1/browse?ctoken={tok}&continuation={tok}")
        } else {
            "https://music.youtube.com/youtubei/v1/browse".to_string()
        };

        let body_json = serde_json::to_string(&Value::Object(body))
            .map_err(|e| format!("Browse serialize error: {e}"))?;
        let mut req = shared_http()
            .post(&url)
            .header("origin", "https://music.youtube.com")
            .header("x-origin", "https://music.youtube.com")
            .header("referer", "https://music.youtube.com/")
            .header("content-type", "application/json")
            .body(body_json);
        if let Some(sess) = session {
            req = req
                .header("cookie", &sess.cookie)
                .header("x-goog-authuser", sess.auth_user_clean());
            if let Some(visitor) = sess.visitor_data.as_deref().filter(|s| !s.is_empty()) {
                req = req.header("x-goog-visitor-id", visitor);
            }
            if let Some(auth) = sess.authorization_header("https://music.youtube.com") {
                req = req.header("authorization", auth);
            }
        }
        let resp = req
            .send()
            .await
            .map_err(|e| format!("Browse HTTP error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Browse failed with HTTP {}", resp.status()));
        }
        let text = body_as_text_limited(resp, MAX_BROWSE_BYTES)
            .await
            .map_err(|e| format!("Browse body read error: {e}"))?
            .ok_or_else(|| "Browse response exceeded byte limit".to_string())?;
        decode_youtube_json(&text).map_err(|e| format!("Browse JSON decode error: {e}"))
    }

    pub async fn get_home(
        params: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<HomePageData, String> {
        let raw = Self::browse_raw(Some("FEmusic_home"), params, None, session).await?;
        Ok(YouTubeResponseParser::parse_home_page(&raw))
    }

    pub async fn get_browse(
        browse_id: &str,
        params: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<BrowsePageData, String> {
        let raw = Self::browse_raw(Some(browse_id), params, None, session).await?;
        let home = YouTubeResponseParser::parse_home_page(&raw);
        Ok(BrowsePageData {
            title: YouTubeResponseParser::page_title(&raw),
            sections: home.sections,
            continuation: home.continuation,
            visitor_data: None,
        })
    }

    pub async fn get_album(
        album_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<AlbumPage, String> {
        let raw = Self::browse_raw(Some(album_id), None, None, session).await?;
        let header = YouTubeAlbumParser::parse_album_header(&raw, album_id)
            .ok_or_else(|| "Failed to parse album header".to_string())?;
        let parsed = YouTubeResponseParser::parse_browse_response(&raw, None);
        let songs: Vec<SongItem> = parsed
            .sections
            .into_iter()
            .flat_map(|(_, items)| items)
            .filter_map(|it| match it {
                YTItem::Song(s) => Some(s),
                _ => None,
            })
            .collect();
        let (other_versions, artist_albums) = YouTubeResponseParser::secondary_section_list(&raw)
            .and_then(|s| s.get("contents"))
            .and_then(Value::as_array)
            .map(|c| YouTubeAlbumParser::parse_album_recommendations(c))
            .unwrap_or_default();
        Ok(AlbumPage {
            album: header.item,
            songs,
            other_versions,
            artist_albums,
            description: header.description,
        })
    }

    pub async fn get_artist(
        channel_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<ArtistPageResult, String> {
        let raw = Self::browse_raw(Some(channel_id), None, None, session).await?;
        Ok(YouTubeArtistParser::parse_artist(&raw, channel_id))
    }

    pub async fn get_playlist_sections(
        playlist_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<Vec<(String, Vec<YTItem>)>, String> {
        let browse_id = if playlist_id.starts_with("VL") {
            playlist_id.to_string()
        } else {
            format!("VL{playlist_id}")
        };
        let raw = Self::browse_raw(Some(&browse_id), None, None, session).await?;
        let parsed = YouTubeResponseParser::parse_browse_response(&raw, Some("Songs"));
        Ok(YouTubePlaylistParser::parse_playlist_sections(
            &raw,
            parsed,
            playlist_id,
        ))
    }

    pub async fn get_podcast(
        podcast_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<PodcastPage, String> {
        let raw = Self::browse_raw(Some(podcast_id), None, None, session).await?;
        YouTubePodcastParser::parse_podcast(&raw, podcast_id, &[])
            .ok_or_else(|| "Podcast response has no content".to_string())
    }
}
