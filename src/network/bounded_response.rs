use stream_download::http::reqwest::header::HeaderMap;
use stream_download::http::reqwest::{RequestBuilder, Response};

/// Default upper cap for bounded HTTP responses (16 MiB).
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct TextResponse {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: String,
}

/// Reads the response body up to `max_bytes`.
///
/// Returns `Ok(None)` if `Content-Length` or the streamed payload exceeds `max_bytes`
/// (reading up to `max_bytes + 1` bytes so oversized chunked/lying responses are caught
/// without preallocating a full buffer), and drops the response stream immediately on exit.
pub async fn body_as_bytes_limited(
    mut response: Response,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, String> {
    if max_bytes == 0 {
        return Err("max_bytes must be positive".to_string());
    }

    if let Some(len) = response
        .headers()
        .get(stream_download::http::reqwest::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
    {
        if len > max_bytes {
            return Ok(None);
        }
    }

    let limit_plus_one = max_bytes.saturating_add(1);
    let mut buf = Vec::new();

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("Failed reading HTTP response chunk: {e}"))?
    {
        let remaining = limit_plus_one.saturating_sub(buf.len());
        if chunk.len() >= remaining {
            // Exceeded max_bytes; drop response immediately to close stream.
            return Ok(None);
        }
        buf.extend_from_slice(&chunk);
    }

    Ok(Some(buf))
}

/// Reads the response body as UTF-8 text up to `max_bytes`, returning `Ok(None)` if oversized.
pub async fn body_as_text_limited(
    response: Response,
    max_bytes: usize,
) -> Result<Option<String>, String> {
    let Some(bytes) = body_as_bytes_limited(response, max_bytes).await? else {
        return Ok(None);
    };
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Executes an HTTP request and reads up to `max_bytes` of UTF-8 text while preserving status & headers.
pub async fn send_text_limited(
    request: RequestBuilder,
    max_bytes: usize,
) -> Result<Option<TextResponse>, String> {
    let response = request
        .send()
        .await
        .map_err(|e| format!("HTTP request failed: {e}"))?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let Some(body) = body_as_text_limited(response, max_bytes).await? else {
        return Ok(None);
    };
    Ok(Some(TextResponse {
        status,
        headers,
        body,
    }))
}
