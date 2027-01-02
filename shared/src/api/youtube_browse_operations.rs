use crate::api::api_error::ApiError;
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
use crate::network::http_client_provider::HttpClientProvider;
use serde_json::{Map, Value, json};

const MAX_BROWSE_BYTES: usize = 8 * 1024 * 1024;

pub struct YouTubeBrowseOperations;

impl YouTubeBrowseOperations {
    pub fn response_visitor_data(raw: &Map<String, Value>) -> Option<String> {
        raw.get("responseContext")
            .and_then(|rc| rc.get("visitorData"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    }

    pub async fn browse_raw(
        http: &HttpClientProvider,
        browse_id: Option<&str>,
        params: Option<&str>,
        continuation: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<Map<String, Value>, ApiError> {
        Self::browse_raw_with_visitor(http, browse_id, params, continuation, None, session).await
    }

    pub async fn browse_raw_with_visitor(
        http: &HttpClientProvider,
        browse_id: Option<&str>,
        params: Option<&str>,
        continuation: Option<&str>,
        visitor_data: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<Map<String, Value>, ApiError> {
        http.offline_guard().ensure_allowed("music.youtube.com")?;
        let effective_visitor = visitor_data
            .filter(|s| !s.is_empty())
            .or_else(|| {
                session
                    .and_then(|s| s.visitor_data.as_deref())
                    .filter(|s| !s.is_empty())
            });
        let mut client = json!({
            "clientName": "WEB_REMIX",
            "clientVersion": "1.20260101.01.00",
            "hl": "en",
            "gl": "US",
        });
        if let Some(visitor) = effective_visitor {
            if let Some(obj) = client.as_object_mut() {
                obj.insert("visitorData".to_string(), json!(visitor));
            }
        }
        let mut body = serde_json::Map::new();
        body.insert("context".to_string(), json!({ "client": client }));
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

        let body_json = serde_json::to_string(&Value::Object(body)).map_err(|e| ApiError::Codec {
            operation: "Browse serialize",
            detail: e.to_string(),
        })?;

        let mut last_err: Option<ApiError> = None;
        for attempt in 0..2 {
            let mut req = http
                .client()
                .post(&url)
                .header("origin", "https://music.youtube.com")
                .header("x-origin", "https://music.youtube.com")
                .header("referer", "https://music.youtube.com/")
                .header("content-type", "application/json")
                .body(body_json.clone());
            if let Some(visitor) = effective_visitor {
                req = req.header("x-goog-visitor-id", visitor);
            }
            if let Some(sess) = session {
                req = req
                    .header("cookie", &sess.cookie)
                    .header("x-goog-authuser", sess.auth_user_clean());
                if let Some(auth) = sess.authorization_header("https://music.youtube.com") {
                    req = req.header("authorization", auth);
                }
            }
            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        let text = body_as_text_limited(resp, MAX_BROWSE_BYTES)
                            .await?
                            .ok_or_else(|| ApiError::InvalidResponse {
                                operation: "Browse",
                                detail: "response exceeded byte limit".to_string(),
                            })?;
                        return decode_youtube_json(&text).map_err(|e| ApiError::Codec {
                            operation: "Browse JSON",
                            detail: e.to_string(),
                        });
                    }
                    let err = ApiError::HttpStatus {
                        operation: "Browse",
                        status: status.as_u16(),
                    };
                    if !status.is_server_error() || attempt == 1 {
                        return Err(err);
                    }
                    last_err = Some(err);
                }
                Err(e) => {
                    let err = ApiError::HttpTransport {
                        operation: "Browse",
                        detail: e.to_string(),
                    };
                    if attempt == 1 {
                        return Err(err);
                    }
                    last_err = Some(err);
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        Err(last_err.unwrap_or_else(|| ApiError::Client {
            operation: "Browse",
            detail: "failed after retries".to_string(),
        }))
    }

    pub async fn get_home_page(
        http: &HttpClientProvider,
        params: Option<&str>,
        continuation: Option<&str>,
        visitor_data: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<(HomePageData, Option<String>), ApiError> {
        let browse_id = if continuation.is_some() {
            None
        } else {
            Some("FEmusic_home")
        };
        let raw = Self::browse_raw_with_visitor(
            http,
            browse_id,
            params,
            continuation,
            visitor_data,
            session,
        )
        .await?;
        let next_visitor = Self::response_visitor_data(&raw)
            .or_else(|| visitor_data.map(ToString::to_string));
        Ok((YouTubeResponseParser::parse_home_page(&raw), next_visitor))
    }

    pub async fn get_home(
        http: &HttpClientProvider,
        params: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<HomePageData, ApiError> {
        let (page, _) = Self::get_home_page(http, params, None, None, session).await?;
        Ok(page)
    }

    pub async fn get_browse(
        http: &HttpClientProvider,
        browse_id: &str,
        params: Option<&str>,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<BrowsePageData, ApiError> {
        let raw = Self::browse_raw(http, Some(browse_id), params, None, session).await?;
        let home = YouTubeResponseParser::parse_home_page(&raw);
        Ok(BrowsePageData {
            title: YouTubeResponseParser::page_title(&raw),
            sections: home.sections,
            continuation: home.continuation,
            visitor_data: None,
        })
    }

    pub async fn get_album(
        http: &HttpClientProvider,
        album_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<AlbumPage, ApiError> {
        let raw = Self::browse_raw(http, Some(album_id), None, None, session).await?;
        let header = YouTubeAlbumParser::parse_album_header(&raw, album_id).ok_or_else(|| {
            ApiError::InvalidResponse {
                operation: "Album",
                detail: "failed to parse album header".to_string(),
            }
        })?;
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
        http: &HttpClientProvider,
        channel_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<ArtistPageResult, ApiError> {
        let raw = Self::browse_raw(http, Some(channel_id), None, None, session).await?;
        Ok(YouTubeArtistParser::parse_artist(&raw, channel_id))
    }

    pub async fn get_playlist_sections(
        http: &HttpClientProvider,
        playlist_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<Vec<(String, Vec<YTItem>)>, ApiError> {
        let browse_id = if playlist_id.starts_with("VL") {
            playlist_id.to_string()
        } else {
            format!("VL{playlist_id}")
        };
        let raw = Self::browse_raw(http, Some(&browse_id), None, None, session).await?;
        let parsed = YouTubeResponseParser::parse_browse_response(&raw, Some("Songs"));
        Ok(YouTubePlaylistParser::parse_playlist_sections(
            &raw,
            parsed,
            playlist_id,
        ))
    }

    pub async fn get_podcast(
        http: &HttpClientProvider,
        podcast_id: &str,
        session: Option<&YouTubeAuthSession>,
    ) -> Result<PodcastPage, ApiError> {
        let raw = Self::browse_raw(http, Some(podcast_id), None, None, session).await?;
        YouTubePodcastParser::parse_podcast(&raw, podcast_id, &[]).ok_or_else(|| {
            ApiError::InvalidResponse {
                operation: "Podcast",
                detail: "response has no content".to_string(),
            }
        })
    }
}
