use crate::youtube::playback::default_stream_resolver::PLAYBACK_CLIENT_CATALOG;
use crate::youtube::playback::playback_event::PlaybackEventKind;
use crate::youtube::playback::playback_event_log::PlaybackEventLog;
use crate::youtube::playback::playback_resource::PlaybackResource;
use crate::youtube::playback::web_po_token_health::WebPoTokenHealth;
use std::collections::{BTreeMap, HashSet};

pub struct TokenlessStreamRenewal;

impl TokenlessStreamRenewal {
    pub const RENEW_AFTER_MEDIA_MS: u64 = 45_000;
    pub const BACKGROUND_RENEW_AFTER_MEDIA_MS: u64 = 20_000;
    pub const RESOLVE_TIMEOUT_MS: u64 = 6_000;
    pub const RETRY_DELAY_MS: u64 = 5_000;
    pub const MAX_ATTEMPTS: u32 = 3;

    pub fn needs_renewal(resource: &PlaybackResource) -> bool {
        resource.profile_id.ends_with("__nopo")
            && resource.profile_id != WebPoTokenHealth::TOKENLESS_AUDIO_PROFILE
            && !(WebPoTokenHealth::TOKENLESS_PROFILES.contains(&resource.profile_id.as_str())
                && WebPoTokenHealth::tokens_rejected())
            && resource.client_name != "local"
            && !resource.is_live
    }

    pub fn renewal_exclusions(current: &PlaybackResource) -> HashSet<String> {
        let mut tokenless: HashSet<String> = PLAYBACK_CLIENT_CATALOG
            .iter()
            .filter(|p| !p.requires_token)
            .map(|p| p.profile_id.to_string())
            .collect();
        if WebPoTokenHealth::tokens_rejected() {
            for keep in WebPoTokenHealth::TOKENLESS_PROFILES {
                tokenless.remove(*keep);
            }
        }
        tokenless.insert(current.profile_id.clone());
        tokenless
    }

    pub fn recovery_exclusions(
        resource: Option<&PlaybackResource>,
        position_ms: u64,
    ) -> HashSet<String> {
        match resource {
            Some(r) if Self::needs_renewal(r) && position_ms >= Self::RENEW_AFTER_MEDIA_MS => {
                Self::renewal_exclusions(r)
            }
            _ => HashSet::new(),
        }
    }

    pub fn log_renewal_started(
        event_log: &PlaybackEventLog,
        current: &PlaybackResource,
        position_ms: u64,
    ) {
        let mut details = BTreeMap::new();
        details.insert("positionMs".to_string(), position_ms.to_string());
        details.insert("selection".to_string(), "automatic".to_string());
        event_log.info(
            PlaybackEventKind::Recovery,
            "Proactive tokenless stream re-resolution started.",
            Some(&current.video_id),
            details,
        );
    }
}
