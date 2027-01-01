use crate::playback::mix::mix_curves::{
    Curve, CustomCurves, bezier, curve_of, equal_power, line,
};

pub const AUTO_VOLUME: i32 = 12;
pub const EQUAL_POWER_VOLUME: i32 = 13;
pub const AUTO_EQ: i32 = 16;
pub const AUTO_BASS_HZ: f64 = 170.0;
const NEUTRAL: f64 = 0.5;
const AUTO_HANDOVER: f64 = 0.625;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxKind {
    Reverb,
    Echo,
    Delay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FxEnvelope {
    Center,
    CutEnd,
    OutEnd,
}

struct FxStyle {
    kind: FxKind,
    beats: f64,
    shape: FxEnvelope,
}

impl FxStyle {
    fn envelope(&self, ramp_width: f64) -> Curve {
        let cut = 1.0 - ramp_width / 8.0;
        match self.shape {
            FxEnvelope::Center => curve_of(vec![
                line(0.0, 0.5, 0.0, 0.5),
                line(0.5, 1.0, 0.5, 0.5),
            ]),
            FxEnvelope::CutEnd => curve_of(vec![
                line(0.0, 0.5, 0.0, 0.0),
                line(0.5, cut, 0.0, 0.5),
                line(cut, 1.0, 0.5, 0.0),
            ]),
            FxEnvelope::OutEnd => curve_of(vec![
                line(0.0, 0.5, 0.0, 0.0),
                line(0.5, 1.0, 0.0, 0.5),
            ]),
        }
    }
}

fn fx_style(id: i32) -> Option<FxStyle> {
    match id {
        1 => Some(FxStyle { kind: FxKind::Reverb, beats: 0.0, shape: FxEnvelope::Center }),
        2 => Some(FxStyle { kind: FxKind::Reverb, beats: 0.0, shape: FxEnvelope::CutEnd }),
        3 => Some(FxStyle { kind: FxKind::Reverb, beats: 0.0, shape: FxEnvelope::OutEnd }),
        4 => Some(FxStyle { kind: FxKind::Echo, beats: 0.5, shape: FxEnvelope::CutEnd }),
        5 => Some(FxStyle { kind: FxKind::Echo, beats: 0.5, shape: FxEnvelope::OutEnd }),
        6 => Some(FxStyle { kind: FxKind::Echo, beats: 0.75, shape: FxEnvelope::CutEnd }),
        7 => Some(FxStyle { kind: FxKind::Echo, beats: 0.75, shape: FxEnvelope::OutEnd }),
        8 => Some(FxStyle { kind: FxKind::Delay, beats: 0.5, shape: FxEnvelope::CutEnd }),
        9 => Some(FxStyle { kind: FxKind::Delay, beats: 0.75, shape: FxEnvelope::CutEnd }),
        10 => Some(FxStyle { kind: FxKind::Echo, beats: 1.0, shape: FxEnvelope::CutEnd }),
        11 => Some(FxStyle { kind: FxKind::Echo, beats: 1.0, shape: FxEnvelope::OutEnd }),
        _ => None,
    }
}

pub fn ramp_width(bars: i32) -> f64 {
    1.0 / (16.0 * bars.clamp(2, 32) as f64)
}

#[derive(Debug, Clone)]
pub struct MixAutomation {
    pub volume_out: Curve,
    pub volume_in: Curve,
    pub eq_low_out: Curve,
    pub eq_mid_out: Curve,
    pub eq_high_out: Curve,
    pub eq_low_in: Curve,
    pub eq_mid_in: Curve,
    pub eq_high_in: Curve,
    pub cutoff_out: Curve,
    pub cutoff_in: Curve,
    pub noise_color_out: Curve,
    pub echo_wet: Curve,
    pub reverb_wet: Curve,
    pub delay_wet: Curve,
    pub effect_beats: f64,
    pub split_bass: bool,
    pub soft_clip: bool,
}

impl MixAutomation {
    pub fn of(
        bars: i32,
        volume: i32,
        eq: i32,
        filter: i32,
        fx: i32,
        custom: Option<&CustomCurves>,
    ) -> Self {
        let width = ramp_width(bars);
        let (volume_out, volume_in) = custom
            .and_then(|c| c.volume.as_ref())
            .map(super::mix_curves::CustomCurve::to_curves)
            .unwrap_or_else(|| volume_curves(volume, width));

        let bands = custom
            .and_then(|c| c.eq.as_ref())
            .map(|c| {
                let (out, into) = c.to_curves();
                EqCurves {
                    low_out: out,
                    low_in: into,
                    mid_out: Curve::constant(NEUTRAL),
                    mid_in: Curve::constant(NEUTRAL),
                    high_out: Curve::constant(NEUTRAL),
                    high_in: Curve::constant(NEUTRAL),
                }
            })
            .unwrap_or_else(|| eq_curves(eq, width));

        let (cutoff_out, cutoff_in, noise_color_out) = custom
            .and_then(|c| c.filter.as_ref())
            .map(|c| {
                let (out, into) = c.to_curves();
                (out, into, Curve::constant(NEUTRAL))
            })
            .unwrap_or_else(|| filter_curves(filter, width));

        let effect = fx_style(fx);
        let wet = |kind: FxKind| -> Curve {
            match &effect {
                Some(e) if e.kind == kind => e.envelope(width),
                _ => Curve::constant(0.0),
            }
        };

        Self {
            volume_out,
            volume_in,
            eq_low_out: bands.low_out,
            eq_mid_out: bands.mid_out,
            eq_high_out: bands.high_out,
            eq_low_in: bands.low_in,
            eq_mid_in: bands.mid_in,
            eq_high_in: bands.high_in,
            cutoff_out,
            cutoff_in,
            noise_color_out,
            echo_wet: wet(FxKind::Echo),
            reverb_wet: wet(FxKind::Reverb),
            delay_wet: wet(FxKind::Delay),
            effect_beats: effect.as_ref().map(|e| e.beats).unwrap_or(1.0),
            split_bass: volume == AUTO_VOLUME
                && eq == AUTO_EQ
                && custom.is_none_or(|c| c.volume.is_none() && c.eq.is_none()),
            soft_clip: volume == AUTO_VOLUME || volume == EQUAL_POWER_VOLUME,
        }
    }
}

fn volume_curves(id: i32, r: f64) -> (Curve, Curve) {
    let tiny = r / 16.0;
    let fade_out_from = |from: f64| {
        curve_of(vec![line(0.0, from, 1.0, 1.0), line(from, 1.0, 1.0, 0.0)])
    };
    let slow_in = || curve_of(vec![line(0.0, 0.5, 0.0, 1.0), line(0.5, 1.0, 1.0, 1.0)]);
    let fast_in = || {
        curve_of(vec![
            line(0.0, 0.5 - r, 0.0, 0.0),
            line(0.5 - r, 0.5, 0.0, 1.0),
            line(0.5, 1.0, 1.0, 1.0),
        ])
    };
    let tiny_in = || {
        curve_of(vec![
            bezier(0.0, tiny, 0.5, 0.5, 0.0, 1.0),
            line(tiny, 1.0, 1.0, 1.0),
        ])
    };
    let cut_out = || {
        curve_of(vec![
            line(0.0, 0.5, 1.0, 1.0),
            line(0.5, 0.5 + r, 1.0, 0.0),
            line(0.5 + r, 1.0, 0.0, 0.0),
        ])
    };
    let late_out = || {
        curve_of(vec![
            line(0.0, 1.0 - tiny, 1.0, 1.0),
            bezier(1.0 - tiny, 1.0, 0.5, 0.5, 1.0, 0.0),
        ])
    };

    match id {
        1 => (cut_out(), fast_in()),
        2 => (
            curve_of(vec![line(0.0, 1.0, 1.0, 0.0)]),
            curve_of(vec![line(0.0, 1.0, 0.0, 1.0)]),
        ),
        5 => (fade_out_from(0.5), slow_in()),
        7 => (late_out(), tiny_in()),
        9 => (late_out(), slow_in()),
        10 => (fade_out_from(0.5), tiny_in()),
        11 => (fade_out_from(1.0 - 16.0 * r), slow_in()),
        AUTO_VOLUME => (
            curve_of(vec![
                line(0.0, AUTO_HANDOVER, 1.0, 1.0),
                equal_power(AUTO_HANDOVER, 1.0, false),
            ]),
            curve_of(vec![
                equal_power(0.0, AUTO_HANDOVER, true),
                line(AUTO_HANDOVER, 1.0, 1.0, 1.0),
            ]),
        ),
        EQUAL_POWER_VOLUME => (
            curve_of(vec![equal_power(0.0, 1.0, false)]),
            curve_of(vec![equal_power(0.0, 1.0, true)]),
        ),
        _ => (
            curve_of(vec![bezier(0.0, 1.0, 0.6, 0.6, 1.0, 0.0)]),
            curve_of(vec![bezier(0.0, 1.0, 0.4, 0.4, 0.0, 1.0)]),
        ),
    }
}

struct EqCurves {
    low_out: Curve,
    low_in: Curve,
    mid_out: Curve,
    mid_in: Curve,
    high_out: Curve,
    high_in: Curve,
}

fn exchange(e: f64, w: f64, from: f64, to: f64) -> Curve {
    curve_of(vec![
        line(0.0, e - w, from, from),
        bezier(e - w, e, 0.5, 0.5, from, to),
        line(e, 1.0, to, to),
    ])
}

fn eq_curves(id: i32, r: f64) -> EqCurves {
    let tiny = r / 16.0;
    let swap = |at: f64, width: f64| EqCurves {
        low_out: exchange(at, width, NEUTRAL, 0.0),
        low_in: exchange(at, width, 0.0, NEUTRAL),
        mid_out: Curve::constant(NEUTRAL),
        mid_in: Curve::constant(NEUTRAL),
        high_out: Curve::constant(NEUTRAL),
        high_in: Curve::constant(NEUTRAL),
    };
    let in_from_cut = curve_of(vec![
        line(0.0, 1.0 - r, 0.0, 0.0),
        bezier(1.0 - r, 1.0, 0.5, 0.5, 0.0, NEUTRAL),
    ]);
    let fade_out = curve_of(vec![
        bezier(0.0, 0.5, 0.75, 0.75, NEUTRAL, 0.0),
        line(0.5, 1.0, 0.0, 0.0),
    ]);
    let cut = 1.0 - r / 2.0;
    let rise = 1.0 - r * 3.0 / 8.0;

    match id {
        1 => EqCurves {
            low_out: exchange(0.5, r, NEUTRAL, 0.0),
            low_in: exchange(0.5, r, 0.0, NEUTRAL),
            mid_out: curve_of(vec![bezier(0.0, 1.0, 0.5, 0.5, NEUTRAL, 0.2)]),
            mid_in: curve_of(vec![bezier(0.0, 1.0, 0.5, 0.5, 0.2, NEUTRAL)]),
            high_out: curve_of(vec![
                bezier(0.0, 0.5, 0.5, 0.5, NEUTRAL, 0.2),
                line(0.5, 1.0, 0.2, 0.2),
            ]),
            high_in: curve_of(vec![
                bezier(0.0, 0.5, 0.5, 0.5, 0.2, NEUTRAL),
                line(0.5, 1.0, NEUTRAL, NEUTRAL),
            ]),
        },
        4 => swap(0.5, r),
        10 => swap(1.0, r),
        11 => swap(tiny, tiny),
        12 => EqCurves {
            low_out: exchange(1.0 - 15.0 * r, r, NEUTRAL, 0.0),
            low_in: in_from_cut,
            mid_out: Curve::constant(NEUTRAL),
            mid_in: Curve::constant(NEUTRAL),
            high_out: Curve::constant(NEUTRAL),
            high_in: Curve::constant(NEUTRAL),
        },
        13 => EqCurves {
            low_out: exchange(tiny, tiny, NEUTRAL, 0.0),
            low_in: in_from_cut,
            mid_out: Curve::constant(NEUTRAL),
            mid_in: Curve::constant(NEUTRAL),
            high_out: Curve::constant(NEUTRAL),
            high_in: Curve::constant(NEUTRAL),
        },
        15 => EqCurves {
            low_out: fade_out,
            low_in: Curve::constant(NEUTRAL),
            mid_out: Curve::constant(NEUTRAL),
            mid_in: Curve::constant(NEUTRAL),
            high_out: Curve::constant(NEUTRAL),
            high_in: Curve::constant(NEUTRAL),
        },
        AUTO_EQ => EqCurves {
            low_out: curve_of(vec![
                line(0.0, cut, NEUTRAL, NEUTRAL),
                line(cut, 1.0, NEUTRAL, 0.0),
            ]),
            low_in: curve_of(vec![
                line(0.0, rise, 0.0, 0.0),
                line(rise, 1.0, 0.0, NEUTRAL),
            ]),
            mid_out: Curve::constant(NEUTRAL),
            mid_in: Curve::constant(NEUTRAL),
            high_out: Curve::constant(NEUTRAL),
            high_in: Curve::constant(NEUTRAL),
        },
        _ => EqCurves {
            low_out: Curve::constant(NEUTRAL),
            low_in: Curve::constant(NEUTRAL),
            mid_out: Curve::constant(NEUTRAL),
            mid_in: Curve::constant(NEUTRAL),
            high_out: Curve::constant(NEUTRAL),
            high_in: Curve::constant(NEUTRAL),
        },
    }
}

fn filter_curves(id: i32, r: f64) -> (Curve, Curve, Curve) {
    let sweep = |out: f64, into: f64| -> (Curve, Curve, Curve) {
        let c_out = if (out - NEUTRAL).abs() < f64::EPSILON {
            Curve::constant(NEUTRAL)
        } else {
            curve_of(vec![
                line(0.0, 0.5, NEUTRAL, NEUTRAL),
                line(0.5, 1.0, NEUTRAL, out),
            ])
        };
        let c_in = if (into - NEUTRAL).abs() < f64::EPSILON {
            Curve::constant(NEUTRAL)
        } else {
            curve_of(vec![
                line(0.0, 0.5, into, NEUTRAL),
                line(0.5, 1.0, NEUTRAL, NEUTRAL),
            ])
        };
        (c_out, c_in, Curve::constant(NEUTRAL))
    };

    match id {
        5 => sweep(NEUTRAL, 1.0),
        6 => sweep(1.0, NEUTRAL),
        7 => sweep(1.0, 1.0),
        9 => sweep(NEUTRAL, 0.0),
        10 => sweep(0.0, NEUTRAL),
        11 => sweep(0.0, 0.0),
        12 => sweep(0.0, 1.0),
        13 => sweep(1.0, 0.0),
        14 => (
            curve_of(vec![
                line(0.0, 0.5, NEUTRAL, NEUTRAL),
                line(0.5, 1.0, 0.664268585, 0.83),
            ]),
            Curve::constant(NEUTRAL),
            Curve::constant(NEUTRAL),
        ),
        15 => (
            Curve::constant(NEUTRAL),
            Curve::constant(NEUTRAL),
            curve_of(vec![
                line(0.0, 0.5, NEUTRAL, NEUTRAL),
                line(0.5, 0.5 + 4.0 * r, NEUTRAL, 0.62),
                line(0.5 + 4.0 * r, 1.0, 0.62, 0.83),
            ]),
        ),
        _ => sweep(NEUTRAL, NEUTRAL),
    }
}
