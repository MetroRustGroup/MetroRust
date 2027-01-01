pub const ACTIVE_LYRIC_GAP_HIDE_MS: i64 = 5_000;
pub const ACTIVE_LYRIC_TAIL_HIDE_MS: i64 = 2_000;

/// Pure visibility check matching `ActiveLyricsLine` in `PlayerLayout.kt`.
pub fn should_show_active_lyric_line(
    has_timing: bool,
    pos_ms: i64,
    first_line_start_ms: Option<i64>,
    prev_line_end_ms: Option<i64>,
    cur_line_start_ms: Option<i64>,
    next_line_start_ms: Option<i64>,
    is_after_last_line: bool,
    last_line_end_ms: Option<i64>,
) -> bool {
    if !has_timing {
        return false;
    }
    if let Some(first_ms) = first_line_start_ms
        && cur_line_start_ms.is_none()
        && first_ms - pos_ms > ACTIVE_LYRIC_GAP_HIDE_MS
    {
        return false;
    }
    if is_after_last_line
        && let Some(last_end) = last_line_end_ms
        && pos_ms - last_end > ACTIVE_LYRIC_TAIL_HIDE_MS
    {
        return false;
    }
    if let (Some(prev_end), Some(next_start)) = (prev_line_end_ms, next_line_start_ms)
        && cur_line_start_ms.is_none()
        && next_start - prev_end > ACTIVE_LYRIC_GAP_HIDE_MS
    {
        return false;
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PackedLyrics {
    pub show_active: bool,
    pub show_next: bool,
    pub show_prev: bool,
    pub total_height: f32,
}

/// Greedy 3-slot layout packer matching `ActiveLyricsLine` (`fillHeight = true`).
pub fn pack_active_lyrics(
    max_height: f32,
    spacing: f32,
    active_h: f32,
    next_h: Option<f32>,
    prev_h: Option<f32>,
) -> PackedLyrics {
    if active_h <= 0.0 || active_h > max_height {
        return PackedLyrics {
            show_active: false,
            show_next: false,
            show_prev: false,
            total_height: 0.0,
        };
    }

    let mut used = active_h;
    let mut show_next = false;
    let next_absent_or_fit = match next_h {
        Some(nh) if nh > 0.0 => {
            if used + spacing + nh <= max_height {
                used += spacing + nh;
                show_next = true;
                true
            } else {
                false
            }
        }
        _ => true,
    };

    let mut show_prev = false;
    if next_absent_or_fit
        && let Some(ph) = prev_h
        && ph > 0.0
        && used + spacing + ph <= max_height
    {
        used += spacing + ph;
        show_prev = true;
    }

    PackedLyrics {
        show_active: true,
        show_next,
        show_prev,
        total_height: used,
    }
}

/// Constrains subtitle card drag offsets inside the fullscreen viewport bounds.
pub fn clamp_subtitle_offset(
    offset: (f32, f32),
    viewport: (f32, f32),
    card: (f32, f32),
) -> (f32, f32) {
    let max_x = ((viewport.0 - card.0) * 0.5).max(0.0);
    let max_y = ((viewport.1 - card.1) * 0.5).max(0.0);
    (offset.0.clamp(-max_x, max_x), offset.1.clamp(-max_y, max_y))
}

pub fn zoomed_lyrics_text_size(current_sp: f32, pinch_scale: f32) -> f32 {
    (current_sp * pinch_scale).clamp(14.0, 48.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_lyrics_packer_prioritizes_active_then_next_then_prev() {
        let fit_all = pack_active_lyrics(120.0, 4.0, 32.0, Some(28.0), Some(28.0));
        assert!(fit_all.show_active && fit_all.show_next && fit_all.show_prev);

        // If `next` didn't fit, `prev` must stay hidden even if smaller.
        let skip_prev = pack_active_lyrics(70.0, 4.0, 32.0, Some(40.0), Some(20.0));
        assert!(skip_prev.show_active && !skip_prev.show_next && !skip_prev.show_prev);
    }

    #[test]
    fn subtitle_offset_clamps_to_viewport_half_margins() {
        assert_eq!(
            clamp_subtitle_offset((500.0, -400.0), (1000.0, 800.0), (400.0, 120.0)),
            (300.0, -340.0)
        );
    }
}
