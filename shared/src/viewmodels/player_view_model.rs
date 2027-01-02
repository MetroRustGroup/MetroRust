use std::sync::Mutex;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawerKind {
    Lyrics,
    Queue,
}

/// Unified transition state machine for fullscreen right-side drawers (Lyrics / Queue).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DrawerState {
    Closed,
    Opening(f32),
    Open(DrawerKind),
    BackGesture { kind: DrawerKind, progress: f32 },
    Closing { kind: DrawerKind, progress: f32 },
}

impl DrawerState {
    pub fn is_split_screen(&self) -> bool {
        !matches!(self, Self::Closed)
    }

    pub fn active_kind(&self) -> Option<DrawerKind> {
        match *self {
            Self::Closed => None,
            Self::Opening(_) => None,
            Self::Open(kind) | Self::BackGesture { kind, .. } | Self::Closing { kind, .. } => {
                Some(kind)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandscapeMode {
    SplitStandard,
    LyricsExpanded,
    LyricsBesideCover,
    CanvasOverlay,
}

pub fn resolve_landscape_mode(
    reading_lyrics: bool,
    overlay_controls: bool,
    uses_canvas_thumbnail: bool,
    show_video_surface: bool,
) -> LandscapeMode {
    if overlay_controls && reading_lyrics {
        LandscapeMode::LyricsBesideCover
    } else if reading_lyrics {
        LandscapeMode::LyricsExpanded
    } else if overlay_controls && uses_canvas_thumbnail && !show_video_surface {
        LandscapeMode::CanvasOverlay
    } else {
        LandscapeMode::SplitStandard
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayerStyle {
    #[default]
    Modern,
    Vintage,
    Classic,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FullscreenState {
    pub controls_visible: bool,
    pub display_second: u64,
    pub subtitle_offset: (f32, f32),
}

impl Default for FullscreenState {
    fn default() -> Self {
        Self {
            controls_visible: true,
            display_second: 0,
            subtitle_offset: (0.0, 0.0),
        }
    }
}

impl FullscreenState {
    /// Throttles display timestamp updates to whole seconds with equality suppression.
    pub fn update_display_second(&mut self, pos_ms: i64) -> bool {
        let next = (pos_ms.max(0) as u64) / 1000;
        if next != self.display_second {
            self.display_second = next;
            true
        } else {
            false
        }
    }
}

pub const LANDSCAPE_PLAYER_ARTWORK_SIZE: f32 = 392.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LandscapeLayoutMetrics {
    pub control_width: f32,
    pub artwork_size: f32,
    pub compact_control_pane: bool,
}

/// Computes split-landscape player dimensions, safely clamping below narrow split-window bounds.
pub fn compute_landscape_metrics(
    max_width: f32,
    max_height: f32,
    reading_lyrics: bool,
    is_tv: bool,
) -> LandscapeLayoutMetrics {
    let half_w = (max_width * 0.5).max(0.0);
    let control_width = if reading_lyrics {
        let min_ctrl = 268.0_f32.min(half_w);
        (max_width * 0.4).clamp(min_ctrl, half_w)
    } else {
        half_w
    };
    let art_cap = if is_tv { 360.0 } else { LANDSCAPE_PLAYER_ARTWORK_SIZE };
    let artwork_size = (max_height - 150.0)
        .min(max_width - control_width - 48.0)
        .clamp(160.0, art_cap);
    LandscapeLayoutMetrics {
        control_width,
        artwork_size,
        compact_control_pane: control_width < 400.0,
    }
}

/// Pure predicate matching `PlayerBottomControls.shouldShowVideoButton`.
pub fn should_show_video_button(
    is_listen_together_guest: bool,
    hide_video_songs: bool,
    video_playback_enabled: bool,
    song_id: Option<&str>,
    is_local_song: bool,
    is_uploaded_song: bool,
) -> bool {
    if is_listen_together_guest || hide_video_songs || !video_playback_enabled {
        return false;
    }
    let Some(id) = song_id.filter(|s| !s.is_empty()) else {
        return false;
    };
    if is_local_song || is_uploaded_song || id.starts_with("local_") {
        return false;
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuestVolumeMemory {
    pub last_audible: f32,
}

impl Default for GuestVolumeMemory {
    fn default() -> Self {
        Self { last_audible: 1.0 }
    }
}

impl GuestVolumeMemory {
    pub fn observe(&mut self, volume: f32) {
        if volume > 0.01 {
            self.last_audible = volume.clamp(0.0, 1.0);
        }
    }

    pub fn toggle(&self, current: f32) -> f32 {
        if current > 0.01 {
            0.0
        } else {
            self.last_audible.max(0.25)
        }
    }
}

pub fn sleep_timer_description(
    remaining_ms: Option<i64>,
    end_of_song: bool,
    end_of_playlist: bool,
) -> String {
    if end_of_playlist {
        return "Sleep timer: stop at end of playlist".to_string();
    }
    if end_of_song {
        return "Sleep timer: stop at end of song".to_string();
    }
    let Some(ms) = remaining_ms.filter(|&v| v > 0) else {
        return "Sleep timer off".to_string();
    };
    let mins = ms / 60_000;
    if mins <= 0 {
        "Sleep timer: less than one minute remaining".to_string()
    } else if mins < 60 {
        format!("Sleep timer: {mins}m remaining")
    } else {
        let hrs = mins / 60;
        let rem_m = mins % 60;
        format!("Sleep timer: {hrs}h {rem_m}m remaining")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReorderState {
    Idle,
    Dragging { anchor_key: u64, order: Vec<u64> },
    AwaitingAck { order: Vec<u64> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueUiAction {
    PlayIndex(usize),
    RemoveIndex(usize),
    ClearQueue,
    UndoRemoval,
    ToggleShuffle,
    CycleRepeat,
    ToggleLike(String),
    AddToPlaylist(String),
    CloseDrawer,
}

impl QueueUiAction {
    pub fn allowed_for_guest(&self) -> bool {
        match self {
            Self::ToggleLike(_) | Self::AddToPlaylist(_) | Self::CloseDrawer => true,
            Self::PlayIndex(_)
            | Self::RemoveIndex(_)
            | Self::ClearQueue
            | Self::UndoRemoval
            | Self::ToggleShuffle
            | Self::CycleRepeat => false,
        }
    }
}

// ---------------------------------------------------------------------------
// MetroProgress transition state & edge-fade mask (1:1 port of MetroProgress.kt)
// ---------------------------------------------------------------------------

pub const METRO_CONTAINER_HEIGHT_PX: f32 = 48.0;
pub const METRO_TRAIN_HEIGHT_PX: f32 = 22.0;
pub const METRO_TRACK_THICKNESS_PX: f32 = 4.0;
pub const METRO_EDGE_FADE_MAX_PX: f32 = 16.0;
pub const METRO_BACKWARD_FADE_MS: f32 = 200.0;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetroSkipEvent {
    pub seq: u64,
    pub backward_destination: Option<String>,
}

/// Thread-safe Rust equivalent of `MetroEasterEggState.kt`.
#[derive(Debug, Default)]
pub struct MetroEasterEggState {
    latest_skip: Mutex<MetroSkipEvent>,
}

impl MetroEasterEggState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_skip(&self, backward_destination: Option<&str>) {
        if let Ok(mut guard) = self.latest_skip.lock() {
            guard.seq = guard.seq.wrapping_add(1);
            guard.backward_destination = backward_destination.map(str::to_string);
        }
    }

    pub fn latest_skip(&self) -> MetroSkipEvent {
        self.latest_skip
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum MetroTransitionKind {
    BackwardFade {
        start_pos: f32,
    },
    ForwardExit {
        start_pos: f32,
        target: f32,
        duration_ms: f32,
    },
}

#[derive(Debug, Clone, Copy)]
struct ActiveMetroTransition {
    kind: MetroTransitionKind,
    started_at: Instant,
}

/// Pure Rust port of `MetroProgressTransitionState` from `MetroProgress.kt`.
#[derive(Debug, Clone)]
pub struct MetroProgressTransitionState {
    previous_song_id: Option<String>,
    current_track_song_id: Option<String>,
    last_seen_skip_seq: u64,
    last_song_progress: f32,
    pub is_transitioning: bool,
    pub head_fraction: f32,
    pub alpha: f32,
    pub track_width_px: f32,
    active: Option<ActiveMetroTransition>,
}

impl Default for MetroProgressTransitionState {
    fn default() -> Self {
        Self::new(0)
    }
}

impl MetroProgressTransitionState {
    pub fn new(initial_skip_seq: u64) -> Self {
        Self {
            previous_song_id: None,
            current_track_song_id: None,
            last_seen_skip_seq: initial_skip_seq,
            last_song_progress: 0.0,
            is_transitioning: false,
            head_fraction: 0.0,
            alpha: 1.0,
            track_width_px: 380.0,
            active: None,
        }
    }

    pub fn set_track_width(&mut self, width_px: f32) {
        if width_px.is_finite() && width_px > 0.0 {
            self.track_width_px = width_px;
        }
    }

    pub fn reset(&mut self) {
        self.previous_song_id = None;
        self.current_track_song_id = None;
        self.last_song_progress = 0.0;
        self.is_transitioning = false;
        self.head_fraction = 0.0;
        self.alpha = 1.0;
        self.active = None;
    }

    /// Mirrors `LaunchedEffect(isDragging)` in `MetroProgress.kt`.
    pub fn on_drag_started(&mut self) {
        if self.is_transitioning {
            self.active = None;
            self.alpha = 1.0;
            self.is_transitioning = false;
        }
    }

    /// Call on normal playback ticks so `last_song_progress` stays current.
    pub fn observe_progress(&mut self, song_id: Option<&str>, progress: f32, is_dragging: bool) {
        if !is_dragging && self.is_transitioning {
            return;
        }
        let p = progress.clamp(0.0, 1.0);
        if song_id.is_some() && song_id == self.current_track_song_id.as_deref() {
            self.last_song_progress = p;
        }
    }

    /// Mirrors `LaunchedEffect(songId)` in `MetroProgress.kt`.
    /// Returns `true` if a 60 FPS transition timer should run.
    pub fn on_song_changed(
        &mut self,
        song_id: &str,
        easter_egg: &MetroEasterEggState,
        is_dragging: bool,
        animate: bool,
        train_aspect_ratio: f32,
        now: Instant,
    ) -> bool {
        if song_id.is_empty() {
            self.reset();
            return false;
        }

        let prev = self.previous_song_id.replace(song_id.to_string());
        let Some(prev_id) = prev else {
            self.current_track_song_id = Some(song_id.to_string());
            return false;
        };
        if prev_id == song_id {
            self.current_track_song_id = Some(song_id.to_string());
            return false;
        }

        let skip = easter_egg.latest_skip();
        let backward = skip.seq != self.last_seen_skip_seq
            && skip.backward_destination.as_deref() == Some(song_id);
        self.last_seen_skip_seq = skip.seq;

        // If a rapid skip interrupts an in-flight transition, continue from current head_fraction.
        let start_position = if self.is_transitioning {
            self.active = None;
            self.head_fraction
        } else {
            self.last_song_progress
        };

        self.current_track_song_id = Some(song_id.to_string());

        if !animate || is_dragging {
            self.last_song_progress = 0.0;
            self.head_fraction = 0.0;
            self.alpha = 1.0;
            self.is_transitioning = false;
            self.active = None;
            return false;
        }

        if backward {
            self.is_transitioning = true;
            self.head_fraction = start_position;
            self.alpha = 1.0;
            self.active = Some(ActiveMetroTransition {
                kind: MetroTransitionKind::BackwardFade {
                    start_pos: start_position,
                },
                started_at: now,
            });
            return true;
        }

        if self.track_width_px > 0.0 {
            let rail_top_px = (METRO_CONTAINER_HEIGHT_PX / 2.0) - (METRO_TRACK_THICKNESS_PX / 2.0);
            let effective_train_h = METRO_TRAIN_HEIGHT_PX.min(rail_top_px.max(0.0));
            let effective_train_w = effective_train_h * train_aspect_ratio.max(0.5);
            let train_width_fraction = effective_train_w / self.track_width_px;
            let target = 1.0 + train_width_fraction;

            if start_position < target {
                let distance = (target - start_position).max(0.15);
                let duration_ms = (distance * 450.0).clamp(280.0, 650.0);
                self.is_transitioning = true;
                self.head_fraction = start_position;
                self.alpha = 1.0;
                self.active = Some(ActiveMetroTransition {
                    kind: MetroTransitionKind::ForwardExit {
                        start_pos: start_position,
                        target,
                        duration_ms,
                    },
                    started_at: now,
                });
                return true;
            }
        }

        self.last_song_progress = 0.0;
        self.head_fraction = 0.0;
        self.alpha = 1.0;
        self.is_transitioning = false;
        self.active = None;
        false
    }

    /// Advances the active transition; returns `true` while still running.
    pub fn tick(&mut self, now: Instant) -> bool {
        let Some(anim) = self.active else {
            self.is_transitioning = false;
            return false;
        };

        let elapsed_ms = now.saturating_duration_since(anim.started_at).as_secs_f32() * 1000.0;
        match anim.kind {
            MetroTransitionKind::BackwardFade { start_pos } => {
                let t = (elapsed_ms / METRO_BACKWARD_FADE_MS).clamp(0.0, 1.0);
                if t >= 1.0 {
                    self.active = None;
                    self.is_transitioning = false;
                    self.head_fraction = 0.0;
                    self.alpha = 1.0;
                    self.last_song_progress = 0.0;
                    false
                } else {
                    self.head_fraction = start_pos;
                    self.alpha = 1.0 - cubic_bezier(0.4, 0.0, 0.2, 1.0, t);
                    true
                }
            }
            MetroTransitionKind::ForwardExit {
                start_pos,
                target,
                duration_ms,
            } => {
                let t = (elapsed_ms / duration_ms).clamp(0.0, 1.0);
                if t >= 1.0 {
                    self.active = None;
                    self.is_transitioning = false;
                    self.head_fraction = 0.0;
                    self.alpha = 1.0;
                    self.last_song_progress = 0.0;
                    false
                } else {
                    let eased = cubic_bezier(0.4, 0.0, 1.0, 1.0, t); // FastOutLinearInEasing
                    self.head_fraction = start_pos + (target - start_pos) * eased;
                    self.alpha = 1.0;
                    true
                }
            }
        }
    }
}

/// Exact pixel-level replica of `BlendMode.DstIn` horizontal 16px edge fade from `MetroProgress.kt`.
/// Returns `None` when the train is clear of both edges so the caller can reuse the unmasked bitmap.
pub fn apply_metro_edge_fade_rgba(
    src_rgba: &[u8],
    width: u32,
    height: u32,
    head_fraction: f32,
    track_width_px: f32,
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || track_width_px <= 0.0 || head_fraction <= 0.0 {
        return None;
    }
    let rail_top_px = (METRO_CONTAINER_HEIGHT_PX / 2.0) - (METRO_TRACK_THICKNESS_PX / 2.0);
    let effective_train_h = METRO_TRAIN_HEIGHT_PX.min(rail_top_px.max(0.0));
    let aspect = width as f32 / height as f32;
    let effective_train_w = effective_train_h * aspect;

    let head_x = track_width_px * head_fraction;
    let train_left_x = head_x - effective_train_w;
    let edge_fade_px = METRO_EDGE_FADE_MAX_PX.min(track_width_px / 2.0);
    let needs_edge_fade = train_left_x < edge_fade_px || head_x > track_width_px - edge_fade_px;

    if !needs_edge_fade {
        return None;
    }

    let w = width as usize;
    let h = height as usize;
    let mut col_masks = vec![1.0_f32; w];
    for (col, mask) in col_masks.iter_mut().enumerate() {
        let u = (col as f32 + 0.5) / w as f32;
        let track_x = train_left_x + u * effective_train_w;
        *mask = if track_x <= 0.0 || track_x >= track_width_px {
            0.0
        } else if edge_fade_px <= 0.0 {
            1.0
        } else {
            let left = (track_x / edge_fade_px).clamp(0.0, 1.0);
            let right = ((track_width_px - track_x) / edge_fade_px).clamp(0.0, 1.0);
            left.min(right)
        };
    }

    let mut out = src_rgba.to_vec();
    for row in 0..h {
        let row_start = row * w * 4;
        for (col, &mask) in col_masks.iter().enumerate() {
            if mask < 0.999 {
                let a_idx = row_start + col * 4 + 3;
                out[a_idx] = (out[a_idx] as f32 * mask).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    Some(out)
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let ax = 1.0 - 3.0 * x2 + 3.0 * x1;
    let bx = 3.0 * x2 - 6.0 * x1;
    let cx = 3.0 * x1;

    let mut u = t;
    for _ in 0..5 {
        let x = ((ax * u + bx) * u + cx) * u;
        let dx = (3.0 * ax * u + 2.0 * bx) * u + cx;
        if dx.abs() < 1e-5 {
            break;
        }
        u = (u - (x - t) / dx).clamp(0.0, 1.0);
    }

    let ay = 1.0 - 3.0 * y2 + 3.0 * y1;
    let by = 3.0 * y2 - 6.0 * y1;
    let cy = 3.0 * y1;
    ((ay * u + by) * u + cy) * u
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn landscape_metrics_clamp_narrow_split_panes_without_panicking() {
        let narrow = compute_landscape_metrics(500.0, 600.0, true, false);
        assert!((narrow.control_width - 250.0).abs() < 0.01);
        assert!(narrow.compact_control_pane);

        let wide = compute_landscape_metrics(1400.0, 900.0, false, false);
        assert!((wide.control_width - 700.0).abs() < 0.01);
        assert!((wide.artwork_size - LANDSCAPE_PLAYER_ARTWORK_SIZE).abs() < 0.01);
    }

    #[test]
    fn guest_volume_restores_floor_and_video_gate_blocks_local_ids() {
        let mut mem = GuestVolumeMemory::default();
        mem.observe(0.10);
        assert!((mem.toggle(0.0) - 0.25).abs() < 0.001);
        assert!((mem.toggle(0.5) - 0.0).abs() < 0.001);

        assert!(!should_show_video_button(false, false, true, Some("local_1"), false, false));
        assert!(should_show_video_button(false, false, true, Some("dQw4w9WgXcQ"), false, false));
    }

    #[test]
    fn metro_progress_transitions_forward_and_backward() {
        let t0 = Instant::now();
        let easter_egg = MetroEasterEggState::new();
        let mut state = MetroProgressTransitionState::new(easter_egg.latest_skip().seq);
        state.set_track_width(400.0);

        assert!(!state.on_song_changed("song_a", &easter_egg, false, true, 3.5, t0));
        state.observe_progress(Some("song_a"), 0.5, false);

        // Forward skip drives train off the right edge
        assert!(state.on_song_changed("song_b", &easter_egg, false, true, 3.5, t0));
        assert!(state.is_transitioning);
        assert!(state.tick(t0 + Duration::from_millis(120)));
        assert!(state.head_fraction > 0.5);
        assert!(!state.tick(t0 + Duration::from_millis(700)));
        assert!(!state.is_transitioning);
        assert!((state.head_fraction - 0.0).abs() < 0.001);

        // Backward skip fades out in place over 200ms
        state.observe_progress(Some("song_b"), 0.4, false);
        easter_egg.mark_skip(Some("song_a"));
        assert!(state.on_song_changed("song_a", &easter_egg, false, true, 3.5, t0));
        assert!(state.tick(t0 + Duration::from_millis(100)));
        assert!((state.head_fraction - 0.4).abs() < 0.001);
        assert!(state.alpha < 1.0 && state.alpha > 0.0);
        assert!(!state.tick(t0 + Duration::from_millis(250)));
        assert!(!state.is_transitioning);
    }
}