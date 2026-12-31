use crate::youtube::playback::playback_event::PlaybackEvent;
use std::collections::VecDeque;

pub struct PlaybackEventBuffer {
    max_events: usize,
    events: VecDeque<PlaybackEvent>,
}

impl PlaybackEventBuffer {
    pub fn new(max_events: usize) -> Self {
        Self {
            max_events: max_events.max(1),
            events: VecDeque::with_capacity(max_events.min(512)),
        }
    }

    pub fn push(&mut self, event: PlaybackEvent) {
        if self.events.len() >= self.max_events {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    pub fn snapshot(&self) -> Vec<PlaybackEvent> {
        self.events.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}
