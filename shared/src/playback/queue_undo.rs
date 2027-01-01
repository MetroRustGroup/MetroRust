use crate::playback::music_queue::{MusicQueueSnapshot, QueueRemoval};
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct QueueUndo {
    pub before: MusicQueueSnapshot,
    pub after: MusicQueueSnapshot,
    pub removals: Vec<QueueRemoval>,
    pub session_id: Option<String>,
    pub queue_revision: Option<String>,
}

impl QueueUndo {
    pub fn single(
        before: MusicQueueSnapshot,
        after: MusicQueueSnapshot,
        removal: QueueRemoval,
        session_id: Option<String>,
        queue_revision: Option<String>,
    ) -> Self {
        Self {
            before,
            after,
            removals: vec![removal],
            session_id,
            queue_revision,
        }
    }

    pub fn is_current(
        &self,
        queue: &MusicQueueSnapshot,
        session_id: Option<&str>,
        current_revision: Option<&str>,
    ) -> bool {
        if self.session_id.as_deref() != session_id {
            return false;
        }
        if self.after.current_index != queue.current_index {
            return false;
        }
        if session_id.is_none() {
            &self.after == queue
        } else {
            self.queue_revision.as_deref() == current_revision
        }
    }

    pub fn original_removal_indices(&self) -> Vec<usize> {
        let mut tracked: Vec<usize> = (0..self.before.displayed_items.len()).collect();
        let mut removed = BTreeSet::new();

        for batch in &self.removals {
            let mut indices: Vec<usize> = batch.items.iter().map(|i| i.index).collect();
            indices.sort_unstable_by(|a, b| b.cmp(a));
            for idx in indices {
                if idx < tracked.len() {
                    let orig = tracked.remove(idx);
                    removed.insert(orig);
                }
            }
        }
        removed.into_iter().collect()
    }

    pub fn append(
        current: Option<Self>,
        before: MusicQueueSnapshot,
        after: MusicQueueSnapshot,
        removal: QueueRemoval,
        session_id: Option<String>,
        current_revision: Option<String>,
        new_revision: Option<String>,
    ) -> Self {
        if let Some(mut existing) = current {
            if existing.is_current(&before, session_id.as_deref(), current_revision.as_deref()) {
                existing.removals.push(removal);
                existing.after = after;
                existing.queue_revision = new_revision;
                return existing;
            }
        }
        Self::single(before, after, removal, session_id, new_revision)
    }
}
