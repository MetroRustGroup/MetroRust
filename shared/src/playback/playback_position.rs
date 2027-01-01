pub fn interpolate_playback_position(
    sampled_position_ms: u64,
    elapsed_realtime_ms: u64,
    playback_speed: f32,
    duration_ms: u64,
) -> u64 {
    if duration_ms == 0 {
        return sampled_position_ms;
    }
    let bounded_sample = sampled_position_ms.min(duration_ms);
    let speed = if playback_speed.is_finite() {
        playback_speed.max(0.0)
    } else {
        0.0
    };
    let increment = ((elapsed_realtime_ms as f64) * (speed as f64)) as u64;
    let remaining = duration_ms - bounded_sample;
    if increment >= remaining {
        duration_ms
    } else {
        bounded_sample + increment
    }
}
