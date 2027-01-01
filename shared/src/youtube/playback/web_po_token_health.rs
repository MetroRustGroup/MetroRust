use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Remembers that YouTube recently rejected web PO tokens (SABR stuck in attestation pending,
/// or 403 on a tokenized direct URL). While set, playback prefers the tokenless VISIONOS client.
pub struct WebPoTokenHealth;

impl WebPoTokenHealth {
    pub const TOKENLESS_AUDIO_CLIENT: &'static str = "VISIONOS";
    pub const TOKENLESS_AUDIO_PROFILE: &'static str = "VISIONOS__nopo";
    pub const TOKENLESS_PROGRESSIVE_CLIENT: &'static str = "IOS";
    pub const TOKENLESS_PROFILES: &'static [&'static str] =
        &[Self::TOKENLESS_AUDIO_PROFILE, "IOS__nopo"];
    const REJECTION_TTL_MS: u64 = 30 * 60_000;

    fn rejected_until_ms() -> &'static AtomicU64 {
        static REJECTED_UNTIL: AtomicU64 = AtomicU64::new(0);
        &REJECTED_UNTIL
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    pub fn record_rejection() {
        Self::record_rejection_at(Self::now_ms());
    }

    pub fn record_rejection_at(now_ms: u64) {
        Self::rejected_until_ms().store(now_ms.saturating_add(Self::REJECTION_TTL_MS), Ordering::Release);
    }

    pub fn tokens_rejected() -> bool {
        Self::tokens_rejected_at(Self::now_ms())
    }

    pub fn tokens_rejected_at(now_ms: u64) -> bool {
        now_ms < Self::rejected_until_ms().load(Ordering::Acquire)
    }

    pub fn reset() {
        Self::rejected_until_ms().store(0, Ordering::Release);
    }
}
