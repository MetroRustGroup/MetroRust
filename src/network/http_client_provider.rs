use crate::network::bounded_response::{DEFAULT_MAX_RESPONSE_BYTES, body_as_bytes_limited};
use crate::network::http_failure_log::{HttpFailureLogConfig, log_http_failure, log_http_response};
use crate::network::offline_mode_guard::{
    end_when_offline_mode_blocks, ensure_allowed_by_offline_mode,
};
use std::sync::OnceLock;
use stream_download::http::reqwest::Client as ReqwestClient;

static SHARED_HTTP: OnceLock<ReqwestClient> = OnceLock::new();

/// Creates a configured HTTP client for MetroRust shared networking.
pub fn create_http_client() -> ReqwestClient {
    ReqwestClient::builder()
        .pool_max_idle_per_host(6)
        .tcp_nodelay(true)
        .build()
        .unwrap_or_else(|_| ReqwestClient::new())
}

/// Returns the shared connection-pooled HTTP client instance.
pub fn shared_http() -> ReqwestClient {
    SHARED_HTTP.get_or_init(create_http_client).clone()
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

/// Fetches raw bytes up to `DEFAULT_MAX_RESPONSE_BYTES` (16 MiB), respecting offline mode & failure logging.
pub async fn fetch_bytes(url: &str) -> Option<Vec<u8>> {
    fetch_bytes_limited(url, DEFAULT_MAX_RESPONSE_BYTES).await
}

/// Fetches raw bytes up to `max_bytes`, respecting offline mode & failure logging.
pub async fn fetch_bytes_limited(url: &str, max_bytes: usize) -> Option<Vec<u8>> {
    let host = extract_host(url);
    if ensure_allowed_by_offline_mode(host).is_err() {
        return None;
    }

    let cfg = HttpFailureLogConfig::default();
    let req = shared_http().get(url).send();
    let resp = match end_when_offline_mode_blocks(req).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            log_http_failure(host, &e, e.is_timeout(), &cfg);
            return None;
        }
        Err(_) => return None,
    };

    let status = resp.status().as_u16();
    log_http_response(host, status, None, &cfg);
    if !resp.status().is_success() {
        return None;
    }

    body_as_bytes_limited(resp, max_bytes).await.ok().flatten()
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
