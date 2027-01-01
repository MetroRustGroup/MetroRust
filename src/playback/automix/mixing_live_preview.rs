use crate::playback::mixing_transition::MixingTransitionSpec;

#[derive(Debug, Clone)]
pub struct MixPreviewSource {
    pub path: String,
    pub gain: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixPreviewPlayhead {
    pub outgoing_seconds: Option<f64>,
    pub incoming_seconds: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MixPreviewStatus {
    #[default]
    Stopped,
    Loading,
    Playing,
}

pub trait MixingLivePreview: Send {
    fn volume(&self) -> f32;
    fn set_volume(&mut self, volume: f32);
    fn status(&self) -> MixPreviewStatus;
    fn playhead(&self) -> Option<MixPreviewPlayhead>;
    fn matched(&self) -> bool;
    fn update(&mut self, spec: MixingTransitionSpec);
    fn play(&mut self, lead_bars: u32);
    fn stop(&mut self);
    fn close(&mut self);
}
