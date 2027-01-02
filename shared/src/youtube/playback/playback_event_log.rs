use crate::youtube::playback::playback_event::{
    PlaybackEvent, PlaybackEventKind, PlaybackEventLevel, format_epoch_ms_iso_utc,
};
use crate::youtube::playback::playback_event_buffer::PlaybackEventBuffer;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::error::Error;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_EVENTS: usize = 500;
const DEDUP_WINDOW_MS: u64 = 1_000;

#[derive(Clone)]
struct LastStructuredFailure {
    tag: String,
    exception_type: String,
    error_hash: u64,
    timestamp_ms: u64,
}

pub struct PlaybackEventLog {
    describe_playback_error: bool,
    next_id: AtomicU64,
    buffer: Mutex<PlaybackEventBuffer>,
    last_structured_failure: Mutex<Option<LastStructuredFailure>>,
}

impl PlaybackEventLog {
    pub fn new(describe_playback_error: bool) -> Self {
        Self {
            describe_playback_error,
            next_id: AtomicU64::new(1),
            buffer: Mutex::new(PlaybackEventBuffer::new(MAX_EVENTS)),
            last_structured_failure: Mutex::new(None),
        }
    }

    pub fn debug(
        &self,
        kind: PlaybackEventKind,
        message: &str,
        video_id: Option<&str>,
        details: BTreeMap<String, String>,
    ) {
        self.record(
            PlaybackEventLevel::Debug,
            kind,
            message,
            video_id,
            None,
            None,
            details,
            None,
        );
    }

    pub fn info(
        &self,
        kind: PlaybackEventKind,
        message: &str,
        video_id: Option<&str>,
        details: BTreeMap<String, String>,
    ) {
        self.record(
            PlaybackEventLevel::Info,
            kind,
            message,
            video_id,
            None,
            None,
            details,
            None,
        );
    }

    pub fn warn(
        &self,
        kind: PlaybackEventKind,
        message: &str,
        video_id: Option<&str>,
        details: BTreeMap<String, String>,
        error: Option<&(dyn Error + 'static)>,
    ) {
        self.record(
            PlaybackEventLevel::Warn,
            kind,
            message,
            video_id,
            None,
            None,
            details,
            error,
        );
    }

    pub fn error(
        &self,
        kind: PlaybackEventKind,
        tag: &str,
        message: &str,
        error: Option<&(dyn Error + 'static)>,
    ) {
        let now = now_epoch_ms();
        if let Some(err) = error {
            let err_type = short_error_type(err);
            let err_hash = simple_hash(&err.to_string());
            if let Ok(mut g) = self.last_structured_failure.lock() {
                *g = Some(LastStructuredFailure {
                    tag: tag.to_string(),
                    exception_type: err_type,
                    error_hash: err_hash,
                    timestamp_ms: now,
                });
            }
        }
        let mut details = BTreeMap::new();
        details.insert("tag".to_string(), tag.to_string());
        self.record(
            PlaybackEventLevel::Error,
            kind,
            message,
            None,
            None,
            None,
            details,
            error,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        level: PlaybackEventLevel,
        kind: PlaybackEventKind,
        message: &str,
        video_id: Option<&str>,
        client_name: Option<&str>,
        profile_id: Option<&str>,
        details: BTreeMap<String, String>,
        error: Option<&(dyn Error + 'static)>,
    ) {
        let mut merged_msg = redact_diagnostic_text(message);
        let mut safe_details = BTreeMap::new();
        for (k, v) in details {
            safe_details.insert(k, redact_diagnostic_text(&v));
        }

        if let Some(err) = error {
            let desc = if self.describe_playback_error {
                redact_diagnostic_text(&err.to_string())
            } else {
                short_error_type(err)
            };
            if !desc.is_empty() && !merged_msg.contains(&desc) {
                if !merged_msg.is_empty() {
                    merged_msg.push_str(": ");
                }
                merged_msg.push_str(&desc);
            }
            safe_details.insert("errorType".to_string(), short_error_type(err));
            let causes = cause_chain_summary(err);
            if !causes.is_empty() {
                safe_details.insert("causes".to_string(), causes.join(" -> "));
            }
        }

        let evt = PlaybackEvent {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            timestamp_ms: now_epoch_ms(),
            level,
            kind,
            message: merged_msg,
            video_id: video_id.map(ToString::to_string),
            client_name: client_name.map(ToString::to_string),
            profile_id: profile_id.map(ToString::to_string),
            details: safe_details,
        };

        if let Ok(mut buf) = self.buffer.lock() {
            buf.push(evt);
        }
    }

    pub fn capture_application_failure(
        &self,
        level: PlaybackEventLevel,
        tag: &str,
        message: &str,
        error: Option<&(dyn Error + 'static)>,
    ) {
        if !matches!(level, PlaybackEventLevel::Warn | PlaybackEventLevel::Error) {
            return;
        }
        let prev = self
            .last_structured_failure
            .lock()
            .ok()
            .and_then(|mut g| g.take());

        let now = now_epoch_ms();
        if let (Some(prev), Some(err)) = (prev, error) {
            let err_type = short_error_type(err);
            let err_hash = simple_hash(&err.to_string());
            if prev.tag == tag
                && prev.exception_type == err_type
                && prev.error_hash == err_hash
                && now.saturating_sub(prev.timestamp_ms) <= DEDUP_WINDOW_MS
            {
                return;
            }
        }

        let mut details = BTreeMap::new();
        details.insert("tag".to_string(), tag.to_string());
        if let Some(err) = error {
            let causes = cause_chain_summary(err);
            if !causes.is_empty() {
                details.insert("causeTypes".to_string(), causes.join(","));
            }
        }
        self.record(
            level,
            PlaybackEventKind::Other,
            message,
            None,
            None,
            None,
            details,
            None,
        );
    }

    pub fn capture_yt_logger(
        &self,
        level: PlaybackEventLevel,
        tag: &str,
        message: &str,
        mut details: BTreeMap<String, String>,
    ) {
        let kind = kind_for_yt_tag(tag);
        let client_name = details.remove("client");
        details.insert("tag".to_string(), tag.to_string());
        self.record(
            level,
            kind,
            message,
            None,
            client_name.as_deref(),
            None,
            details,
            None,
        );
    }

    pub fn snapshot(&self) -> Vec<PlaybackEvent> {
        self.buffer
            .lock()
            .map(|b| b.snapshot())
            .unwrap_or_default()
    }

    pub fn export_text(&self, max_chars: usize) -> String {
        let snap = self.snapshot();
        let header = format!(
            "MetroRust Playback Event Log\nexported={}\nevents={}\n{}\n\n",
            format_epoch_ms_iso_utc(now_epoch_ms()),
            snap.len(),
            playback_environment_snapshot(),
        );
        if max_chars <= header.len() {
            return header.chars().take(max_chars).collect();
        }

        const OMITTED_MARKER: &str = "--- older events omitted ---\n";
        let budget = max_chars - header.len();
        let mut kept: VecDeque<String> = VecDeque::new();
        let mut kept_len = 0usize;
        let mut omitted = false;

        for evt in snap.iter().rev() {
            let line = format!("{}\n\n", evt.to_log_line());
            let marker_reserve = if omitted { OMITTED_MARKER.len() } else { 0 };
            if kept_len + line.len() + marker_reserve <= budget {
                kept_len += line.len();
                kept.push_front(line);
            } else {
                omitted = true;
                break;
            }
        }

        while omitted && kept_len + OMITTED_MARKER.len() > budget {
            if let Some(dropped) = kept.pop_front() {
                kept_len = kept_len.saturating_sub(dropped.len());
            } else {
                break;
            }
        }

        let mut out = header;
        if omitted && OMITTED_MARKER.len() <= budget {
            out.push_str(OMITTED_MARKER);
        }
        for entry in kept {
            out.push_str(&entry);
        }
        out
    }
}

pub fn kind_for_yt_tag(tag: &str) -> PlaybackEventKind {
    let lower = tag.to_ascii_lowercase();
    if lower.contains("sabr") {
        PlaybackEventKind::Sabr
    } else if lower.contains("token") || lower.contains("botguard") {
        PlaybackEventKind::Token
    } else if lower.contains("cipher") || lower.contains("ejs") || lower.contains("playerconfig") {
        PlaybackEventKind::Cipher
    } else if lower.contains("streamresolver")
        || lower.contains("innertubeextractor")
        || lower.contains("ytconfig")
    {
        PlaybackEventKind::Resolve
    } else if lower.contains("playerclient") || tag.eq_ignore_ascii_case("InnerTube") {
        PlaybackEventKind::Client
    } else if lower.contains("musicvideo") || lower.contains("player") {
        PlaybackEventKind::Player
    } else {
        PlaybackEventKind::Trace
    }
}

pub fn redact_diagnostic_text(input: &str) -> String {
    let mut out = input.to_string();
    for secret_key in ["cookie=", "authorization=", "token=", "po_token=", "key="] {
        if let Some(idx) = out.to_ascii_lowercase().find(secret_key) {
            let start = idx + secret_key.len();
            let end = out[start..]
                .find(['&', ' ', ';', '\n'])
                .map(|i| start + i)
                .unwrap_or(out.len());
            out.replace_range(start..end, "[REDACTED]");
        }
    }
    out
}

fn playback_environment_snapshot() -> String {
    format!(
        "os={} arch={} version={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        env!("CARGO_PKG_VERSION")
    )
}

fn cause_chain_summary(err: &(dyn Error + 'static)) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut cur: Option<&(dyn Error + 'static)> = Some(err);
    while let Some(e) = cur {
        let ptr = (e as *const dyn Error) as *const ();
        if !seen.insert(ptr) || out.len() >= 5 {
            break;
        }
        let t = short_error_type(e);
        if !out.contains(&t) {
            out.push(t);
        }
        cur = e.source();
    }
    out
}

fn short_error_type(err: &(dyn Error + 'static)) -> String {
    let msg = err.to_string();
    msg.split(':').next().unwrap_or("Error").trim().to_string()
}

fn simple_hash(s: &str) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl crate::network::http_failure_log::HttpEventLogger for PlaybackEventLog {
    fn log_network_error(&self, tag: &str, message: &str, error: Option<&(dyn Error + 'static)>) {
        self.error(PlaybackEventKind::Network, tag, message, error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yt_tag_classification_and_bounded_export() {
        assert_eq!(kind_for_yt_tag("SabrFetcher"), PlaybackEventKind::Sabr);
        assert_eq!(kind_for_yt_tag("BotGuard"), PlaybackEventKind::Token);
        assert_eq!(kind_for_yt_tag("InnerTube"), PlaybackEventKind::Client);

        let log = PlaybackEventLog::new(true);
        for i in 0..10 {
            log.info(
                PlaybackEventKind::Queue,
                &format!("Event {i}"),
                None,
                BTreeMap::new(),
            );
        }
        let exported = log.export_text(220);
        assert!(exported.len() <= 220);
        assert!(exported.contains("--- older events omitted ---"));
    }
}
