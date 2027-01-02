use crate::storage::app_cache_dir;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

pub const DEFAULT_FARADAY_PLAYER_CONFIG_URL: &str =
    "https://raw.githubusercontent.com/MetrolistGroup/faraday/main/player_config.json";

pub trait PlayerConfigRepository: Send + Sync {
    fn enabled(&self) -> bool;
    fn source_url(&self) -> String;
    fn default_source_url(&self) -> String;
    fn cached_json(&self) -> String;
    fn set_cached_json(&self, value: String);
    fn cached_at_ms(&self) -> u64;
    fn set_cached_at_ms(&self, value: u64);
    fn cached_source_url(&self) -> String;
    fn set_cached_source_url(&self, value: String);
    fn cached_etag(&self) -> String;
    fn set_cached_etag(&self, value: String);
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedPlayerConfigState {
    source_url_override: Option<String>,
    cached_json: String,
    cached_at_ms: u64,
    cached_source_url: String,
    cached_etag: String,
}

fn config_path() -> PathBuf {
    app_cache_dir().join("player_config_cache.json")
}

fn load_state() -> PersistedPlayerConfigState {
    let path = config_path();
    let Ok(raw) = fs::read_to_string(path) else {
        return PersistedPlayerConfigState::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_state(state: &PersistedPlayerConfigState) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string(state) {
        let _ = fs::write(path, json);
    }
}

pub struct MetrolistPlayerConfigRepository {
    state: Mutex<PersistedPlayerConfigState>,
}

impl Default for MetrolistPlayerConfigRepository {
    fn default() -> Self {
        Self::new()
    }
}

impl MetrolistPlayerConfigRepository {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(load_state()),
        }
    }

    pub fn set_source_url_override(&self, url: Option<String>) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.source_url_override = url.filter(|u| !u.trim().is_empty());
        save_state(&guard);
    }
}

impl PlayerConfigRepository for MetrolistPlayerConfigRepository {
    fn enabled(&self) -> bool {
        true
    }

    fn source_url(&self) -> String {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .source_url_override
            .clone()
            .unwrap_or_else(|| DEFAULT_FARADAY_PLAYER_CONFIG_URL.to_string())
    }

    fn default_source_url(&self) -> String {
        DEFAULT_FARADAY_PLAYER_CONFIG_URL.to_string()
    }

    fn cached_json(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cached_json
            .clone()
    }

    fn set_cached_json(&self, value: String) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached_json = value;
        save_state(&guard);
    }

    fn cached_at_ms(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cached_at_ms
    }

    fn set_cached_at_ms(&self, value: u64) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached_at_ms = value;
        save_state(&guard);
    }

    fn cached_source_url(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cached_source_url
            .clone()
    }

    fn set_cached_source_url(&self, value: String) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached_source_url = value;
        save_state(&guard);
    }

    fn cached_etag(&self) -> String {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .cached_etag
            .clone()
    }

    fn set_cached_etag(&self, value: String) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.cached_etag = value;
        save_state(&guard);
    }
}
