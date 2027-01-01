#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IosAudioProcessingConfig {
    pub normalization_enabled: bool,
    pub sample_rate_hz: u32,
}

impl Default for IosAudioProcessingConfig {
    fn default() -> Self {
        Self {
            normalization_enabled: false,
            sample_rate_hz: 48_000,
        }
    }
}
