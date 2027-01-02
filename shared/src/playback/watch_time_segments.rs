pub const MIN_WATCH_TIME_SEGMENT_MS: u64 = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrainedWatchTime {
    pub start_seconds: String,
    pub end_seconds: String,
    pub segments: Vec<(u64, u64)>,
}

#[derive(Debug, Default, Clone)]
pub struct WatchTimeSegments {
    pending: Vec<(u64, u64)>,
    reported: Vec<(u64, u64)>,
    open_start_ms: Option<u64>,
    last_position_ms: u64,
}

impl WatchTimeSegments {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self) -> bool {
        self.open_start_ms.is_some()
    }

    pub fn last_known_position_ms(&self) -> u64 {
        self.last_position_ms
    }

    pub fn on_play(&mut self, position_ms: u64) {
        if self.open_start_ms.is_none() {
            self.open_start_ms = Some(position_ms);
        }
        self.last_position_ms = position_ms;
    }

    pub fn on_progress(&mut self, position_ms: u64) {
        if self.open_start_ms.is_none() || position_ms < self.last_position_ms {
            return;
        }
        self.last_position_ms = position_ms;
    }

    pub fn on_pause(&mut self, position_ms: u64) {
        self.close_at(position_ms);
    }

    pub fn on_seek(&mut self, from_position_ms: u64, to_position_ms: u64, continue_playing: bool) {
        self.close_at(from_position_ms);
        if continue_playing {
            self.open_start_ms = Some(to_position_ms);
        }
        self.last_position_ms = to_position_ms;
    }

    pub fn drain(&mut self, current_position_ms: u64, continue_playing: bool) -> Option<DrainedWatchTime> {
        if self.open_start_ms.is_some() {
            let close_pos = current_position_ms.max(self.last_position_ms);
            self.close_at(close_pos);
        }
        let merged = merge_segments(&self.pending);
        let mut emitted = Vec::new();
        for seg in merged {
            for rem in self.subtract_reported(seg) {
                if rem.1.saturating_sub(rem.0) >= MIN_WATCH_TIME_SEGMENT_MS {
                    emitted.push(rem);
                }
            }
        }
        self.pending.clear();
        if continue_playing {
            self.open_start_ms = Some(current_position_ms);
            self.last_position_ms = current_position_ms;
        }
        if emitted.is_empty() {
            return None;
        }
        let mut combined = self.reported.clone();
        combined.extend_from_slice(&emitted);
        self.reported = merge_segments(&combined);

        let start_seconds = emitted
            .iter()
            .map(|(s, _)| Self::format_seconds(*s))
            .collect::<Vec<_>>()
            .join(",");
        let end_seconds = emitted
            .iter()
            .map(|(_, e)| Self::format_seconds(*e))
            .collect::<Vec<_>>()
            .join(",");
        Some(DrainedWatchTime {
            start_seconds,
            end_seconds,
            segments: emitted,
        })
    }

    pub fn format_seconds(milliseconds: u64) -> String {
        let tenths = (milliseconds.saturating_add(50)) / 100;
        format!("{}.{}", tenths / 10, tenths % 10)
    }

    fn close_at(&mut self, position_ms: u64) {
        let Some(start) = self.open_start_ms.take() else {
            return;
        };
        let end = position_ms.max(start);
        if end > start {
            self.pending.push((start, end));
        }
        self.last_position_ms = end;
    }

    fn subtract_reported(&self, segment: (u64, u64)) -> Vec<(u64, u64)> {
        let mut remaining = vec![segment];
        for &(cov_start, cov_end) in &self.reported {
            let mut next = Vec::new();
            for (cand_start, cand_end) in remaining {
                if cov_end <= cand_start || cov_start >= cand_end {
                    next.push((cand_start, cand_end));
                } else if cov_start <= cand_start && cov_end >= cand_end {
                    // Covered completely
                } else if cov_start <= cand_start {
                    next.push((cov_end, cand_end));
                } else if cov_end >= cand_end {
                    next.push((cand_start, cov_start));
                } else {
                    next.push((cand_start, cov_start));
                    next.push((cov_end, cand_end));
                }
            }
            remaining = next;
        }
        remaining
    }
}

fn merge_segments(segments: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut sorted: Vec<(u64, u64)> = segments.iter().copied().filter(|(s, e)| e > s).collect();
    if sorted.is_empty() {
        return Vec::new();
    }
    sorted.sort_by_key(|(s, _)| *s);
    let mut merged = vec![sorted[0]];
    for (s, e) in sorted.into_iter().skip(1) {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
            } else {
                merged.push((s, e));
            }
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_and_deduplicates_reported_watch_time_segments() {
        let mut segs = WatchTimeSegments::new();
        segs.on_play(0);
        segs.on_progress(5_000);
        let first = segs.drain(5_000, true).unwrap();
        assert_eq!(first.start_seconds, "0.0");
        assert_eq!(first.end_seconds, "5.0");

        segs.on_seek(5_000, 2_000, true);
        segs.on_progress(8_000);
        let second = segs.drain(8_000, false).unwrap();
        assert_eq!(second.segments, vec![(5_000, 8_000)]);
    }
}
