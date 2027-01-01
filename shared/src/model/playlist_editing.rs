use crate::model::models::PlaylistItem;

pub fn is_editable_playlist_id(raw: &str) -> bool {
    let id = raw.strip_prefix("VL").unwrap_or(raw);
    !id.is_empty()
        && !matches!(id, "LM" | "SE" | "liked" | "downloaded")
        && !["VL", "MPRE", "OLAK", "RD", "FE", "MPSP", "LP", "LM:"]
            .iter()
            .any(|p| id.starts_with(p))
}

pub fn can_edit_playlist(playlist: &PlaylistItem) -> bool {
    playlist.is_editable && (playlist.is_local || is_editable_playlist_id(&playlist.id))
}
