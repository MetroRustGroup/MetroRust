use crate::api::youtube_browse_operations::YouTubeBrowseOperations;
use crate::api::youtube_repository::YouTubeSource;
use crate::auth::auth_manager;
use crate::auth::youtube_session::YouTubeAuthSession;
use crate::db::history_store::LocalLibrary;
use crate::model::home_section_policy::{
    is_desktop_home_discovery_section, merge_and_deduplicate_home_sections,
    without_regional_charts,
};
use crate::model::models::{Chip, EpisodeItem, HomePageData, HomeSection, SongItem, Track, YTItem};
use crate::network::http_client_provider::HttpClientProvider;
use crate::playback::player_session::InternalEvent;
use crate::repository::home_feed_cache::{HomeFeedCache, home_cache_session_key};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const HOME_CONTINUATION_PAGES: usize = 2;

/// Aborts a spawned background task automatically if the parent task returns early or cancels.
struct AbortOnDrop<T>(Option<JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    fn new(handle: JoinHandle<T>) -> Self {
        Self(Some(handle))
    }

    async fn join(mut self) -> Result<T, tokio::task::JoinError> {
        self.0
            .take()
            .expect("AbortOnDrop handle already joined")
            .await
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// Lazily collects up to 2 distinct non-empty video IDs without eagerly querying Liked/History.
pub(crate) fn home_seed_ids(library: &LocalLibrary) -> Vec<String> {
    fn push_from(seeds: &mut Vec<String>, tracks: impl IntoIterator<Item = Track>) {
        for t in tracks {
            if seeds.len() >= 2 {
                break;
            }
            let id = t.video_id.trim();
            if !id.is_empty() && !seeds.iter().any(|s| s == id) {
                seeds.push(id.to_string());
            }
        }
    }

    let mut seeds = Vec::with_capacity(2);
    push_from(&mut seeds, library.speed_dial_tracks(4));
    if seeds.len() < 2 {
        push_from(&mut seeds, library.liked_tracks().into_iter().take(4));
    }
    if seeds.len() < 2 {
        push_from(&mut seeds, library.history_tracks(4));
    }
    seeds
}

/// Applies Metrolist desktop Home discovery policy:
/// drops untitled shelves (such as FEmusic_explore's 4-pill nav grid), library shelves, and regional charts.
fn normalize_home_sections(sections: Vec<HomeSection>, signed_in: bool) -> Vec<HomeSection> {
    let empty_playlists = HashSet::new();
    let filtered = without_regional_charts(sections, signed_in)
        .into_iter()
        .filter(|s| {
            is_desktop_home_discovery_section(s, &empty_playlists) && !s.title.trim().is_empty()
        })
        .collect();
    merge_and_deduplicate_home_sections(filtered, &empty_playlists)
}

#[inline]
fn sections_shape(sections: &[HomeSection]) -> (usize, usize) {
    let items: usize = sections.iter().map(|s| s.items.len()).sum();
    (sections.len(), items)
}

#[inline]
fn has_playable_song(sections: &[HomeSection]) -> bool {
    sections.iter().any(|sec| {
        sec.items
            .iter()
            .any(|item| matches!(item, YTItem::Song(s) if !s.id.is_empty()))
    })
}

fn home_section_tracks(sections: &[HomeSection]) -> Vec<Track> {
    let total_items: usize = sections.iter().map(|s| s.items.len()).sum();
    let mut seen: HashSet<&str> = HashSet::with_capacity(total_items.min(128));
    let mut out = Vec::with_capacity(total_items.min(128));
    for sec in sections {
        for item in &sec.items {
            if let YTItem::Song(s) = item
                && !s.id.is_empty()
                && seen.insert(s.id.as_str())
            {
                out.push(s.to_track());
            }
        }
    }
    out
}

fn emit_home_page(
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    chips: Vec<Chip>,
    sections: Vec<HomeSection>,
    selected_chip: Option<String>,
) {
    let tracks = home_section_tracks(&sections);
    let _ = internal_tx.send(InternalEvent::HomePageDone {
        chips,
        sections,
        selected_chip,
    });
    if !tracks.is_empty() {
        let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
    }
}

fn episode_to_track(ep: EpisodeItem, fallback_artist: &str) -> Track {
    let artist = ep
        .author
        .map(|a| a.name)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| ep.subtitle.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| fallback_artist.to_string());
    Track {
        video_id: ep.id,
        title: ep.title,
        artist,
        duration: ep.duration.map(Duration::from_secs),
        thumbnail_url: ep.thumbnail,
    }
}

fn push_unique_track(tracks: &mut Vec<Track>, seen: &mut HashSet<String>, track: Track) {
    if !track.video_id.trim().is_empty() && seen.insert(track.video_id.clone()) {
        tracks.push(track);
    }
}

fn collect_playable_yt_items(
    items: Vec<YTItem>,
    fallback_artist: &str,
    tracks: &mut Vec<Track>,
    seen: &mut HashSet<String>,
) {
    for it in items {
        match it {
            YTItem::Song(s) => push_unique_track(tracks, seen, s.to_track()),
            YTItem::Episode(ep) => {
                push_unique_track(tracks, seen, episode_to_track(ep, fallback_artist));
            }
            _ => {}
        }
    }
}

pub(crate) fn spawn_home_load(
    http: &HttpClientProvider,
    home_cache: &Arc<HomeFeedCache>,
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    force_refresh: bool,
    seed_ids: Vec<String>,
    auth_session: Option<YouTubeAuthSession>,
    home_counter: &Arc<AtomicU64>,
) {
    let generation = home_counter.fetch_add(1, Ordering::AcqRel) + 1;
    let home_counter = Arc::clone(home_counter);
    let http = http.clone();
    let home_cache = Arc::clone(home_cache);
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();

    tokio::spawn(async move {
        let is_current = || home_counter.load(Ordering::Acquire) == generation;
        let signed_in = auth_session.is_some();
        let session_key = home_cache_session_key(auth_session.as_ref());

        // 1. Instant persistent disk/memory cache hit (<5ms startup, works offline)
        let mut had_cached = false;
        if let Some((cached_page, is_stale)) = home_cache.read_cached_home(&session_key).await {
            let cached_sections = normalize_home_sections(cached_page.sections, signed_in);
            if !cached_sections.is_empty() && is_current() {
                had_cached = true;
                emit_home_page(&internal_tx, cached_page.chips, cached_sections, None);
                if !force_refresh && !is_stale {
                    return;
                }
            }
        }

        if !is_current() {
            return;
        }

        // 2. Launch Explore concurrently; AbortOnDrop cancels it immediately on early return
        let auth_exp = auth_session.clone();
        let http_exp = http.clone();
        let explore_handle = AbortOnDrop::new(tokio::spawn(async move {
            YouTubeBrowseOperations::get_browse(
                &http_exp,
                "FEmusic_explore",
                None,
                auth_exp.as_ref(),
            )
            .await
        }));

        // 3. Fetch FEmusic_home page 1 immediately
        let mut chips: Vec<Chip> = Vec::new();
        let mut all_sections: Vec<HomeSection> = Vec::new();
        let mut continuation: Option<String> = None;
        let mut visitor_data: Option<String> = None;
        let mut home_ok = false;
        let mut last_cached_shape: Option<(usize, usize)> = None;

        match YouTubeBrowseOperations::get_home_page(
            &http,
            None,
            None,
            None,
            auth_session.as_ref(),
        )
        .await
        {
            Ok((page, visitor)) => {
                home_ok = true;
                chips = page.chips;
                continuation = page.continuation;
                visitor_data = visitor;
                all_sections = normalize_home_sections(page.sections, signed_in);

                if !is_current() {
                    return;
                }
                if !all_sections.is_empty() {
                    emit_home_page(&internal_tx, chips.clone(), all_sections.clone(), None);
                    // On cold start, persist page 1 right away so quick exit still populates cache.
                    if !had_cached {
                        home_cache
                            .write_cached_home(
                                &session_key,
                                &HomePageData {
                                    chips: chips.clone(),
                                    sections: all_sections.clone(),
                                    continuation: continuation.clone(),
                                },
                            )
                            .await;
                        last_cached_shape = Some(sections_shape(&all_sections));
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "FEmusic_home initial load failed");
            }
        }

        // 4. Follow up to 2 continuation pages progressively using visitorData
        let mut seen_tokens: HashSet<String> = HashSet::with_capacity(HOME_CONTINUATION_PAGES);
        for _ in 0..HOME_CONTINUATION_PAGES {
            let Some(tok) = continuation.take() else {
                break;
            };
            if tok.is_empty() || !seen_tokens.insert(tok.clone()) || !is_current() {
                break;
            }
            match YouTubeBrowseOperations::get_home_page(
                &http,
                None,
                Some(&tok),
                visitor_data.as_deref(),
                auth_session.as_ref(),
            )
            .await
            {
                Ok((next_page, next_visitor)) => {
                    visitor_data = next_visitor.or(visitor_data);
                    continuation = next_page.continuation;
                    if !next_page.sections.is_empty() {
                        let before_shape = sections_shape(&all_sections);
                        all_sections.extend(next_page.sections);
                        all_sections = normalize_home_sections(all_sections, signed_in);
                        if !is_current() {
                            return;
                        }
                        if sections_shape(&all_sections) != before_shape {
                            emit_home_page(&internal_tx, chips.clone(), all_sections.clone(), None);
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "FEmusic_home continuation failed");
                    break;
                }
            }
        }

        // 5. Merge titled FEmusic_explore discovery shelves cleanly
        if let Ok(Ok(exp)) = explore_handle.join().await {
            if !is_current() {
                return;
            }
            if !exp.sections.is_empty() {
                let before_shape = sections_shape(&all_sections);
                all_sections.extend(exp.sections);
                all_sections = normalize_home_sections(all_sections, signed_in);
                if !all_sections.is_empty()
                    && (sections_shape(&all_sections) != before_shape || !home_ok)
                {
                    emit_home_page(&internal_tx, chips.clone(), all_sections.clone(), None);
                }
            }
        }

        if !is_current() {
            return;
        }

        // Single final cache write after all continuations + Explore have merged.
        if !all_sections.is_empty() {
            let final_shape = sections_shape(&all_sections);
            if last_cached_shape != Some(final_shape) {
                home_cache
                    .write_cached_home(
                        &session_key,
                        &HomePageData {
                            chips: chips.clone(),
                            sections: all_sections.clone(),
                            continuation: continuation.clone(),
                        },
                    )
                    .await;
            }
        }

        // 6. Fallback tracks only if browse produced zero playable songs and no cache was shown
        if !has_playable_song(&all_sections) && !had_cached {
            let fallback = if let Some(session) = auth_session.as_ref()
                && let Ok(tracks) = auth_manager::fetch_home_feed(&http, session, 60).await
                && !tracks.is_empty()
            {
                Ok(tracks)
            } else {
                source.get_home_suggestions(force_refresh, seed_ids).await
            };
            if !is_current() {
                return;
            }
            match fallback {
                Ok(tracks) => {
                    // Preserve already-rendered album/playlist/artist shelves instead of wiping them.
                    if all_sections.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomePageDone {
                            chips,
                            sections: Vec::new(),
                            selected_chip: None,
                        });
                    }
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                Err(error) => {
                    if all_sections.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomeFailed(error.to_string()));
                    }
                }
            }
        } else if !home_ok && all_sections.is_empty() && !had_cached {
            let _ = internal_tx.send(InternalEvent::HomeFailed(
                "Could not load YouTube Music home feed".to_string(),
            ));
        }
    });
}

pub(crate) fn spawn_home_chip_load(
    http: &HttpClientProvider,
    home_cache: &Arc<HomeFeedCache>,
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    chip_title: Option<String>,
    params: Option<String>,
    auth_session: Option<YouTubeAuthSession>,
    home_counter: &Arc<AtomicU64>,
) {
    let clean_params = params
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let clean_title = chip_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    if clean_params.is_none() && clean_title.is_none() {
        spawn_home_load(
            http,
            home_cache,
            source,
            internal_tx,
            false,
            Vec::new(),
            auth_session,
            home_counter,
        );
        return;
    }

    let generation = home_counter.fetch_add(1, Ordering::AcqRel) + 1;
    let home_counter = Arc::clone(home_counter);
    let http = http.clone();
    let home_cache = Arc::clone(home_cache);
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();

    tokio::spawn(async move {
        let is_current = || home_counter.load(Ordering::Acquire) == generation;
        let signed_in = auth_session.is_some();
        let session_key = home_cache_session_key(auth_session.as_ref());

        if let Some(p) = clean_params.as_deref() {
            let mut had_cached = false;
            if let Some((cached_page, is_stale)) =
                home_cache.read_cached_chip(&session_key, p).await
            {
                let cached_sections = normalize_home_sections(cached_page.sections, signed_in);
                if !cached_sections.is_empty() && is_current() {
                    had_cached = true;
                    emit_home_page(
                        &internal_tx,
                        cached_page.chips,
                        cached_sections,
                        clean_title.clone(),
                    );
                    if !is_stale {
                        return;
                    }
                }
            }

            if !is_current() {
                return;
            }

            match YouTubeBrowseOperations::get_home_page(
                &http,
                Some(p),
                None,
                None,
                auth_session.as_ref(),
            )
            .await
            {
                Ok((page, visitor_data)) => {
                    if !is_current() {
                        return;
                    }
                    let chips = page.chips;
                    let mut all_sections = normalize_home_sections(page.sections, signed_in);
                    let mut cont = page.continuation;

                    if !all_sections.is_empty() {
                        emit_home_page(
                            &internal_tx,
                            chips.clone(),
                            all_sections.clone(),
                            clean_title.clone(),
                        );
                    }

                    if let Some(tok) = cont.take().filter(|t| !t.is_empty())
                        && is_current()
                        && let Ok((next_page, _)) = YouTubeBrowseOperations::get_home_page(
                            &http,
                            None,
                            Some(&tok),
                            visitor_data.as_deref(),
                            auth_session.as_ref(),
                        )
                        .await
                    {
                        cont = next_page.continuation;
                        if !next_page.sections.is_empty() && is_current() {
                            let before_shape = sections_shape(&all_sections);
                            all_sections.extend(next_page.sections);
                            all_sections = normalize_home_sections(all_sections, signed_in);
                            if sections_shape(&all_sections) != before_shape {
                                emit_home_page(
                                    &internal_tx,
                                    chips.clone(),
                                    all_sections.clone(),
                                    clean_title.clone(),
                                );
                            }
                        }
                    }

                    if !all_sections.is_empty() {
                        home_cache
                            .write_cached_chip(
                                &session_key,
                                p,
                                &HomePageData {
                                    chips,
                                    sections: all_sections,
                                    continuation: cont,
                                },
                            )
                            .await;
                        return;
                    }
                    if had_cached {
                        return;
                    }
                    // Empty response with no title to fall back to: clear loading spinner cleanly.
                    if clean_title.is_none() && is_current() {
                        let _ = internal_tx.send(InternalEvent::HomePageDone {
                            chips,
                            sections: Vec::new(),
                            selected_chip: None,
                        });
                        return;
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "Home chip load failed");
                    if had_cached {
                        return;
                    }
                }
            }
        }

        if !is_current() {
            return;
        }
        if let Some(title) = clean_title {
            let result = source.search(&title, 18).await;
            if !is_current() {
                return;
            }
            match result {
                Ok(tracks) => {
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: Vec::new(),
                        sections: Vec::new(),
                        selected_chip: Some(title),
                    });
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                Err(_) => {
                    let _ = internal_tx.send(InternalEvent::HomeFailed(format!(
                        "Could not load '{title}'"
                    )));
                }
            }
        }
    });
}

pub(crate) fn spawn_open_home_item(
    http: &HttpClientProvider,
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    kind: String,
    id: String,
    params: Option<String>,
    title: String,
    auth_session: Option<YouTubeAuthSession>,
) {
    let http = http.clone();
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();

    tokio::spawn(async move {
        let trimmed_id = id.trim();
        let trimmed_title = title.trim();
        let mut tracks: Vec<Track> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        match kind.as_str() {
            "album" => {
                if !trimmed_id.is_empty()
                    && let Ok(page) =
                        YouTubeBrowseOperations::get_album(&http, trimmed_id, auth_session.as_ref())
                            .await
                {
                    for s in page.songs {
                        push_unique_track(&mut tracks, &mut seen, SongItem::to_track(&s));
                    }
                }
            }
            "playlist" => {
                if !trimmed_id.is_empty()
                    && let Ok(sections) = YouTubeBrowseOperations::get_playlist_sections(
                        &http,
                        trimmed_id,
                        auth_session.as_ref(),
                    )
                    .await
                {
                    for (_, items) in sections {
                        collect_playable_yt_items(items, trimmed_title, &mut tracks, &mut seen);
                    }
                }
            }
            "artist" => {
                if !trimmed_id.is_empty()
                    && let Ok((radio_tracks, _)) =
                        source.get_radio_tracks(trimmed_id, None, 20).await
                {
                    for t in radio_tracks {
                        push_unique_track(&mut tracks, &mut seen, t);
                    }
                }
                if tracks.is_empty()
                    && !trimmed_id.is_empty()
                    && let Ok(artist) = YouTubeBrowseOperations::get_artist(
                        &http,
                        trimmed_id,
                        auth_session.as_ref(),
                    )
                    .await
                {
                    for (_, items) in artist.sections {
                        collect_playable_yt_items(items, trimmed_title, &mut tracks, &mut seen);
                    }
                }
                if tracks.is_empty()
                    && !trimmed_title.is_empty()
                    && let Ok(search_tracks) = source.search(trimmed_title, 18).await
                {
                    for t in search_tracks {
                        push_unique_track(&mut tracks, &mut seen, t);
                    }
                }
            }
            "podcast" => {
                if !trimmed_id.is_empty()
                    && let Ok(page) = YouTubeBrowseOperations::get_podcast(
                        &http,
                        trimmed_id,
                        auth_session.as_ref(),
                    )
                    .await
                {
                    for ep in page.episodes {
                        push_unique_track(
                            &mut tracks,
                            &mut seen,
                            episode_to_track(ep, trimmed_title),
                        );
                    }
                }
            }
            _ => {
                if !trimmed_id.is_empty()
                    && let Ok(page) = YouTubeBrowseOperations::get_browse(
                        &http,
                        trimmed_id,
                        params.as_deref(),
                        auth_session.as_ref(),
                    )
                    .await
                {
                    for sec in page.sections {
                        collect_playable_yt_items(sec.items, trimmed_title, &mut tracks, &mut seen);
                    }
                }
                if tracks.is_empty()
                    && !trimmed_title.is_empty()
                    && let Ok(search_tracks) = source.search(trimmed_title, 18).await
                {
                    for t in search_tracks {
                        push_unique_track(&mut tracks, &mut seen, t);
                    }
                }
            }
        }

        if !tracks.is_empty() {
            let _ = internal_tx.send(InternalEvent::QueueTracksReady {
                tracks,
                shuffle: false,
            });
        } else {
            let _ = internal_tx.send(InternalEvent::HomeFailed(format!(
                "No playable tracks found for '{title}'"
            )));
        }
    });
}