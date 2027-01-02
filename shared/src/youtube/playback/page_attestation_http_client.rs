use crate::network::bounded_response::{DEFAULT_MAX_RESPONSE_BYTES, body_as_text_limited};
use crate::network::http_client_provider::extract_host;
use crate::network::http_failure_log::{HttpFailureLogConfig, log_http_failure, log_http_response};
use crate::network::offline_mode_guard::OfflineModeGuard;
use crate::youtube::playback::playback_event_log::PlaybackEventLog;
use std::sync::Arc;
use std::time::Duration;
use stream_download::http::reqwest::{Client as ReqwestClient, redirect::Policy};

/// Cookie-less HTTP client for page attestation requests, respecting offline mode
/// and failure logging without following redirects.
#[derive(Clone)]
pub struct PageAttestationHttpClient {
    client: ReqwestClient,
    offline_guard: Arc<OfflineModeGuard>,
    event_log: Arc<PlaybackEventLog>,
}

impl Default for PageAttestationHttpClient {
    fn default() -> Self {
        Self::new(
            Arc::new(OfflineModeGuard::new()),
            Arc::new(PlaybackEventLog::new(true)),
        )
    }
}

impl PageAttestationHttpClient {
    pub fn new(
        offline_guard: Arc<OfflineModeGuard>,
        event_log: Arc<PlaybackEventLog>,
    ) -> Self {
        let client = ReqwestClient::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(4)
            .tcp_nodelay(true)
            .build()
            .unwrap_or_else(|_| ReqwestClient::new());
        Self {
            client,
            offline_guard,
            event_log,
        }
    }

    pub async fn get_text(&self, url: &str, user_agent: Option<&str>) -> Option<(u16, String)> {
        let host = extract_host(url);
        if self.offline_guard.ensure_allowed(host).is_err() {
            return None;
        }
        let cfg = HttpFailureLogConfig::default();
        let mut req = self.client.get(url);
        if let Some(ua) = user_agent {
            req = req.header("user-agent", ua);
        }
        let resp = match self.offline_guard.end_when_blocked(req.send()).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                log_http_failure(&*self.event_log, host, &e, e.is_timeout(), &cfg);
                return None;
            }
            Err(_) => return None,
        };
        let status = resp.status().as_u16();
        log_http_response(&*self.event_log, host, status, None, &cfg);
        let text = body_as_text_limited(resp, DEFAULT_MAX_RESPONSE_BYTES)
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
        Some((status, text))
    }
}
