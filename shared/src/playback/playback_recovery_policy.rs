use crate::playback::playback_failure::PlaybackFailure;
use crate::playback::playback_failure_category::PlaybackFailureCategory;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackRecoveryAction {
    None,
    RetrySameUrl,
    RefreshUrl,
    InvalidateNetwork,
    RefreshToken,
    RetryClient,
    ReloadPlayerConfig,
    RebuildRenderer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackRecoveryBudget {
    pub requests_remaining: i32,
    pub attempts_remaining: i32,
    pub deadline_at_ms: u64,
    pub last_failure_position_ms: Option<u64>,
    pub last_failure_at_ms: Option<u64>,
    pub same_url_retried: bool,
    pub url_refreshes_remaining: i32,
    pub player_config_reloaded: bool,
}

impl PlaybackRecoveryBudget {
    pub const URL_REFRESHES: i32 = 4;
    pub const WINDOW_MS: u64 = 60_000;

    pub fn starting(now_ms: u64) -> Self {
        Self {
            requests_remaining: 4,
            attempts_remaining: 6,
            deadline_at_ms: now_ms.saturating_add(Self::WINDOW_MS),
            last_failure_position_ms: None,
            last_failure_at_ms: None,
            same_url_retried: false,
            url_refreshes_remaining: Self::URL_REFRESHES,
            player_config_reloaded: false,
        }
    }

    pub fn can_start(&self, now_ms: u64) -> bool {
        self.requests_remaining > 0 && self.attempts_remaining > 0 && now_ms < self.deadline_at_ms
    }

    pub fn for_playback_failure(
        self,
        position_ms: u64,
        now_ms: u64,
        category: PlaybackFailureCategory,
        during_recovery: bool,
    ) -> Self {
        if PlaybackRecoveryPolicy::requires_fresh_url(category) && self.url_refreshes_remaining > 0 {
            return Self {
                requests_remaining: self.requests_remaining.max(self.url_refreshes_remaining),
                attempts_remaining: self.attempts_remaining.max(self.url_refreshes_remaining),
                deadline_at_ms: now_ms.saturating_add(Self::WINDOW_MS),
                last_failure_position_ms: Some(position_ms),
                last_failure_at_ms: Some(now_ms),
                ..self
            };
        }

        let progressed = self
            .last_failure_position_ms
            .is_some_and(|prev| position_ms.saturating_sub(prev) >= 30_000);
        let new_run = !during_recovery
            && self
                .last_failure_at_ms
                .is_none_or(|prev| now_ms.saturating_sub(prev) >= Self::WINDOW_MS);

        let base = if progressed || new_run {
            Self::starting(now_ms)
        } else {
            self
        };
        Self {
            last_failure_position_ms: Some(position_ms),
            last_failure_at_ms: Some(now_ms),
            url_refreshes_remaining: self.url_refreshes_remaining,
            player_config_reloaded: self.player_config_reloaded,
            ..base
        }
    }

    pub fn consume_request(self) -> Self {
        Self {
            requests_remaining: (self.requests_remaining - 1).max(0),
            ..self
        }
    }

    pub fn consume_attempt(self) -> Self {
        Self {
            attempts_remaining: (self.attempts_remaining - 1).max(0),
            ..self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackRecoveryDecision {
    pub action: PlaybackRecoveryAction,
    pub budget: PlaybackRecoveryBudget,
}

pub struct PlaybackRecoveryPolicy;

impl PlaybackRecoveryPolicy {
    pub fn requires_fresh_url(category: PlaybackFailureCategory) -> bool {
        matches!(
            category,
            PlaybackFailureCategory::CdnForbidden | PlaybackFailureCategory::UrlExpired
        )
    }

    pub fn can_recover(failure: &PlaybackFailure) -> bool {
        failure.is_media_source_failure
            || matches!(
                failure.category,
                PlaybackFailureCategory::Decoder | PlaybackFailureCategory::Renderer
            )
    }

    pub fn decide(
        category: PlaybackFailureCategory,
        budget: PlaybackRecoveryBudget,
        now_ms: u64,
        profile_is_tokenless: bool,
    ) -> PlaybackRecoveryDecision {
        if !budget.can_start(now_ms)
            || (Self::requires_fresh_url(category) && budget.url_refreshes_remaining <= 0)
        {
            return PlaybackRecoveryDecision {
                action: PlaybackRecoveryAction::None,
                budget,
            };
        }

        let timeout_action = if budget.same_url_retried {
            PlaybackRecoveryAction::RetryClient
        } else {
            PlaybackRecoveryAction::RetrySameUrl
        };

        let fresh_url_action = if category == PlaybackFailureCategory::CdnForbidden
            && !budget.player_config_reloaded
            && !profile_is_tokenless
        {
            PlaybackRecoveryAction::ReloadPlayerConfig
        } else {
            PlaybackRecoveryAction::RefreshUrl
        };

        let action = match category {
            PlaybackFailureCategory::CdnForbidden => fresh_url_action,
            PlaybackFailureCategory::Token | PlaybackFailureCategory::SabrAttestation => {
                PlaybackRecoveryAction::RefreshToken
            }
            PlaybackFailureCategory::UrlExpired => PlaybackRecoveryAction::RefreshUrl,
            PlaybackFailureCategory::SabrProtocol => PlaybackRecoveryAction::RetryClient,
            PlaybackFailureCategory::Timeout => timeout_action,
            PlaybackFailureCategory::Network => PlaybackRecoveryAction::InvalidateNetwork,
            PlaybackFailureCategory::RateLimit | PlaybackFailureCategory::Unavailable => {
                PlaybackRecoveryAction::None
            }
            PlaybackFailureCategory::Decoder | PlaybackFailureCategory::Renderer => {
                PlaybackRecoveryAction::RebuildRenderer
            }
            PlaybackFailureCategory::Playability | PlaybackFailureCategory::Unknown => {
                PlaybackRecoveryAction::RetryClient
            }
        };

        let mut next = budget.consume_attempt();
        if action == PlaybackRecoveryAction::RetrySameUrl {
            next.same_url_retried = true;
        }
        if Self::requires_fresh_url(category) {
            next.url_refreshes_remaining = (next.url_refreshes_remaining - 1).max(0);
        }
        if action == PlaybackRecoveryAction::ReloadPlayerConfig {
            next.player_config_reloaded = true;
        }

        PlaybackRecoveryDecision {
            action,
            budget: next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_policy_refreshes_403_and_stops_on_rate_limit() {
        let budget = PlaybackRecoveryBudget::starting(1_000);
        let d1 = PlaybackRecoveryPolicy::decide(
            PlaybackFailureCategory::CdnForbidden,
            budget,
            1_100,
            false,
        );
        assert_eq!(d1.action, PlaybackRecoveryAction::ReloadPlayerConfig);
        assert_eq!(d1.budget.url_refreshes_remaining, 3);

        let d2 = PlaybackRecoveryPolicy::decide(
            PlaybackFailureCategory::CdnForbidden,
            d1.budget,
            1_200,
            false,
        );
        assert_eq!(d2.action, PlaybackRecoveryAction::RefreshUrl);

        let rl = PlaybackRecoveryPolicy::decide(
            PlaybackFailureCategory::RateLimit,
            budget,
            1_100,
            false,
        );
        assert_eq!(rl.action, PlaybackRecoveryAction::None);
    }

    #[test]
    fn timeout_retries_same_url_once_then_switches_client() {
        let budget = PlaybackRecoveryBudget::starting(0);
        let first =
            PlaybackRecoveryPolicy::decide(PlaybackFailureCategory::Timeout, budget, 100, false);
        assert_eq!(first.action, PlaybackRecoveryAction::RetrySameUrl);

        let second = PlaybackRecoveryPolicy::decide(
            PlaybackFailureCategory::Timeout,
            first.budget,
            200,
            false,
        );
        assert_eq!(second.action, PlaybackRecoveryAction::RetryClient);
    }
}
