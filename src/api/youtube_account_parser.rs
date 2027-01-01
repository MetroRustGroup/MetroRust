use crate::api::youtube_response_parser::YouTubeResponseParser;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubeAccount {
    pub name: String,
    pub byline: Option<String>,
    pub channel_handle: Option<String>,
    pub thumbnail_url: Option<String>,
    pub is_selected: bool,
    pub signin_url: Option<String>,
    pub page_id: Option<String>,
    pub data_sync_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    pub name: String,
    pub email: Option<String>,
    pub channel_handle: Option<String>,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicMembership {
    Unknown,
    Free,
    Premium,
}

pub fn parse_account_info_response(raw_body: &str) -> Option<AccountInfo> {
    let val: Value = serde_json::from_str(raw_body).ok()?;
    let header = find_object(&val, "activeAccountHeaderRenderer")?;
    let name = text_from_runs(header, "accountName").filter(|s| !s.trim().is_empty())?;
    Some(AccountInfo {
        name,
        email: text_from_runs(header, "email"),
        channel_handle: text_from_runs(header, "channelHandle"),
        thumbnail_url: thumbnail_url(header),
    })
}

pub fn parse_accounts_list_response(raw_body: &str) -> Vec<YouTubeAccount> {
    let Ok(val) = serde_json::from_str::<Value>(raw_body) else {
        return Vec::new();
    };
    let mut accounts = Vec::new();
    collect_account_items(&val, &mut accounts);
    accounts
}

pub fn parse_music_membership(raw_body: &str) -> MusicMembership {
    let Ok(val) = serde_json::from_str::<Value>(raw_body) else {
        return MusicMembership::Unknown;
    };
    if find_object(&val, "activeAccountHeaderRenderer").is_none() {
        return MusicMembership::Unknown;
    }
    let mut entries = Vec::new();
    collect_objects(&val, "compactLinkRenderer", &mut entries);
    let mut targets = Vec::new();
    for entry in &entries {
        collect_targets(&Value::Object((*entry).clone()), &mut targets);
    }

    let opens_path = |path: &str| {
        targets
            .iter()
            .any(|t| t.split('?').next().unwrap_or(t).ends_with(path))
    };
    let has_icon = |icon: &str| {
        entries
            .iter()
            .any(|e| {
                YouTubeResponseParser::map_pointer(e, "/icon/iconType").and_then(Value::as_str)
                    == Some(icon)
            })
    };

    if opens_path("/music_premium") {
        MusicMembership::Free
    } else if targets.iter().any(|t| t == "SPunlimited") || has_icon("UNLIMITED") {
        MusicMembership::Unknown
    } else if targets.iter().any(|t| t == "SPmemberships")
        || opens_path("/paid_memberships")
        || has_icon("MONETIZATION_ON")
    {
        MusicMembership::Premium
    } else {
        MusicMembership::Unknown
    }
}

fn find_object<'a>(val: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
    match val {
        Value::Object(map) => {
            if let Some(obj) = map.get(key).and_then(Value::as_object) {
                return Some(obj);
            }
            map.values().find_map(|v| find_object(v, key))
        }
        Value::Array(arr) => arr.iter().find_map(|v| find_object(v, key)),
        _ => None,
    }
}

fn collect_objects<'a>(val: &'a Value, key: &str, out: &mut Vec<&'a Map<String, Value>>) {
    match val {
        Value::Object(map) => {
            if let Some(obj) = map.get(key).and_then(Value::as_object) {
                out.push(obj);
            }
            for v in map.values() {
                collect_objects(v, key, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_objects(v, key, out);
            }
        }
        _ => {}
    }
}

fn collect_targets(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(k.as_str(), "browseId" | "canonicalBaseUrl" | "url") {
                    if let Some(s) = v.as_str() {
                        out.push(s.to_string());
                    }
                } else {
                    collect_targets(v, out);
                }
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_targets(v, out);
            }
        }
        _ => {}
    }
}

fn collect_account_items(val: &Value, out: &mut Vec<YouTubeAccount>) {
    match val {
        Value::Object(map) => {
            if let Some(r) = map
                .get("accountItem")
                .or_else(|| map.get("accountItemRenderer"))
                .and_then(Value::as_object)
            {
                if let Some(acc) = to_account(r) {
                    out.push(acc);
                }
            }
            for v in map.values() {
                collect_account_items(v, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_account_items(v, out);
            }
        }
        _ => {}
    }
}

fn to_account(obj: &Map<String, Value>) -> Option<YouTubeAccount> {
    let name = text_from_runs(obj, "accountName")
        .or_else(|| text_from_runs(obj, "channelHandle"))
        .or_else(|| text_from_runs(obj, "accountByline"))?;
    let val = Value::Object(obj.clone());
    let ep = find_object(&val, "selectActiveIdentityEndpoint");
    Some(YouTubeAccount {
        name,
        byline: text_from_runs(obj, "accountByline"),
        channel_handle: text_from_runs(obj, "channelHandle"),
        thumbnail_url: thumbnail_url(obj),
        is_selected: obj
            .get("isSelected")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        signin_url: ep.and_then(|e| token_value(e, "accountSigninToken", "signinUrl")),
        page_id: ep.and_then(|e| token_value(e, "pageIdToken", "pageId")),
        data_sync_id: ep.and_then(|e| token_value(e, "datasyncIdToken", "datasyncIdToken")),
    })
}

fn text_from_runs(obj: &Map<String, Value>, key: &str) -> Option<String> {
    let text = obj.get(key).and_then(Value::as_object)?;
    if let Some(runs) = text.get("runs").and_then(Value::as_array) {
        let joined: String = runs
            .iter()
            .filter_map(|r| r.get("text").and_then(Value::as_str))
            .collect();
        if !joined.trim().is_empty() {
            return Some(joined);
        }
    }
    text.get("simpleText")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
}

fn thumbnail_url(obj: &Map<String, Value>) -> Option<String> {
    YouTubeResponseParser::map_pointer(obj, "/accountPhoto/thumbnails")
        .and_then(Value::as_array)
        .and_then(|t| t.last())
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn token_value(ep: &Map<String, Value>, token_key: &str, value_key: &str) -> Option<String> {
    ep.get("supportedTokens")
        .and_then(Value::as_array)?
        .iter()
        .find_map(|tok| {
            tok.get(token_key)
                .and_then(|t| t.get(value_key))
                .and_then(Value::as_str)
                .map(ToString::to_string)
        })
}
