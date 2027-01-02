use crate::playback::mix_tempo::MixTempo;
use crate::playback::mixing_transition::{
    BEATS_PER_BAR, MIXING_BAR_COUNTS, MIXING_WAVEFORM_PER_SECOND, MixingPresets,
    MixingTransitionSpec, SongAnalysis, available_bars, crossfade_seconds, loudness_at,
    nearest_index, pulse_ratio, transition_start_limits,
};

const SILENCE_LEVEL: f32 = 0.05;
const FULL_ENERGY_SHARE: f32 = 0.75;
const QUIET_SHARE: f32 = 0.3;
const MAX_CUT_SECONDS: f64 = 45.0;
const MAX_SKIP_SECONDS: f64 = 30.0;
const TIMED_CROSSFADE_SECONDS: f64 = 5.0;
const TIMED_SNAP_SECONDS: f64 = 2.0;
const STEADY_TEMPO_SHARE: f64 = 0.04;

pub struct MixSong {
    pub duration_seconds: f64,
    pub envelope: Option<Vec<u8>>,
    pub envelope_start_seconds: f64,
    pub tempo: Option<MixTempo>,
    pub key_name: Option<String>,
}

impl MixSong {
    pub fn from_analysis(analysis: Option<&SongAnalysis>, fallback_duration_seconds: f64) -> Self {
        let waveform = analysis
            .and_then(|a| a.waveform.as_ref())
            .filter(|w| !w.is_empty())
            .cloned();
        let dur = waveform
            .as_ref()
            .map(|w| w.len() as f64 / MIXING_WAVEFORM_PER_SECOND as f64)
            .unwrap_or(fallback_duration_seconds);
        Self {
            duration_seconds: dur,
            envelope: waveform,
            envelope_start_seconds: 0.0,
            tempo: analysis.map(SongAnalysis::to_tempo),
            key_name: analysis.and_then(|a| a.key_name.clone()),
        }
    }

    pub fn bpm(&self) -> Option<f64> {
        self.tempo.as_ref().and_then(|t| t.bpm)
    }

    pub fn beats(&self) -> &[f64] {
        self.tempo.as_ref().map(|t| t.beats.as_slice()).unwrap_or(&[])
    }

    pub fn downbeats(&self) -> &[f64] {
        self.tempo
            .as_ref()
            .map(|t| t.downbeats.as_slice())
            .unwrap_or(&[])
    }

    pub fn edge(&self, outgoing: bool) -> Self {
        Self {
            duration_seconds: self.duration_seconds,
            envelope: self.envelope.clone(),
            envelope_start_seconds: self.envelope_start_seconds,
            tempo: self.tempo.as_ref().map(|t| t.edge(outgoing)),
            key_name: self.key_name.clone(),
        }
    }

    fn audible_seconds(&self) -> (f64, f64) {
        let Some(levels) = &self.envelope else {
            return (0.0, self.duration_seconds);
        };
        let Some(first) = (0..levels.len()).find(|&i| loudness_at(levels, i) >= SILENCE_LEVEL) else {
            return (0.0, self.duration_seconds);
        };
        let last = (0..levels.len())
            .rfind(|&i| loudness_at(levels, i) >= SILENCE_LEVEL)
            .unwrap_or(first);
        let per_sec = MIXING_WAVEFORM_PER_SECOND as f64;
        (
            self.envelope_start_seconds + (first as f64) / per_sec,
            self.envelope_start_seconds + ((last + 1) as f64) / per_sec,
        )
    }
}

pub fn auto_mix_spec(from: &MixSong, to: &MixSong) -> MixingTransitionSpec {
    let outgoing = from.edge(true);
    let incoming = to.edge(false);
    let pulse = pulse_ratio(outgoing.bpm(), incoming.bpm());

    let build_spec = |bars: i32, matched: bool| -> Option<MixingTransitionSpec> {
        let shorter = outgoing.duration_seconds.min(incoming.duration_seconds);
        let timed = if shorter > 0.0 {
            TIMED_CROSSFADE_SECONDS.min(shorter / 2.0)
        } else {
            TIMED_CROSSFADE_SECONDS
        };
        let overlap = if matched {
            crossfade_seconds(bars, outgoing.bpm(), 8.0)
        } else {
            timed
        };
        let limits = transition_start_limits(
            outgoing.duration_seconds,
            incoming.duration_seconds,
            overlap,
            if matched { 3.0 } else { 0.0 },
        );
        let earliest = limits
            .outgoing
            .0
            .max(outgoing.duration_seconds - MAX_CUT_SECONDS - overlap);
        let latest = MAX_SKIP_SECONDS.min(limits.incoming.1);

        let (_, audible_end) = outgoing.audible_seconds();
        let target_out = (audible_end - overlap).clamp(earliest, limits.outgoing.1.max(earliest));
        let outgoing_start = pick_outgoing_start(
            &outgoing,
            target_out,
            earliest,
            limits.outgoing.1.max(earliest),
            overlap,
            matched,
        );

        let (audible_start, _) = incoming.audible_seconds();
        let incoming_start = audible_start.min(latest).clamp(0.0, latest);

        Some(MixingTransitionSpec {
            outgoing_start_ms: (outgoing_start * 1000.0).round() as u64,
            incoming_start_ms: (incoming_start * 1000.0).round() as u64,
            bars,
            preset_id: MixingPresets::DEFAULT.id.to_string(),
            beat_match: matched,
            volume_style: None,
            eq_style: None,
            filter_style: None,
            fx_style: None,
            custom_curves: None,
            timed_seconds: (!matched).then_some(timed),
        })
    };

    if pulse.is_some() && !outgoing.beats().is_empty() && !incoming.beats().is_empty() {
        let wanted = if keys_clash(outgoing.key_name.as_deref(), incoming.key_name.as_deref()) {
            2
        } else {
            4
        };
        let fits = available_bars(
            outgoing.bpm(),
            outgoing.duration_seconds.min(incoming.duration_seconds),
        );
        for &bars in fits.iter().rev() {
            if bars <= wanted {
                if let Some(spec) = build_spec(bars, true) {
                    return spec;
                }
            }
        }
    }

    if let Some(spec) = build_spec(MIXING_BAR_COUNTS[0], false) {
        return spec;
    }

    MixingTransitionSpec {
        outgoing_start_ms: (outgoing.duration_seconds * 1000.0).round() as u64,
        incoming_start_ms: 0,
        bars: MIXING_BAR_COUNTS[0],
        preset_id: MixingPresets::DEFAULT.id.to_string(),
        beat_match: false,
        volume_style: None,
        eq_style: None,
        filter_style: None,
        fx_style: None,
        custom_curves: None,
        timed_seconds: Some(0.0),
    }
}

fn pick_outgoing_start(
    song: &MixSong,
    target: f64,
    lo: f64,
    hi: f64,
    overlap: f64,
    beat_matched: bool,
) -> f64 {
    let starts: Vec<f64> = song
        .downbeats()
        .iter()
        .copied()
        .filter(|&d| d >= lo && d <= hi)
        .collect();
    if starts.is_empty() {
        return target;
    }
    let steady: Vec<f64> = if beat_matched {
        starts
            .iter()
            .copied()
            .filter(|&s| is_steady(song, s, overlap))
            .collect()
    } else {
        Vec::new()
    };
    let pool = if steady.is_empty() { &starts } else { &steady };
    let best = pool
        .iter()
        .copied()
        .min_by(|a, b| (a - target).abs().total_cmp(&(b - target).abs()));
    match best {
        Some(b) if beat_matched || (b - target).abs() <= TIMED_SNAP_SECONDS => b,
        _ => target,
    }
}

fn is_steady(song: &MixSong, start: f64, overlap: f64) -> bool {
    let Some(bpm) = song.bpm() else {
        return true;
    };
    let beats = song.beats();
    let Some(first) = nearest_index(beats, start) else {
        return true;
    };
    let count = (overlap * bpm / 60.0).round() as usize;
    let last = (first + count).min(beats.len().saturating_sub(1));
    let mut b = first;
    while b + BEATS_PER_BAR <= last {
        let span = beats[b + BEATS_PER_BAR] - beats[b];
        if span > 0.0 {
            let local_bpm = 60.0 * (BEATS_PER_BAR as f64) / span;
            if (local_bpm / bpm - 1.0).abs() > STEADY_TEMPO_SHARE {
                return false;
            }
        }
        b += BEATS_PER_BAR;
    }
    true
}

pub fn keys_clash(first: Option<&str>, second: Option<&str>) -> bool {
    let (Some(a), Some(b)) = (first.and_then(camelot_key), second.and_then(camelot_key)) else {
        return false;
    };
    let num_a = a[..a.len() - 1].parse::<i32>().unwrap_or(0);
    let num_b = b[..b.len() - 1].parse::<i32>().unwrap_or(0);
    let mode_a = a.as_bytes()[a.len() - 1];
    let mode_b = b.as_bytes()[b.len() - 1];
    let steps = (num_a - num_b).rem_euclid(12);
    !(steps == 0 || (mode_a == mode_b && (steps == 1 || steps == 11)))
}

fn camelot_key(key: &str) -> Option<String> {
    let trimmed = key.trim().to_ascii_uppercase();
    if trimmed.len() >= 2 && (trimmed.ends_with('A') || trimmed.ends_with('B')) {
        if let Ok(n) = trimmed[..trimmed.len() - 1].parse::<u8>() {
            if (1..=12).contains(&n) {
                return Some(trimmed);
            }
        }
    }
    None
}

#[allow(dead_code)]
fn _thresholds_used() -> (f32, f32) {
    (FULL_ENERGY_SHARE, QUIET_SHARE)
}
