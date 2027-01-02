use crate::playback::playback_failure_category::PlaybackFailureCategory;
use crate::storage::app_cache_dir;
use crate::youtube::playback::stream_resolve_exception::StreamDiagnostics;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

pub const REPORT_EVERY_LAUNCHES: u32 = 5;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedClientStats {
    launches: u32,
    counts: HashMap<String, HashMap<String, u64>>,
}

fn stats_path() -> PathBuf {
    app_cache_dir().join("playback_client_stats.json")
}

fn load_stats() -> PersistedClientStats {
    let Ok(raw) = fs::read_to_string(stats_path()) else {
        return PersistedClientStats::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_stats(stats: &PersistedClientStats) {
    let path = stats_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(stats) {
        let _ = fs::write(path, json);
    }
}

pub struct PlaybackClientStats {
    inner: Mutex<PersistedClientStats>,
}

impl Default for PlaybackClientStats {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackClientStats {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(load_stats()),
        }
    }

    pub fn record_attempts(&self, diagnostics: Option<&StreamDiagnostics>) {
        let Some(diag) = diagnostics else {
            return;
        };
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut changed = false;
        for attempt in &diag.attempts {
            let Some(bucket) = attempt_bucket(&attempt.outcome) else {
                continue;
            };
            let Some(profile) = attempt.profile_id.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let entry = guard.counts.entry(profile.to_string()).or_default();
            *entry.entry(format!("attempt.{bucket}")).or_insert(0) += 1;
            changed = true;
        }
        if changed {
            save_stats(&guard);
        }
    }

    pub fn record_playback(
        &self,
        profile_id: Option<&str>,
        failure: Option<PlaybackFailureCategory>,
    ) {
        let Some(profile) = profile_id.filter(|s| !s.is_empty()) else {
            return;
        };
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let counter = match failure {
            Some(cat) => format!("play.fail.{}", cat.as_str().to_ascii_lowercase()),
            None => "play.ok".to_string(),
        };
        let entry = guard.counts.entry(profile.to_string()).or_default();
        *entry.entry(counter).or_insert(0) += 1;
        save_stats(&guard);
    }

    pub fn take_report_on_launch(&self) -> Option<HashMap<String, HashMap<String, u64>>> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.launches = guard.launches.saturating_add(1);
        if guard.launches < REPORT_EVERY_LAUNCHES {
            save_stats(&guard);
            return None;
        }
        guard.launches = 0;
        let report = std::mem::take(&mut guard.counts);
        save_stats(&guard);
        (!report.is_empty()).then_some(report)
    }
}

fn attempt_bucket(outcome: &str) -> Option<&'static str> {
    if outcome == "playable_response" {
        Some("playable_response")
    } else if outcome == "no_playable_response" {
        Some("no_playable_response")
    } else if outcome == "po_token_unavailable" {
        Some("po_token_unavailable")
    } else if outcome == "request_budget_exhausted" {
        Some("request_budget_exhausted")
    } else if outcome.starts_with("selection:") {
        None
    } else if outcome.starts_with("playability:") {
        Some("playability")
    } else if outcome.starts_with("request:") {
        Some("request_failure")
    } else if outcome.starts_with("transport:") {
        Some("transport")
    } else {
        Some("other")
    }
}
