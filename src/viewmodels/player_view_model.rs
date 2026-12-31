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

#[cfg(test)]
mod tests {
    use super::*;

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
}
