use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RendererFlags {
    pub explicit: bool,
    pub new_release: bool,
    pub podcast_episode: bool,
    pub editable: bool,
}

pub fn renderer_flags(element: &Value) -> RendererFlags {
    let mut flags = RendererFlags::default();
    visit_flags(element, &mut flags);
    flags
}

fn visit_flags(element: &Value, flags: &mut RendererFlags) -> bool {
    match element {
        Value::Object(map) => {
            for (k, v) in map {
                apply_text_flag(k, flags);
                if visit_flags(v, flags) {
                    return true;
                }
            }
            false
        }
        Value::Array(arr) => {
            for item in arr {
                if visit_flags(item, flags) {
                    return true;
                }
            }
            false
        }
        Value::String(s) => {
            apply_text_flag(s, flags);
            flags.explicit && flags.new_release && flags.podcast_episode && flags.editable
        }
        _ => false,
    }
}

fn apply_text_flag(text: &str, flags: &mut RendererFlags) {
    if text.contains("MUSIC_EXPLICIT_BADGE") {
        flags.explicit = true;
    }
    if text.contains("MUSIC_NEW_RELEASE_BADGE") {
        flags.new_release = true;
    }
    if text.contains("PODCAST_EPISODE") || text == "MUSIC_PAGE_TYPE_NON_MUSIC_AUDIO_TRACK_PAGE" {
        flags.podcast_episode = true;
    }
    if text.contains("editPlaylistEndpoint") {
        flags.editable = true;
    }
}

pub fn has_playlist_edit_controls(element: &Value) -> bool {
    any_json_text(element, &|s| {
        s.contains("musicEditablePlaylistDetailHeaderRenderer")
            || s.contains("editPlaylistEndpoint")
            || s.contains("ACTION_MOVE_VIDEO_BEFORE")
            || s.contains("ACTION_REMOVE_VIDEO")
    })
}

pub fn any_json_text(element: &Value, predicate: &impl Fn(&str) -> bool) -> bool {
    match element {
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| predicate(k) || any_json_text(v, predicate)),
        Value::Array(arr) => arr.iter().any(|v| any_json_text(v, predicate)),
        Value::String(s) => predicate(s),
        _ => false,
    }
}
