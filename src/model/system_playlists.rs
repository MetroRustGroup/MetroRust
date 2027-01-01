use crate::model::models::PlaylistItem;

pub fn is_system_playlist(playlist: &PlaylistItem) -> bool {
    is_system_playlist_id(&playlist.id)
}

pub fn is_system_playlist_id(id: &str) -> bool {
    is_liked_music_playlist_id(id)
        || id.eq_ignore_ascii_case("RDPN")
        || id.eq_ignore_ascii_case("VLRDPN")
        || id.eq_ignore_ascii_case("SE")
        || id.eq_ignore_ascii_case("VLSE")
}

fn is_liked_music_playlist_id(id: &str) -> bool {
    id.eq_ignore_ascii_case("LM")
        || id.eq_ignore_ascii_case("VLLM")
        || id.starts_with("LM:")
}
