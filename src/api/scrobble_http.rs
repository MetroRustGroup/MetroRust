use crate::api::scrobble_api_exception::ScrobbleFailureDisposition;
use std::collections::BTreeMap;

pub fn scrobble_status_disposition(status_code: u16) -> ScrobbleFailureDisposition {
    match status_code {
        401 | 403 => ScrobbleFailureDisposition::Authentication,
        408 | 425 | 429 | 500..=599 => ScrobbleFailureDisposition::Retry,
        _ => ScrobbleFailureDisposition::Permanent,
    }
}

pub fn parse_retry_after(value: Option<&str>) -> Option<u64> {
    let text = value?.trim();
    if text.is_empty() {
        return None;
    }
    text.parse::<u64>().ok().map(|s| s.saturating_mul(1_000))
}

pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", byte));
            }
        }
    }
    out
}

pub fn encode_form_params(params: &BTreeMap<String, String>) -> String {
    params
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}
