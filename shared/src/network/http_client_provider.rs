use crate::network::bounded_response::{DEFAULT_MAX_RESPONSE_BYTES, body_as_bytes_limited};
use crate::network::http_failure_log::{
    HttpEventLogger, HttpFailureLogConfig, NoopHttpEventLogger, log_http_failure,
    log_http_response,
};
use crate::network::offline_mode_guard::OfflineModeGuard;
use reqwest::{Client as ReqwestClient, ClientBuilder};
use std::sync::Arc;
use std::time::Duration;

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(20);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_STREAM_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Returns a preconfigured HTTP client builder with connect/read timeouts and connection pooling.
pub fn http_client_builder(max_idle_per_host: usize, read_timeout: Duration) -> ClientBuilder {
    ReqwestClient::builder()
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .read_timeout(read_timeout)
        .pool_max_idle_per_host(max_idle_per_host)
        .tcp_nodelay(true)
}

pub fn build_http_client(builder: ClientBuilder) -> ReqwestClient {
    builder.build().unwrap_or_else(|e| {
        tracing::warn!(error = %e, "Failed to build configured ReqwestClient, using default");
        ReqwestClient::new()
    })
}

/// Creates a configured HTTP client for MetroRust API/metadata networking.
pub fn create_http_client() -> ReqwestClient {
    build_http_client(
        http_client_builder(6, DEFAULT_READ_TIMEOUT).timeout(DEFAULT_REQUEST_TIMEOUT),
    )
}

/// Creates a configured HTTP client for long-lived audio stream downloads (chunk read timeout, no short total deadline).
pub fn create_streaming_http_client() -> ReqwestClient {
    build_http_client(http_client_builder(6, DEFAULT_STREAM_READ_TIMEOUT))
}

/// Owns the connection-pooled HTTP clients alongside the shared offline guard and event logger.
#[derive(Clone)]
pub struct HttpClientProvider {
    client: ReqwestClient,
    streaming_client: ReqwestClient,
    offline_guard: Arc<OfflineModeGuard>,
    event_logger: Arc<dyn HttpEventLogger>,
}

impl HttpClientProvider {
    pub fn new(
        offline_guard: Arc<OfflineModeGuard>,
        event_logger: Arc<dyn HttpEventLogger>,
    ) -> Self {
        Self {
            client: create_http_client(),
            streaming_client: create_streaming_http_client(),
            offline_guard,
            event_logger,
        }
    }

    /// Creates an isolated provider suitable for standalone use and tests.
    pub fn standalone() -> Self {
        Self::new(
            Arc::new(OfflineModeGuard::new()),
            Arc::new(NoopHttpEventLogger),
        )
    }

    pub fn client(&self) -> &ReqwestClient {
        &self.client
    }

    pub fn streaming_client(&self) -> &ReqwestClient {
        &self.streaming_client
    }

    pub fn offline_guard(&self) -> &Arc<OfflineModeGuard> {
        &self.offline_guard
    }

    pub fn event_logger(&self) -> &Arc<dyn HttpEventLogger> {
        &self.event_logger
    }

    /// Fetches raw bytes up to `DEFAULT_MAX_RESPONSE_BYTES` (16 MiB), respecting offline mode & failure logging.
    pub async fn fetch_bytes(&self, url: &str) -> Option<Vec<u8>> {
        self.fetch_bytes_limited(url, DEFAULT_MAX_RESPONSE_BYTES).await
    }

    /// Fetches raw bytes up to `max_bytes`, respecting offline mode & failure logging.
    pub async fn fetch_bytes_limited(&self, url: &str, max_bytes: usize) -> Option<Vec<u8>> {
        let host = extract_host(url);
        if self.offline_guard.ensure_allowed(host).is_err() {
            return None;
        }

        let cfg = HttpFailureLogConfig::default();
        let req = self.client.get(url).send();
        let resp = match self.offline_guard.end_when_blocked(req).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                log_http_failure(&*self.event_logger, host, &e, e.is_timeout(), &cfg);
                return None;
            }
            Err(_) => return None,
        };

        let status = resp.status().as_u16();
        log_http_response(&*self.event_logger, host, status, None, &cfg);
        if !resp.status().is_success() {
            return None;
        }

        body_as_bytes_limited(resp, max_bytes).await.ok().flatten()
    }
}

pub fn extract_host(url: &str) -> &str {
    let without_scheme = url
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url);
    let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    if host_port.starts_with('[') {
        if let Some(end) = host_port.find(']') {
            return &host_port[..=end];
        }
        return host_port;
    }
    host_port.split(':').next().unwrap_or(host_port)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_host_handles_ipv4_ipv6_and_ports() {
        assert_eq!(extract_host("https://music.youtube.com/watch?v=1"), "music.youtube.com");
        assert_eq!(extract_host("http://localhost:8080/api"), "localhost");
        assert_eq!(extract_host("http://[::1]:9000/test"), "[::1]");
    }
}
