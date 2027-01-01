#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod utils;
mod web;

use crate::utils::system_media_manager as mpris;
use crate::web::desktop_web_view;
use metrolist_shared::auth::youtube_session;
use metrolist_shared::db::history_store::StatisticsPeriod;
use metrolist_shared::model::home_section_layout::{home_section_layout, HomeSectionLayout};
use metrolist_shared::model::models::{Command, Event, HomeSection, PlaybackStatus, SongItem, Track, YTItem};
use metrolist_shared::model::repeat_mode::RepeatMode;
use metrolist_shared::network::http_client_provider;
use metrolist_shared::playback::player_session as engine;
use metrolist_shared::viewmodels::player_view_model::{
    apply_metro_edge_fade_rgba, MetroProgressTransitionState,
};
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString,
    Timer, TimerMode, VecModel,
};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::error::Error;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

slint::include_modules!();

type DecodedRgba = (u32, u32, Vec<u8>);

const MAX_COVER_CACHE_ENTRIES: usize = 512;
const MAX_COVER_DECODE_PX: u32 = 512;
const COVER_FETCH_CONCURRENCY: usize = 12;
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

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
    rgba: Arc<DecodedRgba>,
    blurred: Option<Arc<DecodedRgba>>,
    palette: Option<DynamicPalette>,
}

#[derive(Default)]
struct CoverLru {
    map: HashMap<String, CachedCover>,
    order: VecDeque<String>,
    id_to_url: HashMap<String, String>,
}

impl CoverLru {
    fn get(&self, url: &str) -> Option<&CachedCover> {
        self.map.get(url)
    }

    fn get_by_id(&self, id: &str) -> Option<(&str, &CachedCover)> {
        let url = self.id_to_url.get(id)?;
        let cover = self.map.get(url)?;
        Some((url.as_str(), cover))
    }

    fn url_for_id(&self, id: &str) -> Option<&str> {
        self.id_to_url.get(id).map(String::as_str)
    }

    fn contains(&self, url: &str) -> bool {
        self.map.contains_key(url)
    }

    fn register_ids(&mut self, ids: &[String], url: &str) {
        if self.id_to_url.len() >= MAX_COVER_CACHE_ENTRIES * 4 {
            self.id_to_url.retain(|_, u| self.map.contains_key(u));
        }
        for id in ids {
            self.id_to_url.insert(id.clone(), url.to_string());
        }
    }

    fn insert(&mut self, url: String, cover: CachedCover) {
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
#[derive(Default)]
struct AppStore {
    speed_dial: Mutex<Vec<Track>>,
    home: Mutex<Vec<Track>>,
    home_sections: Mutex<Vec<HomeSection>>,
    section_raw: Mutex<Vec<YTItem>>,
    section_songs: Mutex<Vec<Track>>,
    section_req_id: AtomicU64,
    liked: Mutex<Vec<Track>>,
    history: Mutex<Vec<Track>>,
    stats: Mutex<Vec<Track>>,
    search: Mutex<Vec<Track>>,
    queue: Mutex<Vec<Track>>,
    liked_ids: Mutex<HashSet<String>>,
    covers: Mutex<CoverLru>,
    duration: Mutex<Option<Duration>>,
    lyric_timestamps: Mutex<Vec<u64>>,
    recent_rolls: Mutex<Vec<String>>,
    last_elapsed_sec: AtomicU64,
    last_duration_sec: AtomicI64,
}

impl AppStore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            last_elapsed_sec: AtomicU64::new(u64::MAX),
            last_duration_sec: AtomicI64::new(-1),
            ..Self::default()
        })
    }

    fn next_section_req(&self) -> u64 {
        self.section_req_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn find_track(&self, video_id: &str) -> Option<Track> {
        for list in [
            &self.speed_dial,
            &self.home,
            &self.liked,
            &self.history,
            &self.search,
            &self.queue,
            &self.stats,
            &self.section_songs,
        ] {
            if let Ok(g) = list.lock()
                && let Some(t) = g.iter().find(|t| t.video_id == video_id)
            {
                return Some(t.clone());
            }
        }
        if let Ok(sections) = self.home_sections.lock() {
            for sec in sections.iter() {
                for it in &sec.items {
                    match it {
                        YTItem::Song(s) if s.id == video_id => return Some(s.to_track()),
                        YTItem::Episode(ep) if ep.id == video_id => {
                            return Some(episode_to_track(ep));
                        }
                        _ => {}
                    }
                }
            }
        }
        None
    }
    fn find_thumbnail_url(&self, id: &str) -> Option<String> {
        if id.is_empty() {
            return None;
        }
        if let Ok(g) = self.covers.lock()
            && let Some(u) = g.url_for_id(id)
        {
            return Some(u.to_string());
        }
        if let Ok(sections) = self.home_sections.lock() {
            for sec in sections.iter() {
                for it in &sec.items {
                    let (item_id, thumb) = yt_item_id_and_thumb(it);
                    if item_id == id
                        && let Some(u) = thumb.filter(|u| u.trim().starts_with("http"))
                    {
                        return Some(u.to_string());
                    }
                }
            }
        }
        if let Ok(raw) = self.section_raw.lock() {
            for it in raw.iter() {
                let (item_id, thumb) = yt_item_id_and_thumb(it);
                if item_id == id
                    && let Some(u) = thumb.filter(|u| u.trim().starts_with("http"))
                {
                    return Some(u.to_string());
                }
            }
        }
        for list in [
            &self.speed_dial,
            &self.home,
            &self.liked,
            &self.history,
            &self.search,
            &self.queue,
            &self.stats,
            &self.section_songs,
        ] {
            if let Ok(g) = list.lock()
                && let Some(u) = g
                    .iter()
                    .find(|t| t.video_id == id)
                    .and_then(|t| t.thumbnail_url.as_deref())
                    .filter(|u| u.trim().starts_with("http"))
            {
                return Some(u.to_string());
            }
        }
        None
    }

    fn resolve_track_thumbnail_url(&self, video_id: &str, url: Option<&str>) -> Option<String> {
        if let Some(u) = url.map(str::trim).filter(|u| u.starts_with("http")) {
            return Some(u.to_string());
        }
        if let Some(found) = self.find_thumbnail_url(video_id) {
            return Some(found);
        }
        (!video_id.is_empty()).then(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"))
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

fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn rgba_to_slint_image((w, h, pixels): &DecodedRgba) -> Image {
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

fn ensure_cover_effects(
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

fn apply_palette(ui: &AppWindow, p: DynamicPalette) {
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

fn yt_item_id_and_thumb(it: &YTItem) -> (&str, Option<&str>) {
    match it {
        YTItem::Song(s) => (&s.id, s.thumbnail_url.as_deref()),
        YTItem::Album(a) => (&a.id, a.thumbnail.as_deref()),
        YTItem::Artist(ar) => (&ar.id, ar.thumbnail.as_deref()),
        YTItem::Playlist(p) => (&p.id, p.thumbnail.as_deref()),
        YTItem::Podcast(pod) => (&pod.id, pod.thumbnail.as_deref()),
        YTItem::Episode(ep) => (&ep.id, ep.thumbnail.as_deref()),
        YTItem::Browse(b) => (&b.id, b.thumbnail.as_deref()),
    }
}

fn shelf_key(idx: usize, sec: &HomeSection) -> String {
    sec.header_browse_id
        .clone()
        .unwrap_or_else(|| format!("shelf:{idx}:{}", sec.title))
}

fn episode_to_track(ep: &metrolist_shared::model::models::EpisodeItem) -> Track {
    Track {
        video_id: ep.id.clone(),
        title: ep.title.clone(),
        artist: ep
            .author
            .as_ref()
            .map(|a| a.name.clone())
            .or_else(|| ep.subtitle.clone())
            .unwrap_or_default(),
        duration: ep.duration.map(Duration::from_secs),
        thumbnail_url: ep.thumbnail.clone(),
    }
}

fn to_ui_items(tracks: &[Track], store: &AppStore) -> Vec<TrackItem> {
    let covers = store.covers.lock().ok();
    let liked = store.liked_ids.lock().ok();
    tracks
        .iter()
        .map(|t| {
            let cover = t
                .thumbnail_url
                .as_deref()
                .and_then(|u| covers.as_ref()?.get(u))
                .map(|c| rgba_to_slint_image(&c.rgba));
            TrackItem {
                video_id: t.video_id.clone().into(),
                title: t.title.clone().into(),
                artist: t.artist.clone().into(),
                duration: t.duration.map(format_duration).unwrap_or_default().into(),
                has_cover: cover.is_some(),
                cover: cover.unwrap_or_default(),
                is_liked: liked.as_ref().is_some_and(|s| s.contains(&t.video_id)),
            }
        })
        .collect()
}

fn yt_items_to_cards(items: &[YTItem], store: &AppStore) -> (Vec<HomeCardUi>, Vec<(String, String)>) {
    let covers = store.covers.lock().ok();
    let liked = store.liked_ids.lock().ok();
    let mut cover_requests = Vec::new();
    let mut cards = Vec::with_capacity(items.len());

    for it in items {
        let (id, title, subtitle, kind, params, thumb, is_explicit) = match it {
            YTItem::Song(s) => (
                s.id.as_str(),
                s.title.as_str(),
                s.artist.clone(),
                if s.is_video_song() { "video" } else { "song" },
                s.endpoint_params.as_deref().unwrap_or(""),
                s.thumbnail_url.as_deref(),
                s.is_explicit,
            ),
            YTItem::Album(a) => (
                a.id.as_str(),
                a.title.as_str(),
                a.artists.iter().map(|ar| ar.name.as_str()).collect::<Vec<_>>().join(", "),
                "album",
                "",
                a.thumbnail.as_deref(),
                a.is_explicit,
            ),
            YTItem::Artist(ar) => (
                ar.id.as_str(),
                ar.title.as_str(),
                ar.monthly_listeners.clone().unwrap_or_default(),
                "artist",
                "",
                ar.thumbnail.as_deref(),
                false,
            ),
            YTItem::Playlist(p) => (
                p.id.as_str(),
                p.title.as_str(),
                p.author.clone().or_else(|| p.song_count.clone()).unwrap_or_default(),
                "playlist",
                "",
                p.thumbnail.as_deref(),
                false,
            ),
            YTItem::Podcast(pod) => (
                pod.id.as_str(),
                pod.title.as_str(),
                pod.author.clone().unwrap_or_default(),
                "podcast",
                "",
                pod.thumbnail.as_deref(),
                false,
            ),
            YTItem::Episode(ep) => (
                ep.id.as_str(),
                ep.title.as_str(),
                ep.subtitle.clone().unwrap_or_default(),
                "episode",
                "",
                ep.thumbnail.as_deref(),
                false,
            ),
            YTItem::Browse(b) => (
                b.id.as_str(),
                b.title.as_str(),
                b.subtitle.clone().unwrap_or_default(),
                "browse",
                b.params.as_deref().unwrap_or(""),
                b.thumbnail.as_deref(),
                false,
            ),
        };

        let cover = thumb
            .and_then(|u| covers.as_ref()?.get(u))
            .map(|c| rgba_to_slint_image(&c.rgba));
        if cover.is_none()
            && let Some(url) = thumb
        {
            cover_requests.push((id.to_string(), url.to_string()));
        }

        cards.push(HomeCardUi {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.into(),
            kind: kind.into(),
            params: params.into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            is_liked: liked.as_ref().is_some_and(|s| s.contains(id)),
            is_explicit,
        });
    }
    (cards, cover_requests)
}

fn yt_items_to_tracks(items: &[YTItem]) -> Vec<Track> {
    items
        .iter()
        .filter_map(|it| match it {
            YTItem::Song(s) => Some(s.to_track()),
            YTItem::Episode(ep) => Some(episode_to_track(ep)),
            _ => None,
        })
        .collect()
}

fn apply_home_section_yt_items(
    ui: &AppWindow,
    title: &str,
    items: &[YTItem],
    store: &AppStore,
) -> Vec<(String, String)> {
    let layout = if !items.is_empty() && items.iter().all(|it| matches!(it, YTItem::Browse(_))) {
        3
    } else {
        match home_section_layout(items) {
            HomeSectionLayout::List => 0,
            HomeSectionLayout::Grid => 1,
            HomeSectionLayout::Videos => 2,
        }
    };
    let tracks = yt_items_to_tracks(items);
    let show_play_shuffle = !tracks.is_empty()
        && items
            .iter()
            .all(|it| matches!(it, YTItem::Song(_) | YTItem::Episode(_)));
    let ui_tracks = to_ui_items(&tracks, store);
    let (cards, cover_requests) = yt_items_to_cards(items, store);

    if let Ok(mut g) = store.section_raw.lock() {
        *g = items.to_vec();
    }
    if let Ok(mut g) = store.section_songs.lock() {
        *g = tracks;
    }

    ui.set_home_section_title(title.into());
    ui.set_home_section_layout(layout);
    ui.set_home_section_show_play_shuffle(show_play_shuffle);
    ui.set_home_section_tracks(ModelRc::new(VecModel::from(ui_tracks)));
    ui.set_home_section_cards(ModelRc::new(VecModel::from(cards)));
    ui.set_home_section_open(true);
    cover_requests
}

fn apply_home_section_tracks(ui: &AppWindow, title: &str, tracks: &[Track], store: &AppStore) {
    let raw_items: Vec<YTItem> = tracks
        .iter()
        .map(|t| YTItem::Song(SongItem::from_track(t)))
        .collect();
    let ui_tracks = to_ui_items(tracks, store);
    if let Ok(mut g) = store.section_raw.lock() {
        *g = raw_items;
    }
    if let Ok(mut g) = store.section_songs.lock() {
        *g = tracks.to_vec();
    }
    ui.set_home_section_title(title.into());
    ui.set_home_section_layout(0);
    ui.set_home_section_show_play_shuffle(!tracks.is_empty());
    ui.set_home_section_loading(false);
    ui.set_home_section_tracks(ModelRc::new(VecModel::from(ui_tracks)));
    ui.set_home_section_cards(ModelRc::new(VecModel::from(Vec::<HomeCardUi>::new())));
    ui.set_home_section_open(true);
}

/// Maps parsed `HomeSection`s to `HomeShelfUi` matching Metrolist's `HomeShelfBuilder.kt` 1:1.
fn to_home_shelf_ui(sections: &[HomeSection], store: &AppStore) -> Vec<HomeShelfUi> {
    let mut shelves_ui = Vec::with_capacity(sections.len());
    for (idx, sec) in sections.iter().enumerate() {
        let all_browse = sec.items.iter().all(|it| matches!(it, YTItem::Browse(_)));
        let all_videos = sec
            .items
            .iter()
            .all(|it| matches!(it, YTItem::Song(s) if s.is_video_song()));
        let is_forgotten = sec
            .browse_id
            .as_deref()
            .is_some_and(|b| b.starts_with("FEmusic_forgotten_favorites"))
            || sec.title.eq_ignore_ascii_case("forgotten favorites");
        let is_quick_picks = sec.title.eq_ignore_ascii_case("quick picks");
        let rows = sec.num_items_per_column.unwrap_or(if is_quick_picks {
            4
        } else if sec.is_multi_row {
            2
        } else {
            1
        });
        let use_two_row_cards = rows == 2 && !sec.is_responsive_list;

        let style = if all_browse {
            3 // Moods & Genres 4-row pills
        } else if !sec.is_responsive_list && all_videos {
            2 // 16:9 Video Shelf
        } else if is_forgotten {
            0 // Forgotten Favorites -> square carousel
        } else if sec.is_responsive_list
            || is_quick_picks
            || (sec.is_multi_row && !use_two_row_cards)
        {
            1 // Horizontal 4-row compact Song Gallery
        } else if sec.is_list_style {
            4 // Vertical Song List (musicShelfRenderer)
        } else {
            0 // Standard / Similar / Album Carousel
        };

        let header_art = sec
            .thumbnail
            .as_deref()
            .and_then(|u| store.covers.lock().ok()?.get(u).map(|c| rgba_to_slint_image(&c.rgba)));
        let (cards, _) = yt_items_to_cards(&sec.items, store);

        shelves_ui.push(HomeShelfUi {
            key: shelf_key(idx, sec).into(),
            title: sec.title.clone().into(),
            label: sec.subtitle.clone().unwrap_or_default().into(),
            browse_id: sec.browse_id.clone().unwrap_or_default().into(),
            params: sec.params.clone().unwrap_or_default().into(),
            style,
            has_header_art: header_art.is_some(),
            header_art: header_art.unwrap_or_default(),
            header_artist: sec.header_browse_id.as_deref().is_some_and(|id| id.starts_with("UC")),
            can_play_all: is_quick_picks,
            items: ModelRc::new(VecModel::from(cards)),
        });
    }
    shelves_ui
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

fn patch_tracks_liked(model_rc: ModelRc<TrackItem>, liked: &HashSet<String>) {
    let Some(model) = model_rc.as_any().downcast_ref::<VecModel<TrackItem>>() else {
        return;
    };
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

fn patch_cards_liked(model_rc: ModelRc<HomeCardUi>, liked: &HashSet<String>) {
    let Some(cards) = model_rc.as_any().downcast_ref::<VecModel<HomeCardUi>>() else {
        return;
    };
    for c in 0..cards.row_count() {
        if let Some(mut card) = cards.row_data(c) {
            let should_like = liked.contains(card.id.as_str());
            if card.is_liked != should_like {
                card.is_liked = should_like;
                cards.set_row_data(c, card);
            }
        }
    }
}

fn patch_home_shelves_liked(model_rc: ModelRc<HomeShelfUi>, liked: &HashSet<String>) {
    let Some(shelves) = model_rc.as_any().downcast_ref::<VecModel<HomeShelfUi>>() else {
        return;
    };
    for s in 0..shelves.row_count() {
        if let Some(shelf) = shelves.row_data(s) {
            patch_cards_liked(shelf.items, liked);
        }
    }
}

fn spawn_cover_fetch(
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

        // Insert before draining waiters so concurrent callers either join waiters or hit cache.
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

fn fetch_covers_for(
    tracks: &[Track],
    rt: &tokio::runtime::Handle,
    ui_weak: &slint::Weak<AppWindow>,
    store: &Arc<AppStore>,
) {
    for t in tracks {
        if let Some(url) = &t.thumbnail_url {
            spawn_cover_fetch(rt, ui_weak.clone(), Arc::clone(store), t.video_id.clone(), url.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// MetroProgress UI-thread runtime (active only when slider-style == 1)
// ---------------------------------------------------------------------------

struct MetroTrainAsset {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    unmasked: Image,
    aspect_ratio: f32,
}

struct MetroUiRuntime {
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
            state: RefCell::new(MetroProgressTransitionState::new()),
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

fn metro_init_ui(ui: &AppWindow) {
    with_metro(|rt| {
        if let Some(a) = &rt.asset {
            ui.set_metro_train_image(a.unmasked.clone());
            ui.set_has_metro_train_image(true);
            ui.set_metro_train_aspect_ratio(a.aspect_ratio);
        }
    });
}

fn metro_on_song_changed(ui: &AppWindow, song_id: &str) {
    let ui_weak = ui.as_weak();
    let animate = ui.get_show_fullscreen_player() && ui.get_slider_style() == 1;
    with_metro(|rt| {
        rt.timer.stop();
        let aspect = rt.asset.as_ref().map_or(3.5, |a| a.aspect_ratio);
        let (running, head, alpha, width_px) = {
            let mut s = rt.state.borrow_mut();
            let running =
                s.on_song_changed(song_id, rt.is_dragging.get(), animate, aspect, Instant::now());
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

fn metro_on_track_cleared(ui: &AppWindow) {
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

fn send_indexed_track(
    list: &Mutex<Vec<Track>>,
    idx: i32,
    tx: &tokio::sync::mpsc::UnboundedSender<Command>,
    make_cmd: fn(Track) -> Command,
) {
    if let Ok(i) = usize::try_from(idx)
        && let Ok(g) = list.lock()
        && let Some(t) = g.get(i).cloned()
    {
        let _ = tx.send(make_cmd(t));
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    youtube_session::register_web_login_hooks(
        desktop_web_view::launch_webview_login,
        desktop_web_view::clear_webview_data,
    );
    let rt = tokio::runtime::Runtime::new()?;
    let _guard = rt.enter();
    let handle = engine::start()?;
    mpris::start(handle.cmd_tx.clone(), handle.subscribe());

    let ui = AppWindow::new()?;
    metro_init_ui(&ui);

    let store = AppStore::new();
    let tx = handle.cmd_tx.clone();

    // --- Metro slider callbacks ---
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
            with_metro(|rt| {
                rt.is_dragging.set(false);
                let width_px = rt.state.borrow().track_width_px;
                rt.apply_train_mask(&ui, ui.get_progress().clamp(0.0, 1.0), width_px);
            });
        }
    });
    ui.on_metro_track_width_changed(move |width_px| {
        with_metro(|rt| rt.state.borrow_mut().set_track_width(width_px));
    });

    // --- Search, Auth, Stats & Song Context Menu ---
    {
        let (tx, w) = (tx.clone(), ui.as_weak());
        ui.on_search(move |query| {
            if let Some(ui) = w.upgrade() {
                ui.set_search_query(query.clone());
                ui.set_show_suggestions(false);
                ui.set_status_text(format!("Searching '{query}'...").into());
            }
            let _ = tx.send(Command::Search(query.to_string()));
        });
    }
    {
        let tx = tx.clone();
        ui.on_search_edited(move |q| {
            let _ = tx.send(Command::SearchSuggestions(q.to_string()));
        });
    }
    {
        let tx = tx.clone();
        ui.on_stats_period_changed(move |idx| {
            let _ = tx.send(Command::SetStatsPeriod(StatisticsPeriod::from_index(idx)));
        });
    }

    macro_rules! bind_menu {
        ($cb:ident, $cmd:expr) => {{
            let (tx, st) = (tx.clone(), Arc::clone(&store));
            ui.$cb(move |id| {
                if let Some(t) = st.find_track(id.as_str()) {
                    let _ = tx.send($cmd(t));
                }
            });
        }};
    }
    bind_menu!(on_menu_play_now, Command::PlayTrack);
    bind_menu!(on_menu_play_next, Command::PlayNext);
    bind_menu!(on_menu_add_to_queue, Command::EnqueueTrack);
    bind_menu!(on_menu_toggle_like, Command::ToggleLike);

    {
        let (tx, w) = (tx.clone(), ui.as_weak());
        ui.on_toggle_autoplay(move || {
            if let Some(ui) = w.upgrade() {
                let next = !ui.get_autoplay();
                ui.set_autoplay(next);
                let _ = tx.send(Command::SetAutoplay(next));
            }
        });
    }

    macro_rules! bind_cmd {
        ($cb:ident, $cmd:expr) => {{
            let tx = tx.clone();
            ui.$cb(move || {
                let _ = tx.send($cmd);
            });
        }};
    }
    bind_cmd!(on_auth_web_login, Command::LaunchYouTubeWebLogin);
    bind_cmd!(on_auth_sign_out, Command::SignOutYouTube);
    bind_cmd!(on_auth_sync_now, Command::SyncYouTubeLibrary);
    bind_cmd!(on_toggle_like_current, Command::ToggleLikeCurrent);
    bind_cmd!(on_clear_history, Command::ClearHistory);
    bind_cmd!(on_clear_queue, Command::ClearQueue);
    bind_cmd!(on_toggle_pause, Command::TogglePause);
    bind_cmd!(on_prev_track, Command::Previous);
    bind_cmd!(on_next_track, Command::Next);
    bind_cmd!(on_toggle_shuffle, Command::ToggleShuffle);
    bind_cmd!(on_cycle_repeat, Command::CycleRepeatMode);
    bind_cmd!(on_undo_queue_removal, Command::UndoQueueRemoval);

    {
        let tx = tx.clone();
        ui.on_auth_sign_in(move |cookie| {
            let _ = tx.send(Command::SignInYouTube(cookie.to_string()));
        });
    }

    // --- Home & Section Browse Navigation ---
    {
        let (tx, w) = (tx.clone(), ui.as_weak());
        ui.on_refresh_home(move || {
            if let Some(ui) = w.upgrade() {
                ui.set_home_section_open(false);
                ui.set_is_loading_home(true);
                ui.set_status_text("Refreshing suggestions...".into());
            }
            let _ = tx.send(Command::LoadHome { force_refresh: true });
        });
    }
    {
        let (tx, w, st) = (tx.clone(), ui.as_weak(), Arc::clone(&store));
        ui.on_home_chip_activated(move |title, params| {
            st.next_section_req();
            if let Some(ui) = w.upgrade() {
                ui.set_home_section_open(false);
                ui.set_is_loading_shelves(true);
                ui.set_status_text(if title.is_empty() {
                    "Loading home feed...".into()
                } else {
                    format!("Loading {title}...").into()
                });
            }
            let _ = tx.send(Command::LoadHomeChip {
                chip_title: (!title.is_empty()).then(|| title.to_string()),
                params: (!params.is_empty()).then(|| params.to_string()),
            });
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(&store));
        ui.on_open_speed_dial_section(move || {
            st.next_section_req();
            if let (Some(ui), Ok(tracks)) = (w.upgrade(), st.speed_dial.lock()) {
                apply_home_section_tracks(&ui, "Speed dial", &tracks, &st);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(&store));
        ui.on_open_listen_again_section(move || {
            st.next_section_req();
            if let (Some(ui), Ok(tracks)) = (w.upgrade(), st.history.lock()) {
                apply_home_section_tracks(&ui, "Listen again", &tracks, &st);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(&store));
        ui.on_open_home_picks_section(move || {
            st.next_section_req();
            if let (Some(ui), Ok(tracks)) = (w.upgrade(), st.home.lock()) {
                let chip = ui.get_selected_home_chip();
                let title = if chip.is_empty() {
                    "Trending songs for you".to_string()
                } else {
                    format!("{chip} picks")
                };
                apply_home_section_tracks(&ui, &title, &tracks, &st);
            }
        });
    }
    {
        let (tx, w, st, rth) = (tx.clone(), ui.as_weak(), Arc::clone(&store), rt.handle().clone());
        ui.on_open_home_section(move |sidx| {
            let (Some(ui), Ok(idx)) = (w.upgrade(), usize::try_from(sidx)) else {
                return;
            };
            let sec = st.home_sections.lock().ok().and_then(|g| g.get(idx).cloned());
            let Some(sec) = sec else {
                return;
            };
            let req_id = st.next_section_req();
            let reqs = apply_home_section_yt_items(&ui, &sec.title, &sec.items, &st);
            for (id, url) in reqs {
                spawn_cover_fetch(&rth, w.clone(), Arc::clone(&st), id, url);
            }
            let bid = sec
                .browse_id
                .as_deref()
                .filter(|id| !id.trim().is_empty() && !id.starts_with("UC"));
            if let Some(browse_id) = bid {
                ui.set_home_section_loading(true);
                let _ = tx.send(Command::FetchHomeSectionBrowse {
                    request_id: req_id,
                    browse_id: browse_id.to_string(),
                    params: sec.params.clone(),
                    title: sec.title.clone(),
                });
            } else {
                ui.set_home_section_loading(false);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(&store));
        ui.on_close_home_section(move || {
            st.next_section_req();
            if let Some(ui) = w.upgrade() {
                ui.set_home_section_open(false);
                ui.set_home_section_loading(false);
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(&store));
        ui.on_play_home_section_all(move || {
            if let Ok(g) = st.section_songs.lock()
                && !g.is_empty()
            {
                let _ = tx.send(Command::PlayTracks(g.clone()));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(&store));
        ui.on_shuffle_home_section(move || {
            if let Ok(g) = st.section_songs.lock()
                && !g.is_empty()
            {
                let _ = tx.send(Command::ShuffleTracks(g.clone()));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(&store));
        ui.on_play_home_section_track(move |idx| {
            if let Ok(i) = usize::try_from(idx)
                && let Ok(g) = st.section_songs.lock()
                && i < g.len()
            {
                let _ = tx.send(Command::PlayTracks(g[i..].to_vec()));
            }
        });
    }
    {
        let (tx, w, st) = (tx.clone(), ui.as_weak(), Arc::clone(&store));
        ui.on_open_home_item(move |card| {
            if card.kind.as_str() == "browse" && !card.id.is_empty() {
                let req_id = st.next_section_req();
                if let Some(ui) = w.upgrade() {
                    if let Ok(mut g) = st.section_raw.lock() {
                        g.clear();
                    }
                    if let Ok(mut g) = st.section_songs.lock() {
                        g.clear();
                    }
                    ui.set_home_section_title(card.title.clone());
                    ui.set_home_section_layout(0);
                    ui.set_home_section_show_play_shuffle(false);
                    ui.set_home_section_tracks(ModelRc::new(VecModel::from(Vec::<TrackItem>::new())));
                    ui.set_home_section_cards(ModelRc::new(VecModel::from(Vec::<HomeCardUi>::new())));
                    ui.set_home_section_loading(true);
                    ui.set_home_section_open(true);
                }
                let _ = tx.send(Command::FetchHomeSectionBrowse {
                    request_id: req_id,
                    browse_id: card.id.to_string(),
                    params: (!card.params.is_empty()).then(|| card.params.to_string()),
                    title: card.title.to_string(),
                });
                return;
            }
            if let Some(ui) = w.upgrade() {
                ui.set_status_text(format!("Opening {}...", card.title).into());
            }
            let thumb_url = st.find_thumbnail_url(card.id.as_str()).or_else(|| {
                (matches!(card.kind.as_str(), "song" | "video" | "episode") && !card.id.is_empty())
                    .then(|| format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", card.id))
            });
            let _ = tx.send(Command::OpenHomeItem {
                kind: card.kind.to_string(),
                id: card.id.to_string(),
                params: (!card.params.is_empty()).then(|| card.params.to_string()),
                title: card.title.to_string(),
                subtitle: card.subtitle.to_string(),
                thumbnail_url: thumb_url,
            });
        });
    }

    // --- Indexed Track Callbacks ---
    macro_rules! bind_idx {
        ($cb:ident, $field:ident, $cmd:expr) => {{
            let (tx, st) = (tx.clone(), Arc::clone(&store));
            ui.$cb(move |idx| send_indexed_track(&st.$field, idx, &tx, $cmd));
        }};
    }
    bind_idx!(on_play_stat_track, stats, Command::PlayTrack);
    bind_idx!(on_queue_stat_track, stats, Command::EnqueueTrack);
    bind_idx!(on_queue_home_section_track, section_songs, Command::EnqueueTrack);
    bind_idx!(on_play_speed_dial, speed_dial, Command::PlayTrack);
    bind_idx!(on_queue_speed_dial, speed_dial, Command::EnqueueTrack);
    bind_idx!(on_play_home, home, Command::PlayTrack);
    bind_idx!(on_queue_home, home, Command::EnqueueTrack);
    bind_idx!(on_play_liked, liked, Command::PlayTrack);
    bind_idx!(on_unlike_liked, liked, Command::ToggleLike);
    bind_idx!(on_play_history, history, Command::PlayTrack);
    bind_idx!(on_queue_history, history, Command::EnqueueTrack);
    bind_idx!(on_play_result, search, Command::PlayTrack);
    bind_idx!(on_queue_result, search, Command::EnqueueTrack);

    {
        let (tx, st) = (tx.clone(), Arc::clone(&store));
        ui.on_surprise_me(move || {
            let mut pool = st.speed_dial.lock().map(|g| g.clone()).unwrap_or_default();
            if pool.is_empty() {
                pool = st.home.lock().map(|g| g.clone()).unwrap_or_default();
            }
            if pool.is_empty() {
                return;
            }
            let mut recent = st.recent_rolls.lock().ok();
            let candidates: Vec<&Track> = match recent.as_ref() {
                Some(r) => {
                    let filtered: Vec<&Track> =
                        pool.iter().filter(|t| !r.contains(&t.video_id)).collect();
                    if filtered.is_empty() { pool.iter().collect() } else { filtered }
                }
                None => pool.iter().collect(),
            };
            let mut rng = metrolist_shared::playback::spread_shuffle::SimpleRng::from_time();
            let pick = candidates[rng.gen_range(candidates.len())].clone();
            if let Some(ref mut r) = recent {
                r.push(pick.video_id.clone());
                if r.len() > 3 {
                    r.remove(0);
                }
            }
            let _ = tx.send(Command::PlayTrack(pick));
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(&store));
        ui.on_play_all_liked(move || {
            if let Ok(g) = st.liked.lock()
                && !g.is_empty()
            {
                let _ = tx.send(Command::PlayTracks(g.clone()));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(&store));
        ui.on_play_queue_item(move |idx| {
            if let Ok(i) = usize::try_from(idx)
                && let Ok(g) = st.queue.lock()
                && let Some(track) = g.get(i).cloned()
            {
                let _ = tx.send(Command::RemoveFromQueue(i));
                let _ = tx.send(Command::PlayTrack(track));
            }
        });
    }
    {
        let tx = tx.clone();
        ui.on_remove_queue_item(move |idx| {
            if let Ok(i) = usize::try_from(idx) {
                let _ = tx.send(Command::RemoveFromQueue(i));
            }
        });
    }
    {
        let tx = tx.clone();
        ui.on_volume_changed(move |vol| {
            if vol.is_finite() {
                let _ = tx.send(Command::SetVolume((vol / 100.0).clamp(0.0, 1.0)));
            }
        });
    }
    {
        let (tx, st, w) = (tx.clone(), Arc::clone(&store), ui.as_weak());
        ui.on_seek_to(move |ratio| {
            if !ratio.is_finite() {
                return;
            }
            let clamped = ratio.clamp(0.0, 1.0);
            if let Some(ui) = w.upgrade() {
                with_metro(|rt| {
                    rt.is_dragging.set(false);
                    let width_px = rt.state.borrow().track_width_px;
                    rt.apply_train_mask(&ui, clamped, width_px);
                });
            }
            if let Ok(g) = st.duration.lock()
                && let Some(total) = *g
            {
                let target_secs = total.as_secs_f64() * (clamped as f64);
                let _ = tx.send(Command::Seek(Duration::from_secs_f64(target_secs)));
            }
        });
    }
    {
        let tx = tx.clone();
        ui.on_seek_to_ms(move |ms| {
            if ms >= 0 {
                let _ = tx.send(Command::Seek(Duration::from_millis(ms as u64)));
            }
        });
    }
    {
        let (tx, w) = (tx.clone(), ui.as_weak());
        ui.on_toggle_lrclib_fallback(move || {
            let next = w.upgrade().map(|u| !u.get_lrclib_fallback()).unwrap_or(true);
            let _ = tx.send(Command::SetLrclibFallback(next));
        });
    }

    // --- Engine Event Loop ---
    let ui_weak = ui.as_weak();
    let rt_handle = rt.handle().clone();
    let mut evt_rx = handle.subscribe();

    handle.send(Command::RequestStatus);
    handle.send(Command::LoadHome { force_refresh: false });

    rt.spawn(async move {
        loop {
            match evt_rx.recv().await {
                Ok(evt) => {
                    match &evt {
                        Event::LibraryUpdated { liked, history, speed_dial } => {
                            fetch_covers_for(speed_dial, &rt_handle, &ui_weak, &store);
                            fetch_covers_for(liked, &rt_handle, &ui_weak, &store);
                            fetch_covers_for(history, &rt_handle, &ui_weak, &store);
                        }
                        Event::HomeLoaded(tracks)
                        | Event::SearchResults { tracks, .. }
                        | Event::QueueChanged(tracks) => {
                            fetch_covers_for(tracks, &rt_handle, &ui_weak, &store);
                        }
                        Event::HomePageLoaded { sections, .. } => {
                            for (idx, sec) in sections.iter().filter(|s| !s.items.is_empty()).enumerate() {
                                if let Some(url) = &sec.thumbnail {
                                    spawn_cover_fetch(
                                        &rt_handle,
                                        ui_weak.clone(),
                                        Arc::clone(&store),
                                        shelf_key(idx, sec),
                                        url.clone(),
                                    );
                                }
                                for it in &sec.items {
                                    let (id, url) = yt_item_id_and_thumb(it);
                                    if let Some(u) = url {
                                        spawn_cover_fetch(
                                            &rt_handle,
                                            ui_weak.clone(),
                                            Arc::clone(&store),
                                            id.to_string(),
                                            u.to_string(),
                                        );
                                    }
                                }
                            }
                        }
                        Event::HomeSectionBrowseLoaded { sections, .. } => {
                            for sec in sections {
                                for it in &sec.items {
                                    let (id, url) = yt_item_id_and_thumb(it);
                                    if let Some(u) = url {
                                        spawn_cover_fetch(
                                            &rt_handle,
                                            ui_weak.clone(),
                                            Arc::clone(&store),
                                            id.to_string(),
                                            u.to_string(),
                                        );
                                    }
                                }
                            }
                        }
                        Event::StatsUpdated(stats) => {
                            for s in &stats.top_tracks {
                                if let Some(u) = &s.track.thumbnail_url {
                                    spawn_cover_fetch(
                                        &rt_handle,
                                        ui_weak.clone(),
                                        Arc::clone(&store),
                                        s.track.video_id.clone(),
                                        u.clone(),
                                    );
                                }
                            }
                        }
                        Event::TrackChanged(Some(t)) => {
                            if let Some(u) = store
                                .resolve_track_thumbnail_url(&t.video_id, t.thumbnail_url.as_deref())
                            {
                                spawn_cover_fetch(
                                    &rt_handle,
                                    ui_weak.clone(),
                                    Arc::clone(&store),
                                    t.video_id.clone(),
                                    u,
                                );
                            }
                        }
                        _ => {}
                    }

                    let st = Arc::clone(&store);
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| match evt {
                        Event::LibraryUpdated { liked, history, speed_dial } => {
                            let new_set: HashSet<String> =
                                liked.iter().map(|t| t.video_id.clone()).collect();
                            if let Ok(mut g) = st.liked_ids.lock() {
                                *g = new_set.clone();
                            }
                            ui.set_is_current_liked(new_set.contains(ui.get_current_video_id().as_str()));
                            ui.set_liked_count(liked.len() as i32);
                            ui.set_liked_tracks(ModelRc::new(VecModel::from(to_ui_items(&liked, &st))));
                            ui.set_history_tracks(ModelRc::new(VecModel::from(to_ui_items(&history, &st))));
                            ui.set_speed_dial_tracks(ModelRc::new(VecModel::from(to_ui_items(&speed_dial, &st))));
                            if let Ok(mut g) = st.liked.lock() {
                                *g = liked;
                            }
                            if let Ok(mut g) = st.history.lock() {
                                *g = history;
                            }
                            if let Ok(mut g) = st.speed_dial.lock() {
                                *g = speed_dial;
                            }
                            for model in [
                                ui.get_home_tracks(),
                                ui.get_search_results(),
                                ui.get_queue_items(),
                                ui.get_stats_top_tracks(),
                                ui.get_home_section_tracks(),
                            ] {
                                patch_tracks_liked(model, &new_set);
                            }
                            patch_cards_liked(ui.get_home_section_cards(), &new_set);
                            patch_home_shelves_liked(ui.get_home_shelves(), &new_set);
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
                            let mut top_ui = to_ui_items(&top_tracks, &st);
                            for (item, s) in top_ui.iter_mut().zip(&stats.top_tracks) {
                                let label = if s.play_count == 1 { "play" } else { "plays" };
                                item.artist = format!("{} • {} {label}", s.track.artist, s.play_count).into();
                            }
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
                            if let Ok(mut g) = st.stats.lock() {
                                *g = top_tracks;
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
                            let ui_items = to_ui_items(&tracks, &st);
                            if let Ok(mut g) = st.home.lock() {
                                *g = tracks;
                            }
                            ui.set_home_tracks(ModelRc::new(VecModel::from(ui_items)));
                            if ui.get_home_shelves().row_count() > 0 {
                                ui.set_is_loading_home(false);
                                ui.set_is_loading_shelves(false);
                            }
                            if ui.get_current_video_id().is_empty() {
                                ui.set_status_text(format!("{count} suggestions ready").into());
                            }
                        }
                        Event::HomePageLoaded { chips, sections, selected_chip } => {
                            let sel_chip = selected_chip.unwrap_or_default();
                            let chips_ui: Vec<HomeChipUi> = chips
                                .into_iter()
                                .map(|c| {
                                    let selected = !sel_chip.is_empty() && c.title == sel_chip;
                                    HomeChipUi {
                                        title: c.title.into(),
                                        params: c.params.unwrap_or_default().into(),
                                        browse_id: c.browse_id.unwrap_or_default().into(),
                                        selected,
                                    }
                                })
                                .collect();
                            let sections: Vec<HomeSection> =
                                sections.into_iter().filter(|s| !s.items.is_empty()).collect();
                            let shelves_ui = to_home_shelf_ui(&sections, &st);
                            if let Ok(mut g) = st.home_sections.lock() {
                                *g = sections;
                            }
                            if !chips_ui.is_empty() {
                                ui.set_home_chips(ModelRc::new(VecModel::from(chips_ui)));
                            }
                            ui.set_home_shelves(ModelRc::new(VecModel::from(shelves_ui)));
                            ui.set_selected_home_chip(sel_chip.into());
                            ui.set_is_loading_home(false);
                            ui.set_is_loading_shelves(false);
                        }
                        Event::HomeSectionBrowseLoaded { request_id, title, sections } => {
                            if st.section_req_id.load(Ordering::Relaxed) == request_id
                                && ui.get_home_section_open()
                            {
                                let merged: Vec<YTItem> =
                                    sections.into_iter().flat_map(|s| s.items).collect();
                                if !merged.is_empty() {
                                    let display_title = if title.is_empty() {
                                        ui.get_home_section_title().to_string()
                                    } else {
                                        title
                                    };
                                    let _ = apply_home_section_yt_items(&ui, &display_title, &merged, &st);
                                }
                                ui.set_home_section_loading(false);
                            }
                        }
                        Event::SearchResults { query, tracks } => {
                            let count = tracks.len();
                            let ui_items = to_ui_items(&tracks, &st);
                            if let Ok(mut g) = st.search.lock() {
                                *g = tracks;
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
                        Event::AutoplayChanged(enabled) => ui.set_autoplay(enabled),
                        Event::TrackChanged(Some(track)) => {
                            if let Ok(mut g) = st.duration.lock() {
                                *g = track.duration;
                            }
                            st.last_elapsed_sec.store(0, Ordering::Relaxed);
                            st.last_duration_sec.store(
                                track.duration.map_or(-1, |d| d.as_secs() as i64),
                                Ordering::Relaxed,
                            );
                            let is_liked =
                                st.liked_ids.lock().is_ok_and(|s| s.contains(&track.video_id));
                            let song_id = track.video_id.clone();
                            ui.set_is_current_liked(is_liked);
                            ui.set_current_video_id(track.video_id.into());
                            ui.set_now_playing(track.title.into());
                            ui.set_artist_text(track.artist.into());
                            ui.set_elapsed_text("0:00".into());
                            ui.set_duration_secs(track.duration.map_or(0, |d| d.as_secs() as i32));
                            ui.set_can_seek(track.duration.is_some());
                            ui.set_total_text(
                                track.duration.map(format_duration).unwrap_or_else(|| "0:00".into()).into(),
                            );
                            ui.set_progress(0.0);
                            metro_on_song_changed(&ui, &song_id);

                            let resolved_url = st.resolve_track_thumbnail_url(
                                &song_id,
                                track.thumbnail_url.as_deref(),
                            );
                            let cached = st.covers.lock().ok().and_then(|g| {
                                resolved_url
                                    .as_deref()
                                    .and_then(|u| g.get(u).cloned().map(|c| (u.to_string(), c)))
                                    .or_else(|| {
                                        g.get_by_id(&song_id)
                                            .map(|(u, c)| (u.to_string(), c.clone()))
                                    })
                            });
                            if let Some((cache_key, cover)) = cached {
                                let (blurred, palette) =
                                    ensure_cover_effects(&st, Some(&cache_key), cover.clone());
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
                            if let Ok(mut g) = st.duration.lock() {
                                *g = None;
                            }
                            if let Ok(mut g) = st.lyric_timestamps.lock() {
                                g.clear();
                            }
                            st.last_elapsed_sec.store(u64::MAX, Ordering::Relaxed);
                            st.last_duration_sec.store(-1, Ordering::Relaxed);
                            ui.set_is_current_liked(false);
                            ui.set_current_video_id("".into());
                            ui.set_now_playing("Nothing playing".into());
                            ui.set_artist_text("".into());
                            ui.set_elapsed_text("0:00".into());
                            ui.set_total_text("0:00".into());
                            ui.set_duration_secs(0);
                            ui.set_can_seek(false);
                            ui.set_progress(0.0);
                            metro_on_track_cleared(&ui);
                            ui.set_has_now_playing_cover(false);
                            ui.set_lyrics_lines(ModelRc::new(VecModel::from(Vec::<LyricLine>::new())));
                            ui.set_lyrics_synced(false);
                            ui.set_lyrics_loading(false);
                            ui.set_lyrics_source("".into());
                            ui.set_lyrics_error("".into());
                            ui.set_active_lyric_index(-1);
                            apply_palette(&ui, DynamicPalette::default());
                        }
                        Event::PlaybackStateChanged(status) => {
                            let (text, paused) = match status {
                                PlaybackStatus::Stopped => ("Stopped", true),
                                PlaybackStatus::Loading => ("Buffering...", false),
                                PlaybackStatus::Playing => ("Playing", false),
                                PlaybackStatus::Paused => ("Paused", true),
                            };
                            ui.set_status_text(text.into());
                            ui.set_is_paused(paused);
                        }
                        Event::Progress { position, duration } => {
                            let pos_sec = position.as_secs();
                            if st.last_elapsed_sec.swap(pos_sec, Ordering::Relaxed) != pos_sec {
                                ui.set_elapsed_text(format_duration(position).into());
                            }
                            if let Ok(ts) = st.lyric_timestamps.lock()
                                && !ts.is_empty()
                            {
                                let pos_ms = position.as_millis() as u64;
                                let idx = ts.partition_point(|&t| t <= pos_ms);
                                let active = if idx == 0 { -1 } else { (idx - 1) as i32 };
                                if ui.get_active_lyric_index() != active {
                                    ui.set_active_lyric_index(active);
                                }
                            }
                            if let Some(total) = duration {
                                let dur_sec = total.as_secs() as i64;
                                if st.last_duration_sec.swap(dur_sec, Ordering::Relaxed) != dur_sec {
                                    if let Ok(mut g) = st.duration.lock() {
                                        *g = Some(total);
                                    }
                                    ui.set_duration_secs(dur_sec as i32);
                                    ui.set_can_seek(true);
                                    ui.set_total_text(format_duration(total).into());
                                }
                                let secs = total.as_secs_f32();
                                let ratio = if secs > 0.0 {
                                    (position.as_secs_f32() / secs).clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                ui.set_progress(ratio);
                                let cur_id = ui.get_current_video_id();
                                with_metro(|rt| {
                                    let dragging = rt.is_dragging.get();
                                    let (transitioning, width_px) = {
                                        let mut s = rt.state.borrow_mut();
                                        s.observe_progress(Some(cur_id.as_str()), ratio, dragging);
                                        (s.is_transitioning, s.track_width_px)
                                    };
                                    if !dragging && !transitioning {
                                        rt.apply_train_mask(&ui, ratio, width_px);
                                    }
                                });
                            } else if st.last_duration_sec.swap(-2, Ordering::Relaxed) != -2 {
                                ui.set_total_text("--:--".into());
                                ui.set_can_seek(false);
                                ui.set_progress(0.0);
                            }
                        }
                        Event::VolumeChanged(vol) => {
                            let pct = (vol * 100.0).clamp(0.0, 100.0);
                            if (ui.get_volume() - pct).abs() > 0.5 {
                                ui.set_volume(pct);
                            }
                        }
                        Event::QueueChanged(queue) => {
                            let ui_items = to_ui_items(&queue, &st);
                            let count = queue.len() as i32;
                            if let Ok(mut g) = st.queue.lock() {
                                *g = queue;
                            }
                            ui.set_queue_items(ModelRc::new(VecModel::from(ui_items)));
                            ui.set_queue_count(count);
                        }
                        Event::LyricsLoading { video_id } => {
                            if ui.get_current_video_id() == video_id.as_str() {
                                if let Ok(mut g) = st.lyric_timestamps.lock() {
                                    g.clear();
                                }
                                ui.set_lyrics_loading(true);
                                ui.set_lyrics_error("".into());
                                ui.set_lyrics_source("".into());
                                ui.set_lyrics_synced(false);
                                ui.set_active_lyric_index(-1);
                                ui.set_lyrics_lines(ModelRc::new(VecModel::from(Vec::<LyricLine>::new())));
                            }
                        }
                        Event::LyricsLoaded { video_id, lyrics, error } => {
                            if ui.get_current_video_id() == video_id.as_str() {
                                ui.set_lyrics_loading(false);
                                ui.set_active_lyric_index(-1);
                                if let Some(data) = lyrics {
                                    if let Ok(mut g) = st.lyric_timestamps.lock() {
                                        if data.is_synced {
                                            *g = data.lines.iter().map(|l| l.time_ms.unwrap_or(0)).collect();
                                        } else {
                                            g.clear();
                                        }
                                    }
                                    let lines: Vec<LyricLine> = data
                                        .lines
                                        .into_iter()
                                        .map(|l| LyricLine {
                                            text: l.text.into(),
                                            time_ms: l.time_ms.map_or(-1, |ms| ms.min(i32::MAX as u64) as i32),
                                        })
                                        .collect();
                                    ui.set_lyrics_lines(ModelRc::new(VecModel::from(lines)));
                                    ui.set_lyrics_synced(data.is_synced);
                                    ui.set_lyrics_source(data.source.into());
                                    ui.set_lyrics_error("".into());
                                } else {
                                    if let Ok(mut g) = st.lyric_timestamps.lock() {
                                        g.clear();
                                    }
                                    ui.set_lyrics_lines(ModelRc::new(VecModel::from(Vec::<LyricLine>::new())));
                                    ui.set_lyrics_synced(false);
                                    ui.set_lyrics_source("".into());
                                    ui.set_lyrics_error(error.unwrap_or_default().into());
                                }
                            }
                        }
                        Event::LrclibFallbackChanged(enabled) => ui.set_lrclib_fallback(enabled),
                        Event::ShuffleChanged(enabled) => ui.set_shuffle_enabled(enabled),
                        Event::RepeatModeChanged(mode) => {
                            ui.set_repeat_mode(match mode {
                                RepeatMode::Off => 0,
                                RepeatMode::All => 1,
                                RepeatMode::One => 2,
                            });
                        }
                        Event::QueueUndoAvailable(avail) => ui.set_queue_undo_available(avail),
                        Event::Error(err) => {
                            ui.set_is_loading_home(false);
                            ui.set_is_loading_shelves(false);
                            ui.set_home_section_loading(false);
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
    drop(_guard);
    rt.shutdown_timeout(SHUTDOWN_TIMEOUT);
    Ok(())
}