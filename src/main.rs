use metro_cli::db::history_store::StatisticsPeriod;
use metro_cli::model::models::{Command, Event, PlaybackStatus, Track};
use metro_cli::model::repeat_mode::RepeatMode;
use metro_cli::network::http_client_provider;
use metro_cli::playback::{mpris, player_session as engine};
use metro_cli::update::latest_release as updater;
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString,
    VecModel,
};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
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
    blurred: Option<DecodedRgba>,
    palette: Option<DynamicPalette>,
}

const MAX_COVER_CACHE_ENTRIES: usize = 512;
const COVER_FETCH_CONCURRENCY: usize = 12;

fn cover_cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("metrorust").join("covers")
}

fn cover_disk_path(url: &str) -> PathBuf {
    // Stable FNV-1a 64-bit hash for disk cache filenames.
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in url.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    cover_cache_dir().join(format!("{hash:016x}.img"))
}

fn cover_in_flight() -> &'static Mutex<HashSet<String>> {
    static IN_FLIGHT: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    IN_FLIGHT.get_or_init(|| Mutex::new(HashSet::new()))
}

fn cover_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    static SEM: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(COVER_FETCH_CONCURRENCY)))
}

struct InFlightGuard(String);
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = cover_in_flight().lock() {
            guard.remove(&self.0);
        }
    }
}

fn ensure_cover_effects(cache: &CoverCache, url: Option<&str>, mut cover: CachedCover) -> (DecodedRgba, DynamicPalette) {
    let need_blur = cover.blurred.is_none();
    let need_palette = cover.palette.is_none();
    if need_blur {
        cover.blurred = Some(make_blurred_cover(&cover.rgba));
    }
    if need_palette {
        cover.palette = Some(extract_palette(&cover.rgba));
    }
    if (need_blur || need_palette)
        && let Some(key) = url
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(key.to_string(), cover.clone());
    }
    (
        cover.blurred.unwrap_or_else(|| cover.rgba.clone()),
        cover.palette.unwrap_or_default(),
    )
}

type CoverCache = Arc<Mutex<HashMap<String, CachedCover>>>;
type LikedSet = Arc<Mutex<HashSet<String>>>;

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

fn to_ui_items(tracks: &[Track], cache: &CoverCache, liked_ids: &LikedSet) -> Vec<TrackItem> {
    let liked_guard = liked_ids.lock().ok();
    tracks
        .iter()
        .map(|t| {
            let cover = cached_cover(cache, t.thumbnail_url.as_deref())
                .map(|c| rgba_to_slint_image(&c.rgba));
            let is_liked = liked_guard
                .as_ref()
                .map(|set| set.contains(&t.video_id))
                .unwrap_or(false);
            TrackItem {
                video_id: t.video_id.clone().into(),
                title: t.title.clone().into(),
                artist: t.artist.clone().into(),
                duration: t.duration.map(format_duration).unwrap_or_default().into(),
                has_cover: cover.is_some(),
                cover: cover.unwrap_or_default(),
                is_liked,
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

fn patch_model_liked(model_rc: ModelRc<TrackItem>, liked: &HashSet<String>) {
    if let Some(model) = model_rc.as_any().downcast_ref::<VecModel<TrackItem>>() {
        for i in 0..model.row_count() {
            if let Some(mut item) = model.row_data(i) {
                let should_like = liked.contains(item.video_id.as_str());
                if item.is_liked != should_like {
                    item.is_liked = should_like;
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

    // Deduplicate concurrent requests for the same artwork URL across Speed Dial, Home, History, Liked.
    {
        let Ok(mut in_flight) = cover_in_flight().lock() else {
            return;
        };
        if !in_flight.insert(url.clone()) {
            return;
        }
    }

    rt.spawn(async move {
        let _guard = InFlightGuard(url.clone());
        let disk_path = cover_disk_path(&url);

        let bytes = match tokio::fs::read(&disk_path).await {
            Ok(cached) if !cached.is_empty() => cached,
            _ => {
                let _permit = match cover_semaphore().clone().acquire_owned().await {
                    Ok(p) => p,
                    Err(_) => return,
                };
                let Some(fetched) = http_client_provider::fetch_bytes(&url).await else {
                    return;
                };
                let save_path = disk_path.clone();
                let save_bytes = fetched.clone();
                tokio::spawn(async move {
                    if let Some(parent) = save_path.parent() {
                        let _ = tokio::fs::create_dir_all(parent).await;
                    }
                    let _ = tokio::fs::write(save_path, save_bytes).await;
                });
                fetched
            }
        };

        // Decode once; blur & palette are computed lazily only for the active now-playing track.
        let decoded = tokio::task::spawn_blocking(move || {
            let img = image::load_from_memory(&bytes).ok()?;
            let rgba_buf = img.to_rgba8();
            let rgba = (rgba_buf.width(), rgba_buf.height(), rgba_buf.into_raw());
            Some(CachedCover {
                rgba,
                blurred: None,
                palette: None,
            })
        })
        .await
        .ok()
        .flatten();

        let Some(cover) = decoded else {
            return;
        };

        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= MAX_COVER_CACHE_ENTRIES {
                guard.clear();
            }
            guard.insert(url.clone(), cover.clone());
        }

        let cache_for_ui = Arc::clone(&cache);
        let url_for_ui = url;
        let _ = ui_weak.upgrade_in_event_loop(move |ui| {
            let img = rgba_to_slint_image(&cover.rgba);

            if ui.get_current_video_id().as_str() == video_id {
                let (blurred, palette) =
                    ensure_cover_effects(&cache_for_ui, Some(&url_for_ui), cover.clone());
                ui.set_now_playing_cover(img.clone());
                ui.set_now_playing_blurred_cover(rgba_to_slint_image(&blurred));
                ui.set_has_now_playing_cover(true);
                apply_palette(&ui, palette);
            }

            patch_model_cover(ui.get_speed_dial_tracks(), &video_id, &img);
            patch_model_cover(ui.get_home_tracks(), &video_id, &img);
            patch_model_cover(ui.get_liked_tracks(), &video_id, &img);
            patch_model_cover(ui.get_history_tracks(), &video_id, &img);
            patch_model_cover(ui.get_search_results(), &video_id, &img);
            patch_model_cover(ui.get_queue_items(), &video_id, &img);
            patch_model_cover(ui.get_stats_top_tracks(), &video_id, &img);
        });
    });
}

fn fetch_covers_for(
    tracks: &[Track],
    rt: &tokio::runtime::Handle,
    ui_weak: &slint::Weak<AppWindow>,
    cache: &CoverCache,
) {
    for t in tracks {
        if let Some(url) = &t.thumbnail_url {
            spawn_cover_fetch(
                rt,
                ui_weak.clone(),
                Arc::clone(cache),
                t.video_id.clone(),
                url.clone(),
            );
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    let _guard = rt.enter();
    let handle = engine::start()?;

    mpris::start(handle.cmd_tx.clone(), handle.subscribe());

    let ui = AppWindow::new()?;
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    let speed_dial_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let home_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let liked_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let history_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let stats_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let search_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let queue_tracks: Arc<Mutex<Vec<Track>>> = Arc::new(Mutex::new(Vec::new()));
    let liked_ids: LikedSet = Arc::new(Mutex::new(HashSet::new()));
    let cover_cache: CoverCache = Arc::new(Mutex::new(HashMap::new()));
    let current_duration: Arc<Mutex<Option<Duration>>> = Arc::new(Mutex::new(None));
    let lyric_timestamps: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));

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
    ui.on_stats_period_changed(move |idx| {
        let _ = tx.send(Command::SetStatsPeriod(StatisticsPeriod::from_index(idx)));
    });

    let tx = handle.cmd_tx.clone();
    let stats_ref = Arc::clone(&stats_tracks);
    ui.on_play_stat_track(move |idx| {
        if let Ok(guard) = stats_ref.lock()
            && let Some(t) = guard.get(idx as usize).cloned()
        {
            let _ = tx.send(Command::PlayTrack(t));
        }
    });

    let tx = handle.cmd_tx.clone();
    let stats_ref = Arc::clone(&stats_tracks);
    ui.on_queue_stat_track(move |idx| {
        if let Ok(guard) = stats_ref.lock()
            && let Some(t) = guard.get(idx as usize).cloned()
        {
            let _ = tx.send(Command::EnqueueTrack(t));
        }
    });

    let all_lists = vec![
        Arc::clone(&speed_dial_tracks),
        Arc::clone(&home_tracks),
        Arc::clone(&liked_tracks),
        Arc::clone(&history_tracks),
        Arc::clone(&search_tracks),
        Arc::clone(&queue_tracks),
        Arc::clone(&stats_tracks),
    ];
    let find_track = move |lists: &[Arc<Mutex<Vec<Track>>>], video_id: &str| -> Option<Track> {
        for list in lists {
            if let Ok(guard) = list.lock()
                && let Some(t) = guard.iter().find(|t| t.video_id == video_id)
            {
                return Some(t.clone());
            }
        }
        None
    };

    let tx = handle.cmd_tx.clone();
    let lists_ref = all_lists.clone();
    ui.on_menu_play_now(move |id| {
        if let Some(t) = find_track(&lists_ref, id.as_str()) {
            let _ = tx.send(Command::PlayTrack(t));
        }
    });

    let tx = handle.cmd_tx.clone();
    let lists_ref = all_lists.clone();
    ui.on_menu_play_next(move |id| {
        if let Some(t) = find_track(&lists_ref, id.as_str()) {
            let _ = tx.send(Command::PlayNext(t));
        }
    });

    let tx = handle.cmd_tx.clone();
    let lists_ref = all_lists.clone();
    ui.on_menu_add_to_queue(move |id| {
        if let Some(t) = find_track(&lists_ref, id.as_str()) {
            let _ = tx.send(Command::EnqueueTrack(t));
        }
    });

    let tx = handle.cmd_tx.clone();
    let lists_ref = all_lists;
    ui.on_menu_toggle_like(move |id| {
        if let Some(t) = find_track(&lists_ref, id.as_str()) {
            let _ = tx.send(Command::ToggleLike(t));
        }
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
    ui.on_auth_web_login(move || {
        let _ = tx.send(Command::LaunchYouTubeWebLogin);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_auth_sign_in(move |cookie| {
        let _ = tx.send(Command::SignInYouTube(cookie.to_string()));
    });

    let tx = handle.cmd_tx.clone();
    ui.on_auth_sign_out(move || {
        let _ = tx.send(Command::SignOutYouTube);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_auth_sync_now(move || {
        let _ = tx.send(Command::SyncYouTubeLibrary);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_toggle_like_current(move || {
        let _ = tx.send(Command::ToggleLikeCurrent);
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
    let sd_ref = Arc::clone(&speed_dial_tracks);
    ui.on_play_speed_dial(move |idx| {
        if let Ok(guard) = sd_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::PlayTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let sd_ref = Arc::clone(&speed_dial_tracks);
    ui.on_queue_speed_dial(move |idx| {
        if let Ok(guard) = sd_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::EnqueueTrack(track));
            }
        }
    });

    let sd_surp = Arc::clone(&speed_dial_tracks);
    let home_surp = Arc::clone(&home_tracks);
    let recent_rolls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let tx = handle.cmd_tx.clone();
    ui.on_surprise_me(move || {
        let mut pool = sd_surp
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        if pool.is_empty() {
            pool = home_surp.lock().map(|g| g.clone()).unwrap_or_default();
        }
        if pool.is_empty() {
            return;
        }
        let mut recent = recent_rolls.lock().ok();
        let candidates: Vec<&Track> = match recent.as_ref() {
            Some(r) => {
                let filtered: Vec<&Track> = pool
                    .iter()
                    .filter(|t| !r.contains(&t.video_id))
                    .collect();
                if filtered.is_empty() {
                    pool.iter().collect()
                } else {
                    filtered
                }
            }
            None => pool.iter().collect(),
        };
        let mut rng = metro_cli::playback::spread_shuffle::SimpleRng::from_time();
        let pick = candidates[rng.gen_range(candidates.len())].clone();
        if let Some(ref mut r) = recent {
            r.push(pick.video_id.clone());
            if r.len() > 3 {
                r.remove(0);
            }
        }
        let _ = tx.send(Command::PlayTrack(pick));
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
    let liked_ref = Arc::clone(&liked_tracks);
    ui.on_play_liked(move |idx| {
        if let Ok(guard) = liked_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::PlayTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let liked_ref = Arc::clone(&liked_tracks);
    ui.on_unlike_liked(move |idx| {
        if let Ok(guard) = liked_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::ToggleLike(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let liked_ref = Arc::clone(&liked_tracks);
    ui.on_play_all_liked(move || {
        if let Ok(guard) = liked_ref.lock() {
            if let Some((first, rest)) = guard.split_first() {
                let _ = tx.send(Command::ClearQueue);
                let _ = tx.send(Command::PlayTrack(first.clone()));
                for track in rest {
                    let _ = tx.send(Command::EnqueueTrack(track.clone()));
                }
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let hist_ref = Arc::clone(&history_tracks);
    ui.on_play_history(move |idx| {
        if let Ok(guard) = hist_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::PlayTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    let hist_ref = Arc::clone(&history_tracks);
    ui.on_queue_history(move |idx| {
        if let Ok(guard) = hist_ref.lock() {
            if let Some(track) = guard.get(idx as usize).cloned() {
                let _ = tx.send(Command::EnqueueTrack(track));
            }
        }
    });

    let tx = handle.cmd_tx.clone();
    ui.on_clear_history(move || {
        let _ = tx.send(Command::ClearHistory);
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

    let tx = handle.cmd_tx.clone();
    ui.on_toggle_shuffle(move || {
        let _ = tx.send(Command::ToggleShuffle);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_cycle_repeat(move || {
        let _ = tx.send(Command::CycleRepeatMode);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_undo_queue_removal(move || {
        let _ = tx.send(Command::UndoQueueRemoval);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_seek_to_ms(move |ms| {
        if ms >= 0 {
            let _ = tx.send(Command::Seek(Duration::from_millis(ms as u64)));
        }
    });

    let tx = handle.cmd_tx.clone();
    let ui_lrc = ui.as_weak();
    ui.on_toggle_lrclib_fallback(move || {
        let next = ui_lrc
            .upgrade()
            .map(|u| !u.get_lrclib_fallback())
            .unwrap_or(true);
        let _ = tx.send(Command::SetLrclibFallback(next));
    });

    let pending_release: Arc<Mutex<Option<updater::ReleaseInfo>>> = Arc::new(Mutex::new(None));
    let applied_appimage: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));

    let spawn_update_check = {
        let rt_h = rt.handle().clone();
        let ui_w = ui.as_weak();
        let rel_store = Arc::clone(&pending_release);
        move |respect_skipped: bool| {
            let ui_w = ui_w.clone();
            let rel_store = Arc::clone(&rel_store);
            let _ = ui_w.upgrade_in_event_loop(|u| {
                u.set_update_checking(true);
                u.set_update_status("Checking GitHub Releases...".into());
            });
            rt_h.spawn(async move {
                let res = updater::check_for_update(env!("CARGO_PKG_VERSION")).await;
                let skipped = if respect_skipped {
                    updater::load_skipped_version()
                } else {
                    None
                };
                let _ = ui_w.upgrade_in_event_loop(move |u| {
                    u.set_update_checking(false);
                    match res {
                        Ok(Some(info)) => {
                            if skipped.as_deref() == Some(info.version.as_str()) {
                                u.set_update_available(false);
                                u.set_update_status("Up to date".into());
                                return;
                            }
                            let can_self = info.is_appimage_runtime && info.appimage_url.is_some();
                            u.set_update_version(info.version.clone().into());
                            u.set_update_notes(info.notes.clone().into());
                            u.set_update_url(info.html_url.clone().into());
                            u.set_update_can_self_install(can_self);
                            u.set_update_available(true);
                            u.set_update_status(if can_self {
                                "Ready to download AppImage update".into()
                            } else {
                                format!("Download available at {}", info.html_url).into()
                            });
                            if let Ok(mut g) = rel_store.lock() {
                                *g = Some(info);
                            }
                        }
                        Ok(None) => {
                            u.set_update_available(false);
                            u.set_update_status("You're on the latest version".into());
                        }
                        Err(err) => {
                            u.set_update_status(err.into());
                        }
                    }
                });
            });
        }
    };

    {
        let check_fn = spawn_update_check.clone();
        ui.on_check_for_updates(move || {
            check_fn(false);
        });
    }

    {
        let rt_h = rt.handle().clone();
        let ui_w = ui.as_weak();
        let rel_store = Arc::clone(&pending_release);
        let applied_store = Arc::clone(&applied_appimage);
        ui.on_install_update(move || {
            let url = rel_store
                .lock()
                .ok()
                .and_then(|g| g.as_ref().and_then(|r| r.appimage_url.clone()));
            let Some(url) = url else {
                return;
            };
            if let Some(u) = ui_w.upgrade() {
                u.set_update_downloading(true);
                u.set_update_status("Downloading AppImage update...".into());
            }
            let ui_w = ui_w.clone();
            let applied_store = Arc::clone(&applied_store);
            rt_h.spawn(async move {
                let res = updater::download_and_apply_appimage(&url).await;
                let _ = ui_w.upgrade_in_event_loop(move |u| {
                    u.set_update_downloading(false);
                    match res {
                        Ok(path) => {
                            if let Ok(mut g) = applied_store.lock() {
                                *g = Some(path);
                            }
                            u.set_update_ready_restart(true);
                            u.set_update_status("Update installed — restart to apply".into());
                        }
                        Err(err) => {
                            u.set_update_status(err.into());
                        }
                    }
                });
            });
        });
    }

    {
        let ui_w = ui.as_weak();
        ui.on_skip_update(move || {
            if let Some(u) = ui_w.upgrade() {
                let ver = u.get_update_version().to_string();
                if !ver.is_empty() {
                    updater::save_skipped_version(Some(&ver));
                }
                u.set_update_available(false);
                u.set_show_update_dialog(false);
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let applied_store = Arc::clone(&applied_appimage);
        ui.on_restart_for_update(move || {
            let path = applied_store.lock().ok().and_then(|g| g.clone());
            if let Some(path) = path {
                if let Err(err) = updater::restart_appimage(&path) {
                    if let Some(u) = ui_w.upgrade() {
                        u.set_update_status(err.into());
                    }
                }
            }
        });
    }

    // Delayed startup update check so it never slows down app launch
    {
        let rt_h = rt.handle().clone();
        let ui_w = ui.as_weak();
        let rel_store = Arc::clone(&pending_release);
        rt_h.spawn(async move {
            tokio::time::sleep(Duration::from_secs(3)).await;
            if let Ok(Some(info)) = updater::check_for_update(env!("CARGO_PKG_VERSION")).await {
                if updater::load_skipped_version().as_deref() == Some(info.version.as_str()) {
                    return;
                }
                let _ = ui_w.upgrade_in_event_loop(move |u| {
                    let can_self = info.is_appimage_runtime && info.appimage_url.is_some();
                    u.set_update_version(info.version.clone().into());
                    u.set_update_notes(info.notes.clone().into());
                    u.set_update_url(info.html_url.clone().into());
                    u.set_update_can_self_install(can_self);
                    u.set_update_available(true);
                    u.set_update_status(if can_self {
                        "Ready to download AppImage update".into()
                    } else {
                        format!("Download available at {}", info.html_url).into()
                    });
                    if let Ok(mut g) = rel_store.lock() {
                        *g = Some(info);
                    }
                });
            }
        });
    }

    let ui_weak = ui.as_weak();
    let sd_bg = Arc::clone(&speed_dial_tracks);
    let home_bg = Arc::clone(&home_tracks);
    let liked_bg = Arc::clone(&liked_tracks);
    let hist_bg = Arc::clone(&history_tracks);
    let stats_bg = Arc::clone(&stats_tracks);
    let results_bg = Arc::clone(&search_tracks);
    let queue_bg = Arc::clone(&queue_tracks);
    let liked_ids_bg = Arc::clone(&liked_ids);
    let cache_bg = Arc::clone(&cover_cache);
    let dur_bg = Arc::clone(&current_duration);
    let lyr_ts_bg = Arc::clone(&lyric_timestamps);
    let rt_handle = rt.handle().clone();
    let mut evt_rx = handle.subscribe();

    // Load saved local Library/History/Speed Dial + live Home suggestions
    handle.send(Command::RequestStatus);
    handle.send(Command::LoadHome {
        force_refresh: false,
    });

    rt.spawn(async move {
        loop {
            match evt_rx.recv().await {
                Ok(evt) => {
                    match &evt {
                        Event::LibraryUpdated {
                            liked,
                            history,
                            speed_dial,
                        } => {
                            fetch_covers_for(speed_dial, &rt_handle, &ui_weak, &cache_bg);
                            fetch_covers_for(liked, &rt_handle, &ui_weak, &cache_bg);
                            fetch_covers_for(history, &rt_handle, &ui_weak, &cache_bg);
                        }
                        Event::HomeLoaded(tracks)
                        | Event::SearchResults { tracks, .. }
                        | Event::QueueChanged(tracks) => {
                            fetch_covers_for(tracks, &rt_handle, &ui_weak, &cache_bg);
                        }
                        Event::StatsUpdated(stats) => {
                            let tracks: Vec<Track> =
                                stats.top_tracks.iter().map(|s| s.track.clone()).collect();
                            fetch_covers_for(&tracks, &rt_handle, &ui_weak, &cache_bg);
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
                    let sd_bg = Arc::clone(&sd_bg);
                    let home_bg = Arc::clone(&home_bg);
                    let liked_bg = Arc::clone(&liked_bg);
                    let hist_bg = Arc::clone(&hist_bg);
                    let stats_bg = Arc::clone(&stats_bg);
                    let results_bg = Arc::clone(&results_bg);
                    let queue_bg = Arc::clone(&queue_bg);
                    let liked_ids_ui = Arc::clone(&liked_ids_bg);
                    let cache_ui = Arc::clone(&cache_bg);
                    let dur_ui = Arc::clone(&dur_bg);
                    let lyr_ts_ui = Arc::clone(&lyr_ts_bg);

                    let _ = ui_weak.upgrade_in_event_loop(move |ui| match evt {
                        Event::LibraryUpdated {
                            liked,
                            history,
                            speed_dial,
                        } => {
                            let new_set: HashSet<String> =
                                liked.iter().map(|t| t.video_id.clone()).collect();
                            if let Ok(mut guard) = liked_ids_ui.lock() {
                                *guard = new_set.clone();
                            }

                            let current_id = ui.get_current_video_id();
                            ui.set_is_current_liked(new_set.contains(current_id.as_str()));

                            let liked_count = liked.len() as i32;
                            let liked_ui = to_ui_items(&liked, &cache_ui, &liked_ids_ui);
                            let history_ui = to_ui_items(&history, &cache_ui, &liked_ids_ui);
                            let sd_ui = to_ui_items(&speed_dial, &cache_ui, &liked_ids_ui);

                            if let Ok(mut guard) = liked_bg.lock() {
                                *guard = liked;
                            }
                            if let Ok(mut guard) = hist_bg.lock() {
                                *guard = history;
                            }
                            if let Ok(mut guard) = sd_bg.lock() {
                                *guard = speed_dial;
                            }

                            ui.set_liked_count(liked_count);
                            ui.set_liked_tracks(ModelRc::new(VecModel::from(liked_ui)));
                            ui.set_history_tracks(ModelRc::new(VecModel::from(history_ui)));
                            ui.set_speed_dial_tracks(ModelRc::new(VecModel::from(sd_ui)));

                            patch_model_liked(ui.get_home_tracks(), &new_set);
                            patch_model_liked(ui.get_search_results(), &new_set);
                            patch_model_liked(ui.get_queue_items(), &new_set);
                        }
                        Event::StatsUpdated(stats) => {
                            let mins = stats.total_time_ms / 60_000;
                            let time_text = if mins >= 60 {
                                format!("{}h {}m", mins / 60, mins % 60)
                            } else {
                                format!("{mins}m")
                            };
                            let top_tracks: Vec<Track> =
                                stats.top_tracks.iter().map(|s| s.track.clone()).collect();
                            let top_ui: Vec<TrackItem> = stats
                                .top_tracks
                                .iter()
                                .map(|s| {
                                    let mut item = to_ui_items(
                                        std::slice::from_ref(&s.track),
                                        &cache_ui,
                                        &liked_ids_ui,
                                    )
                                    .remove(0);
                                    let plays = s.play_count;
                                    item.artist = format!(
                                        "{} • {} {}",
                                        s.track.artist,
                                        plays,
                                        if plays == 1 { "play" } else { "plays" }
                                    )
                                    .into();
                                    item
                                })
                                .collect();
                            let artists_ui: Vec<StatArtistItem> = stats
                                .top_artists
                                .iter()
                                .enumerate()
                                .map(|(i, a)| StatArtistItem {
                                    name: a.name.clone().into(),
                                    plays_text: format!(
                                        "{} {}",
                                        a.play_count,
                                        if a.play_count == 1 { "play" } else { "plays" }
                                    )
                                    .into(),
                                    rank: (i + 1) as i32,
                                })
                                .collect();
                            if let Ok(mut guard) = stats_bg.lock() {
                                *guard = top_tracks;
                            }
                            ui.set_stats_period(stats.period.to_index());
                            ui.set_stats_total_plays(stats.total_plays as i32);
                            ui.set_stats_time_text(time_text.into());
                            ui.set_stats_artist_count(stats.artist_count as i32);
                            ui.set_stats_unique_tracks(stats.unique_tracks as i32);
                            ui.set_stats_top_tracks(ModelRc::new(VecModel::from(top_ui)));
                            ui.set_stats_top_artists(ModelRc::new(VecModel::from(artists_ui)));
                        }
                        Event::AuthStateChanged(info) => {
                            ui.set_auth_signed_in(info.signed_in);
                            ui.set_auth_syncing(info.syncing);
                            ui.set_auth_name(info.account_name.into());
                            ui.set_auth_email(info.account_email.into());
                            ui.set_auth_handle(info.account_handle.into());
                            ui.set_auth_status(info.status_text.into());
                        }
                        Event::HomeLoaded(tracks) => {
                            let count = tracks.len();
                            let ui_items = to_ui_items(&tracks, &cache_ui, &liked_ids_ui);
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
                            let ui_items = to_ui_items(&tracks, &cache_ui, &liked_ids_ui);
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
                            let is_liked = liked_ids_ui
                                .lock()
                                .map(|s| s.contains(&track.video_id))
                                .unwrap_or(false);
                            ui.set_is_current_liked(is_liked);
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
                                let (blurred, palette) = ensure_cover_effects(
                                    &cache_ui,
                                    track.thumbnail_url.as_deref(),
                                    cover.clone(),
                                );
                                ui.set_now_playing_cover(rgba_to_slint_image(&cover.rgba));
                                ui.set_now_playing_blurred_cover(rgba_to_slint_image(&blurred));
                                ui.set_has_now_playing_cover(true);
                                apply_palette(&ui, palette);
                            } else {
                                ui.set_has_now_playing_cover(false);
                                apply_palette(&ui, DynamicPalette::default());
                            }
                        }
                        Event::TrackChanged(None) => {
                            if let Ok(mut guard) = dur_ui.lock() {
                                *guard = None;
                            }
                            if let Ok(mut guard) = lyr_ts_ui.lock() {
                                guard.clear();
                            }
                            ui.set_is_current_liked(false);
                            ui.set_current_video_id("".into());
                            ui.set_now_playing("Nothing playing".into());
                            ui.set_artist_text("".into());
                            ui.set_elapsed_text("0:00".into());
                            ui.set_total_text("0:00".into());
                            ui.set_duration_secs(0);
                            ui.set_can_seek(false);
                            ui.set_progress(0.0);
                            ui.set_has_now_playing_cover(false);
                            ui.set_lyrics_lines(ModelRc::new(VecModel::from(Vec::<LyricLine>::new())));
                            ui.set_lyrics_synced(false);
                            ui.set_lyrics_loading(false);
                            ui.set_lyrics_source("".into());
                            ui.set_lyrics_error("".into());
                            ui.set_active_lyric_index(-1);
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
                            if let Ok(guard) = lyr_ts_ui.lock() {
                                if !guard.is_empty() {
                                    let pos_ms = position.as_millis() as u64;
                                    let active = guard
                                        .iter()
                                        .rposition(|&ts| ts <= pos_ms)
                                        .map(|i| i as i32)
                                        .unwrap_or(-1);
                                    if ui.get_active_lyric_index() != active {
                                        ui.set_active_lyric_index(active);
                                    }
                                }
                            }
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
                            let ui_items = to_ui_items(&queue, &cache_ui, &liked_ids_ui);
                            let count = queue.len() as i32;
                            if let Ok(mut guard) = queue_bg.lock() {
                                *guard = queue;
                            }
                            ui.set_queue_items(ModelRc::new(VecModel::from(ui_items)));
                            ui.set_queue_count(count);
                        }
                        Event::LyricsLoading { video_id } => {
                            if ui.get_current_video_id() == video_id.as_str() {
                                if let Ok(mut guard) = lyr_ts_ui.lock() {
                                    guard.clear();
                                }
                                ui.set_lyrics_loading(true);
                                ui.set_lyrics_error("".into());
                                ui.set_lyrics_source("".into());
                                ui.set_lyrics_synced(false);
                                ui.set_active_lyric_index(-1);
                                ui.set_lyrics_lines(ModelRc::new(VecModel::from(
                                    Vec::<LyricLine>::new(),
                                )));
                            }
                        }
                        Event::LyricsLoaded {
                            video_id,
                            lyrics,
                            error,
                        } => {
                            if ui.get_current_video_id() == video_id.as_str() {
                                ui.set_lyrics_loading(false);
                                ui.set_active_lyric_index(-1);
                                if let Some(data) = lyrics {
                                    if let Ok(mut guard) = lyr_ts_ui.lock() {
                                        if data.is_synced {
                                            *guard = data
                                                .lines
                                                .iter()
                                                .map(|l| l.time_ms.unwrap_or(0))
                                                .collect();
                                        } else {
                                            guard.clear();
                                        }
                                    }
                                    let slint_lines: Vec<LyricLine> = data
                                        .lines
                                        .into_iter()
                                        .map(|l| LyricLine {
                                            text: l.text.into(),
                                            time_ms: l.time_ms.map(|ms| ms as i32).unwrap_or(-1),
                                        })
                                        .collect();
                                    ui.set_lyrics_lines(ModelRc::new(VecModel::from(slint_lines)));
                                    ui.set_lyrics_synced(data.is_synced);
                                    ui.set_lyrics_source(data.source.into());
                                    ui.set_lyrics_error("".into());
                                } else {
                                    if let Ok(mut guard) = lyr_ts_ui.lock() {
                                        guard.clear();
                                    }
                                    ui.set_lyrics_lines(ModelRc::new(VecModel::from(
                                        Vec::<LyricLine>::new(),
                                    )));
                                    ui.set_lyrics_synced(false);
                                    ui.set_lyrics_source("".into());
                                    ui.set_lyrics_error(error.unwrap_or_default().into());
                                }
                            }
                        }
                        Event::LrclibFallbackChanged(enabled) => {
                            ui.set_lrclib_fallback(enabled);
                        }
                        Event::ShuffleChanged(enabled) => {
                            ui.set_shuffle_enabled(enabled);
                        }
                        Event::RepeatModeChanged(mode) => {
                            let idx = match mode {
                                RepeatMode::Off => 0,
                                RepeatMode::All => 1,
                                RepeatMode::One => 2,
                            };
                            ui.set_repeat_mode(idx);
                        }
                        Event::QueueUndoAvailable(avail) => {
                            ui.set_queue_undo_available(avail);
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