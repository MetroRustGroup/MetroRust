use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

#[derive(Debug, Clone)]
pub struct CurveSegment {
    pub start: f64,
    pub end: f64,
    xs: Vec<f64>,
    ys: Vec<f64>,
}

impl CurveSegment {
    pub fn at(&self, u: f64) -> f64 {
        let x = if self.end > self.start {
            ((u - self.start) / (self.end - self.start)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if self.xs.len() == 2 {
            return self.ys[0] + (self.ys[1] - self.ys[0]) * x;
        }
        let mut low = 0.0;
        let mut high = 1.0;
        for _ in 0..16 {
            let mid = (low + high) / 2.0;
            if cubic(&self.xs, mid) < x {
                low = mid;
            } else {
                high = mid;
            }
        }
        cubic(&self.ys, (low + high) / 2.0)
    }
}

fn cubic(p: &[f64], t: f64) -> f64 {
    let s = 1.0 - t;
    s * s * s * p[0] + 3.0 * s * s * t * p[1] + 3.0 * s * t * t * p[2] + t * t * t * p[3]
}

#[derive(Debug, Clone)]
pub struct Curve {
    pub segments: Vec<CurveSegment>,
}

impl Curve {
    pub fn constant(value: f64) -> Self {
        Self {
            segments: vec![line(0.0, 1.0, value, value)],
        }
    }

    pub fn at(&self, u: f64) -> f64 {
        let clamped = u.clamp(0.0, 1.0);
        let segment = self
            .segments
            .iter()
            .find(|s| clamped < s.end)
            .or_else(|| self.segments.last());
        segment.map(|s| s.at(clamped)).unwrap_or(0.5)
    }
}

pub fn line(start: f64, end: f64, from: f64, to: f64) -> CurveSegment {
    CurveSegment {
        start,
        end,
        xs: vec![0.0, 1.0],
        ys: vec![from, to],
    }
}

pub fn bezier(start: f64, end: f64, x1: f64, x2: f64, from: f64, to: f64) -> CurveSegment {
    CurveSegment {
        start,
        end,
        xs: vec![0.0, x1, x2, 1.0],
        ys: vec![from, from, to, to],
    }
}

pub fn equal_power(start: f64, end: f64, rising: bool) -> CurveSegment {
    CurveSegment {
        start,
        end,
        xs: vec![0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0],
        ys: if rising {
            vec![0.0, PI / 6.0, 1.0, 1.0]
        } else {
            vec![1.0, 1.0, PI / 6.0, 0.0]
        },
    }
}

pub fn curve_of(segments: Vec<CurveSegment>) -> Curve {
    Curve {
        segments: segments
            .into_iter()
            .filter(|s| (s.end - s.start).abs() > 0.0)
            .collect(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub u: f64,
    pub value: f64,
}

impl CurvePoint {
    pub fn of(u: f64, value: f64) -> Self {
        Self {
            u: (u.clamp(0.0, 1.0) * 1000.0).round() / 1000.0,
            value: (value.clamp(0.0, 1.0) * 1000.0).round() / 1000.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomCurve {
    pub outgoing: Vec<CurvePoint>,
    pub incoming: Vec<CurvePoint>,
}

impl CustomCurve {
    pub fn side(&self, incoming: bool) -> &[CurvePoint] {
        if incoming {
            &self.incoming
        } else {
            &self.outgoing
        }
    }

    pub fn from_curves(outgoing: &Curve, incoming: &Curve) -> Self {
        Self {
            outgoing: vec![
                CurvePoint::of(0.0, outgoing.at(0.0)),
                CurvePoint::of(1.0, outgoing.at(1.0)),
            ],
            incoming: vec![
                CurvePoint::of(0.0, incoming.at(0.0)),
                CurvePoint::of(1.0, incoming.at(1.0)),
            ],
        }
    }

    pub fn to_curves(&self) -> (Curve, Curve) {
        (points_to_curve(&self.outgoing), points_to_curve(&self.incoming))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CustomCurves {
    pub volume: Option<CustomCurve>,
    pub eq: Option<CustomCurve>,
    pub filter: Option<CustomCurve>,
}

impl CustomCurves {
    pub fn is_empty(&self) -> bool {
        self.volume.is_none() && self.eq.is_none() && self.filter.is_none()
    }
}

pub fn points_to_curve(points: &[CurvePoint]) -> Curve {
    let segments: Vec<CurveSegment> = points
        .windows(2)
        .filter_map(|w| {
            let (a, b) = (w[0], w[1]);
            (b.u > a.u).then(|| line(a.u, b.u, a.value, b.value))
        })
        .collect();
    if segments.is_empty() {
        Curve::constant(0.5)
    } else {
        Curve { segments }
    }
}

pub fn smooth_step(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
