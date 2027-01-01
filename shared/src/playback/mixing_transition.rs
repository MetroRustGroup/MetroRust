use crate::playback::mix::mix_curves::CustomCurves;
use crate::playback::mix::mix_styles::{AUTO_EQ, AUTO_VOLUME, EQUAL_POWER_VOLUME, MixAutomation};
use crate::playback::mix_tempo::MixTempo;
use serde::{Deserialize, Serialize};

pub const MIXING_BAR_COUNTS: &[i32] = &[2, 4, 8, 16];
pub const MAX_MIX_SECONDS: f64 = 35.0;
pub const MAX_MIX_SHARE: f64 = 0.2;
pub const BEATS_PER_BAR: usize = 4;
pub const MAX_BEATMATCH_STRETCH: f64 = 0.08;
pub const MIXING_WAVEFORM_PER_SECOND: usize = 10;
pub const LOCAL_GRID_SUFFIX: &str = "+local";
pub const EDGE_GAP_SECONDS: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixingPreset {
    pub id: &'static str,
    pub volume: i32,
    pub eq: i32,
    pub filter: i32,
    pub fx: i32,
}

impl MixingPreset {
    pub fn is_none(&self) -> bool {
        self.id == "none"
    }
}

pub struct MixingPresets;

impl MixingPresets {
    pub const FADE: MixingPreset = MixingPreset { id: "fade", volume: 6, eq: 4, filter: 0, fx: 0 };
    pub const RISE: MixingPreset = MixingPreset { id: "rise", volume: 7, eq: 10, filter: 13, fx: 0 };
    pub const BLEND: MixingPreset = MixingPreset { id: "blend", volume: 7, eq: 1, filter: 0, fx: 0 };
    pub const WAVE: MixingPreset = MixingPreset { id: "wave", volume: 7, eq: 4, filter: 11, fx: 0 };
    pub const MELT: MixingPreset = MixingPreset { id: "melt", volume: 5, eq: 4, filter: 7, fx: 0 };
    pub const SLAM: MixingPreset = MixingPreset { id: "slam", volume: 1, eq: 0, filter: 0, fx: 0 };
    pub const DISSOLVE: MixingPreset = MixingPreset { id: "dissolve", volume: 9, eq: 10, filter: 14, fx: 5 };
    pub const SURGE: MixingPreset = MixingPreset { id: "surge", volume: 9, eq: 10, filter: 14, fx: 3 };
    pub const AFTERGLOW: MixingPreset = MixingPreset { id: "afterglow", volume: 6, eq: 4, filter: 0, fx: 1 };
    pub const NONE: MixingPreset = MixingPreset { id: "none", volume: 0, eq: 0, filter: 0, fx: 0 };
    pub const DEFAULT: MixingPreset = MixingPreset { id: "short_blend", volume: AUTO_VOLUME, eq: AUTO_EQ, filter: 0, fx: 0 };

    pub const ALL: &'static [MixingPreset] = &[
        Self::FADE,
        Self::RISE,
        Self::BLEND,
        Self::WAVE,
        Self::MELT,
        Self::SLAM,
        Self::DISSOLVE,
        Self::SURGE,
        Self::AFTERGLOW,
    ];

    pub fn by_id(id: &str) -> MixingPreset {
        if let Some(p) = Self::ALL.iter().find(|p| p.id == id) {
            return *p;
        }
        if id == Self::NONE.id {
            return Self::NONE;
        }
        if id == Self::DEFAULT.id {
            return Self::DEFAULT;
        }
        match id {
            "smooth" | "clean_fade" => Self::FADE,
            "long_blend" => Self::BLEND,
            "quick" => Self::SLAM,
            _ => Self::FADE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MixingTransitionSpec {
    pub outgoing_start_ms: u64,
    pub incoming_start_ms: u64,
    pub bars: i32,
    pub preset_id: String,
    pub beat_match: bool,
    pub volume_style: Option<i32>,
    pub eq_style: Option<i32>,
    pub filter_style: Option<i32>,
    pub fx_style: Option<i32>,
    pub custom_curves: Option<CustomCurves>,
    pub timed_seconds: Option<f64>,
}

impl MixingTransitionSpec {
    pub fn preset(&self) -> MixingPreset {
        MixingPresets::by_id(&self.preset_id)
    }

    pub fn blend_seconds(&self, outgoing_bpm: Option<f64>) -> f64 {
        self.timed_seconds
            .unwrap_or_else(|| crossfade_seconds(self.bars, outgoing_bpm, 8.0))
    }

    pub fn automation(&self) -> MixAutomation {
        let preset = self.preset();
        let timed_auto = self.timed_seconds.is_some() && preset == MixingPresets::DEFAULT;
        MixAutomation::of(
            self.bars,
            self.volume_style.unwrap_or(if timed_auto {
                EQUAL_POWER_VOLUME
            } else {
                preset.volume
            }),
            self.eq_style.unwrap_or(if timed_auto { 0 } else { preset.eq }),
            self.filter_style.unwrap_or(preset.filter),
            self.fx_style.unwrap_or(preset.fx),
            self.custom_curves.as_ref(),
        )
    }
}

#[derive(Debug, Clone)]
pub struct SongAnalysis {
    pub song_id: String,
    pub bpm: Option<f64>,
    pub beats: Vec<f64>,
    pub downbeats: Vec<f64>,
    pub key_name: Option<String>,
    pub waveform: Option<Vec<u8>>,
    pub detector_id: String,
}

impl SongAnalysis {
    pub fn to_tempo(&self) -> MixTempo {
        let song_seconds = self
            .waveform
            .as_ref()
            .map(|w| w.len() as f64 / MIXING_WAVEFORM_PER_SECOND as f64)
            .unwrap_or(0.0);
        MixTempo::new(
            self.bpm,
            self.beats.clone(),
            self.downbeats.clone(),
            song_seconds,
            self.detector_id.ends_with(LOCAL_GRID_SUFFIX),
        )
    }
}

pub fn mixing_playlist_key(playlist_id: &str) -> &str {
    playlist_id.strip_prefix("VL").unwrap_or(playlist_id)
}

pub fn crossfade_seconds(bars: i32, bpm: Option<f64>, fallback_seconds: f64) -> f64 {
    match bpm {
        Some(b) if b.is_finite() && b > 0.0 => (bars as f64) * 4.0 * 60.0 / b,
        _ => fallback_seconds,
    }
}

pub fn available_bars(bpm: Option<f64>, shorter_song_seconds: f64) -> Vec<i32> {
    let fits: Vec<i32> = MIXING_BAR_COUNTS
        .iter()
        .copied()
        .filter(|&b| {
            let secs = crossfade_seconds(b, bpm, 8.0);
            secs <= MAX_MIX_SECONDS
                && (shorter_song_seconds <= 0.0 || secs <= shorter_song_seconds * MAX_MIX_SHARE)
        })
        .collect();
    if fits.is_empty() {
        vec![MIXING_BAR_COUNTS[0]]
    } else {
        fits
    }
}

pub fn pulse_ratio(outgoing_bpm: Option<f64>, incoming_bpm: Option<f64>) -> Option<(usize, usize)> {
    let out_bpm = outgoing_bpm.filter(|b| b.is_finite() && *b > 0.0)?;
    let in_bpm = incoming_bpm.filter(|b| b.is_finite() && *b > 0.0)?;
    let ratios = [(1usize, 1usize), (1, 2), (2, 1)];
    let best = ratios
        .into_iter()
        .map(|(o, i)| {
            let stretch = (out_bpm * (i as f64) / (in_bpm * (o as f64)) - 1.0).abs();
            ((o, i), stretch)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    (best.1 <= MAX_BEATMATCH_STRETCH).then_some(best.0)
}

pub fn nearest_index(times: &[f64], seconds: f64) -> Option<usize> {
    if times.is_empty() {
        return None;
    }
    let idx = times.partition_point(|&t| t < seconds);
    if idx == 0 {
        Some(0)
    } else if idx >= times.len() {
        Some(times.len() - 1)
    } else if times[idx] - seconds < seconds - times[idx - 1] {
        Some(idx)
    } else {
        Some(idx - 1)
    }
}

pub fn snap_beat(beats: &[f64], downbeats: &[f64], seconds: f64, reach_beats: f64) -> Option<usize> {
    let beat = nearest_index(beats, seconds)?;
    let Some(downbeat) = nearest_index(downbeats, seconds) else {
        return Some(beat);
    };
    if beats.len() <= 1 {
        return Some(beat);
    }
    let period = (beats[beats.len() - 1] - beats[0]) / ((beats.len() - 1) as f64);
    if (downbeats[downbeat] - seconds).abs() > period * reach_beats {
        return Some(beat);
    }
    nearest_index(beats, downbeats[downbeat])
}

pub fn loudness_at(waveform: &[u8], index: usize) -> f32 {
    waveform.get(index).map(|&b| b as f32 / 255.0).unwrap_or(0.0)
}

pub struct TransitionStartLimits {
    pub outgoing: (f64, f64),
    pub incoming: (f64, f64),
}

pub fn transition_start_limits(
    outgoing_duration_seconds: f64,
    incoming_duration_seconds: f64,
    overlap_seconds: f64,
    release_seconds: f64,
) -> TransitionStartLimits {
    const START_MARGIN_SECONDS: f64 = 15.0;
    let outgoing_latest = (outgoing_duration_seconds - overlap_seconds - release_seconds).max(0.0);
    let outgoing_earliest = (outgoing_duration_seconds / 2.0 + START_MARGIN_SECONDS).min(outgoing_latest);
    let incoming_latest = (incoming_duration_seconds / 2.0 - START_MARGIN_SECONDS - overlap_seconds).max(0.0);
    TransitionStartLimits {
        outgoing: (outgoing_earliest, outgoing_latest),
        incoming: (0.0, incoming_latest),
    }
}
