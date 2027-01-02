use crate::playback::automix::automix::AnalysisWait;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisJob {
    pub song_id: String,
    pub high_priority: bool,
}

pub struct MixingAnalysisQueue {
    state: Mutex<QueueInner>,
}

#[derive(Default)]
struct QueueInner {
    pending: VecDeque<AnalysisJob>,
    active: Option<String>,
    paused: Option<AnalysisWait>,
    waiting: HashMap<String, AnalysisWait>,
}

impl Default for MixingAnalysisQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl MixingAnalysisQueue {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(QueueInner::default()),
        }
    }

    pub fn enqueue(&self, song_id: impl Into<String>, high_priority: bool) {
        let id = song_id.into();
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.active.as_deref() == Some(&id) {
            return;
        }
        guard.pending.retain(|j| j.song_id != id);
        let job = AnalysisJob {
            song_id: id,
            high_priority,
        };
        if high_priority {
            guard.pending.push_front(job);
        } else {
            guard.pending.push_back(job);
        }
    }

    pub fn pop_next(&self) -> Option<AnalysisJob> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.paused.is_some() {
            return None;
        }
        let job = guard.pending.pop_front()?;
        guard.active = Some(job.song_id.clone());
        Some(job)
    }

    pub fn mark_finished(&self, song_id: &str, wait: Option<AnalysisWait>) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.active.as_deref() == Some(song_id) {
            guard.active = None;
        }
        match wait {
            Some(w) => {
                guard.waiting.insert(song_id.to_string(), w);
            }
            None => {
                guard.waiting.remove(song_id);
            }
        }
    }

    pub fn set_paused(&self, paused: Option<AnalysisWait>) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.paused = paused;
    }

    pub fn active_song(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .active
            .clone()
    }
}
