use crate::auth::youtube_session::YouTubeAuthSession;
use crate::model::models::HomePageData;
use crate::storage::app_cache_dir;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const HOME_CACHE_TTL_SECS: u64 = 10 * 60;
const CHIP_CACHE_TTL_SECS: u64 = 15 * 60;
const MAX_CACHED_CHIPS: usize = 24;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedChipPage {
    pub updated_at_secs: u64,
    pub page: HomePageData,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HomeFeedSnapshot {
    pub session_key: String,
    pub updated_at_secs: u64,
    pub primary: Option<HomePageData>,
    #[serde(default)]
    pub chips: HashMap<String, CachedChipPage>,
}

fn cache_file_path() -> PathBuf {
    app_cache_dir().join("home_feed_cache.json")
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn home_cache_session_key(session: Option<&YouTubeAuthSession>) -> String {
    let Some(sess) = session else {
        return "guest".to_string();
    };
    let mut hasher = DefaultHasher::new();
    sess.auth_user_clean().hash(&mut hasher);
    if let Some(sync) = sess.data_sync_id.as_deref().filter(|s| !s.is_empty()) {
        sync.hash(&mut hasher);
    } else if let Some(email) = sess
        .account
        .as_ref()
        .map(|a| a.email.as_str())
        .filter(|s| !s.is_empty())
    {
        email.hash(&mut hasher);
    } else {
        sess.cookie.hash(&mut hasher);
    }
    format!("auth:{:016x}", hasher.finish())
}

#[derive(Debug, Default)]
pub struct HomeFeedCache {
    memory: Mutex<Option<HomeFeedSnapshot>>,
}

impl HomeFeedCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn load_snapshot_for_session(&self, session_key: &str) -> Option<HomeFeedSnapshot> {
        let guard = self.memory.lock().ok()?;
        if let Some(mem) = guard.as_ref() {
            if mem.session_key == session_key {
                return Some(mem.clone());
            }
        }
        drop(guard);

        let path = cache_file_path();
        let raw = fs::read_to_string(path).ok()?;
        let parsed: HomeFeedSnapshot = serde_json::from_str(&raw).ok()?;
        if parsed.session_key != session_key {
            return None;
        }
        if let Ok(mut guard) = self.memory.lock() {
            *guard = Some(parsed.clone());
        }
        Some(parsed)
    }

    fn save_snapshot(&self, snapshot: &HomeFeedSnapshot) {
        if let Ok(mut guard) = self.memory.lock() {
            *guard = Some(snapshot.clone());
        }
        let path = cache_file_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(snapshot) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(tmp, path);
            }
        }
    }

    pub fn read_cached_home(&self, session_key: &str) -> Option<(HomePageData, bool)> {
        let snap = self.load_snapshot_for_session(session_key)?;
        let page = snap.primary?;
        if page.sections.is_empty() {
            return None;
        }
        let age = now_secs().saturating_sub(snap.updated_at_secs);
        let is_stale = age >= HOME_CACHE_TTL_SECS || page.sections.len() < 3;
        Some((page, is_stale))
    }

    pub fn write_cached_home(&self, session_key: &str, page: &HomePageData) {
        if page.sections.is_empty() {
            return;
        }
        let mut snap = self
            .load_snapshot_for_session(session_key)
            .unwrap_or_else(|| HomeFeedSnapshot {
                session_key: session_key.to_string(),
                ..Default::default()
            });
        snap.session_key = session_key.to_string();
        snap.updated_at_secs = now_secs();
        snap.primary = Some(page.clone());
        self.save_snapshot(&snap);
    }

    pub fn read_cached_chip(&self, session_key: &str, params: &str) -> Option<(HomePageData, bool)> {
        let snap = self.load_snapshot_for_session(session_key)?;
        let entry = snap.chips.get(params)?;
        if entry.page.sections.is_empty() {
            return None;
        }
        let age = now_secs().saturating_sub(entry.updated_at_secs);
        Some((entry.page.clone(), age >= CHIP_CACHE_TTL_SECS))
    }

    pub fn write_cached_chip(&self, session_key: &str, params: &str, page: &HomePageData) {
        if params.is_empty() || page.sections.is_empty() {
            return;
        }
        let mut snap = self
            .load_snapshot_for_session(session_key)
            .unwrap_or_else(|| HomeFeedSnapshot {
                session_key: session_key.to_string(),
                ..Default::default()
            });
        snap.session_key = session_key.to_string();
        snap.chips.insert(
            params.to_string(),
            CachedChipPage {
                updated_at_secs: now_secs(),
                page: page.clone(),
            },
        );
        if snap.chips.len() > MAX_CACHED_CHIPS {
            if let Some(oldest_key) = snap
                .chips
                .iter()
                .min_by_key(|(_, v)| v.updated_at_secs)
                .map(|(k, _)| k.clone())
            {
                snap.chips.remove(&oldest_key);
            }
        }
        self.save_snapshot(&snap);
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.memory.lock() {
            *guard = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::models::{Chip, HomeSection};

    #[test]
    fn snapshot_serializes_and_detects_session_isolation() {
        let mut chips = HashMap::new();
        chips.insert(
            "params_relax".to_string(),
            CachedChipPage {
                updated_at_secs: 100,
                page: HomePageData {
                    chips: vec![Chip {
                        title: "Relax".to_string(),
                        params: Some("params_relax".to_string()),
                        browse_id: None,
                    }],
                    sections: vec![HomeSection {
                        title: "Chill Mixes".to_string(),
                        items: vec![],
                        subtitle: None,
                        browse_id: None,
                        params: None,
                        is_list_style: false,
                        is_category_component: false,
                        is_multi_row: false,
                        continuation: None,
                        has_title: true,
                        is_personal: false,
                        thumbnail: None,
                        header_browse_id: None,
                        num_items_per_column: None,
                        is_responsive_list: false,
                    }],
                    continuation: None,
                },
            },
        );
        let snap = HomeFeedSnapshot {
            session_key: "auth:1234".to_string(),
            updated_at_secs: 100,
            primary: None,
            chips,
        };
        let encoded = serde_json::to_string(&snap).unwrap();
        let decoded: HomeFeedSnapshot = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.session_key, "auth:1234");
        assert!(decoded.chips.contains_key("params_relax"));
        assert_eq!(home_cache_session_key(None), "guest");
    }
}
