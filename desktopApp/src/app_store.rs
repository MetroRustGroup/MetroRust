use crate::cover_art::{
    COVER_FETCH_CONCURRENCY, CachedCover, CoverLru, DynamicPalette, apply_palette,
    ensure_cover_effects, rgba_to_slint_image,
};
use crate::{AppWindow, HomeCardUi, HomeShelfUi, TrackItem};
use metrorust_shared::app_context::AppContext;
use metrorust_shared::model::home_section_layout::{HomeSectionLayout, home_section_layout};
use metrorust_shared::model::models::{
    Command, EpisodeItem, HomeSection, SongItem, Track, YTItem,
};
use slint::{Image, Model, ModelRc, VecModel};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;

#[inline]
fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn valid_http_url(url: Option<&str>) -> Option<&str> {
    url.map(str::trim).filter(|u| u.starts_with("http"))
}

pub(crate) struct AppStore {
    pub ctx: Arc<AppContext>,
    pub speed_dial: Mutex<Vec<Track>>,
    pub speed_dial_dirty: AtomicBool,
    pub home: Mutex<Vec<Track>>,
    pub home_sections: Mutex<Vec<HomeSection>>,
    pub section_raw: Mutex<Vec<YTItem>>,
    pub section_songs: Mutex<Vec<Track>>,
    pub section_req_id: AtomicU64,
    pub liked: Mutex<Vec<Track>>,
    pub history: Mutex<Vec<Track>>,
    pub stats: Mutex<Vec<Track>>,
    pub search: Mutex<Vec<Track>>,
    pub queue: Mutex<Vec<Track>>,
    pub liked_ids: Mutex<HashSet<String>>,
    pub covers: Mutex<CoverLru>,
    pub cover_in_flight: Mutex<HashMap<String, Vec<String>>>,
    pub cover_semaphore: Arc<tokio::sync::Semaphore>,
    pub duration: Mutex<Option<Duration>>,
    pub lyric_timestamps: Mutex<Vec<u64>>,
    pub recent_rolls: Mutex<Vec<String>>,
    pub last_elapsed_sec: AtomicU64,
    pub last_duration_sec: AtomicI64,
}

impl AppStore {
    pub fn new(ctx: Arc<AppContext>) -> Arc<Self> {
        Arc::new(Self {
            ctx,
            speed_dial: Mutex::new(Vec::new()),
            speed_dial_dirty: AtomicBool::new(true),
            home: Mutex::new(Vec::new()),
            home_sections: Mutex::new(Vec::new()),
            section_raw: Mutex::new(Vec::new()),
            section_songs: Mutex::new(Vec::new()),
            section_req_id: AtomicU64::new(0),
            liked: Mutex::new(Vec::new()),
            history: Mutex::new(Vec::new()),
            stats: Mutex::new(Vec::new()),
            search: Mutex::new(Vec::new()),
            queue: Mutex::new(Vec::new()),
            liked_ids: Mutex::new(HashSet::new()),
            covers: Mutex::new(CoverLru::default()),
            cover_in_flight: Mutex::new(HashMap::new()),
            cover_semaphore: Arc::new(tokio::sync::Semaphore::new(COVER_FETCH_CONCURRENCY)),
            duration: Mutex::new(None),
            lyric_timestamps: Mutex::new(Vec::new()),
            recent_rolls: Mutex::new(Vec::new()),
            last_elapsed_sec: AtomicU64::new(u64::MAX),
            last_duration_sec: AtomicI64::new(-1),
        })
    }

    pub fn next_section_req(&self) -> u64 {
        self.section_req_id.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn find_track(&self, video_id: &str) -> Option<Track> {
        let video_id = video_id.trim();
        if video_id.is_empty() {
            return None;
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
            let g = lock_unpoisoned(list);
            if let Some(t) = g.iter().find(|t| t.video_id == video_id) {
                return Some(t.clone());
            }
        }
        let sections = lock_unpoisoned(&self.home_sections);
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
        None
    }

    pub fn find_thumbnail_url(&self, id: &str) -> Option<String> {
        let id = id.trim();
        if id.is_empty() {
            return None;
        }
        {
            let g = lock_unpoisoned(&self.covers);
            if let Some(u) = valid_http_url(g.url_for_id(id)) {
                return Some(u.to_string());
            }
        }
        {
            let sections = lock_unpoisoned(&self.home_sections);
            for sec in sections.iter() {
                for it in &sec.items {
                    let (item_id, thumb) = yt_item_id_and_thumb(it);
                    if item_id == id
                        && let Some(u) = valid_http_url(thumb)
                    {
                        return Some(u.to_string());
                    }
                }
            }
        }
        {
            let raw = lock_unpoisoned(&self.section_raw);
            for it in raw.iter() {
                let (item_id, thumb) = yt_item_id_and_thumb(it);
                if item_id == id
                    && let Some(u) = valid_http_url(thumb)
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
            let g = lock_unpoisoned(list);
            if let Some(u) = g
                .iter()
                .find(|t| t.video_id == id)
                .and_then(|t| valid_http_url(t.thumbnail_url.as_deref()))
            {
                return Some(u.to_string());
            }
        }
        None
    }

    pub fn resolve_track_thumbnail_url(&self, video_id: &str, url: Option<&str>) -> Option<String> {
        if let Some(u) = valid_http_url(url) {
            return Some(u.to_string());
        }
        let video_id = video_id.trim();
        if let Some(found) = self.find_thumbnail_url(video_id) {
            return Some(found);
        }
        (!video_id.is_empty()).then(|| format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"))
    }
}

pub(crate) fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(crate) fn yt_item_id_and_thumb(it: &YTItem) -> (&str, Option<&str>) {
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

pub(crate) fn shelf_key(idx: usize, sec: &HomeSection) -> String {
    sec.header_browse_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("shelf:{idx}:{}", sec.title))
}

pub(crate) fn episode_to_track(ep: &EpisodeItem) -> Track {
    let artist = ep
        .author
        .as_ref()
        .map(|a| a.name.trim())
        .filter(|s| !s.is_empty())
        .or_else(|| ep.subtitle.as_deref().map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("")
        .to_string();
    Track {
        video_id: ep.id.clone(),
        title: ep.title.clone(),
        artist,
        duration: ep.duration.map(Duration::from_secs),
        thumbnail_url: ep.thumbnail.clone(),
    }
}

/// Resolves a cached cover into a `slint::Image`, converting each unique URL at most once per pass.
fn resolve_cover_image<'a>(
    covers: &'a CoverLru,
    img_cache: &mut HashMap<&'a str, Image>,
    id: &str,
    thumb: Option<&'a str>,
) -> Option<Image> {
    if let Some(u) = valid_http_url(thumb) {
        if let Some(img) = img_cache.get(u) {
            return Some(img.clone());
        }
        if let Some(c) = covers.get(u) {
            let img = rgba_to_slint_image(&c.rgba);
            img_cache.insert(u, img.clone());
            return Some(img);
        }
    }
    if !id.is_empty()
        && let Some((cached_url, c)) = covers.get_by_id(id)
    {
        if let Some(img) = img_cache.get(cached_url) {
            return Some(img.clone());
        }
        let img = rgba_to_slint_image(&c.rgba);
        img_cache.insert(cached_url, img.clone());
        return Some(img);
    }
    None
}

fn to_ui_items_locked<'a>(
    tracks: &'a [Track],
    covers: &'a CoverLru,
    liked: &HashSet<String>,
    img_cache: &mut HashMap<&'a str, Image>,
) -> Vec<TrackItem> {
    tracks
        .iter()
        .map(|t| {
            let cover = resolve_cover_image(
                covers,
                img_cache,
                &t.video_id,
                t.thumbnail_url.as_deref(),
            );
            TrackItem {
                video_id: t.video_id.as_str().into(),
                title: t.title.as_str().into(),
                artist: t.artist.as_str().into(),
                duration: t.duration.map(format_duration).unwrap_or_default().into(),
                has_cover: cover.is_some(),
                cover: cover.unwrap_or_default(),
                is_liked: liked.contains(&t.video_id),
            }
        })
        .collect()
}

pub(crate) fn to_ui_items(tracks: &[Track], store: &AppStore) -> Vec<TrackItem> {
    let covers = lock_unpoisoned(&store.covers);
    let liked = lock_unpoisoned(&store.liked_ids);
    let mut img_cache = HashMap::with_capacity(tracks.len().min(64));
    to_ui_items_locked(tracks, &covers, &liked, &mut img_cache)
}

fn yt_items_to_cards_locked<'a>(
    items: &'a [YTItem],
    covers: &'a CoverLru,
    liked: &HashSet<String>,
    img_cache: &mut HashMap<&'a str, Image>,
    collect_requests: bool,
) -> (Vec<HomeCardUi>, Vec<(String, String)>) {
    let mut cover_requests = Vec::new();
    let mut requested_urls: HashSet<&str> = HashSet::new();
    let mut cards = Vec::with_capacity(items.len());

    for it in items {
        let (id, title, subtitle, kind, params, thumb, is_explicit) = match it {
            YTItem::Song(s) => (
                s.id.as_str(),
                s.title.as_str(),
                Cow::Borrowed(s.artist.as_str()),
                if s.is_video_song() { "video" } else { "song" },
                s.endpoint_params.as_deref().unwrap_or(""),
                s.thumbnail_url.as_deref(),
                s.is_explicit,
            ),
            YTItem::Album(a) => {
                let sub = match a.artists.as_slice() {
                    [] => Cow::Borrowed(""),
                    [single] => Cow::Borrowed(single.name.as_str()),
                    many => Cow::Owned(
                        many.iter()
                            .map(|ar| ar.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", "),
                    ),
                };
                (
                    a.id.as_str(),
                    a.title.as_str(),
                    sub,
                    "album",
                    "",
                    a.thumbnail.as_deref(),
                    a.is_explicit,
                )
            }
            YTItem::Artist(ar) => (
                ar.id.as_str(),
                ar.title.as_str(),
                Cow::Borrowed(ar.monthly_listeners.as_deref().unwrap_or("")),
                "artist",
                "",
                ar.thumbnail.as_deref(),
                false,
            ),
            YTItem::Playlist(p) => (
                p.id.as_str(),
                p.title.as_str(),
                Cow::Borrowed(
                    p.author
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .or(p.song_count.as_deref())
                        .unwrap_or(""),
                ),
                "playlist",
                "",
                p.thumbnail.as_deref(),
                false,
            ),
            YTItem::Podcast(pod) => (
                pod.id.as_str(),
                pod.title.as_str(),
                Cow::Borrowed(pod.author.as_deref().unwrap_or("")),
                "podcast",
                "",
                pod.thumbnail.as_deref(),
                false,
            ),
            YTItem::Episode(ep) => (
                ep.id.as_str(),
                ep.title.as_str(),
                Cow::Borrowed(
                    ep.subtitle
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| ep.author.as_ref().map(|a| a.name.as_str()))
                        .unwrap_or(""),
                ),
                "episode",
                "",
                ep.thumbnail.as_deref(),
                false,
            ),
            YTItem::Browse(b) => (
                b.id.as_str(),
                b.title.as_str(),
                Cow::Borrowed(b.subtitle.as_deref().unwrap_or("")),
                "browse",
                b.params.as_deref().unwrap_or(""),
                b.thumbnail.as_deref(),
                false,
            ),
        };

        let cover = resolve_cover_image(covers, img_cache, id, thumb);
        if collect_requests
            && cover.is_none()
            && !id.is_empty()
            && let Some(url) = valid_http_url(thumb)
            && requested_urls.insert(url)
        {
            cover_requests.push((id.to_string(), url.to_string()));
        }

        cards.push(HomeCardUi {
            id: id.into(),
            title: title.into(),
            subtitle: subtitle.as_ref().into(),
            kind: kind.into(),
            params: params.into(),
            has_cover: cover.is_some(),
            cover: cover.unwrap_or_default(),
            is_liked: liked.contains(id),
            is_explicit,
        });
    }
    (cards, cover_requests)
}

pub(crate) fn yt_items_to_tracks(items: &[YTItem]) -> Vec<Track> {
    items
        .iter()
        .filter_map(|it| match it {
            YTItem::Song(s) => Some(s.to_track()),
            YTItem::Episode(ep) => Some(episode_to_track(ep)),
            _ => None,
        })
        .collect()
}

pub(crate) fn apply_home_section_yt_items(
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

    // Single lock acquisition and shared Slint image cache across both track & card models.
    let (ui_tracks, cards, cover_requests) = {
        let covers = lock_unpoisoned(&store.covers);
        let liked = lock_unpoisoned(&store.liked_ids);
        let mut img_cache = HashMap::with_capacity(items.len().min(64));
        let ui_tracks = to_ui_items_locked(&tracks, &covers, &liked, &mut img_cache);
        let (cards, cover_requests) =
            yt_items_to_cards_locked(items, &covers, &liked, &mut img_cache, true);
        (ui_tracks, cards, cover_requests)
    };

    *lock_unpoisoned(&store.section_raw) = items.to_vec();
    *lock_unpoisoned(&store.section_songs) = tracks;

    ui.set_home_section_title(title.into());
    ui.set_home_section_layout(layout);
    ui.set_home_section_show_play_shuffle(show_play_shuffle);
    ui.set_home_section_tracks(ModelRc::new(VecModel::from(ui_tracks)));
    ui.set_home_section_cards(ModelRc::new(VecModel::from(cards)));
    ui.set_home_section_open(true);
    cover_requests
}

pub(crate) fn apply_home_section_tracks(
    ui: &AppWindow,
    title: &str,
    tracks: &[Track],
    store: &AppStore,
) {
    let raw_items: Vec<YTItem> = tracks
        .iter()
        .map(|t| YTItem::Song(SongItem::from_track(t)))
        .collect();
    let ui_tracks = to_ui_items(tracks, store);
    *lock_unpoisoned(&store.section_raw) = raw_items;
    *lock_unpoisoned(&store.section_songs) = tracks.to_vec();

    ui.set_home_section_title(title.into());
    ui.set_home_section_layout(0);
    ui.set_home_section_show_play_shuffle(!tracks.is_empty());
    ui.set_home_section_loading(false);
    ui.set_home_section_tracks(ModelRc::new(VecModel::from(ui_tracks)));
    ui.set_home_section_cards(ModelRc::new(VecModel::from(Vec::<HomeCardUi>::new())));
    ui.set_home_section_open(true);
}

/// Maps parsed `HomeSection`s to `HomeShelfUi` matching Metrolist's `HomeShelfBuilder.kt` 1:1.
pub(crate) fn to_home_shelf_ui(sections: &[HomeSection], store: &AppStore) -> Vec<HomeShelfUi> {
    let covers = lock_unpoisoned(&store.covers);
    let liked = lock_unpoisoned(&store.liked_ids);
    let mut img_cache: HashMap<&str, Image> = HashMap::with_capacity(64);
    let mut shelves_ui = Vec::with_capacity(sections.len());

    for (idx, sec) in sections.iter().enumerate() {
        let has_items = !sec.items.is_empty();
        let all_browse = has_items && sec.items.iter().all(|it| matches!(it, YTItem::Browse(_)));
        let all_videos = has_items
            && sec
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

        let header_art = resolve_cover_image(&covers, &mut img_cache, "", sec.thumbnail.as_deref());
        let (cards, _) =
            yt_items_to_cards_locked(&sec.items, &covers, &liked, &mut img_cache, false);

        shelves_ui.push(HomeShelfUi {
            key: shelf_key(idx, sec).into(),
            title: sec.title.as_str().into(),
            label: sec.subtitle.as_deref().unwrap_or("").into(),
            browse_id: sec.browse_id.as_deref().unwrap_or("").into(),
            params: sec.params.as_deref().unwrap_or("").into(),
            style,
            has_header_art: header_art.is_some(),
            header_art: header_art.unwrap_or_default(),
            header_artist: sec
                .header_browse_id
                .as_deref()
                .is_some_and(|id| id.starts_with("UC")),
            can_play_all: is_quick_picks,
            items: ModelRc::new(VecModel::from(cards)),
        });
    }
    shelves_ui
}

pub(crate) fn patch_tracks_liked(model_rc: ModelRc<TrackItem>, liked: &HashSet<String>) {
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

pub(crate) fn patch_cards_liked(model_rc: ModelRc<HomeCardUi>, liked: &HashSet<String>) {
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

pub(crate) fn patch_home_shelves_liked(model_rc: ModelRc<HomeShelfUi>, liked: &HashSet<String>) {
    let Some(shelves) = model_rc.as_any().downcast_ref::<VecModel<HomeShelfUi>>() else {
        return;
    };
    for s in 0..shelves.row_count() {
        if let Some(shelf) = shelves.row_data(s) {
            patch_cards_liked(shelf.items, liked);
        }
    }
}

pub(crate) fn apply_now_playing_cover_from_cache(
    ui: &AppWindow,
    store: &AppStore,
    song_id: &str,
    resolved_url: Option<&str>,
) {
    // Drop the covers lock before calling `ensure_cover_effects` to avoid self-deadlock.
    let cached = {
        let g = lock_unpoisoned(&store.covers);
        valid_http_url(resolved_url)
            .and_then(|u| g.get(u).cloned().map(|c| (u.to_string(), c)))
            .or_else(|| {
                (!song_id.is_empty())
                    .then(|| g.get_by_id(song_id).map(|(u, c)| (u.to_string(), c.clone())))
                    .flatten()
            })
    };
    if let Some((cache_key, cover)) = cached {
        let (blurred, palette): (Arc<_>, DynamicPalette) =
            ensure_cover_effects(store, Some(&cache_key), cover.clone());
        let cover_ref: &CachedCover = &cover;
        ui.set_now_playing_cover(rgba_to_slint_image(&cover_ref.rgba));
        ui.set_now_playing_blurred_cover(rgba_to_slint_image(&blurred));
        ui.set_has_now_playing_cover(true);
        apply_palette(ui, palette);
    } else {
        ui.set_has_now_playing_cover(false);
        apply_palette(ui, DynamicPalette::default());
    }
}

pub(crate) fn send_indexed_track(
    list: &Mutex<Vec<Track>>,
    idx: i32,
    tx: &mpsc::UnboundedSender<Command>,
    make_cmd: fn(Track) -> Command,
) {
    let track = usize::try_from(idx)
        .ok()
        .and_then(|i| lock_unpoisoned(list).get(i).cloned());
    if let Some(t) = track {
        let _ = tx.send(make_cmd(t));
    }
}