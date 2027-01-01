use serde_json::{Map, Value};

pub const MUSIC_VIDEO_TYPE_OMV: &str = "MUSIC_VIDEO_TYPE_OMV";
pub const MUSIC_VIDEO_TYPE_LIVE: &str = "MUSIC_VIDEO_TYPE_LIVE";

pub fn inferred_music_video_type(title: &str, has_video_evidence: bool) -> Option<&'static str> {
    let lower = title.to_ascii_lowercase();
    if lower.contains("official music video")
        || lower.contains("official video")
        || lower.contains("official mv")
    {
        return Some(MUSIC_VIDEO_TYPE_OMV);
    }
    if has_video_evidence
        && (lower.contains("(live")
            || lower.contains("[live")
            || lower.contains("live performance")
            || lower.contains("live session")
            || lower.contains("live video")
            || lower.ends_with("- live"))
    {
        return Some(MUSIC_VIDEO_TYPE_LIVE);
    }
    None
}

pub fn has_explicit_badge(renderer: &Map<String, Value>) -> bool {
    has_explicit_badge_array(renderer.get("badges").and_then(Value::as_array))
        || has_explicit_badge_array(renderer.get("subtitleBadges").and_then(Value::as_array))
}

fn has_explicit_badge_array(arr: Option<&Vec<Value>>) -> bool {
    let Some(items) = arr else {
        return false;
    };
    items.iter().any(|badge| {
        badge
            .pointer("/musicInlineBadgeRenderer/icon/iconType")
            .and_then(Value::as_str)
            == Some("MUSIC_EXPLICIT_BADGE")
    })
}

pub fn has_live_badge(renderer: &Map<String, Value>) -> bool {
    for key in ["badges", "subtitleBadges"] {
        if let Some(arr) = renderer.get(key).and_then(Value::as_array) {
            if arr
                .iter()
                .any(|b| b.get("liveBadge").and_then(Value::as_object).is_some())
            {
                return true;
            }
        }
    }
    false
}

pub fn music_video_type(val: &Value) -> Option<&str> {
    match val {
        Value::Object(map) => {
            if let Some(s) = map.get("musicVideoType").and_then(Value::as_str) {
                return Some(s);
            }
            map.values().find_map(music_video_type)
        }
        Value::Array(arr) => arr.iter().find_map(music_video_type),
        _ => None,
    }
}

pub fn resolve_parsed_music_video_type(
    primary_renderer: &Map<String, Value>,
    fallback_renderer: Option<&Map<String, Value>>,
    title: &str,
    duration: Option<u64>,
) -> Option<String> {
    if duration.is_none_or(|d| d == 0)
        && (has_live_badge(primary_renderer)
            || fallback_renderer.is_some_and(has_live_badge))
    {
        return Some(MUSIC_VIDEO_TYPE_LIVE.to_string());
    }
    let primary_val = Value::Object(primary_renderer.clone());
    if let Some(t) = music_video_type(&primary_val) {
        return Some(t.to_string());
    }
    if let Some(fb) = fallback_renderer {
        let fb_val = Value::Object(fb.clone());
        if let Some(t) = music_video_type(&fb_val) {
            return Some(t.to_string());
        }
    }
    inferred_music_video_type(title, has_video_thumbnail(&primary_val)).map(ToString::to_string)
}

pub fn has_video_thumbnail(val: &Value) -> bool {
    match val {
        Value::Object(map) => {
            if let Some(arr) = map.get("thumbnails").and_then(Value::as_array) {
                if arr.iter().any(|t| {
                    let w = t.get("width").and_then(Value::as_u64);
                    let h = t.get("height").and_then(Value::as_u64);
                    matches!((w, h), (Some(w), Some(h)) if h > 0 && w > h)
                }) {
                    return true;
                }
            }
            map.values().any(has_video_thumbnail)
        }
        Value::Array(arr) => arr.iter().any(has_video_thumbnail),
        _ => false,
    }
}
