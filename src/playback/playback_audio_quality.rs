use crate::youtube::extraction::models::content_hints::AudioQuality;

pub fn audio_quality_of(setting: &str) -> AudioQuality {
    match setting.trim().to_ascii_uppercase().as_str() {
        "HIGH" => AudioQuality::High,
        "LOW" => AudioQuality::Low,
        _ => AudioQuality::Auto,
    }
}
