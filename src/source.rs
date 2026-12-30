use crate::models::Track;
use innertube_rs::{FormatFilter, FormatType, Innertube, QualityPreference, SearchResultItem};
use std::time::Duration;
use stream_download::http::reqwest::Client as ReqwestClient;
use stream_download::http::{Client, HttpStream, RANGE_HEADER_KEY, format_range_header_bytes};
use stream_download::source::{DecodeError, SourceStream};
use stream_download::storage::temp::TempStorageProvider;
use stream_download::{Settings, StreamDownload};

pub struct AudioStream {
    pub reader: StreamDownload<TempStorageProvider>,
    pub byte_len: Option<u64>,
    pub hint: &'static str,
}

#[derive(Debug)]
struct RangeClient(ReqwestClient);

impl Client for RangeClient {
    type Url = <ReqwestClient as Client>::Url;
    type Headers = <ReqwestClient as Client>::Headers;
    type Response = <ReqwestClient as Client>::Response;
    type Error = <ReqwestClient as Client>::Error;

    fn create() -> Self {
        Self(ReqwestClient::create())
    }

    async fn get(&self, url: &Self::Url) -> Result<Self::Response, Self::Error> {
        self.0
            .get(url.clone())
            .header(RANGE_HEADER_KEY, format_range_header_bytes(0, None))
            .send()
            .await
    }

    async fn get_range(
        &self,
        url: &Self::Url,
        start: u64,
        end: Option<u64>,
    ) -> Result<Self::Response, Self::Error> {
        self.0
            .get(url.clone())
            .header(RANGE_HEADER_KEY, format_range_header_bytes(start, end))
            .send()
            .await
    }
}

pub struct YouTubeSource {
    yt: Innertube,
}

impl YouTubeSource {
    pub async fn new() -> Result<Self, String> {
        let yt = Innertube::new()
            .await
            .map_err(|e| format!("InnerTube init failed: {e}"))?;
        Ok(Self { yt })
    }

    pub async fn search(&self, query: &str, limit: usize) -> Result<Vec<Track>, String> {
        let results = self
            .yt
            .search(query, None)
            .await
            .map_err(|e| format!("Search failed: {e}"))?;

        let tracks = results
            .items
            .into_iter()
            .filter_map(|item| match item {
                SearchResultItem::Video(v) => Some(Track {
                    video_id: v.video_id,
                    title: v.title,
                    artist: String::new(),
                    duration: None,
                }),
                _ => None,
            })
            .take(limit)
            .collect();

        Ok(tracks)
    }

    /// Fetches artist and duration metadata for a track without blocking search.
    pub async fn enrich_track(&self, track: &Track) -> Track {
        let mut enriched = track.clone();
        if let Ok(info) = self.yt.get_video_info(&track.video_id).await {
            if let Some(details) = info.video_details {
                let title = details.title.to_string();
                if !title.is_empty() {
                    enriched.title = title;
                }
                enriched.artist = details.author.to_string();
                enriched.duration = details
                    .length_seconds
                    .to_string()
                    .parse::<u64>()
                    .ok()
                    .filter(|&secs| secs > 0)
                    .map(Duration::from_secs);
            }
        }
        enriched
    }

    pub async fn open_audio_stream(&self, video_id: &str) -> Result<AudioStream, String> {
        let filter = FormatFilter {
            format_type: FormatType::AudioOnly,
            quality: QualityPreference::Highest,
            container: Some("mp4".to_string()),
        };

        let stream_url = self
            .yt
            .get_stream_url(video_id, &filter)
            .await
            .map_err(|e| format!("Stream URL error: {e}"))?;

        let byte_len = parse_content_length(&stream_url);
        let parsed_url = stream_url
            .parse()
            .map_err(|e| format!("Invalid stream URL: {e}"))?;

        let stream = HttpStream::<RangeClient>::create(parsed_url)
            .await
            .map_err(|e| format!("HTTP stream error: {e}"))?;

        let reader = match StreamDownload::from_stream(
            stream,
            TempStorageProvider::new(),
            Settings::default(),
        )
        .await
        {
            Ok(r) => r,
            Err(e) => return Err(format!("Download error: {}", e.decode_error().await)),
        };

        Ok(AudioStream {
            reader,
            byte_len,
            hint: "mp4",
        })
    }
}

fn parse_content_length(url: &str) -> Option<u64> {
    url.split(['?', '&'])
        .find_map(|param| param.strip_prefix("clen="))
        .and_then(|val| val.parse().ok())
}