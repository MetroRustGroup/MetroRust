use crate::model::playlist_editing::is_editable_playlist_id;

pub fn is_syncable_playlist_id(raw: &str) -> bool {
    let id = raw.strip_prefix("VL").unwrap_or(raw);
    !id.starts_with("auto:")
        && (is_editable_playlist_id(id) || id.starts_with("OLAK") || id.starts_with("RDCL"))
}
