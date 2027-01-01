use crate::playback::seekable_media_source::SeekableMediaSource;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoPlayerStats {
    pub video_id: String,
    pub cpn: String,
    pub video_codec: String,
    pub audio_codec: String,
    pub container_format: String,
    pub video_resolution: String,
    pub optimal_resolution: String,
    pub viewport_resolution: String,
    pub fps: f64,
    pub target_fps: f64,
    pub video_bitrate_kbps: u64,
    pub audio_bitrate_kbps: u64,
    pub audio_sample_rate: u32,
    pub audio_channels: u32,
    pub pixel_format: String,
    pub color_space: String,
    pub color_conversion: String,
    pub decoded_frames: u64,
    pub rendered_frames: u64,
    pub dropped_frames: u64,
    pub video_pts_ms: u64,
    pub audio_clock_ms: u64,
    pub av_sync_offset_ms: i64,
    pub render_duration_ms: f64,
    pub stream_source: String,
    pub media_size_bytes: u64,
    pub stream_position_bytes: u64,
    pub buffer_health_ms: u64,
    pub volume: f32,
    pub is_paused: bool,
    pub is_resolving: bool,
    pub counterpart_source: String,
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pts_ms: u64,
    pub rgba: Vec<u8>,
}

pub trait VideoPlayer: Send {
    fn has_own_audio(&self) -> bool;
    fn get_stats(&self) -> VideoPlayerStats;
    fn load_url(&mut self, url: &str, headers: &BTreeMap<String, String>) -> bool;
    fn load_source(&mut self, source: Box<dyn SeekableMediaSource>) -> bool;
    fn play(&mut self, start_paused: bool);
    fn pause(&mut self);
    fn resume(&mut self);
    fn seek_to(&mut self, position_ms: u64);
    fn set_volume(&mut self, volume: f32);
    fn close(&mut self);
}
