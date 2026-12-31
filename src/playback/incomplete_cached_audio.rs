pub const CACHED_AUDIO_PROFILE_ID: &str = "cached-audio";
const CACHED_AUDIO_END_TOLERANCE_MS: i64 = 5_000;

/// Detects a truncated cached audio file that stopped playing well before container & metadata duration.
pub fn cached_audio_ended_early(
    position_ms: i64,
    container_duration_ms: i64,
    song_duration_ms: Option<i64>,
) -> bool {
    let before = |duration_ms: i64| {
        position_ms < duration_ms - CACHED_AUDIO_END_TOLERANCE_MS.max(duration_ms / 50)
    };
    position_ms >= 0
        && container_duration_ms > 0
        && before(container_duration_ms)
        && song_duration_ms.is_none_or(|d| d <= 0 || before(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_truncated_cached_audio_respecting_tolerance() {
        assert!(cached_audio_ended_early(45_000, 180_000, Some(180_000)));
        assert!(!cached_audio_ended_early(178_000, 180_000, Some(180_000)));
        assert!(!cached_audio_ended_early(120_000, 180_000, Some(120_000)));
    }
}
