pub fn should_play_after_song_change(
    keep_paused: bool,
    has_current_song: bool,
    playback_requested: bool,
) -> bool {
    !keep_paused || !has_current_song || playback_requested
}
