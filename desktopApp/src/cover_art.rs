use crate::app_store::AppStore;
use crate::{AppWindow, HomeCardUi, HomeShelfUi, Theme, TrackItem};
use metrolist_shared::model::models::Track;
use metrolist_shared::network::http_client_provider;
use slint::{Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

pub(crate) type DecodedRgba = (u32, u32, Vec<u8>);

const MAX_COVER_CACHE_ENTRIES: usize = 512;
const MAX_COVER_DECODE_PX: u32 = 512;
const COVER_FETCH_CONCURRENCY: usize = 12;

#[derive(Clone, Copy)]
pub(crate) struct DynamicPalette {
    pub accent: (u8, u8, u8),
    pub accent_container: (u8, u8, u8),
    pub on_accent: (u8, u8, u8),
    pub player_bg: (u8, u8, u8),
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
pub(crate) struct CachedCover {
    pub rgba: Arc<DecodedRgba>,
    pub blurred: Option<Arc<DecodedRgba>>,
    pub palette: Option<DynamicPalette>,
}

#[derive(Default)]
pub(crate) struct CoverLru {
    map: HashMap<String, CachedCover>,
    order: VecDeque<String>,
    id_to_url: HashMap<String, String>,
}

impl CoverLru {
    pub fn get(&self, url: &str) -> Option<&CachedCover> {
        self.map.get(url)
    }

    pub fn get_by_id(&self, id: &str) -> Option<(&str, &CachedCover)> {
        let url = self.id_to_url.get(id)?;
        let cover = self.map.get(url)?;
        Some((url.as_str(), cover))
    }

    pub fn url_for_id(&self, id: &str) -> Option<&str> {
        self.id_to_url.get(id).map(String::as_str)
    }

    pub fn contains(&self, url: &str) -> bool {
        self.map.contains_key(url)
    }

    pub fn register_ids(&mut self, ids: &[String], url: &str) {
        if self.id_to_url.len() >= MAX_COVER_CACHE_ENTRIES * 4 {
            self.id_to_url.retain(|_, u| self.map.contains_key(u));
        }
        for id in ids {
            self.id_to_url.insert(id.clone(), url.to_string());
        }
    }

    pub fn insert(&mut self, url: String, cover: CachedCover) {
        if self.map.contains_key(&url) {
            self.map.insert(url, cover);
            return;
        }
        while self.map.len() >= MAX_COVER_CACHE_ENTRIES {
            match self.order.pop_front() {
                Some(old) => {
                    self.map.remove(&old);
                }
                None => break,
            }
        }
        self.order.push_back(url.clone());
        self.map.insert(url, cover);
    }
}

fn cover_disk_path(url: &str) -> PathBuf {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in url.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    metrolist_shared::storage::app_cache_dir()
        .join("covers")
        .join(format!("{hash:016x}.img"))
}

fn cover_in_flight() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static IN_FLIGHT: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    IN_FLIGHT.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cover_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    static SEM: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(COVER_FETCH_CONCURRENCY)))
}

struct InFlightGuard(Option<String>);
impl InFlightGuard {
    fn take_waiters(&mut self) -> Vec<String> {
        self.0
            .take()
            .and_then(|url| cover_in_flight().lock().ok()?.remove(&url))
            .unwrap_or_default()
    }
}
impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Some(url) = self.0.take()
            && let Ok(mut g) = cover_in_flight().lock()
        {
            g.remove(&url);
        }
    }
}

pub(crate) fn rgba_to_slint_image((w, h, pixels): &DecodedRgba) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(pixels, *w, *h))
}

fn compute_blur_and_palette((w, h, pixels): &DecodedRgba) -> (DecodedRgba, DynamicPalette) {
    let Some(buf) = image::RgbaImage::from_raw(*w, *h, pixels.clone()) else {
        return ((*w, *h, pixels.clone()), DynamicPalette::default());
    };
    let small = image::imageops::resize(&buf, 48, 48, image::imageops::FilterType::Triangle);
    let palette = extract_palette(small.as_raw());
    let blurred = image::imageops::blur(&small, 5.0);
    ((blurred.width(), blurred.height(), blurred.into_raw()), palette)
}

fn extract_palette(pixels: &[u8]) -> DynamicPalette {
    let (mut r_sum, mut g_sum, mut b_sum, mut weight_sum) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for px in pixels.chunks_exact(4) {
        if px[3] < 128 {
            continue;
        }
        let (r, g, b) = (px[0] as f64 / 255.0, px[1] as f64 / 255.0, px[2] as f64 / 255.0);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let sat = if max > 0.001 { (max - min) / max } else { 0.0 };
        if sat > 0.22 && max > 0.18 && min < 0.88 {
            let w = sat * sat;
            r_sum += r * w;
            g_sum += g * w;
            b_sum += b * w;
            weight_sum += w;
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
    let blend = |base: f64, tint: f64, a: f64| to_u8(base * (1.0 - a) + tint * a);
    DynamicPalette {
        accent: (to_u8(r), to_u8(g), to_u8(b)),
        accent_container: (blend(0.11, r, 0.26), blend(0.11, g, 0.26), blend(0.14, b, 0.26)),
        on_accent: (blend(0.04, r, 0.14), blend(0.04, g, 0.14), blend(0.06, b, 0.14)),
        player_bg: (blend(0.09, r, 0.12), blend(0.09, g, 0.12), blend(0.12, b, 0.12)),
    }
}

pub(crate) fn ensure_cover_effects(
    store: &AppStore,
    url: Option<&str>,
    mut cover: CachedCover,
) -> (Arc<DecodedRgba>, DynamicPalette) {
    if cover.blurred.is_none() || cover.palette.is_none() {
        let (blurred, palette) = compute_blur_and_palette(&cover.rgba);
        cover.blurred = Some(Arc::new(blurred));
        cover.palette = Some(palette);
        if let Some(key) = url
            && let Ok(mut g) = store.covers.lock()
        {
            g.insert(key.to_string(), cover.clone());
        }
    }
    (
        cover.blurred.unwrap_or_else(|| Arc::clone(&cover.rgba)),
        cover.palette.unwrap_or_default(),
    )
}

pub(crate) fn apply_palette(ui: &AppWindow, p: DynamicPalette) {
    let theme = ui.global::<Theme>();
    theme.set_accent(Color::from_rgb_u8(p.accent.0, p.accent.1, p.accent.2));
    theme.set_accent_container(Color::from_rgb_u8(
        p.accent_container.0,
        p.accent_container.1,
        p.accent_container.2,
    ));
    theme.set_on_accent(Color::from_rgb_u8(p.on_accent.0, p.on_accent.1, p.on_accent.2));
    theme.set_player_bg(Color::from_rgb_u8(p.player_bg.0, p.player_bg.1, p.player_bg.2));
}

fn patch_tracks_cover(model_rc: ModelRc<TrackItem>, ids: &[String], img: &Image) {
    let Some(model) = model_rc.as_any().downcast_ref::<VecModel<TrackItem>>() else {
        return;
    };
    for i in 0..model.row_count() {
        if let Some(mut item) = model.row_data(i)
            && !item.has_cover
            && ids.iter().any(|id| id == item.video_id.as_str())
        {
            item.cover = img.clone();
            item.has_cover = true;
            model.set_row_data(i, item);
        }
    }
}

fn patch_cards_cover(model_rc: ModelRc<HomeCardUi>, ids: &[String], img: &Image) {
    let Some(cards) = model_rc.as_any().downcast_ref::<VecModel<HomeCardUi>>() else {
        return;
    };
    for c in 0..cards.row_count() {
        if let Some(mut card) = cards.row_data(c)
            && !card.has_cover
            && ids.iter().any(|id| id == card.id.as_str())
        {
            card.cover = img.clone();
            card.has_cover = true;
            cards.set_row_data(c, card);
        }
    }
}

fn patch_home_shelves_cover(model_rc: ModelRc<HomeShelfUi>, ids: &[String], img: &Image) {
    let Some(shelves) = model_rc.as_any().downcast_ref::<VecModel<HomeShelfUi>>() else {
        return;
    };
    for s in 0..shelves.row_count() {
        if let Some(mut shelf) = shelves.row_data(s) {
            patch_cards_cover(shelf.items.clone(), ids, img);
            if !shelf.has_header_art && ids.iter().any(|id| id == shelf.key.as_str()) {
                shelf.header_art = img.clone();
                shelf.has_header_art = true;
                shelves.set_row_data(s, shelf);
            }
        }
    }
}

pub(crate) fn spawn_cover_fetch(
    rt: &tokio::runtime::Handle,
    ui_weak: slint::Weak<AppWindow>,
    store: Arc<AppStore>,
    item_id: String,
    url: String,
) {
    if let Ok(mut g) = store.covers.lock()
        && g.contains(&url)
    {
        g.register_ids(&[item_id], &url);
        return;
    }
    {
        let Ok(mut in_flight) = cover_in_flight().lock() else {
            return;
        };
        if let Some(waiters) = in_flight.get_mut(&url) {
            if !waiters.iter().any(|id| id == &item_id) {
                waiters.push(item_id);
            }
            return;
        }
        in_flight.insert(url.clone(), vec![item_id]);
    }

    rt.spawn(async move {
        let mut guard = InFlightGuard(Some(url.clone()));
        let disk_path = cover_disk_path(&url);
        let mut from_disk = false;

        let bytes = match tokio::fs::read(&disk_path).await {
            Ok(cached) if !cached.is_empty() => {
                from_disk = true;
                cached
            }
            _ => {
                let Ok(_permit) = cover_semaphore().clone().acquire_owned().await else {
                    return;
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
                    let tmp_path = save_path.with_extension("tmp");
                    if tokio::fs::write(&tmp_path, save_bytes).await.is_ok() {
                        let _ = tokio::fs::rename(&tmp_path, &save_path).await;
                    }
                });
                fetched
            }
        };

        let decoded = tokio::task::spawn_blocking(move || {
            let img = image::load_from_memory(&bytes).ok()?;
            let scaled = if img.width() > MAX_COVER_DECODE_PX || img.height() > MAX_COVER_DECODE_PX
            {
                img.thumbnail(MAX_COVER_DECODE_PX, MAX_COVER_DECODE_PX)
            } else {
                img
            };
            let rgba_buf = scaled.to_rgba8();
            Some(CachedCover {
                rgba: Arc::new((rgba_buf.width(), rgba_buf.height(), rgba_buf.into_raw())),
                blurred: None,
                palette: None,
            })
        })
        .await
        .ok()
        .flatten();

        let Some(cover) = decoded else {
            if from_disk {
                let _ = tokio::fs::remove_file(&disk_path).await;
            }
            return;
        };

        if let Ok(mut g) = store.covers.lock() {
            g.insert(url.clone(), cover.clone());
        }
        let waiters = guard.take_waiters();
        if waiters.is_empty() {
            return;
        }
        if let Ok(mut g) = store.covers.lock() {
            g.register_ids(&waiters, &url);
        }

        let _ = ui_weak.upgrade_in_event_loop(move |ui| {
            let img = rgba_to_slint_image(&cover.rgba);
            let current_id = ui.get_current_video_id();
            if waiters.iter().any(|id| id == current_id.as_str()) {
                let (blurred, palette) = ensure_cover_effects(&store, Some(&url), cover.clone());
                ui.set_now_playing_cover(img.clone());
                ui.set_now_playing_blurred_cover(rgba_to_slint_image(&blurred));
                ui.set_has_now_playing_cover(true);
                apply_palette(&ui, palette);
            }
            for model in [
                ui.get_speed_dial_tracks(),
                ui.get_home_tracks(),
                ui.get_liked_tracks(),
                ui.get_history_tracks(),
                ui.get_search_results(),
                ui.get_queue_items(),
                ui.get_stats_top_tracks(),
                ui.get_home_section_tracks(),
            ] {
                patch_tracks_cover(model, &waiters, &img);
            }
            patch_cards_cover(ui.get_home_section_cards(), &waiters, &img);
            patch_home_shelves_cover(ui.get_home_shelves(), &waiters, &img);
        });
    });
}

pub(crate) fn fetch_covers_for(
    tracks: &[Track],
    rt: &tokio::runtime::Handle,
    ui_weak: &slint::Weak<AppWindow>,
    store: &Arc<AppStore>,
) {
    for t in tracks {
        if let Some(url) = &t.thumbnail_url {
            spawn_cover_fetch(
                rt,
                ui_weak.clone(),
                Arc::clone(store),
                t.video_id.clone(),
                url.clone(),
            );
        }
    }
}
