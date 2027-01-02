use crate::AppWindow;
use crate::cover_art::rgba_to_slint_image;
use metrolist_shared::viewmodels::player_view_model::{
    MetroEasterEggState, MetroProgressTransitionState, apply_metro_edge_fade_rgba,
};
use slint::{ComponentHandle, Image, Timer, TimerMode};
use std::cell::{Cell, OnceCell, RefCell};
use std::time::{Duration, Instant};

struct MetroTrainAsset {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    unmasked: Image,
    aspect_ratio: f32,
}

pub(crate) struct MetroUiRuntime {
    asset: Option<MetroTrainAsset>,
    state: RefCell<MetroProgressTransitionState>,
    is_dragging: Cell<bool>,
    last_was_masked: Cell<bool>,
    timer: Timer,
}

impl MetroUiRuntime {
    fn new() -> Self {
        const TRAIN_BYTES: &[u8] =
            include_bytes!("../../shared/ui/resources/drawable/metro_train.webp");
        let asset = image::load_from_memory(TRAIN_BYTES).ok().map(|img| {
            let rgba = img.to_rgba8();
            let (width, height) = (rgba.width(), rgba.height());
            let raw = rgba.into_raw();
            let unmasked = rgba_to_slint_image(&(width, height, raw.clone()));
            MetroTrainAsset {
                width,
                height,
                rgba: raw,
                unmasked,
                aspect_ratio: width as f32 / height.max(1) as f32,
            }
        });
        Self {
            asset,
            state: RefCell::new(MetroProgressTransitionState::new(0)),
            is_dragging: Cell::new(false),
            last_was_masked: Cell::new(false),
            timer: Timer::default(),
        }
    }

    fn apply_train_mask(&self, ui: &AppWindow, head: f32, width_px: f32) {
        if ui.get_slider_style() != 1 {
            return;
        }
        let Some(asset) = &self.asset else {
            return;
        };
        if let Some(masked) =
            apply_metro_edge_fade_rgba(&asset.rgba, asset.width, asset.height, head, width_px)
        {
            ui.set_metro_train_image(rgba_to_slint_image(&(asset.width, asset.height, masked)));
            self.last_was_masked.set(true);
        } else if self.last_was_masked.replace(false) {
            ui.set_metro_train_image(asset.unmasked.clone());
        }
    }
}

fn with_metro<R>(f: impl FnOnce(&MetroUiRuntime) -> R) -> R {
    thread_local! {
        static RT: OnceCell<MetroUiRuntime> = const { OnceCell::new() };
    }
    RT.with(|cell| f(cell.get_or_init(MetroUiRuntime::new)))
}

pub(crate) fn metro_init_ui(ui: &AppWindow) {
    with_metro(|rt| {
        if let Some(a) = &rt.asset {
            ui.set_metro_train_image(a.unmasked.clone());
            ui.set_metro_train_aspect_ratio(a.aspect_ratio);
            ui.set_has_metro_train_image(true);
        }
    });
}

pub(crate) fn metro_on_song_changed(
    ui: &AppWindow,
    easter_egg: &MetroEasterEggState,
    song_id: &str,
) {
    let ui_weak = ui.as_weak();
    let animate = ui.get_show_fullscreen_player() && ui.get_slider_style() == 1;
    with_metro(|rt| {
        rt.timer.stop();
        let aspect = rt.asset.as_ref().map_or(3.5, |a| a.aspect_ratio);
        let (running, head, alpha, width_px) = {
            let mut s = rt.state.borrow_mut();
            let running = s.on_song_changed(
                song_id,
                easter_egg,
                rt.is_dragging.get(),
                animate,
                aspect,
                Instant::now(),
            );
            (running, s.head_fraction, s.alpha, s.track_width_px)
        };
        ui.set_metro_transition_active(running);
        ui.set_metro_transition_head(head);
        ui.set_metro_transition_alpha(alpha);
        rt.apply_train_mask(ui, head, width_px);

        if running {
            rt.timer
                .start(TimerMode::Repeated, Duration::from_millis(16), move || {
                    let Some(ui) = ui_weak.upgrade() else {
                        return;
                    };
                    with_metro(|rt| {
                        let (still, head, alpha, width_px) = {
                            let mut s = rt.state.borrow_mut();
                            let still = s.tick(Instant::now());
                            (still, s.head_fraction, s.alpha, s.track_width_px)
                        };
                        if !still {
                            rt.timer.stop();
                        }
                        ui.set_metro_transition_active(still);
                        ui.set_metro_transition_head(head);
                        ui.set_metro_transition_alpha(alpha);
                        rt.apply_train_mask(&ui, head, width_px);
                    });
                });
        }
    });
}

pub(crate) fn metro_on_track_cleared(ui: &AppWindow) {
    with_metro(|rt| {
        rt.timer.stop();
        rt.is_dragging.set(false);
        rt.state.borrow_mut().reset();
        ui.set_metro_transition_active(false);
        ui.set_metro_transition_head(0.0);
        ui.set_metro_transition_alpha(1.0);
        if let Some(a) = &rt.asset {
            ui.set_metro_train_image(a.unmasked.clone());
            rt.last_was_masked.set(false);
        }
    });
}

pub(crate) fn metro_observe_progress(ui: &AppWindow, cur_id: &str, ratio: f32) {
    with_metro(|rt| {
        let dragging = rt.is_dragging.get();
        let (transitioning, width_px) = {
            let mut s = rt.state.borrow_mut();
            s.observe_progress(Some(cur_id), ratio, dragging);
            (s.is_transitioning, s.track_width_px)
        };
        if !dragging && !transitioning {
            rt.apply_train_mask(ui, ratio, width_px);
        }
    });
}

pub(crate) fn metro_end_drag_at(ui: &AppWindow, ratio: f32) {
    with_metro(|rt| {
        rt.is_dragging.set(false);
        let width_px = rt.state.borrow().track_width_px;
        rt.apply_train_mask(ui, ratio, width_px);
    });
}

pub(crate) fn register_metro_callbacks(ui: &AppWindow) {
    let w = ui.as_weak();
    ui.on_metro_drag_started(move |ratio| {
        if let Some(ui) = w.upgrade()
            && ratio.is_finite()
        {
            with_metro(|rt| {
                rt.timer.stop();
                rt.is_dragging.set(true);
                let width_px = {
                    let mut s = rt.state.borrow_mut();
                    s.on_drag_started();
                    s.track_width_px
                };
                ui.set_metro_transition_active(false);
                ui.set_metro_transition_alpha(1.0);
                rt.apply_train_mask(&ui, ratio.clamp(0.0, 1.0), width_px);
            });
        }
    });

    let w = ui.as_weak();
    ui.on_metro_drag_moved(move |ratio| {
        if let Some(ui) = w.upgrade()
            && ratio.is_finite()
        {
            with_metro(|rt| {
                let width_px = rt.state.borrow().track_width_px;
                rt.apply_train_mask(&ui, ratio.clamp(0.0, 1.0), width_px);
            });
        }
    });

    let w = ui.as_weak();
    ui.on_metro_drag_cancelled(move || {
        if let Some(ui) = w.upgrade() {
            metro_end_drag_at(&ui, ui.get_progress().clamp(0.0, 1.0));
        }
    });

    ui.on_metro_track_width_changed(move |width_px| {
        with_metro(|rt| rt.state.borrow_mut().set_track_width(width_px));
    });
}
