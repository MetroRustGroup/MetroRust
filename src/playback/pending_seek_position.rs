#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingSeekPosition {
    pub target_ms: u64,
    pub previous_position_ms: u64,
}

impl PendingSeekPosition {
    pub fn is_acknowledged(&self, position_ms: u64, rendered_position_ms: u64) -> bool {
        if self.target_ms == self.previous_position_ms {
            return true;
        }
        position_ms.abs_diff(self.target_ms) < position_ms.abs_diff(self.previous_position_ms)
            && rendered_position_ms.abs_diff(self.target_ms)
                < rendered_position_ms.abs_diff(self.previous_position_ms)
    }
}
