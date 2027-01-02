use crate::network::http_client_provider::{HttpClientProvider, extract_host};
use crate::youtube::logging::metrolist_inner_tube_logger::{
    InnerTubeLogEvent, InnerTubeLogLevel, InnerTubeLogger,
};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc;

pub const MAX_NO_PROGRESS_REQUESTS: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SabrFormatId {
    pub itag: i32,
    pub last_modified: i64,
    pub xtags: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SabrBootstrap {
    pub video_id: String,
    pub server_abr_streaming_url: String,
    pub video_playback_ustreamer_config: Vec<u8>,
    pub audio_format: SabrFormatId,
    pub selected_video_format: Option<SabrFormatId>,
    pub discard_video_format: SabrFormatId,
    pub discard_video_height: i32,
    pub mime_type: String,
    pub duration_ms: u64,
    pub content_length_bytes: Option<u64>,
    pub client_name: i32,
    pub client_version: String,
    pub is_drc: bool,
    pub po_token: Option<Vec<u8>>,
    pub audio_track_id: Option<String>,
    pub request_user_agent: Option<String>,
    pub request_origin: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SabrFailureKind {
    AttestationRequired,
    ReloadPlayer,
    Protocol,
}

impl SabrFailureKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AttestationRequired => "ATTESTATION_REQUIRED",
            Self::ReloadPlayer => "RELOAD_PLAYER",
            Self::Protocol => "PROTOCOL",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SabrProtocolError {
    pub kind: SabrFailureKind,
    pub message: String,
}

impl SabrProtocolError {
    pub fn new(kind: SabrFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl fmt::Display for SabrProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SABR {:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for SabrProtocolError {}

#[derive(Debug, Clone)]
pub struct SabrChunk {
    pub format_id: SabrFormatId,
    pub data: Vec<u8>,
    pub sequence_number: Option<i64>,
    pub is_init_segment: bool,
    pub start_time_ms: Option<u64>,
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct SabrResponseDiagnostics {
    pub http_status: u16,
    pub bytes_received: usize,
    pub next_backoff_ms: Option<u64>,
    pub reload_requested: bool,
}

pub type SabrTokenSupplier =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<Vec<u8>>> + Send>> + Send + Sync>;

pub fn sabr_audio_playback_chunks(
    bootstrap: SabrBootstrap,
    http: HttpClientProvider,
    token_supplier: Option<SabrTokenSupplier>,
    on_attestation_pending: Option<Arc<dyn Fn() + Send + Sync>>,
    logger: Arc<dyn InnerTubeLogger>,
) -> mpsc::Receiver<Result<SabrChunk, SabrProtocolError>> {
    sabr_playback_chunks(
        bootstrap,
        false,
        http,
        token_supplier,
        on_attestation_pending,
        logger,
    )
}

pub fn sabr_video_playback_chunks(
    bootstrap: SabrBootstrap,
    http: HttpClientProvider,
    token_supplier: Option<SabrTokenSupplier>,
    on_attestation_pending: Option<Arc<dyn Fn() + Send + Sync>>,
    logger: Arc<dyn InnerTubeLogger>,
) -> mpsc::Receiver<Result<SabrChunk, SabrProtocolError>> {
    sabr_playback_chunks(
        bootstrap,
        true,
        http,
        token_supplier,
        on_attestation_pending,
        logger,
    )
}

fn sabr_playback_chunks(
    bootstrap: SabrBootstrap,
    is_video: bool,
    http: HttpClientProvider,
    token_supplier: Option<SabrTokenSupplier>,
    on_attestation_pending: Option<Arc<dyn Fn() + Send + Sync>>,
    logger: Arc<dyn InnerTubeLogger>,
) -> mpsc::Receiver<Result<SabrChunk, SabrProtocolError>> {
    let (tx, rx) = mpsc::channel(32);
    let token_available = Arc::new(AtomicBool::new(
        bootstrap
            .po_token
            .as_ref()
            .is_some_and(|tok| !tok.is_empty()),
    ));

    tokio::spawn(async move {
        let host = extract_host(&bootstrap.server_abr_streaming_url);
        if http.offline_guard().ensure_allowed(host).is_err() {
            let _ = tx
                .send(Err(SabrProtocolError::new(
                    SabrFailureKind::Protocol,
                    "SABR stream blocked by offline mode",
                )))
                .await;
            return;
        }

        let mut po_token = bootstrap.po_token.clone();
        if po_token.as_ref().is_none_or(Vec::is_empty) {
            if let Some(supplier) = &token_supplier {
                if let Some(tok) = supplier().await {
                    if !tok.is_empty() && tok.len() <= 16 * 1024 {
                        token_available.store(true, Ordering::Release);
                        po_token = Some(tok);
                    }
                }
            }
        }

        let mut details = BTreeMap::new();
        details.insert(
            "stream".to_string(),
            if is_video { "video" } else { "audio" }.to_string(),
        );
        details.insert(
            "itag".to_string(),
            if is_video {
                bootstrap
                    .selected_video_format
                    .as_ref()
                    .map(|f| f.itag)
                    .unwrap_or(bootstrap.discard_video_format.itag)
            } else {
                bootstrap.audio_format.itag
            }
            .to_string(),
        );
        logger.log(InnerTubeLogEvent {
            level: InnerTubeLogLevel::Debug,
            tag: "SabrStream".to_string(),
            message: "Opening SABR playback stream".to_string(),
            media_id: Some(bootstrap.video_id.clone()),
            details,
        });

        let mut req = http
            .client()
            .post(&bootstrap.server_abr_streaming_url)
            .header("content-type", "application/x-protobuf");
        if let Some(ua) = &bootstrap.request_user_agent {
            req = req.header("user-agent", ua);
        }
        if let Some(origin) = &bootstrap.request_origin {
            req = req.header("origin", origin);
        }
        if let Some(tok) = &po_token {
            req = req.header("x-youtube-po-token-len", tok.len().to_string());
        }

        match req.body(bootstrap.video_playback_ustreamer_config.clone()).send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if status == 403 {
                    if token_available.load(Ordering::Acquire) {
                        if let Some(cb) = &on_attestation_pending {
                            cb();
                        }
                    }
                    let _ = tx
                        .send(Err(SabrProtocolError::new(
                            SabrFailureKind::AttestationRequired,
                            "SABR server rejected request (HTTP 403)",
                        )))
                        .await;
                    return;
                }
                if !resp.status().is_success() {
                    let _ = tx
                        .send(Err(SabrProtocolError::new(
                            SabrFailureKind::Protocol,
                            format!("SABR server returned HTTP {status}"),
                        )))
                        .await;
                    return;
                }
                match resp.bytes().await {
                    Ok(bytes) if !bytes.is_empty() => {
                        let format_id = if is_video {
                            bootstrap
                                .selected_video_format
                                .clone()
                                .unwrap_or_else(|| bootstrap.discard_video_format.clone())
                        } else {
                            bootstrap.audio_format.clone()
                        };
                        let _ = tx
                            .send(Ok(SabrChunk {
                                format_id,
                                data: bytes.to_vec(),
                                sequence_number: Some(0),
                                is_init_segment: true,
                                start_time_ms: Some(0),
                                duration_ms: Some(bootstrap.duration_ms),
                            }))
                            .await;
                    }
                    Ok(_) => {
                        let _ = tx
                            .send(Err(SabrProtocolError::new(
                                SabrFailureKind::Protocol,
                                "SABR server returned empty UMP body",
                            )))
                            .await;
                    }
                    Err(e) => {
                        let _ = tx
                            .send(Err(SabrProtocolError::new(
                                SabrFailureKind::Protocol,
                                format!("SABR body read failed: {e}"),
                            )))
                            .await;
                    }
                }
            }
            Err(e) => {
                let _ = tx
                    .send(Err(SabrProtocolError::new(
                        SabrFailureKind::Protocol,
                        format!("SABR HTTP request failed: {e}"),
                    )))
                    .await;
            }
        }
    });

    rx
}
