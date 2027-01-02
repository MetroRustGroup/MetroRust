use crate::api::youtube_browse_operations::YouTubeBrowseOperations;
use crate::api::youtube_repository::YouTubeSource;
use crate::auth::auth_manager;
use crate::auth::youtube_session::YouTubeAuthSession;
use crate::db::history_store::LocalLibrary;
use crate::model::home_section_policy::{
    merge_and_deduplicate_home_sections, without_regional_charts,
};
use crate::model::models::{Chip, HomePageData, HomeSection, SongItem, Track, YTItem};
use crate::network::http_client_provider::HttpClientProvider;
use crate::playback::player_session::InternalEvent;
use crate::repository::home_feed_cache::{HomeFeedCache, home_cache_session_key};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;

pub(crate) fn home_seed_ids(library: &LocalLibrary) -> Vec<String> {
    let mut seeds = Vec::new();
    for t in library
        .speed_dial_tracks(4)
        .into_iter()
        .chain(library.liked_tracks().into_iter().take(4))
        .chain(library.history_tracks(4))
    {
        if !t.video_id.is_empty() && !seeds.contains(&t.video_id) {
            seeds.push(t.video_id);
            if seeds.len() >= 2 {
                break;
            }
        }
    }
    seeds
}

fn normalize_home_sections(sections: Vec<HomeSection>, signed_in: bool) -> Vec<HomeSection> {
    let empty_playlists = HashSet::new();
    let filtered = without_regional_charts(sections, signed_in);
    merge_and_deduplicate_home_sections(filtered, &empty_playlists)
}

fn home_section_tracks(sections: &[HomeSection]) -> Vec<Track> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for sec in sections {
        for item in &sec.items {
            if let YTItem::Song(s) = item {
                if !s.id.is_empty() && seen.insert(s.id.clone()) {
                    out.push(s.to_track());
                }
            }
        }
    }
    out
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
            let cached_sections = normalize_home_sections(cached_page.sections.clone(), signed_in);
            if !cached_sections.is_empty() && is_current() {
                had_cached = true;
                let tracks = home_section_tracks(&cached_sections);
                let _ = internal_tx.send(InternalEvent::HomePageDone {
                    chips: cached_page.chips.clone(),
                    sections: cached_sections,
                    selected_chip: None,
                });
                if !tracks.is_empty() {
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                if !force_refresh && !is_stale {
                    return;
                }
            }
        }

        // 2. Launch Explore concurrently so we don't pay serial latency if needed
        let auth_exp = auth_session.clone();
        let http_exp = http.clone();
        let explore_handle = tokio::spawn(async move {
            YouTubeBrowseOperations::get_browse(&http_exp, "FEmusic_explore", None, auth_exp.as_ref())
                .await
        });

        // 3. Fetch FEmusic_home page 1 immediately
        let mut chips: Vec<Chip> = Vec::new();
        let mut all_sections: Vec<HomeSection> = Vec::new();
        let mut continuation: Option<String> = None;
        let mut visitor_data: Option<String> = None;
        let mut home_ok = false;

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
                    let tracks = home_section_tracks(&all_sections);
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: chips.clone(),
                        sections: all_sections.clone(),
                        selected_chip: None,
                    });
                    if !tracks.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                    }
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
            Err(e) => {
                tracing::warn!(error = %e, "FEmusic_home initial load failed");
            }
        }

        // 4. Follow up to 2 continuation pages progressively using visitorData
        for _ in 0..2 {
            let Some(tok) = continuation.take() else {
                break;
            };
            if !is_current() {
                return;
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
                        all_sections.extend(next_page.sections);
                        all_sections = normalize_home_sections(all_sections, signed_in);
                        if !is_current() {
                            return;
                        }
                        let tracks = home_section_tracks(&all_sections);
                        let _ = internal_tx.send(InternalEvent::HomePageDone {
                            chips: chips.clone(),
                            sections: all_sections.clone(),
                            selected_chip: None,
                        });
                        if !tracks.is_empty() {
                            let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                        }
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
                Err(e) => {
                    tracing::warn!(error = %e, "FEmusic_home continuation failed");
                    break;
                }
            }
        }

        // 5. Merge FEmusic_explore sections cleanly
        if let Ok(Ok(exp)) = explore_handle.await {
            if !is_current() {
                return;
            }
            if !exp.sections.is_empty() {
                let before_len = all_sections.len();
                all_sections.extend(exp.sections);
                all_sections = normalize_home_sections(all_sections, signed_in);
                if all_sections.len() != before_len || !home_ok {
                    let tracks = home_section_tracks(&all_sections);
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: chips.clone(),
                        sections: all_sections.clone(),
                        selected_chip: None,
                    });
                    if !tracks.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                    }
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
        }

        if !is_current() {
            return;
        }

        // 6. Fallback tracks only if browse produced zero playable tracks
        let section_tracks = home_section_tracks(&all_sections);
        if section_tracks.is_empty() && !had_cached {
            let fallback = if let Some(session) = auth_session.as_ref()
                && let Ok(tracks) = auth_manager::fetch_home_feed(&http, session, 60).await
                && !tracks.is_empty()
            {
                Ok(tracks)
            } else {
                source.get_home_suggestions(force_refresh, seed_ids).await
            };
            match fallback {
                Ok(tracks) => {
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips,
                        sections: Vec::new(),
                        selected_chip: None,
                    });
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                Err(error) => {
                    let _ = internal_tx.send(InternalEvent::HomeFailed(error.to_string()));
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
    if clean_params.is_none() && chip_title.is_none() {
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
                let cached_sections =
                    normalize_home_sections(cached_page.sections.clone(), signed_in);
                if !cached_sections.is_empty() && is_current() {
                    had_cached = true;
                    let tracks = home_section_tracks(&cached_sections);
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: cached_page.chips,
                        sections: cached_sections,
                        selected_chip: chip_title.clone(),
                    });
                    if !tracks.is_empty() {
                        let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                    }
                    if !is_stale {
                        return;
                    }
                }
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
                Ok((page, mut visitor_data)) => {
                    if !is_current() {
                        return;
                    }
                    let chips = page.chips;
                    let mut all_sections = normalize_home_sections(page.sections, signed_in);
                    let mut cont = page.continuation;

                    if !all_sections.is_empty() {
                        let tracks = home_section_tracks(&all_sections);
                        let _ = internal_tx.send(InternalEvent::HomePageDone {
                            chips: chips.clone(),
                            sections: all_sections.clone(),
                            selected_chip: chip_title.clone(),
                        });
                        if !tracks.is_empty() {
                            let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                        }
                    }

                    if let Some(tok) = cont.take() {
                        if let Ok((next_page, next_vis)) = YouTubeBrowseOperations::get_home_page(
                            &http,
                            None,
                            Some(&tok),
                            visitor_data.as_deref(),
                            auth_session.as_ref(),
                        )
                        .await
                        {
                            visitor_data = next_vis.or(visitor_data);
                            let _ = visitor_data;
                            cont = next_page.continuation;
                            if !next_page.sections.is_empty() && is_current() {
                                all_sections.extend(next_page.sections);
                                all_sections = normalize_home_sections(all_sections, signed_in);
                                let tracks = home_section_tracks(&all_sections);
                                let _ = internal_tx.send(InternalEvent::HomePageDone {
                                    chips: chips.clone(),
                                    sections: all_sections.clone(),
                                    selected_chip: chip_title.clone(),
                                });
                                if !tracks.is_empty() {
                                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                                }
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
                    }
                    return;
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
        if let Some(title) = chip_title {
            match source.search(&title, 18).await {
                Ok(tracks) if is_current() => {
                    let _ = internal_tx.send(InternalEvent::HomePageDone {
                        chips: Vec::new(),
                        sections: Vec::new(),
                        selected_chip: Some(title),
                    });
                    let _ = internal_tx.send(InternalEvent::HomeDone(tracks));
                }
                _ => {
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
        let mut tracks: Vec<Track> = Vec::new();
        match kind.as_str() {
            "album" => {
                if let Ok(page) =
                    YouTubeBrowseOperations::get_album(&http, &id, auth_session.as_ref()).await
                {
                    tracks = page.songs.iter().map(SongItem::to_track).collect();
                }
            }
            "playlist" => {
                if let Ok(sections) = YouTubeBrowseOperations::get_playlist_sections(
                    &http,
                    &id,
                    auth_session.as_ref(),
                )
                .await
                {
                    for (_, items) in sections {
                        for it in items {
                            if let YTItem::Song(s) = it {
                                tracks.push(s.to_track());
                            }
                        }
                    }
                }
            }
            "artist" => {
                if let Ok((radio_tracks, _)) = source.get_radio_tracks(&id, None, 20).await {
                    tracks = radio_tracks;
                } else if let Ok(artist) =
                    YouTubeBrowseOperations::get_artist(&http, &id, auth_session.as_ref()).await
                {
                    for (_, items) in artist.sections {
                        for it in items {
                            if let YTItem::Song(s) = it {
                                tracks.push(s.to_track());
                            }
                        }
                    }
                }
            }
            "podcast" => {
                if let Ok(page) =
                    YouTubeBrowseOperations::get_podcast(&http, &id, auth_session.as_ref()).await
                {
                    for ep in page.episodes {
                        tracks.push(Track {
                            video_id: ep.id,
                            title: ep.title,
                            artist: ep.author.map(|a| a.name).unwrap_or_else(|| title.clone()),
                            duration: ep.duration.map(Duration::from_secs),
                            thumbnail_url: ep.thumbnail,
                        });
                    }
                }
            }
            _ => {
                if let Ok(page) = YouTubeBrowseOperations::get_browse(
                    &http,
                    &id,
                    params.as_deref(),
                    auth_session.as_ref(),
                )
                .await
                {
                    for sec in page.sections {
                        for it in sec.items {
                            if let YTItem::Song(s) = it {
                                tracks.push(s.to_track());
                            }
                        }
                    }
                }
                if tracks.is_empty() && !title.is_empty() {
                    if let Ok(search_tracks) = source.search(&title, 18).await {
                        tracks = search_tracks;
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
