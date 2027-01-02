use crate::model::playback_failure_category::PlaybackFailureCategory;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ClientHealthSnapshot {
    pub consecutive_failures: u32,
    pub cooldown_until_ms: Option<u64>,
    pub last_success_at_ms: Option<u64>,
    pub total_successes: u64,
    pub total_failures: u64,
}

#[derive(Debug, Default)]
struct ClientHealthState {
    preferred_client: Option<String>,
    records: HashMap<String, ClientHealthSnapshot>,
}

/// Adaptive per-client health and cooldown tracker matching Metrolist's playback strategy.
/// Promotes the most recently succeeding client and cools down failing clients (such as 403
/// CDN rejections) so subsequent tracks skip broken clients without repeating wasted retries.
pub struct ClientHealthTracker {
    state: Mutex<ClientHealthState>,
}

impl Default for ClientHealthTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ClientHealthTracker {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(ClientHealthState::default()),
        }
    }

    pub fn record_success(&self, client_name: &str, now_ms: u64) {
        let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.preferred_client = Some(client_name.to_string());
        let entry = guard.records.entry(client_name.to_string()).or_default();
        entry.consecutive_failures = 0;
        entry.cooldown_until_ms = None;
        entry.last_success_at_ms = Some(now_ms);
        entry.total_successes = entry.total_successes.saturating_add(1);
    }

    pub fn record_failure(
        &self,
        client_name: &str,
        category: PlaybackFailureCategory,
        now_ms: u64,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.preferred_client.as_deref() == Some(client_name) {
            guard.preferred_client = None;
        }
        let entry = guard.records.entry(client_name.to_string()).or_default();
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.total_failures = entry.total_failures.saturating_add(1);

        let cooldown_ms = cooldown_duration_ms(category, entry.consecutive_failures);
        if cooldown_ms > 0 {
            entry.cooldown_until_ms = Some(now_ms.saturating_add(cooldown_ms));
        }
    }

    pub fn is_cooled_down(&self, client_name: &str, now_ms: u64) -> bool {
        let guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .records
            .get(client_name)
            .and_then(|r| r.cooldown_until_ms)
            .is_some_and(|until| now_ms < until)
    }

    pub fn preferred_client(&self) -> Option<String> {
        let guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.preferred_client.clone()
    }

    pub fn snapshot(&self, client_name: &str) -> ClientHealthSnapshot {
        let guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.records.get(client_name).copied().unwrap_or_default()
    }

    /// Order candidate items into:
    /// 1) healthy items matching `preferred_client`
    /// 2) other healthy (non-cooled-down) items in base priority order
    /// 3) cooled-down items ordered by lowest failure count / earliest cooldown expiry
    pub fn order_candidates<T, F>(&self, items: &[T], now_ms: u64, client_of: F) -> Vec<T>
    where
        T: Copy,
        F: Fn(&T) -> &'static str,
    {
        let guard = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let preferred = guard.preferred_client.as_deref();

        let mut preferred_healthy = Vec::new();
        let mut other_healthy = Vec::new();
        let mut cooled_down: Vec<(u32, u64, usize, T)> = Vec::new();

        for (idx, &item) in items.iter().enumerate() {
            let client = client_of(&item);
            let record = guard.records.get(client).copied().unwrap_or_default();
            let in_cooldown = record
                .cooldown_until_ms
                .is_some_and(|until| now_ms < until);

            if in_cooldown {
                cooled_down.push((
                    record.consecutive_failures,
                    record.cooldown_until_ms.unwrap_or(u64::MAX),
                    idx,
                    item,
                ));
            } else if preferred == Some(client) {
                preferred_healthy.push(item);
            } else {
                other_healthy.push(item);
            }
        }

        cooled_down.sort_by_key(|(fails, until, idx, _)| (*fails, *until, *idx));

        preferred_healthy.extend(other_healthy);
        preferred_healthy.extend(cooled_down.into_iter().map(|(_, _, _, item)| item));
        preferred_healthy
    }
}

fn cooldown_duration_ms(category: PlaybackFailureCategory, consecutive_failures: u32) -> u64 {
    match category {
        PlaybackFailureCategory::CdnForbidden
        | PlaybackFailureCategory::Token
        | PlaybackFailureCategory::SabrAttestation
        | PlaybackFailureCategory::Playability
        | PlaybackFailureCategory::RateLimit => match consecutive_failures {
            0 => 0,
            1 => 30_000,
            2 => 120_000,
            _ => 300_000,
        },
        PlaybackFailureCategory::Timeout | PlaybackFailureCategory::Network => {
            if consecutive_failures >= 2 {
                10_000
            } else {
                0
            }
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_promotes_winner_and_deprioritizes_403_clients() {
        let tracker = ClientHealthTracker::new();
        let profiles = ["VISIONOS", "IOS", "ANDROID_VR", "ANDROID", "WEB"];

        tracker.record_failure("ANDROID_VR", PlaybackFailureCategory::CdnForbidden, 1_000);
        tracker.record_failure("IOS", PlaybackFailureCategory::CdnForbidden, 1_100);
        tracker.record_success("VISIONOS", 1_200);

        let ordered = tracker.order_candidates(&profiles, 2_000, |c| c);
        assert_eq!(
            ordered,
            vec!["VISIONOS", "ANDROID", "WEB", "ANDROID_VR", "IOS"]
        );
        assert!(tracker.is_cooled_down("ANDROID_VR", 2_000));
        assert!(!tracker.is_cooled_down("ANDROID_VR", 35_000));
    }

    #[test]
    fn preferred_client_moves_to_front_while_healthy() {
        let tracker = ClientHealthTracker::new();
        let profiles = ["VISIONOS", "IOS", "ANDROID_VR"];

        tracker.record_success("IOS", 5_000);
        assert_eq!(
            tracker.order_candidates(&profiles, 6_000, |c| c),
            vec!["IOS", "VISIONOS", "ANDROID_VR"]
        );

        tracker.record_failure("IOS", PlaybackFailureCategory::CdnForbidden, 7_000);
        assert_eq!(
            tracker.order_candidates(&profiles, 8_000, |c| c),
            vec!["VISIONOS", "ANDROID_VR", "IOS"]
        );
    }
}
