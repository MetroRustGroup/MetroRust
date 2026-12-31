use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountProfile {
    pub name: String,
    pub email: String,
    pub handle: String,
    pub thumbnail_url: Option<String>,
}

pub fn sanitize_data_sync_id(raw: &str) -> String {
    raw.trim().trim_end_matches("||").trim().to_string()
}

pub fn sanitize_auth_user(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        trimmed.to_string()
    } else {
        "0".to_string()
    }
}

/// Extracts page id from a brand-account `DATASYNC_ID` (`<page>||<user>`).
pub fn delegated_session_id_from_data_sync_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (page, user) = trimmed.split_once("||")?;
    let page = page.trim();
    (!page.is_empty() && !user.trim().is_empty()).then(|| page.to_string())
}
