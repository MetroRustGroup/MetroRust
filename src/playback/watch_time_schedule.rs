#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchTimeSchedule {
    scheduled_offsets_ms: Vec<u64>,
    default_interval_ms: Option<u64>,
}

impl WatchTimeSchedule {
    pub fn new(scheduled_seconds: Option<&[u32]>, default_interval_seconds: Option<u32>) -> Self {
        let mut offsets: Vec<u64> = scheduled_seconds
            .unwrap_or(&[])
            .iter()
            .copied()
            .filter(|&s| s > 0)
            .map(|s| (s as u64) * 1_000)
            .collect();
        offsets.sort_unstable();
        offsets.dedup();
        Self {
            scheduled_offsets_ms: offsets,
            default_interval_ms: default_interval_seconds
                .filter(|&s| s > 0)
                .map(|s| (s as u64) * 1_000),
        }
    }

    pub fn flush_offset_ms(&self, index: usize) -> Option<u64> {
        if index < self.scheduled_offsets_ms.len() {
            return Some(self.scheduled_offsets_ms[index]);
        }
        let interval = self.default_interval_ms?;
        let base = self.scheduled_offsets_ms.last().copied().unwrap_or(0);
        let extra_steps = (index - self.scheduled_offsets_ms.len() + 1) as u64;
        Some(base.saturating_add(extra_steps.saturating_mul(interval)))
    }
}
