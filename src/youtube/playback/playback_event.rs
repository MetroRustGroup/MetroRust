use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlaybackEventLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl PlaybackEventLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaybackEventKind {
    Resolve,
    Client,
    Stream,
    Sabr,
    Player,
    Queue,
    Recovery,
    Token,
    Cipher,
    Trace,
    Network,
    Import,
    Sync,
    Other,
}

impl PlaybackEventKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Resolve => "RESOLVE",
            Self::Client => "CLIENT",
            Self::Stream => "STREAM",
            Self::Sabr => "SABR",
            Self::Player => "PLAYER",
            Self::Queue => "QUEUE",
            Self::Recovery => "RECOVERY",
            Self::Token => "TOKEN",
            Self::Cipher => "CIPHER",
            Self::Trace => "TRACE",
            Self::Network => "NETWORK",
            Self::Import => "IMPORT",
            Self::Sync => "SYNC",
            Self::Other => "OTHER",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackEvent {
    pub id: u64,
    pub timestamp_ms: u64,
    pub level: PlaybackEventLevel,
    pub kind: PlaybackEventKind,
    pub message: String,
    pub video_id: Option<String>,
    pub client_name: Option<String>,
    pub profile_id: Option<String>,
    pub details: BTreeMap<String, String>,
}

/// Converts epoch milliseconds to an ISO-8601 UTC string (e.g. `2026-12-31T15:00:00.123Z`).
pub fn format_epoch_ms_iso_utc(epoch_ms: u64) -> String {
    let total_secs = (epoch_ms / 1000) as i64;
    let ms = epoch_ms % 1000;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let sec = secs_of_day % 60;

    // Civil-from-days algorithm (Howard Hinnant)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}.{ms:03}Z")
}

pub fn format_playback_log_details(details: &BTreeMap<String, String>) -> String {
    details
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl PlaybackEvent {
    pub fn to_log_line(&self) -> String {
        let mut tags = vec![
            format_epoch_ms_iso_utc(self.timestamp_ms),
            self.level.as_str().to_string(),
            self.kind.as_str().to_string(),
        ];
        if let Some(vid) = &self.video_id {
            tags.push(format!("video={vid}"));
        }
        if let Some(client) = &self.client_name {
            tags.push(format!("client={client}"));
        }
        if let Some(prof) = &self.profile_id {
            tags.push(format!("profile={prof}"));
        }

        let mut out = format!("{}\n  {}", tags.join(" "), self.message);
        if !self.details.is_empty() {
            out.push_str("\n  ");
            out.push_str(&format_playback_log_details(&self.details));
        }
        out
    }
}

impl fmt::Display for PlaybackEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_log_line())
    }
}
