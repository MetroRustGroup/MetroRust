#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaybackFailureCategory {
    CdnForbidden,
    Token,
    UrlExpired,
    Decoder,
    SabrProtocol,
    SabrAttestation,
    Timeout,
    RateLimit,
    Network,
    Renderer,
    Playability,
    Unavailable,
    Unknown,
}

impl PlaybackFailureCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CdnForbidden => "CDN_FORBIDDEN",
            Self::Token => "TOKEN",
            Self::UrlExpired => "URL_EXPIRED",
            Self::Decoder => "DECODER",
            Self::SabrProtocol => "SABR_PROTOCOL",
            Self::SabrAttestation => "SABR_ATTESTATION",
            Self::Timeout => "TIMEOUT",
            Self::RateLimit => "RATE_LIMIT",
            Self::Network => "NETWORK",
            Self::Renderer => "RENDERER",
            Self::Playability => "PLAYABILITY",
            Self::Unavailable => "UNAVAILABLE",
            Self::Unknown => "UNKNOWN",
        }
    }
}

pub struct PlaybackFailureClassifier;

impl PlaybackFailureClassifier {
    pub fn from_http_status(status: u16) -> PlaybackFailureCategory {
        match status {
            401 | 407 => PlaybackFailureCategory::Token,
            403 => PlaybackFailureCategory::CdnForbidden,
            404 | 410 => PlaybackFailureCategory::UrlExpired,
            408 => PlaybackFailureCategory::Timeout,
            425 => PlaybackFailureCategory::Network,
            429 => PlaybackFailureCategory::RateLimit,
            500..=599 => PlaybackFailureCategory::Network,
            _ => PlaybackFailureCategory::Unknown,
        }
    }

    pub fn from_message(message: &str) -> PlaybackFailureCategory {
        if let Some(status) = extract_http_status(message) {
            let cat = Self::from_http_status(status);
            if cat != PlaybackFailureCategory::Unknown {
                return cat;
            }
        }
        let lower = message.to_ascii_lowercase();
        if lower.contains("sabr") && lower.contains("attestation") {
            PlaybackFailureCategory::SabrAttestation
        } else if lower.contains("sabr") {
            PlaybackFailureCategory::SabrProtocol
        } else if lower.contains("timeout") || lower.contains("timed out") {
            PlaybackFailureCategory::Timeout
        } else if lower.contains("forbidden") || lower.contains("403") {
            PlaybackFailureCategory::CdnForbidden
        } else if lower.contains("expired") || lower.contains("410") {
            PlaybackFailureCategory::UrlExpired
        } else if lower.contains("decoder") || lower.contains("decode") || lower.contains("codec") {
            PlaybackFailureCategory::Decoder
        } else if lower.contains("renderer") || lower.contains("audio device") {
            PlaybackFailureCategory::Renderer
        } else if lower.contains("unavailable") || lower.contains("removed") || lower.contains("private") {
            PlaybackFailureCategory::Unavailable
        } else if lower.contains("unplayable") || lower.contains("login required") {
            PlaybackFailureCategory::Playability
        } else if lower.contains("rate limit") || lower.contains("too many requests") {
            PlaybackFailureCategory::RateLimit
        } else if lower.contains("connect")
            || lower.contains("dns")
            || lower.contains("network")
            || lower.contains("socket")
            || lower.contains("broken pipe")
            || lower.contains("connection reset")
            || lower.contains("unexpected eof")
            || lower.contains("host")
        {
            PlaybackFailureCategory::Network
        } else {
            PlaybackFailureCategory::Unknown
        }
    }
}

/// Extracts a 3-digit HTTP status code (e.g. `"HTTP stream status 403 Forbidden"`) from an error message.
pub fn extract_http_status(message: &str) -> Option<u16> {
    let bytes = message.as_bytes();
    let mut i = 0;
    while i + 3 <= bytes.len() {
        if bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
        {
            let before_ok = i == 0 || !bytes[i - 1].is_ascii_digit();
            let after_ok = i + 3 == bytes.len() || !bytes[i + 3].is_ascii_digit();
            if before_ok && after_ok {
                if let Ok(code) = message[i..i + 3].parse::<u16>()
                    && (400..=599).contains(&code)
                {
                    return Some(code);
                }
            }
        }
        i += 1;
    }
    None
}
