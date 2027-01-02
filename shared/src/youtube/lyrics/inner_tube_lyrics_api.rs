use crate::network::http_client_provider::HttpClientProvider;
use crate::youtube::youtube_error::YouTubeError;
use innertube_rs::Innertube;
use serde_json::Value;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YouTubeTranscriptCue {
    pub text: String,
    pub start_ms: u64,
    pub duration_ms: u64,
}

pub struct InnerTubeLyricsApi {
    yt: Arc<Innertube>,
    http: HttpClientProvider,
}

impl InnerTubeLyricsApi {
    pub fn new(yt: Arc<Innertube>, http: HttpClientProvider) -> Self {
        Self { yt, http }
    }

    pub async fn player(&self, video_id: &str) -> Result<Value, YouTubeError> {
        let web = self
            .yt
            .get_basic_info(video_id, None)
            .await
            .map_err(|e| YouTubeError::PlayerInfo(e.to_string()))?;
        if web.player_response.captions.is_some() {
            return Ok(serde_json::to_value(&web.player_response)?);
        }
        // Signed out, WEB may omit captions; IOS still lists caption tracks.
        let ios_opts = innertube_rs::GetVideoInfoOptions {
            client: Some("IOS".to_string()),
            ..Default::default()
        };
        if let Ok(ios) = self.yt.get_basic_info(video_id, Some(&ios_opts)).await {
            if ios.player_response.captions.is_some() {
                return Ok(serde_json::to_value(&ios.player_response)?);
            }
        }
        Ok(serde_json::to_value(&web.player_response)?)
    }

    pub async fn transcript(&self, video_id: &str) -> Result<Vec<YouTubeTranscriptCue>, YouTubeError> {
        let info = self
            .yt
            .get_basic_info(video_id, None)
            .await
            .map_err(|e| YouTubeError::TranscriptInfo(e.to_string()))?;
        let tracks = info.player_response.caption_tracks();
        let Some(first) = tracks.first() else {
            return Ok(Vec::new());
        };
        let text = self.get_text(&first.base_url).await?;
        Ok(parse_srv_or_vtt_cues(&text))
    }

    pub async fn get_text(&self, url: &str) -> Result<String, YouTubeError> {
        let resp = self
            .http
            .client()
            .get(url)
            .send()
            .await
            .map_err(|e| YouTubeError::CaptionRequest(e.to_string()))?;
        if !resp.status().is_success() {
            return Err(YouTubeError::CaptionHttpStatus {
                status: resp.status().as_u16(),
            });
        }
        resp.text()
            .await
            .map_err(|e| YouTubeError::CaptionRequest(e.to_string()))
    }
}

pub fn has_caption_tracks(player_json: &Value) -> bool {
    player_json
        .pointer("/captions/playerCaptionsTracklistRenderer/captionTracks")
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty())
}

fn parse_srv_or_vtt_cues(raw: &str) -> Vec<YouTubeTranscriptCue> {
    let mut cues = Vec::new();
    let mut rest = raw;
    while let Some(idx) = rest.find("<text ") {
        let after = &rest[idx + 6..];
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let attrs = &after[..tag_end];
        let body_start = &after[tag_end + 1..];
        let Some(close_idx) = body_start.find("</text>") else {
            break;
        };
        let text = body_start[..close_idx]
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&#39;", "'")
            .replace("&quot;", "\"")
            .trim()
            .to_string();
        let start_ms = extract_attr_f64(attrs, "start=")
            .map(|s| (s * 1000.0) as u64)
            .unwrap_or(0);
        let duration_ms = extract_attr_f64(attrs, "dur=")
            .map(|s| (s * 1000.0) as u64)
            .unwrap_or(0);
        if !text.is_empty() {
            cues.push(YouTubeTranscriptCue {
                text,
                start_ms,
                duration_ms,
            });
        }
        rest = &body_start[close_idx + 7..];
    }
    cues
}

fn extract_attr_f64(attrs: &str, prefix: &str) -> Option<f64> {
    let idx = attrs.find(prefix)?;
    let after = &attrs[idx + prefix.len()..];
    let quote = after.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let inner = &after[1..];
    let end = inner.find(quote)?;
    inner[..end].parse::<f64>().ok()
}
