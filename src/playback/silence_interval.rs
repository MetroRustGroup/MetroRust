#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SilenceInterval {
    pub start_ms: u64,
    pub end_ms: u64,
}

pub fn detect_silence_intervals(
    rms_windows: &[f32],
    window_duration_ms: u64,
    minimum_silence_ms: u64,
    threshold_db: f32,
) -> Vec<SilenceInterval> {
    if window_duration_ms == 0 || minimum_silence_ms == 0 {
        return Vec::new();
    }
    let threshold = 10.0_f64.powf(threshold_db as f64 / 20.0) as f32;
    let minimum_windows = minimum_silence_ms.div_ceil(window_duration_ms) as usize;
    let mut intervals = Vec::new();
    let mut start: Option<usize> = None;

    for (idx, &rms) in rms_windows.iter().enumerate() {
        let silent = rms.is_finite() && rms >= 0.0 && rms <= threshold;
        if silent && start.is_none() {
            start = Some(idx);
        } else if !silent {
            if let Some(s) = start.take() {
                if idx - s >= minimum_windows {
                    intervals.push(SilenceInterval {
                        start_ms: (s as u64) * window_duration_ms,
                        end_ms: (idx as u64) * window_duration_ms,
                    });
                }
            }
        }
    }

    if let Some(s) = start {
        if rms_windows.len() - s >= minimum_windows {
            intervals.push(SilenceInterval {
                start_ms: (s as u64) * window_duration_ms,
                end_ms: (rms_windows.len() as u64) * window_duration_ms,
            });
        }
    }
    intervals
}
