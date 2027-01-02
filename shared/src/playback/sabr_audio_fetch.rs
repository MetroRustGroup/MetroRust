use crate::network::http_client_provider::HttpClientProvider;
use crate::youtube::logging::metrolist_inner_tube_logger::NoopInnerTubeLogger;
use crate::youtube::playback::playback_resource::PlaybackResource;
use crate::youtube::playback::sabr_playback_streams::{SabrChunk, sabr_audio_playback_chunks};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const SABR_PREPARATION_TIMEOUT_MS: u64 = 20_000;

#[derive(Debug, Clone)]
pub struct IncompleteAudioDownloadError {
    pub message: String,
}

impl IncompleteAudioDownloadError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for IncompleteAudioDownloadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for IncompleteAudioDownloadError {}

pub async fn fetch_sabr_audio<F>(
    http: HttpClientProvider,
    resource: &PlaybackResource,
    max_bytes: u64,
    mut write: F,
) -> Result<u64, IncompleteAudioDownloadError>
where
    F: FnMut(u64, &[u8]) -> Result<(), IncompleteAudioDownloadError>,
{
    let bootstrap = resource
        .sabr_bootstrap
        .clone()
        .ok_or_else(|| IncompleteAudioDownloadError::new("Missing SABR bootstrap"))?;
    let expected_len = bootstrap.content_length_bytes.or(resource.content_length_bytes);
    let expected_duration_ms = Some(bootstrap.duration_ms);
    let rx = sabr_audio_playback_chunks(
        bootstrap,
        http,
        resource.sabr_token_supplier.clone(),
        resource.on_sabr_attestation_pending.clone(),
        Arc::new(NoopInnerTubeLogger),
    );

    tokio::time::timeout(
        Duration::from_millis(SABR_PREPARATION_TIMEOUT_MS),
        collect_sabr_audio(rx, expected_len, max_bytes, expected_duration_ms, |pos, data| {
            write(pos, data)
        }),
    )
    .await
    .map_err(|_| IncompleteAudioDownloadError::new("SABR audio preparation timed out"))?
}

pub async fn collect_sabr_audio<F>(
    mut chunks: mpsc::Receiver<Result<SabrChunk, crate::youtube::playback::sabr_playback_streams::SabrProtocolError>>,
    content_length: Option<u64>,
    max_bytes: u64,
    expected_duration_ms: Option<u64>,
    mut write: F,
) -> Result<u64, IncompleteAudioDownloadError>
where
    F: FnMut(u64, &[u8]) -> Result<(), IncompleteAudioDownloadError>,
{
    if let Some(len) = content_length {
        if len == 0 || len > max_bytes {
            return Err(IncompleteAudioDownloadError::new("Invalid SABR audio size"));
        }
    }

    let mut written = 0u64;
    let mut end_ms = 0u64;
    let cap = content_length.map_or(max_bytes, |cl| cl.min(max_bytes));

    while let Some(item) = chunks.recv().await {
        let chunk = item.map_err(|e| IncompleteAudioDownloadError::new(e.to_string()))?;
        let chunk_len = chunk.data.len() as u64;
        if written.saturating_add(chunk_len) > cap {
            return Err(IncompleteAudioDownloadError::new(
                "SABR audio exceeds maximum allowed byte range",
            ));
        }
        write(written, &chunk.data)?;
        written = written.saturating_add(chunk_len);
        if let (Some(start), Some(dur)) = (chunk.start_time_ms, chunk.duration_ms) {
            end_ms = end_ms.max(start.saturating_add(dur));
        }
    }

    if written < 1024
        || content_length.is_some_and(|cl| written != cl)
        || expected_duration_ms.is_some_and(|exp| {
            exp == 0 || end_ms.abs_diff(exp) > 2_000.max(exp / 100)
        })
    {
        return Err(IncompleteAudioDownloadError::new(
            "SABR audio ended before the complete track was downloaded",
        ));
    }

    Ok(written)
}
