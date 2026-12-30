use metro_cli::engine;
use metro_cli::models::{Command, Event, PlaybackStatus, Track};
use metro_cli::mpris;
use metro_cli::source;
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString,
    VecModel,
};
use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::Duration;

slint::include_modules!();

type DecodedRgba = (u32, u32, Vec<u8>);

#[derive(Clone, Copy)]
struct DynamicPalette {
    accent: (u8, u8, u8),
    accent_container: (u8, u8, u8),
    on_accent: (u8, u8, u8),
    player_bg: (u8, u8, u8),
}

impl Default for DynamicPalette {
    fn default() -> Self {
        Self {
            accent: (168, 199, 250),
            accent_container: (36, 52, 77),
            on_accent: (11, 25, 44),
            player_bg: (24, 24, 32),
        }
    }
}

#[derive(Clone)]
struct CachedCover {
    rgba: DecodedRgba,
    blurred: DecodedRgba,
    palette: DynamicPalette,
}

type CoverCache = Arc<Mutex<HashMap<String, CachedCover>>>;

fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn rgba_to_slint_image((w, h, pixels): &DecodedRgba) -> Image {
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, *w, *h);
    Image::from_rgba8(buf)
}

fn cached_cover(cache: &CoverCache, url: Option<&str>) -> Option<CachedCover> {
    let url = url?;
    let guard = cache.lock().ok()?;
    guard.get(url).cloned()
}

fn make_blurred_cover((w, h, pixels): &DecodedRgba) -> DecodedRgba {
    if let Some(buf) = image::RgbaImage::from_raw(*w, *h, pixels.clone()) {
        let small =
            image::imageops::resize(&buf, 48, 48, image::imageops::FilterType::Triangle);
        let blurred = image::imageops::blur(&small, 5.0);
        return (blurred.width(), blurred.height(), blurred.into_raw());
    }
    (*w, *h, pixels.clone())
}

fn extract_palette((_, _, pixels): &DecodedRgba) -> DynamicPalette {
    let mut r_sum = 0.0f64;
    let mut g_sum = 0.0f64;
    let mut b_sum = 0.0f64;
    let mut weight_sum = 0.0f64;

    for chunk in pixels.chunks_exact(4).step_by(4) {
        let (r, g, b, a) = (
            chunk[0] as f64 / 255.0,
            chunk[1] as f64 / 255.0,
            chunk[2] as f64 / 255.0,
            chunk[3],
        );
        if a < 128 {
            continue;
        }

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let sat = if max > 0.001 { (max - min) / max } else { 0.0 };

        if sat > 0.22 && max > 0.18 && min < 0.88 {
            let weight = sat * sat;
            r_sum += r * weight;
            g_sum += g * weight;
            b_sum += b * weight;
            weight_sum += weight;
        }
    }

    if weight_sum < 1.0 {
        return DynamicPalette::default();
    }

    let (mut r, mut g, mut b) = (r_sum / weight_sum, g_sum / weight_sum, b_sum / weight_sum);

    let lum = 0.299 * r + 0.587 * g + 0.114 * b;
    if lum < 0.62 {
        let boost = (0.62 - lum) / (1.0 - lum).max(0.01);
        r += (1.0 - r) * boost * 0.78;
        g += (1.0 - g) * boost * 0.78;
        b += (1.0 - b) * boost * 0.78;
    }

    let to_u8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let blend = |base: f64, tint: f64, alpha: f64| to_u8(base * (1.0 - alpha) + tint * alpha);

    DynamicPalette {
        accent: (to_u8(r), to_u8(g), to_u8(b)),
        accent_container: (
            blend(0.11, r, 0.26),
            blend(0.11, g, 0.26),
            blend(0.14, b, 0.26),
        ),
        on_accent: (
            blend(0.04, r, 0.14),
            blend(0.04, g, 0.14),
            blend(0.06, b, 0.14),
        ),
        player_bg: (
            blend(0.09, r, 0.12),
            blend(0.09, g, 0.12),
            blend(0.12, b, 0.12),
        ),
    }
}

fn apply_palette(ui: &AppWindow, p: DynamicPalette) {
    let theme = ui.global::<Theme>();
    theme.set_accent(Color::from_rgb_u8(p.accent.0, p.accent.1, p.accent.2));
    theme.set_accent_container(Color::from_rgb_u8(
        p.accent_container.0,
        p.accent_container.1,
        p.accent_container.2,
    ));
    theme.set_on_accent(Color::from_rgb_u8(
        p.on_accent.0,
        p.on_accent.1,
        p.on_accent.2,
    ));
    theme.set_player_bg(Color::from_rgb_u8(
        p.player_bg.0,
        p.player_bg.1,
        p.player_bg.2,
    ));
}

fn to_ui_items(tracks: &[Track], cache: &CoverCache) -> Vec<TrackItem> {
    tracks
        .iter()
        .map(|t| {
            let cover = cached_cover(cache, t.thumbnail_url.as_deref())
                .map(|c| rgba_to_slint_image(&c.rgba));
            TrackItem {
                video_id: t.video_id.clone().into(),
                title: t.title.clone().into(),
                artist: t.artist.clone().into(),
                duration: t.duration.map(format_duration).unwrap_or_default().into(),
                has_cover: cover.is_some(),
                cover: cover.unwrap_or_default(),
            }
        })
        .collect()
}

fn patch_model_cover(model_rc: ModelRc<TrackItem>, video_id: &str, img: &Image) {
    if let Some(model) = model_rc.as_any().downcast_ref::<VecModel<TrackItem>>() {
        for i in 0..model.row_count() {
            if let Some(mut item) = model.row_data(i) {
                if item.video_id.as_str() == video_id && !item.has_cover {
                    item.cover = img.clone();
                    item.has_cover = true;
                    model.set_row_data(i, item);
                }
            }
        }
    }
}

fn spawn_cover_fetch(
    rt: &tokio::runtime::Handle,
    ui_weak: slint::Weak<AppWindow>,
    cache: CoverCache,
    video_id: String,
    url: String,
) {
    if cache
        .lock()
        .map(|g| g.contains_key(&url))
        .unwrap_or(false)
    {
        return;
    }

    rt.spawn(async move {
        let Some(bytes) = source::fetch_bytes(&url).await else {
            return;
        };

        let decoded = tokio::task::spawn_blocking(move || {
            let img = image::load_from_memory(&bytes).ok()?;
            let rgba_buf = img.to_rgba8();
            let rgba = (rgba_buf.width(), rgba_buf.height(), rgba_buf.into_raw());
            let blurred = make_blurred_cover(&rgba);
            let palette = extract_palette(&rgba);
            Some(CachedCover {
                rgba,
                blurred,
                palette,
            })
        })
        .await
        .ok()
        .flatten();

        let Some(cover) = decoded else {
            return;
        };

        if let Ok(mut guard) = cache.lock() {
            if guard.len() > 256 {
                guard.clear();
            }
            guard.insert(url, cover.clone());
        }

        let _ = ui_weak.upgrade_in_event_loop(move |ui| {
            let img = rgba_to_slint_image(&cover.rgba);

            if ui.get_current_video_id().as_str() == video_id {
                ui.set_now_playing_cover(img.clone());
                ui.set_now_playing_blurred_cover(rgba_to_slint_image(&cover.blurred));
                ui.set_has_now_playing_cover(true);
                apply_palette(&ui, cover.palette);
            }

            patch_model_cover(ui.get_home_tracks(), &video_id, &img);
            patch_model_cover(ui.get_search_results(), &video_id, &img);
            patch_model_cover(ui.get_queue_items(), &video_id, &img);
        });
    });
}

fn main() -> Result<(), Box<dyn Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    let _guard = rt.enter();
    let handle = engine::start()?;

    mpris::start(handle.cmd_tx.clone(), handle.subscribe());

    let ui = AppWindow::new()?;
    let home_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let search_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let queue_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let cover_cache: CoverCache = Arc::new(Mutex::new(HashMap::new()));
    let current_duration: Arc<Mutex<Option<Duration>>> = Arc::new(Mutex::new(None));

    let tx = handle.cmd_tx.clone();
    let ui_weak = ui.as_weak();
    ui.on_search(move |query| {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_search_query(query.clone());
            ui.set_show_suggestions(false);
            ui.set_status_text(format!("Searching '{query}'...").into());
        }
        let _ = tx.send(Command::Search(query.to_string()));
    });

    let tx = handle.cmd_tx.clone();
    ui.on_search_edited(move |text| {
        let _ = tx.send(Command::SearchSuggestions(text.to_string()));
    });

    let tx = handle.cmd_tx.clone();
    let ui_weak = ui.as_weak();
    ui.on_toggle_autoplay(move || {
        if let Some(ui) = ui_weak.upgrade() {
            let next = !ui.get_autoplay();
            ui.set_autoplay(next);
            let _ = tx.send(Command::SetAutoplay(next));
        }
    });

    let tx = handle.cmd_tx.clone();
    let ui_weak = ui.as_weak();
    ui.on_refresh_home(move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_is_loading_home(true);
            ui.set_status_text("Refreshing suggestions...".into());
        }
        let _ = tx.send(Command::LoadHome {
            force_refresh: true,
        });
    });

    let tx = handle.cmd_tx.clone();
    let home_ref = Arc::clone(&home_tracks);
    ui.on_play_home(move |idx| {
        if let Ok(guard) = home_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::PlayTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let home_ref = Arc::clone(&home_tracks);
    ui.on_queue_home(move |idx| {
        if let Ok(guard) = home_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::EnqueueTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let results_ref = Arc::clone(&search_tracks);
    ui.on_play_result(move |idx| {
        if let Ok(guard) = results_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::PlayTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let results_ref = Arc::clone(&search_tracks);
    ui.on_queue_result(move |idx| {
        if let Ok(guard) = results_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::EnqueueTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let queue_ref = Arc::clone(&queue_tracks);
    ui.on_play_queue_item(move |idx| {
        let index = idx as usize;
        if let Ok(guard) = queue_ref.lock() {
            if let Some(track) = guard.get(index).cloned() {
                let _ = tx.send(Command::RemoveFromQueue(index));
                let _ = tx.send(Command::PlayTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    ui.on_remove_queue_item(move |idx| {
        let _ = tx.send(Command::RemoveFromQueue(idx as usize));
    });

    let tx = handle.cmd_tx.clone();
    ui.on_clear_queue(move || {
        let _ = tx.send(Command::ClearQueue);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_toggle_pause(move || {
        let _ = tx.send(Command::TogglePause);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_prev_track(move || {
        let _ = tx.send(Command::Previous);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_next_track(move || {
        let _ = tx.send(Command::Next);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_volume_changed(move |vol| {
        let _ = tx.send(Command::SetVolume(vol / 100.0));
    });

    let tx = handle.cmd_tx.clone();
    let dur_ref = Arc::clone(&current_duration);
    ui.on_seek_to(move |ratio| {
        if let Ok(guard) = dur_ref.lock() {
            if let Some(total) = *guard {
                let target_secs = total.as_secs_f64() * (ratio.clamp(0.0, 1.0) as f64);
                let _ = tx.send(Command::Seek(Duration::from_secs_f64(target_secs)));
            }
        }
    });

    let ui_weak = ui.as_weak();
    let home_bg = Arc::clone(&home_tracks);
    let results_bg = Arc::clone(&search_tracks);
    let queue_bg = Arc::clone(&queue_tracks);
    let cache_bg = Arc::clone(&cover_cache);
    let dur_bg = Arc::clone(&current_duration);
    let rt_handle = rt.handle().clone();
    let mut evt_rx = handle.subscribe();

    handle.send(Command::LoadHome {
        force_refresh: false,
    });

    rt.spawn(async move {
        loop {
            match evt_rx.recv().await {
                Ok(evt) => {
                    match &evt {
                        Event::HomeLoaded(tracks)
                        | Event::SearchResults { tracks, .. }
                        | Event::QueueChanged(tracks) => {
                            for t in tracks {
                                if let Some(url) = &t.thumbnail_url {
                                    spawn_cover_fetch(
                                        &rt_handle,
                                        ui_weak.clone(),
                                        Arc::clone(&cache_bg),
                                        t.video_id.clone(),
                                        url.clone(),
                                    );
                                }
                            }
                        }
                        Event::TrackChanged(Some(t)) => {
                            if let Some(url) = &t.thumbnail_url {
                                spawn_cover_fetch(
                                    &rt_handle,
                                    ui_weak.clone(),
                                    Arc::clone(&cache_bg),
                                    t.video_id.clone(),
                                    url.clone(),
                                );
                            }
                        }
                        _ => {}
                    }

                    let ui_weak = ui_weak.clone();
                    let home_bg = Arc::clone(&home_bg);
                    let results_bg = Arc::clone(&results_bg);
                    let queue_bg = Arc::clone(&queue_bg);
                    let cache_ui = Arc::clone(&cache_bg);
                    let dur_ui = Arc::clone(&dur_bg);

                    let _ = ui_weak.upgrade_in_event_loop(move |ui| match evt {
                        Event::HomeLoaded(tracks) => {
                            let count = tracks.len();
                            let ui_items = to_ui_items(&tracks, &cache_ui);
                            if let Ok(mut guard) = home_bg.lock() {
                                *guard = tracks;
                            }
                            ui.set_home_tracks(ModelRc::new(VecModel::from(ui_items)));
                            ui.set_is_loading_home(false);
                            if ui.get_current_video_id().is_empty() {
                                ui.set_status_text(format!("{count} suggestions ready").into());
                            }
                        }
                        Event::SearchResults { query, tracks } => {
                            let count = tracks.len();
                            let ui_items = to_ui_items(&tracks, &cache_ui);
                            if let Ok(mut guard) = results_bg.lock() {
                                *guard = tracks;
                            }
                            ui.set_search_query(query.clone().into());
                            ui.set_search_results(ModelRc::new(VecModel::from(ui_items)));
                            ui.set_status_text(format!("{count} songs for '{query}'").into());
                        }
                        Event::SearchSuggestions { query, suggestions } => {
                            let items: Vec<SharedString> =
                                suggestions.into_iter().map(Into::into).collect();
                            let empty = query.is_empty() || items.is_empty();
                            ui.set_search_suggestions(ModelRc::new(VecModel::from(items)));
                            if empty {
                                ui.set_show_suggestions(false);
                            }
                        }
                        Event::AutoplayChanged(enabled) => {
                            ui.set_autoplay(enabled);
                        }
                        Event::TrackChanged(Some(track)) => {
                            if let Ok(mut guard) = dur_ui.lock() {
                                *guard = track.duration;
                            }
                            ui.set_current_video_id(track.video_id.into());
                            ui.set_now_playing(track.title.into());
                            ui.set_artist_text(track.artist.into());
                            ui.set_elapsed_text("0:00".into());
                            ui.set_duration_secs(
                                track.duration.map(|d| d.as_secs() as i32).unwrap_or(0),
                            );
                            ui.set_can_seek(track.duration.is_some());
                            ui.set_total_text(
                                track
                                    .duration
                                    .map(format_duration)
                                    .unwrap_or_else(|| "0:00".into())
                                    .into(),
                            );
                            ui.set_progress(0.0);

                            if let Some(cover) =
                                cached_cover(&cache_ui, track.thumbnail_url.as_deref())
                            {
                                ui.set_now_playing_cover(rgba_to_slint_image(&cover.rgba));
                                ui.set_now_playing_blurred_cover(rgba_to_slint_image(
                                    &cover.blurred,
                                ));
                                ui.set_has_now_playing_cover(true);
                                apply_palette(&ui, cover.palette);
                            } else {
                                ui.set_has_now_playing_cover(false);
                                apply_palette(&ui, DynamicPalette::default());
                            }
                        }
                        Event::TrackChanged(None) => {
                            if let Ok(mut guard) = dur_ui.lock() {
                                *guard = None;
                            }
                            ui.set_current_video_id("".into());
                            ui.set_now_playing("Nothing playing".into());
                            ui.set_artist_text("".into());
                            ui.set_elapsed_text("0:00".into());
                            ui.set_total_text("0:00".into());
                            ui.set_duration_secs(0);
                            ui.set_can_seek(false);
                            ui.set_progress(0.0);
                            ui.set_has_now_playing_cover(false);
                            apply_palette(&ui, DynamicPalette::default());
                        }
                        Event::PlaybackStateChanged(status) => match status {
                            PlaybackStatus::Stopped => {
                                ui.set_status_text("Stopped".into());
                                ui.set_is_paused(true);
                            }
                            PlaybackStatus::Loading => {
                                ui.set_status_text("Buffering...".into());
                                ui.set_is_paused(false);
                            }
                            PlaybackStatus::Playing => {
                                ui.set_status_text("Playing".into());
                                ui.set_is_paused(false);
                            }
                            PlaybackStatus::Paused => {
                                ui.set_status_text("Paused".into());
                                ui.set_is_paused(true);
                            }
                        },
                        Event::Progress { position, duration } => {
                            ui.set_elapsed_text(format_duration(position).into());
                            if let Some(total) = duration {
                                if let Ok(mut guard) = dur_ui.lock() {
                                    *guard = Some(total);
                                }
                                ui.set_duration_secs(total.as_secs() as i32);
                                ui.set_can_seek(true);
                                ui.set_total_text(format_duration(total).into());
                                let secs = total.as_secs_f32();
                                let ratio = if secs > 0.0 {
                                    (position.as_secs_f32() / secs).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                ui.set_progress(ratio);
                            } else {
                                ui.set_total_text("--:--".into());
                                ui.set_can_seek(false);
                                ui.set_progress(0.0);
                            }
                        }
                        Event::VolumeChanged(vol) => {
                            let pct = vol * 100.0;
                            if (ui.get_volume() - pct).abs() > 0.5 {
                                ui.set_volume(pct);
                            }
                        }
                        Event::QueueChanged(queue) => {
                            let ui_items = to_ui_items(&queue, &cache_ui);
                            let count = queue.len() as i32;
                            if let Ok(mut guard) = queue_bg.lock() {
                                *guard = queue;
                            }
                            ui.set_queue_items(ModelRc::new(VecModel::from(ui_items)));
                            ui.set_queue_count(count);
                        }
                        Event::Error(err) => {
                            ui.set_is_loading_home(false);
                            ui.set_status_text(format!("Error: {err}").into());
                        }
                    });
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    ui.run()?;
    handle.send(Command::Quit);
    Ok(())
}