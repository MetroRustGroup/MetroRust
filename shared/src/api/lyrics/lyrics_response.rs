use crate::network::bounded_response::body_as_text_limited;
use crate::network::http_client_provider::{HttpClientProvider, extract_host};
use crate::network::http_failure_log::{HttpFailureLogConfig, log_http_failure, log_http_response};
use std::collections::HashSet;
use std::fmt;
use std::time::{Duration, Instant};
use stream_download::http::reqwest::RequestBuilder;

pub const DEFAULT_LYRICS_MAX_BYTES: usize = 1024 * 1024; // 1 MiB
const MAX_RETRY_DELAY_SECS: u64 = 5;
const RETRY_BUDGET_MS: u64 = 5_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricsHttpStatusException {
    pub status: u16,
    pub message: String,
}

impl fmt::Display for LyricsHttpStatusException {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Lyrics HTTP {}: {}", self.status, self.message)
    }
}

impl std::error::Error for LyricsHttpStatusException {}

/// Expected HTTP failure codes for missing/unavailable lyrics (`404`, `503`).
pub fn expect_missing_lyrics() -> HashSet<u16> {
    HashSet::from([404, 503])
}

fn lyprio_base_url() -> &'static str {
    option_env!("LYPRIO_BASE_URL").unwrap_or("https://lyprio.boidu.dev")
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedEndpoint<'a> {
    scheme: &'a str,
    host: &'a str,
    port: u16,
    path: &'a str,
}

fn parse_endpoint(url: &str) -> Option<ParsedEndpoint<'_>> {
    let (scheme, rest) = url.split_once("://")?;
    let (authority, path_and_query) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let path = path_and_query.split(['?', '#']).next().unwrap_or("/");
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let default_port = match scheme {
        "https" => 443,
        "http" => 80,
        _ => return None,
    };
    let (host, port) = if host_port.starts_with('[') {
        if let Some(end) = host_port.find(']') {
            let h = &host_port[..=end];
            let p = host_port[end + 1..]
                .strip_prefix(':')
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_port);
            (h, p)
        } else {
            (host_port, default_port)
        }
    } else if let Some((h, p_str)) = host_port.rsplit_once(':') {
        if let Ok(p) = p_str.parse::<u16>() {
            (h, p)
        } else {
            (host_port, default_port)
        }
    } else {
        (host_port, default_port)
    };
    Some(ParsedEndpoint {
        scheme,
        host,
        port,
        path,
    })
}

fn matches_endpoint(url: &str, target_base: &str, expected_path: &str) -> bool {
    let Some(u) = parse_endpoint(url) else {
        return false;
    };
    let Some(t) = parse_endpoint(target_base) else {
        return false;
    };
    u.scheme.eq_ignore_ascii_case(t.scheme)
        && u.host.eq_ignore_ascii_case(t.host)
        && u.port == t.port
        && u.path == expected_path
}

/// Returns true only for HTTP 503 matching Paxsenix, LRCLIB, or Lyprio exact endpoint paths.
pub fn is_expected_lyrics_service_failure(url: &str, status_code: u16) -> bool {
    is_expected_lyrics_service_failure_with_lyprio(url, status_code, lyprio_base_url())
}

pub fn is_expected_lyrics_service_failure_with_lyprio(
    url: &str,
    status_code: u16,
    lyprio_base: &str,
) -> bool {
    if status_code != 503 {
        return false;
    }
    matches_endpoint(url, "https://lyrics.paxsenix.org", "/apple-music/lyrics")
        || matches_endpoint(url, "https://lrclib.net", "/api/search")
        || matches_endpoint(url, lyprio_base, "/v2/lyrics/search")
}

/// Parses `Retry-After` header seconds (`0..=5`). Rejects out-of-range numeric strings.
fn parse_retry_after_ms(header_val: &str) -> Result<Option<u64>, LyricsHttpStatusException> {
    let trimmed = header_val.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        let secs = trimmed.parse::<u64>().map_err(|_| LyricsHttpStatusException {
            status: 503,
            message: "Retry-After overflow".to_string(),
        })?;
        if secs > MAX_RETRY_DELAY_SECS {
            return Err(LyricsHttpStatusException {
                status: 503,
                message: format!("Retry-After {secs}s exceeds 5s cap"),
            });
        }
        return Ok(Some(secs * 1000));
    }
    // Non-numeric HTTP-date fallback: not exceeding budget; treat as 1000ms fallback
    Ok(Some(1_000))
}

/// Executes `build_request` up to 3 times with 503 retry backoff (5s budget) and 1 MiB body cap.
pub async fn read_lyrics_text<F>(
    http: &HttpClientProvider,
    url: &str,
    max_bytes: usize,
    single_attempt: bool,
    mut build_request: F,
) -> Result<Option<String>, LyricsHttpStatusException>
where
    F: FnMut() -> RequestBuilder,
{
    let host = extract_host(url);
    http.offline_guard()
        .ensure_allowed(host)
        .map_err(|e| LyricsHttpStatusException {
            status: 0,
            message: e.to_string(),
        })?;

    let expected = expect_missing_lyrics();
    let cfg = HttpFailureLogConfig {
        expected_status_codes: expected.clone(),
        transport_handled_by_engine: false,
    };

    let max_attempts = if single_attempt { 1 } else { 3 };
    let mut slept_ms = 0u64;

    for attempt in 0..max_attempts {
        let req = build_request().timeout(Duration::from_secs(8));
        let resp = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                log_http_failure(&**http.event_logger(), host, &e, e.is_timeout(), &cfg);
                return Err(LyricsHttpStatusException {
                    status: 0,
                    message: format!("Request failed: {e}"),
                });
            }
        };

        let status = resp.status().as_u16();
        log_http_response(&**http.event_logger(), host, status, Some(&expected), &cfg);

        if status == 404 || status == 204 {
            return Ok(None);
        }

        if status == 503 {
            if single_attempt || attempt + 1 >= max_attempts {
                return Err(LyricsHttpStatusException {
                    status: 503,
                    message: "Service unavailable (503)".to_string(),
                });
            }
            let retry_after_ms = resp
                .headers()
                .get(stream_download::http::reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(parse_retry_after_ms)
                .transpose()?
                .flatten()
                .unwrap_or(0);

            let backoff_ms = 500u64 << attempt;
            let delay_ms = backoff_ms.max(retry_after_ms);
            if slept_ms + delay_ms > RETRY_BUDGET_MS {
                return Err(LyricsHttpStatusException {
                    status: 503,
                    message: "Lyrics retry budget exhausted".to_string(),
                });
            }
            let t0 = Instant::now();
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            slept_ms += t0.elapsed().as_millis().min(delay_ms as u128) as u64;
            continue;
        }

        if !(200..300).contains(&status) {
            return Err(LyricsHttpStatusException {
                status,
                message: format!("Unexpected HTTP status {status}"),
            });
        }

        let body = body_as_text_limited(resp, max_bytes)
            .await
            .map_err(|e| LyricsHttpStatusException {
                status,
                message: e.to_string(),
            })?
            .ok_or_else(|| LyricsHttpStatusException {
                status,
                message: format!("Lyrics payload exceeded {max_bytes} bytes"),
            })?;

        return Ok(Some(body));
    }

    Err(LyricsHttpStatusException {
        status: 503,
        message: "Lyrics retry budget exhausted".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_503_endpoints_match_strictly() {
        assert!(is_expected_lyrics_service_failure(
            "https://lrclib.net/api/search?track_name=foo",
            503
        ));
        assert!(!is_expected_lyrics_service_failure(
            "https://lrclib.net/api/get?track_name=foo",
            503
        ));
        assert!(!is_expected_lyrics_service_failure(
            "https://lrclib.net/api/search?track_name=foo",
            500
        ));
    }
}
