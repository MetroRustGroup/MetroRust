use crate::playback::sponsorblock::sponsor_block::{SponsorBlockSegment, skip_target};

#[derive(Debug, Default)]
pub struct SponsorBlockPlaybackTracker {
    video_id: Option<String>,
    segments: Vec<SponsorBlockSegment>,
    pending_target_ms: Option<u64>,
}

impl SponsorBlockPlaybackTracker {
    pub fn set_segments(&mut self, video_id: Option<String>, segments: Vec<SponsorBlockSegment>) {
        self.video_id = video_id;
        self.segments = segments;
        self.pending_target_ms = None;
    }

    pub fn segment_starts(&self) -> Vec<u64> {
        self.segments.iter().map(|s| s.start_ms).collect()
    }

    /// Returns a target timestamp (ms) to seek past if `position_ms` falls inside a skip segment.
    pub fn check_skip(
        &mut self,
        video_id: &str,
        position_ms: u64,
        duration_ms: u64,
        is_playing: bool,
        can_seek: bool,
    ) -> Option<u64> {
        if self.video_id.as_deref() != Some(video_id) || self.segments.is_empty() {
            return None;
        }
        let target = skip_target(&self.segments, position_ms, duration_ms);
        if target.is_none() {
            self.pending_target_ms = None;
        }
        if is_playing && can_seek {
            if let Some(t) = target {
                if self.pending_target_ms != Some(t) {
                    self.pending_target_ms = Some(t);
                    return Some(t);
                }
            }
        }
        None
    }
}
