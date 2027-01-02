use crate::playback::mixing_transition::{BEATS_PER_BAR, EDGE_GAP_SECONDS, nearest_index};
use std::f64::consts::PI;

#[derive(Debug, Clone)]
pub struct TempoFit {
    pub bpm: f64,
    pub phase: f64,
    pub agreement: f64,
}

impl TempoFit {
    pub fn steady(&self) -> bool {
        self.agreement >= 0.65
    }
}

#[derive(Debug, Clone)]
pub struct MixTempo {
    pub bpm: Option<f64>,
    pub partial: bool,
    pub beats: Vec<f64>,
    pub downbeats: Vec<f64>,
    split: Option<usize>,
}

impl MixTempo {
    pub fn new(
        estimate: Option<f64>,
        detected: Vec<f64>,
        bars: Vec<f64>,
        song_seconds: f64,
        partial: bool,
    ) -> Self {
        let fit = if partial {
            None
        } else {
            fit_tempo(&detected, estimate)
        };
        let bpm = if partial {
            estimate
        } else {
            fit.as_ref().map(|f| f.bpm)
        };
        let split = if partial {
            (1..detected.len()).find(|&i| detected[i] - detected[i - 1] > EDGE_GAP_SECONDS)
        } else {
            None
        };

        let beats = if let Some(ref f) = fit {
            if detected.len() < 4 {
                detected
            } else {
                let grid = if f.steady() {
                    local_beats(f, &detected)
                } else {
                    fill_gaps(&detected, 60.0 / f.bpm)
                };
                let smoothed = if f.steady() {
                    smooth(&smooth(&grid, 2 * BEATS_PER_BAR), 2 * BEATS_PER_BAR)
                } else {
                    follow_tempo(&grid)
                };
                cover_song(&smoothed, song_seconds)
            }
        } else {
            detected
        };

        let downbeats = compute_downbeats(partial, &beats, &bars, fit.as_ref());

        Self {
            bpm,
            partial,
            beats,
            downbeats,
            split,
        }
    }

    pub fn edge(&self, outgoing: bool) -> Self {
        let Some(boundary) = self.split else {
            return self.clone();
        };
        let local = if outgoing {
            self.beats[boundary..].to_vec()
        } else {
            self.beats[..boundary].to_vec()
        };
        if local.len() < 2 {
            return Self::new(None, Vec::new(), Vec::new(), 0.0, true);
        }
        let (Some(&first), Some(&last)) = (local.first(), local.last()) else {
            return Self::new(None, Vec::new(), Vec::new(), 0.0, true);
        };
        let span = last - first;
        let tempo = if span > 0.0 {
            60.0 * ((local.len() - 1) as f64) / span
        } else {
            0.0
        };
        let meter = self
            .downbeats
            .iter()
            .copied()
            .filter(|&d| d >= first && d <= last)
            .collect();
        Self {
            bpm: (tempo > 0.0).then_some(tempo),
            partial: true,
            beats: local,
            downbeats: meter,
            split: None,
        }
    }

    pub fn at(&self, seconds: f64) -> Option<Self> {
        if !self.partial {
            return Some(self.clone());
        }
        let outgoing = self.split.is_some_and(|s| seconds >= self.beats[s] - 0.001);
        let local = self.edge(outgoing);
        let first = *local.beats.first()?;
        let last = *local.beats.last()?;
        if seconds >= first - 0.001 && seconds <= last + 0.001 {
            Some(local)
        } else {
            None
        }
    }
}

fn compute_downbeats(
    partial: bool,
    beats: &[f64],
    bars: &[f64],
    fit: Option<&TempoFit>,
) -> Vec<f64> {
    if partial || beats.is_empty() {
        return bars.to_vec();
    }
    let mut indices: Vec<usize> = bars
        .iter()
        .filter_map(|&b| nearest_index(beats, b))
        .collect();
    indices.dedup();
    if fit.is_some_and(TempoFit::steady) && indices.len() >= BEATS_PER_BAR {
        let mut votes = [0usize; BEATS_PER_BAR];
        for &idx in &indices {
            votes[idx % BEATS_PER_BAR] += 1;
        }
        let first = votes
            .iter()
            .enumerate()
            .max_by_key(|&(_, count)| count)
            .map(|(i, _)| i)
            .unwrap_or(0);
        if (votes[first] as f64) >= (indices.len() as f64) * 0.8 {
            return beats
                .iter()
                .enumerate()
                .filter(|(i, _)| i % BEATS_PER_BAR == first)
                .map(|(_, &b)| b)
                .collect();
        }
    }
    let gaps_in_four = indices
        .windows(2)
        .filter(|w| w[1].saturating_sub(w[0]) == BEATS_PER_BAR)
        .count();
    let total_gaps = indices.len().saturating_sub(1);
    if gaps_in_four * 2 <= total_gaps {
        return indices.into_iter().map(|i| beats[i]).collect();
    }
    let mut last: isize = -(BEATS_PER_BAR as isize);
    let whole: Vec<usize> = indices
        .into_iter()
        .filter(|&idx| {
            let idx_i = idx as isize;
            if idx_i - last >= BEATS_PER_BAR as isize {
                last = idx_i;
                true
            } else {
                false
            }
        })
        .collect();
    whole.into_iter().map(|i| beats[i]).collect()
}

pub fn fit_tempo(beats: &[f64], estimate: Option<f64>) -> Option<TempoFit> {
    let est = estimate.filter(|e| e.is_finite() && *e > 0.0)?;
    if beats.len() < 4 {
        return Some(TempoFit {
            bpm: est,
            phase: 0.0,
            agreement: 0.0,
        });
    }
    let span = *beats.last()? - *beats.first()?;
    let est_beats = span * est / 60.0;
    if est_beats < 1.0
        || est_beats > (beats.len() as f64) * 4.0
        || beats.windows(2).any(|w| w[1] <= w[0])
    {
        return None;
    }
    if beats.len() < 8 {
        return Some(TempoFit {
            bpm: est,
            phase: 0.0,
            agreement: 0.0,
        });
    }

    let samples: Vec<f64> = if beats.len() <= 1024 {
        beats.to_vec()
    } else {
        (0..1024)
            .map(|i| beats[(i * beats.len()) / 1024])
            .collect()
    };

    let mut step = 60.0 / (4.0 * span);
    let mut radius = (est * 0.02 / step).ceil() as isize;
    let mut best = TempoFit {
        bpm: est,
        phase: 0.0,
        agreement: 0.0,
    };
    for _ in 0..3 {
        let center = best.bpm;
        for i in -radius..=radius {
            let bpm = center + (i as f64) * step;
            let freq = 2.0 * PI * bpm / 60.0;
            let mut x = 0.0;
            let mut y = 0.0;
            for &beat in &samples {
                x += (beat * freq).cos();
                y += (beat * freq).sin();
            }
            let agreement = (x * x + y * y).sqrt() / (samples.len() as f64);
            if agreement > best.agreement {
                best = TempoFit {
                    bpm,
                    phase: y.atan2(x) / freq,
                    agreement,
                };
            }
        }
        step /= 8.0;
        radius = 5;
    }
    Some(best)
}

fn local_beats(fit: &TempoFit, times: &[f64]) -> Vec<f64> {
    let period = 60.0 / fit.bpm;
    let slot = |t: f64| ((t - fit.phase) / period).round();
    let offset = |t: f64| t - fit.phase - slot(t) * period;
    let first = slot(times[0]);
    let anchors: Vec<f64> = times
        .iter()
        .copied()
        .filter(|&t| offset(t).abs() < period / 5.0)
        .collect();
    if anchors.is_empty() {
        return times.to_vec();
    }
    let offsets: Vec<f64> = anchors.iter().copied().map(offset).collect();
    let width = offsets.len().min(2 * 8 * BEATS_PER_BAR + 1);
    let mut local = vec![0.0; width];
    let mut next = 0usize;
    let last_time = *times.last().unwrap_or(&times[0]);
    let count = ((slot(last_time) - first) as usize).saturating_add(1);
    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let beat = first + (idx as f64);
        while next < anchors.len() && slot(anchors[next]) < beat {
            next += 1;
        }
        let max_start = offsets.len().saturating_sub(width);
        let start = next.saturating_sub(width / 2).min(max_start);
        local.copy_from_slice(&offsets[start..start + width]);
        local.sort_by(f64::total_cmp);
        out.push(fit.phase + beat * period + local[width / 2]);
    }
    out
}

fn fill_gaps(times: &[f64], period: f64) -> Vec<f64> {
    if times.is_empty() {
        return Vec::new();
    }
    let mut out = vec![times[0]];
    for w in times.windows(2) {
        let gap = w[1] - w[0];
        let count = ((gap / period).round() as usize).max(1);
        for j in 1..count {
            out.push(w[0] + gap * (j as f64) / (count as f64));
        }
        out.push(w[1]);
    }
    out
}

fn cover_song(times: &[f64], song_seconds: f64) -> Vec<f64> {
    if times.len() < 2 {
        return times.to_vec();
    }
    let span = (4 * BEATS_PER_BAR).min(times.len() - 1);
    let head = (times[span] - times[0]) / (span as f64);
    let tail = (times[times.len() - 1] - times[times.len() - 1 - span]) / (span as f64);
    let before = if head > 0.0 {
        (times[0] / head).max(0.0) as usize
    } else {
        0
    };
    let last = times.last().copied().unwrap_or(0.0);
    let after = if tail > 0.0 {
        ((song_seconds - last) / tail).max(0.0) as usize
    } else {
        0
    };
    let mut out = Vec::with_capacity(before + times.len() + after);
    for i in (1..=before).rev() {
        out.push(times[0] - (i as f64) * head);
    }
    out.extend_from_slice(times);
    for i in 1..=after {
        out.push(last + (i as f64) * tail);
    }
    out
}

fn follow_tempo(times: &[f64]) -> Vec<f64> {
    let wide = smooth(&smooth(times, 2 * BEATS_PER_BAR), 2 * BEATS_PER_BAR);
    let near = smooth(times, 2);
    let mut out = Vec::with_capacity(times.len());
    for i in 0..times.len() {
        let lo = i.saturating_sub(BEATS_PER_BAR);
        let hi = (i + BEATS_PER_BAR).min(times.len() - 1);
        let count = (hi - lo + 1) as f64;
        let avg_diff: f64 = (lo..=hi).map(|j| near[j] - wide[j]).sum::<f64>() / count;
        let weight = ((avg_diff.abs() - 0.04) / 0.04).clamp(0.0, 1.0);
        out.push(wide[i] + (near[i] - wide[i]) * weight);
    }
    out
}

fn smooth(times: &[f64], reach: usize) -> Vec<f64> {
    if times.len() < 2 {
        return times.to_vec();
    }
    let radius = reach.min(times.len() - 1);
    if radius == 0 {
        return times.to_vec();
    }
    let last = times.len() - 1;
    let head = (times[radius] - times[0]) / (radius as f64);
    let tail = (times[last] - times[last - radius]) / (radius as f64);
    let denom = (2 * radius + 1) as f64;
    let mut out = Vec::with_capacity(times.len());
    for i in 0..times.len() {
        let mut sum = 0.0;
        let i_s = i as isize;
        let rad_s = radius as isize;
        for j in (i_s - rad_s)..=(i_s + rad_s) {
            sum += if j < 0 {
                times[0] + (j as f64) * head
            } else if j > last as isize {
                times[last] + ((j - last as isize) as f64) * tail
            } else {
                times[j as usize]
            };
        }
        out.push(sum / denom);
    }
    out
}
