use crate::youtube::extraction::models::content_hints::AudioQuality;

pub fn effective_ios_audio_quality(quality: AudioQuality, is_cellular: bool) -> AudioQuality {
    if is_cellular && quality == AudioQuality::Auto {
        AudioQuality::Low
    } else {
        quality
    }
}
