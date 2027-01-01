use crate::youtube::playback::playback_event::{PlaybackEvent, format_epoch_ms_iso_utc};

pub const PLAYBACK_EVENT_PREVIEW_CHARS: usize = 4_096;

fn append_preview(out: &mut String, truncated: &mut bool, value: &str) {
    if *truncated {
        return;
    }
    let current_chars = out.chars().count();
    let remaining = PLAYBACK_EVENT_PREVIEW_CHARS.saturating_sub(current_chars);
    if remaining == 0 {
        *truncated = true;
        return;
    }
    let value_chars = value.chars().count();
    if value_chars <= remaining {
        out.push_str(value);
    } else {
        for ch in value.chars().take(remaining) {
            out.push(ch);
        }
        *truncated = true;
    }
}

pub fn playback_event_preview_text(event: &PlaybackEvent) -> String {
    let mut out = String::new();
    let mut truncated = false;

    append_preview(&mut out, &mut truncated, &format_epoch_ms_iso_utc(event.timestamp_ms));
    append_preview(&mut out, &mut truncated, " ");
    append_preview(&mut out, &mut truncated, event.level.as_str());
    append_preview(&mut out, &mut truncated, " ");
    append_preview(&mut out, &mut truncated, event.kind.as_str());
    if let Some(client) = event.client_name.as_deref().filter(|s| !s.trim().is_empty()) {
        append_preview(&mut out, &mut truncated, " client=");
        append_preview(&mut out, &mut truncated, client);
    }
    if let Some(profile) = event.profile_id.as_deref().filter(|s| !s.trim().is_empty()) {
        append_preview(&mut out, &mut truncated, " profile=");
        append_preview(&mut out, &mut truncated, profile);
    }
    if let Some(video_id) = event.video_id.as_deref().filter(|s| !s.trim().is_empty()) {
        append_preview(&mut out, &mut truncated, " videoId=");
        append_preview(&mut out, &mut truncated, video_id);
    }
    append_preview(&mut out, &mut truncated, "\n  ");
    append_preview(&mut out, &mut truncated, &event.message);

    for (key, value) in &event.details {
        if truncated {
            break;
        }
        append_preview(&mut out, &mut truncated, "\n  ");
        append_preview(&mut out, &mut truncated, key);
        append_preview(&mut out, &mut truncated, "=");
        append_preview(&mut out, &mut truncated, value);
    }

    if truncated && out.pop().is_some() {
        out.push('…');
    }
    out
}
