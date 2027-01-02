use std::collections::HashMap;
use std::fmt;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

fn wall_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// YouTube refuses every request from this network address for a while, whichever song or client asks.
#[derive(Debug, Clone)]
pub struct YouTubeRefusedNetworkError {
    pub status: u16,
    pub message: String,
}

impl YouTubeRefusedNetworkError {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            message: format!("YouTube refuses requests from this network (HTTP {status})"),
        }
    }
}

impl fmt::Display for YouTubeRefusedNetworkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for YouTubeRefusedNetworkError {}

#[derive(Debug, Clone)]
pub struct ExtractionDeferredError {
    pub message: String,
    pub status: Option<u16>,
}

impl fmt::Display for ExtractionDeferredError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExtractionDeferredError {}

struct CooldownState {
    until_ms: u64,
    paused_status: Option<u16>,
    paused_reason: Option<String>,
    backoff_ms: u64,
    revision: u64,
    resolve_failures: u32,
    last_resolve_failure_ms: u64,
    failed_clients: HashMap<String, u64>,
}

impl Default for CooldownState {
    fn default() -> Self {
        Self {
            until_ms: 0,
            paused_status: None,
            paused_reason: None,
            backoff_ms: 5_000,
            revision: 0,
            resolve_failures: 0,
            last_resolve_failure_ms: 0,
            failed_clients: HashMap::new(),
        }
    }
}

pub struct ExtractionCooldown {
    state: Mutex<CooldownState>,
    started_at: Instant,
    custom_elapsed_ms: Option<fn() -> u64>,
    wall_ms: fn() -> u64,
}

impl Default for ExtractionCooldown {
    fn default() -> Self {
        Self::new()
    }
}

impl ExtractionCooldown {
    const BLOCK_PAUSE_MS: u64 = 30_000;

    pub fn new() -> Self {
        Self {
            state: Mutex::new(CooldownState::default()),
            started_at: Instant::now(),
            custom_elapsed_ms: None,
            wall_ms: wall_time_ms,
        }
    }

    pub fn with_clocks(elapsed_ms: fn() -> u64, wall_ms: fn() -> u64) -> Self {
        Self {
            state: Mutex::new(CooldownState::default()),
            started_at: Instant::now(),
            custom_elapsed_ms: Some(elapsed_ms),
            wall_ms,
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        match self.custom_elapsed_ms {
            Some(f) => f(),
            None => self.started_at.elapsed().as_millis() as u64,
        }
    }

    pub async fn before_request(&self) -> Result<u64, ExtractionDeferredError> {
        let guard = self.state.lock().await;
        self.check_allowed(&guard)?;
        Ok(guard.revision)
    }

    pub async fn record_success(&self, started_revision: u64, reset_on_success: bool) {
        let mut guard = self.state.lock().await;
        if reset_on_success && guard.revision == started_revision {
            guard.until_ms = 0;
            guard.backoff_ms = 5_000;
            guard.resolve_failures = 0;
            guard.failed_clients.clear();
        }
    }

    pub async fn record_transient_resolve_failure(
        &self,
        started_revision: u64,
        http_status: Option<u16>,
    ) {
        let mut guard = self.state.lock().await;
        if guard.revision != started_revision {
            return;
        }
        let now = self.elapsed_ms();
        if now.saturating_sub(guard.last_resolve_failure_ms) >= 120_000 {
            guard.resolve_failures = 0;
        }
        guard.last_resolve_failure_ms = now;
        guard.resolve_failures += 1;
        if guard.resolve_failures >= 2 {
            self.trip(&mut guard, http_status, Some("Transient extraction failures".into()), None);
        }
    }

    pub async fn record_response(
        &self,
        status: u16,
        retry_after: Option<&str>,
        client: Option<&str>,
        blocked: bool,
    ) -> Result<(), ExtractionDeferredError> {
        let mut guard = self.state.lock().await;
        if blocked {
            self.trip(
                &mut guard,
                Some(status),
                Some("YouTube refuses requests from this network".into()),
                Some(Self::BLOCK_PAUSE_MS),
            );
            return Err(self.deferred(&guard));
        }

        if status == 429 {
            let retry_ms = retry_after_delay_ms(retry_after, (self.wall_ms)());
            self.trip(
                &mut guard,
                Some(status),
                Some("YouTube rate-limited stream requests (HTTP 429)".into()),
                retry_ms,
            );
            return Err(self.deferred(&guard));
        }

        if matches!(status, 408 | 500 | 502 | 503 | 504) {
            if let Some(client_name) = client {
                let now = self.elapsed_ms();
                guard
                    .failed_clients
                    .retain(|_, ts| now.saturating_sub(*ts) < 30_000);
                guard.failed_clients.insert(client_name.to_string(), now);
                if guard.failed_clients.len() >= 2 {
                    self.trip(
                        &mut guard,
                        Some(status),
                        Some(format!("Multiple player clients returned HTTP {status}")),
                        None,
                    );
                    return Err(self.deferred(&guard));
                }
            }
            return Ok(());
        }

        if (200..300).contains(&status) && client.is_some() {
            guard.failed_clients.clear();
        }
        Ok(())
    }

    pub async fn reset(&self) {
        let mut guard = self.state.lock().await;
        *guard = CooldownState::default();
    }

    fn trip(
        &self,
        guard: &mut CooldownState,
        status: Option<u16>,
        reason: Option<String>,
        minimum_ms: Option<u64>,
    ) {
        let now = self.elapsed_ms();
        let delay = guard.backoff_ms.max(minimum_ms.unwrap_or(0));
        guard.paused_status = status;
        guard.paused_reason = reason;
        guard.until_ms = guard.until_ms.max(now.saturating_add(delay));
        guard.backoff_ms = delay.min(30_000).saturating_mul(2);
        guard.resolve_failures = 0;
        guard.failed_clients.clear();
        guard.revision += 1;
    }

    fn check_allowed(&self, guard: &CooldownState) -> Result<(), ExtractionDeferredError> {
        if self.elapsed_ms() < guard.until_ms {
            Err(self.deferred(guard))
        } else {
            Ok(())
        }
    }

    fn deferred(&self, guard: &CooldownState) -> ExtractionDeferredError {
        let message = match &guard.paused_reason {
            Some(reason) => format!("Stream requests are paused after YouTube refused them ({reason})."),
            None => "Stream requests are paused after YouTube refused them.".to_string(),
        };
        ExtractionDeferredError {
            message,
            status: guard.paused_status,
        }
    }
}

pub fn retry_after_delay_ms(value: Option<&str>, _now_ms: u64) -> Option<u64> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().all(|c| c.is_ascii_digit()) {
        return text
            .parse::<u64>()
            .ok()
            .map(|secs| secs.min(u64::MAX / 1_000) * 1_000);
    }
    None
}

pub fn is_automated_queries_page(status: u16, content_type: Option<&str>, body: &str) -> bool {
    if status != 403 {
        return false;
    }
    let is_html = content_type
        .map(|ct| ct.to_ascii_lowercase().contains("text/html"))
        .unwrap_or(false);
    is_html && (body.contains("automated queries") || body.contains("answer/86640"))
}

pub fn is_transient_extraction_http_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn blocks_after_two_transient_client_failures() {
        let cd = ExtractionCooldown::new();
        assert!(cd.record_response(503, None, Some("VISIONOS"), false).await.is_ok());
        let err = cd
            .record_response(503, None, Some("IOS"), false)
            .await
            .unwrap_err();
        assert_eq!(err.status, Some(503));
        assert!(cd.before_request().await.is_err());
    }
}
