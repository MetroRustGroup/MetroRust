use crate::playback::playback_failure_category::PlaybackFailureCategory;

pub fn should_recreate_ios_audio_session(category: PlaybackFailureCategory) -> bool {
    matches!(
        category,
        PlaybackFailureCategory::Renderer | PlaybackFailureCategory::Decoder
    )
}
