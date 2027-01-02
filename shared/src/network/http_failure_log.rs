use std::collections::HashSet;
use std::error::Error;
use std::future::Future;

/// Observer trait decoupling low-level HTTP failure logging from higher-level diagnostic stores.
pub trait HttpEventLogger: Send + Sync {
    fn log_network_error(&self, tag: &str, message: &str, error: Option<&(dyn Error + 'static)>);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopHttpEventLogger;

impl HttpEventLogger for NoopHttpEventLogger {
    fn log_network_error(&self, _tag: &str, _message: &str, _error: Option<&(dyn Error + 'static)>) {}
}

tokio::task_local! {
    static QUIET_HTTP_FAILURES: bool;
}

/// Configuration matching Metrolist's `HttpFailureLogConfig`.
#[derive(Debug, Clone, Default)]
pub struct HttpFailureLogConfig {
    pub expected_status_codes: HashSet<u16>,
    pub transport_handled_by_engine: bool,
}

/// Platform hook indicating whether the underlying transport already logs failures.
pub const SHARED_HTTP_TRANSPORT_HANDLES_FAILURES: bool = false;

/// Runs an async block with HTTP failure logging muted (e.g. for noisy lyrics fallbacks).
pub async fn with_quiet_http_failures<F: Future>(fut: F) -> F::Output {
    QUIET_HTTP_FAILURES.scope(true, fut).await
}

/// Returns true if the current async task is inside a `with_quiet_http_failures` scope.
pub fn is_quiet_http_call() -> bool {
    QUIET_HTTP_FAILURES.try_with(|v| *v).unwrap_or(false)
}

/// Walks the `Error::source()` chain with cycle protection to detect transport errors.
pub fn has_http_transport_failure_in_cause_chain(err: &(dyn Error + 'static)) -> bool {
    let mut visited = HashSet::new();
    let mut current: Option<&(dyn Error + 'static)> = Some(err);
    while let Some(e) = current {
        let ptr = (e as *const dyn Error) as *const ();
        if !visited.insert(ptr) || visited.len() > 32 {
            break;
        }
        let msg = e.to_string();
        if msg.contains("dns")
            || msg.contains("connect")
            || msg.contains("connection")
            || msg.contains("reset")
            || msg.contains("hyper")
            || msg.contains("rustls")
        {
            return true;
        }
        current = e.source();
    }
    false
}

/// Walks the `Error::source()` chain with cycle protection to detect timeouts.
pub fn has_http_request_timeout_in_cause_chain(err: &(dyn Error + 'static)) -> bool {
    let mut visited = HashSet::new();
    let mut current: Option<&(dyn Error + 'static)> = Some(err);
    while let Some(e) = current {
        let ptr = (e as *const dyn Error) as *const ();
        if !visited.insert(ptr) || visited.len() > 32 {
            break;
        }
        let msg = e.to_string().to_ascii_lowercase();
        if msg.contains("timed out") || msg.contains("timeout") {
            return true;
        }
        current = e.source();
    }
    false
}

/// Logs HTTP error responses (`status >= 400`) using only the host name (never full paths/queries).
pub fn log_http_response(
    event_log: &dyn HttpEventLogger,
    host: &str,
    status: u16,
    per_request_expected: Option<&HashSet<u16>>,
    config: &HttpFailureLogConfig,
) {
    if status < 400 || is_quiet_http_call() {
        return;
    }
    if config.expected_status_codes.contains(&status)
        || per_request_expected.is_some_and(|set| set.contains(&status))
    {
        return;
    }
    let safe_host = if host.is_empty() { "<unknown>" } else { host };
    let msg = format!("HTTP {status} from {safe_host}");
    event_log.log_network_error("HttpClient", &msg, None);
    tracing::warn!(host = safe_host, status, "http_response_error");
}

/// Logs HTTP failures while deduplicating transport errors and ignoring routine cancellations.
pub fn log_http_failure(
    event_log: &dyn HttpEventLogger,
    host: &str,
    err: &(dyn Error + 'static),
    is_cancellation: bool,
    config: &HttpFailureLogConfig,
) {
    if is_quiet_http_call() {
        return;
    }
    if is_cancellation && !has_http_request_timeout_in_cause_chain(err) {
        return;
    }
    let handled_by_engine =
        config.transport_handled_by_engine || SHARED_HTTP_TRANSPORT_HANDLES_FAILURES;
    if handled_by_engine && has_http_transport_failure_in_cause_chain(err) {
        return;
    }
    let safe_host = if host.is_empty() { "<unknown>" } else { host };
    let msg = format!("Request to {safe_host} failed");
    event_log.log_network_error("HttpClient", &msg, Some(err));
    tracing::warn!(host = safe_host, error = %err, "http_request_failed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn quiet_scope_propagates_and_resets() {
        assert!(!is_quiet_http_call());
        let inside = with_quiet_http_failures(async { is_quiet_http_call() }).await;
        assert!(inside);
        assert!(!is_quiet_http_call());
    }
}
