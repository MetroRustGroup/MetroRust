use crate::model::models::SongItem;
use crate::youtube::playback::playback_resource::PlaybackResource;
use std::f32::consts::FRAC_PI_2;

pub const PLAYBACK_CROSSFADE_SKIP_MS: u64 = 300;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LoudnessLevel {
    Aggressive,
    Loud,
    Balanced,
    Quiet,
}

impl LoudnessLevel {
    pub const fn target_lufs(self) -> f32 {
        match self {
            Self::Aggressive => -7.0,
            Self::Loud => -11.0,
            Self::Balanced => -14.0,
            Self::Quiet => -19.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackCrossfadeState<T> {
    pub next_song: T,
    pub progress: f32,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub outgoing_song: Option<T>,
    pub is_mix: bool,
}

pub struct PlaybackCrossfadeController<T> {
    state: Option<PlaybackCrossfadeState<T>>,
}

impl<T> Default for PlaybackCrossfadeController<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> PlaybackCrossfadeController<T> {
    pub fn new() -> Self {
        Self { state: None }
    }

    pub fn state(&self) -> Option<&PlaybackCrossfadeState<T>> {
        self.state.as_ref()
    }

    pub fn start(
        &mut self,
        next_song: T,
        outgoing_song: Option<T>,
        position_ms: u64,
        duration_ms: u64,
        is_mix: bool,
    ) {
        self.state = Some(PlaybackCrossfadeState {
            next_song,
            progress: 0.0,
            position_ms,
            duration_ms,
            outgoing_song,
            is_mix,
        });
    }

    pub fn update(&mut self, progress: f32, position_ms: Option<u64>, duration_ms: Option<u64>) {
        let Some(cur) = self.state.as_mut() else {
            return;
        };
        if !progress.is_finite() {
            return;
        }
        cur.progress = cur.progress.max(progress.clamp(0.0, 1.0));
        if let Some(pos) = position_ms {
            cur.position_ms = cur.position_ms.max(pos);
        }
        if let Some(dur) = duration_ms.filter(|&d| d > 0) {
            cur.duration_ms = dur;
        }
    }

    pub fn complete(&mut self) {
        self.update(1.0, None, None);
    }

    pub fn cancel(&mut self) {
        self.state = None;
    }
}

pub struct PlaybackCrossfadeSkip {
    from_progress: f32,
    last_tick_ms: u64,
    playing_ms: u64,
}

impl PlaybackCrossfadeSkip {
    pub fn new(from_progress: f32, last_tick_ms: u64) -> Self {
        Self {
            from_progress,
            last_tick_ms,
            playing_ms: 0,
        }
    }

    pub fn progress(&mut self, now_ms: u64, playing: bool, clock_speed: f32) -> f32 {
        if playing && clock_speed > 0.0 {
            let delta = now_ms.saturating_sub(self.last_tick_ms) as f64;
            self.playing_ms = self
                .playing_ms
                .saturating_add((delta / clock_speed as f64) as u64);
        }
        self.last_tick_ms = now_ms;
        let ratio = (self.playing_ms as f32 / PLAYBACK_CROSSFADE_SKIP_MS as f32).clamp(0.0, 1.0);
        self.from_progress + (1.0 - self.from_progress) * ratio
    }
}

pub fn playback_crossfade_progress(
    start_position_ms: u64,
    end_position_ms: u64,
    current_position_ms: u64,
    outgoing_has_ended: bool,
) -> f32 {
    if outgoing_has_ended || end_position_ms <= start_position_ms {
        return 1.0;
    }
    let num = current_position_ms.saturating_sub(start_position_ms) as f32;
    let den = (end_position_ms - start_position_ms) as f32;
    (num / den).clamp(0.0, 1.0)
}

pub fn should_start_playback_crossfade(
    current_position_ms: u64,
    duration_ms: u64,
    fade_duration_ms: u64,
    incoming_is_rendering: bool,
) -> bool {
    if !incoming_is_rendering || current_position_ms == 0 || fade_duration_ms == 0 {
        return false;
    }
    let remaining = duration_ms.saturating_sub(current_position_ms);
    (1..=fade_duration_ms).contains(&remaining)
}

pub fn songs_share_album(first: Option<&SongItem>, second: Option<&SongItem>) -> bool {
    let (Some(a), Some(b)) = (first, second) else {
        return false;
    };
    if let (Some(aid), Some(bid)) = (&a.album_id, &b.album_id) {
        if !aid.trim().is_empty() && !bid.trim().is_empty() {
            return aid == bid;
        }
    }
    match (&a.album, &b.album) {
        (Some(aname), Some(bname)) if !aname.trim().is_empty() => {
            aname == bname && a.artist == b.artist
        }
        _ => false,
    }
}

pub fn playback_crossfade_duration_ms(
    enabled: bool,
    preserve_same_album_gapless: bool,
    same_album: bool,
    configured_duration_ms: u64,
    outgoing_duration_ms: u64,
    incoming_duration_ms: u64,
) -> u64 {
    if !enabled || (preserve_same_album_gapless && same_album) {
        return 0;
    }
    configured_duration_ms
        .min(15_000)
        .min(outgoing_duration_ms)
        .min(incoming_duration_ms)
}

pub fn playback_crossfade_gains(progress: f32) -> (f32, f32) {
    if !progress.is_finite() || progress <= 0.0 {
        return (1.0, 0.0);
    }
    if progress >= 1.0 {
        return (0.0, 1.0);
    }
    let angle = progress * FRAC_PI_2;
    (angle.cos().clamp(0.0, 1.0), angle.sin().clamp(0.0, 1.0))
}

pub fn playback_normalization_gain(
    loudness_db: Option<f64>,
    enabled: bool,
    level: LoudnessLevel,
    perceptual_loudness_db: Option<f64>,
) -> f32 {
    if !enabled {
        return 1.0;
    }
    let measured_lufs = perceptual_loudness_db
        .filter(|v| v.is_finite())
        .or_else(|| {
            loudness_db
                .filter(|v| v.is_finite())
                .map(|v| v + LoudnessLevel::Aggressive.target_lufs() as f64)
        });
    let Some(lufs) = measured_lufs else {
        return 1.0;
    };
    let gain_mb = (((level.target_lufs() as f64 - lufs) * 100.0) as i32).clamp(-1500, 300);
    10.0_f64.powf(gain_mb as f64 / 2000.0) as f32
}

pub fn playback_output_gain(
    requested_volume: f32,
    sleep_timer_gain: f32,
    transition_gain: f32,
    normalization_gain: f32,
) -> f32 {
    (requested_volume.clamp(0.0, 1.0) * normalization_gain.max(0.0)).min(1.0)
        * sleep_timer_gain.clamp(0.0, 1.0)
        * transition_gain.clamp(0.0, 1.0)
}

pub fn resource_normalization_gain(
    resource: Option<&PlaybackResource>,
    enabled: bool,
    level: LoudnessLevel,
) -> f32 {
    match resource {
        Some(r) => playback_normalization_gain(
            r.loudness_db,
            enabled,
            level,
            r.perceptual_loudness_db,
        ),
        None => 1.0,
    }
}
