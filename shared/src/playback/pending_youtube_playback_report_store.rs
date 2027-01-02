use crate::storage::{app_cache_dir, enqueue_atomic_write};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

pub const MAX_PENDING_REPORTS: usize = 1_000;
pub const MAX_PENDING_PINGS: usize = 50_000;
const BASE_RETRY_MS: u64 = 30_000;
const MAX_RETRY_MS: u64 = 60 * 60 * 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PendingYouTubePlaybackPing {
    Start {
        offset_ms: u64,
        current_media_time_ms: u64,
    },
    Watchtime {
        offset_ms: u64,
        start_seconds: String,
        end_seconds: String,
        current_media_time_ms: u64,
        real_time_ms: u64,
        #[serde(rename = "final")]
        is_final: bool,
        segments: Vec<(u64, u64)>,
    },
}

impl PendingYouTubePlaybackPing {
    pub fn offset_ms(&self) -> u64 {
        match self {
            Self::Start { offset_ms, .. } | Self::Watchtime { offset_ms, .. } => *offset_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingYouTubePlaybackReport {
    pub id: String,
    pub account_key: String,
    pub video_id: String,
    pub client_playback_nonce: String,
    pub format: Option<i32>,
    pub pings: Vec<PendingYouTubePlaybackPing>,
    pub last_acknowledged_offset_ms: u64,
    pub attempt_count: u32,
    pub next_attempt_at_ms: u64,
}

impl PendingYouTubePlaybackReport {
    pub fn next_attempt(&self, now_ms: u64) -> Self {
        let attempts = self.attempt_count.saturating_add(1);
        let shift = attempts.saturating_sub(1).min(6);
        let backoff = (BASE_RETRY_MS.saturating_mul(1u64 << shift)).min(MAX_RETRY_MS);
        let mut copy = self.clone();
        copy.attempt_count = attempts;
        copy.next_attempt_at_ms = now_ms.saturating_add(backoff);
        copy
    }
}

struct StoreState {
    generation: u64,
    entries: Vec<PendingYouTubePlaybackReport>,
}

fn store_path() -> PathBuf {
    app_cache_dir().join("pending_youtube_playback_reports.json")
}

fn load_entries() -> Vec<PendingYouTubePlaybackReport> {
    let Ok(raw) = fs::read_to_string(store_path()) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn enqueue_snapshot(encoded: Option<Vec<u8>>) {
    if let Some(bytes) = encoded {
        enqueue_atomic_write(store_path(), bytes);
    }
}

pub struct PendingYouTubePlaybackReportStore {
    inner: Mutex<StoreState>,
}

impl Default for PendingYouTubePlaybackReportStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PendingYouTubePlaybackReportStore {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(StoreState {
                generation: 0,
                entries: load_entries(),
            }),
        }
    }

    pub fn generation(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .generation
    }

    pub fn all(&self) -> Vec<PendingYouTubePlaybackReport> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entries
            .clone()
    }

    pub fn append(
        &self,
        report: PendingYouTubePlaybackReport,
        ping: PendingYouTubePlaybackPing,
        expected_generation: u64,
        replaced_report_ids: &HashSet<String>,
    ) -> bool {
        let (result, encoded) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if expected_generation != guard.generation {
                return false;
            }
            let prev_len = guard.entries.len();
            guard.entries.retain(|e| {
                !(e.id != report.id
                    && replaced_report_ids.contains(&e.id)
                    && e.account_key == report.account_key)
            });
            let total_pings: usize = guard.entries.iter().map(|e| e.pings.len()).sum();

            if let Some(pos) = guard.entries.iter().position(|e| e.id == report.id) {
                if guard.entries[pos].pings.contains(&ping) {
                    let encoded = (guard.entries.len() != prev_len)
                        .then(|| serde_json::to_vec(&guard.entries).ok())
                        .flatten();
                    (true, encoded)
                } else if total_pings >= MAX_PENDING_PINGS {
                    (false, None)
                } else {
                    let mut updated = guard.entries.remove(pos);
                    updated.pings.push(ping);
                    guard.entries.push(updated);
                    (true, serde_json::to_vec(&guard.entries).ok())
                }
            } else if guard.entries.len() >= MAX_PENDING_REPORTS
                || total_pings >= MAX_PENDING_PINGS
            {
                (false, None)
            } else {
                let mut new_report = report;
                new_report.pings = vec![ping];
                guard.entries.push(new_report);
                (true, serde_json::to_vec(&guard.entries).ok())
            }
        };
        enqueue_snapshot(encoded);
        result
    }

    pub fn upsert(&self, report: PendingYouTubePlaybackReport) {
        let encoded = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !guard.entries.iter().any(|e| e.id == report.id)
                && guard.entries.len() >= MAX_PENDING_REPORTS
            {
                return;
            }
            guard.entries.retain(|e| e.id != report.id);
            guard.entries.push(report);
            serde_json::to_vec(&guard.entries).ok()
        };
        enqueue_snapshot(encoded);
    }

    pub fn mark_retry(&self, id: &str, now_ms: u64) {
        let encoded = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for entry in &mut guard.entries {
                if entry.id == id {
                    *entry = entry.next_attempt(now_ms);
                }
            }
            serde_json::to_vec(&guard.entries).ok()
        };
        enqueue_snapshot(encoded);
    }

    pub fn remove_all(&self, ids: &HashSet<String>, expected_generation: u64) {
        if ids.is_empty() {
            return;
        }
        let encoded = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if expected_generation != guard.generation {
                return;
            }
            guard.entries.retain(|e| !ids.contains(&e.id));
            serde_json::to_vec(&guard.entries).ok()
        };
        enqueue_snapshot(encoded);
    }

    pub fn remove_ping(&self, id: &str, ping: &PendingYouTubePlaybackPing, retain_empty: bool) {
        let encoded = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut next = Vec::with_capacity(guard.entries.len());
            for mut report in guard.entries.drain(..) {
                if report.id != id {
                    next.push(report);
                    continue;
                }
                if let Some(idx) = report.pings.iter().position(|p| p == ping) {
                    report.pings.remove(idx);
                }
                report.last_acknowledged_offset_ms = ping.offset_ms();
                if !report.pings.is_empty() || retain_empty {
                    next.push(report);
                }
            }
            guard.entries = next;
            serde_json::to_vec(&guard.entries).ok()
        };
        enqueue_snapshot(encoded);
    }

    pub fn clear(&self) {
        let encoded = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.generation = guard.generation.saturating_add(1);
            guard.entries.clear();
            serde_json::to_vec(&guard.entries).ok()
        };
        enqueue_snapshot(encoded);
    }
}
