use crate::playback::playback_failure::PlaybackFailure;
use crate::playback::playback_failure_category::PlaybackFailureCategory;

pub const INTERRUPTED_STALL_LIMIT_MS: u64 = 600_000;
pub const START_STALL_LIMIT_MS: u64 = 120_000;
pub const RESUMED_MS: u64 = 10_000;
pub const RESUME_STALL_MS: u64 = 1_000;
pub const MIN_ADVANCE_MS: u64 = 25;

pub struct PlaybackNetworkRecovery;

impl PlaybackNetworkRecovery {
    pub fn handles_category(category: PlaybackFailureCategory) -> bool {
        matches!(
            category,
            PlaybackFailureCategory::Network | PlaybackFailureCategory::Timeout
        )
    }

    pub fn handles_failure(
        failure: &PlaybackFailure,
        preparation_category: PlaybackFailureCategory,
    ) -> bool {
        Self::handles_category(preparation_category)
            || (failure.is_media_source_failure && Self::handles_category(failure.category))
    }

    pub fn next_backoff_ms(current_backoff_ms: u64) -> u64 {
        current_backoff_ms.saturating_mul(2).min(10_000)
    }
}
