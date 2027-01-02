use crate::app_store::{
    AppStore, apply_home_section_yt_items, apply_now_playing_cover_from_cache, format_duration,
    patch_cards_liked, patch_home_shelves_liked, patch_tracks_liked, shelf_key, to_home_shelf_ui,
    to_ui_items, yt_item_id_and_thumb,
};
use crate::cover_art::{DynamicPalette, apply_palette, fetch_covers_for, spawn_cover_fetch};
use crate::metro_slider::{metro_observe_progress, metro_on_song_changed, metro_on_track_cleared};
use crate::{AppWindow, HomeChipUi, LyricLine, StatArtistItem};
use metrorust_shared::model::models::{Event, HomeSection, PlaybackStatus, Track, YTItem};
use metrorust_shared::model::repeat_mode::RepeatMode;
use slint::{Model, ModelRc, SharedString, VecModel};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::broadcast;

#[inline]
fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn valid_http_url(url: Option<&str>) -> Option<&str> {
    url.map(str::trim).filter(|u| u.starts_with("http"))
}

#[inline]
fn clamp_i32_usize(n: usize) -> i32 {
    n.min(i32::MAX as usize) as i32
}

#[inline]
fn is_renderable_home_section(sec: &HomeSection) -> bool {
    !sec.items.is_empty() && sec.has_title && !sec.title.trim().is_empty()
}

#[inline]
fn should_update_speed_dial(store: &AppStore) -> bool {
    store.speed_dial_dirty.load(Ordering::Acquire)
        || lock_unpoisoned(&store.speed_dial).is_empty()
}

fn tracks_equal(a: &[Track], b: &[Track]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.video_id == y.video_id
                && x.title == y.title
                && x.artist == y.artist
                && x.duration == y.duration
                && x.thumbnail_url == y.thumbnail_url
        })
}

pub(crate) fn spawn_event_bridge(
    ui_weak: slint::Weak<AppWindow>,
    store: Arc<AppStore>,
    mut evt_rx: broadcast::Receiver<Event>,
    rt: &tokio::runtime::Runtime,
) {
    let rt_handle = rt.handle().clone();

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
                            if should_update_speed_dial(&store) {
                                fetch_covers_for(speed_dial, &rt_handle, &ui_weak, &store);
                            }
                            fetch_covers_for(liked, &rt_handle, &ui_weak, &store);
                            fetch_covers_for(history, &rt_handle, &ui_weak, &store);
                        }
                        Event::HomeLoaded(tracks)
                        | Event::SearchResults { tracks, .. }
                        | Event::QueueChanged(tracks) => {
                            fetch_covers_for(tracks, &rt_handle, &ui_weak, &store);
                        }
                        Event::HomePageLoaded { sections, .. } => {
                            let mut seen_urls: HashSet<&str> = HashSet::with_capacity(64);
                            for (idx, sec) in sections
                                .iter()
                                .filter(|s| is_renderable_home_section(s))
                                .enumerate()
                            {
                                if let Some(url) = valid_http_url(sec.thumbnail.as_deref())
                                    && seen_urls.insert(url)
                                {
                                    spawn_cover_fetch(
                                        &rt_handle,
                                        ui_weak.clone(),
                                        Arc::clone(&store),
                                        shelf_key(idx, sec),
                                        url.to_string(),
                                    );
                                }
                                for it in &sec.items {
                                    let (id, url) = yt_item_id_and_thumb(it);
                                    if !id.is_empty()
                                        && let Some(u) = valid_http_url(url)
                                        && seen_urls.insert(u)
                                    {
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
                        Event::HomeSectionBrowseLoaded {
                            request_id,
                            sections,
                            ..
                        } => {
                            if store.section_req_id.load(Ordering::Acquire) == *request_id {
                                let mut seen_urls: HashSet<&str> = HashSet::with_capacity(32);
                                for sec in sections {
                                    for it in &sec.items {
                                        let (id, url) = yt_item_id_and_thumb(it);
                                        if !id.is_empty()
                                            && let Some(u) = valid_http_url(url)
                                            && seen_urls.insert(u)
                                        {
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
                        }
                        Event::StatsUpdated(stats) => {
                            let mut seen_urls: HashSet<&str> =
                                HashSet::with_capacity(stats.top_tracks.len());
                            for s in &stats.top_tracks {
                                if !s.track.video_id.is_empty()
                                    && let Some(u) =
                                        valid_http_url(s.track.thumbnail_url.as_deref())
                                    && seen_urls.insert(u)
                                {
                                    spawn_cover_fetch(
                                        &rt_handle,
                                        ui_weak.clone(),
                                        Arc::clone(&store),
                                        s.track.video_id.clone(),
                                        u.to_string(),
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
                    if ui_weak
                        .upgrade_in_event_loop(move |ui| match evt {
                            Event::LibraryUpdated {
                                liked,
                                history,
                                speed_dial,
                            } => {
                                let new_set: HashSet<String> =
                                    liked.iter().map(|t| t.video_id.clone()).collect();
                                let liked_ids_changed = {
                                    let mut g = lock_unpoisoned(&st.liked_ids);
                                    let changed = *g != new_set;
                                    if changed {
                                        *g = new_set.clone();
                                    }
                                    changed
                                };
                                let liked_list_changed = {
                                    let mut g = lock_unpoisoned(&st.liked);
                                    let changed = !tracks_equal(&g, &liked);
                                    if changed {
                                        *g = liked.clone();
                                    }
                                    changed
                                };
                                let history_changed = {
                                    let mut g = lock_unpoisoned(&st.history);
                                    let changed = !tracks_equal(&g, &history);
                                    if changed {
                                        *g = history.clone();
                                    }
                                    changed
                                };

                                ui.set_is_current_liked(
                                    new_set.contains(ui.get_current_video_id().as_str()),
                                );
                                ui.set_liked_count(clamp_i32_usize(liked.len()));

                                if liked_list_changed || ui.get_liked_tracks().row_count() == 0 {
                                    ui.set_liked_tracks(ModelRc::new(VecModel::from(to_ui_items(
                                        &liked, &st,
                                    ))));
                                }
                                if history_changed || ui.get_history_tracks().row_count() == 0 {
                                    ui.set_history_tracks(ModelRc::new(VecModel::from(
                                        to_ui_items(&history, &st),
                                    )));
                                }

                                // Freeze Speed Dial for the session; only rebuild on startup or Refresh.
                                let update_sd = should_update_speed_dial(&st);
                                if update_sd {
                                    let has_items = !speed_dial.is_empty();
                                    ui.set_speed_dial_tracks(ModelRc::new(VecModel::from(
                                        to_ui_items(&speed_dial, &st),
                                    )));
                                    *lock_unpoisoned(&st.speed_dial) = speed_dial;
                                    if has_items {
                                        st.speed_dial_dirty.store(false, Ordering::Release);
                                    }
                                }

                                if liked_ids_changed {
                                    if !update_sd {
                                        patch_tracks_liked(ui.get_speed_dial_tracks(), &new_set);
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
                                    item.artist =
                                        format!("{} • {} {label}", s.track.artist, s.play_count)
                                            .into();
                                }
                                let artists_ui: Vec<StatArtistItem> = stats
                                    .top_artists
                                    .iter()
                                    .enumerate()
                                    .map(|(i, a)| StatArtistItem {
                                        name: a.name.as_str().into(),
                                        plays_text: format!(
                                            "{} {}",
                                            a.play_count,
                                            if a.play_count == 1 { "play" } else { "plays" }
                                        )
                                        .into(),
                                        rank: clamp_i32_usize(i + 1),
                                    })
                                    .collect();
                                *lock_unpoisoned(&st.stats) = top_tracks;
                                ui.set_stats_period(stats.period.to_index());
                                ui.set_stats_total_plays(
                                    stats.total_plays.min(i32::MAX as u32) as i32,
                                );
                                ui.set_stats_time_text(time_text.into());
                                ui.set_stats_artist_count(clamp_i32_usize(stats.artist_count));
                                ui.set_stats_unique_tracks(clamp_i32_usize(stats.unique_tracks));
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
                                *lock_unpoisoned(&st.home) = tracks;
                                ui.set_home_tracks(ModelRc::new(VecModel::from(ui_items)));
                                if ui.get_home_shelves().row_count() > 0 {
                                    ui.set_is_loading_home(false);
                                    ui.set_is_loading_shelves(false);
                                }
                                if ui.get_current_video_id().is_empty() {
                                    ui.set_status_text(
                                        format!("{count} suggestions ready").into(),
                                    );
                                }
                            }
                            Event::HomePageLoaded {
                                chips,
                                sections,
                                selected_chip,
                            } => {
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
                                let sections: Vec<HomeSection> = sections
                                    .into_iter()
                                    .filter(is_renderable_home_section)
                                    .collect();
                                let shelves_ui = to_home_shelf_ui(&sections, &st);
                                *lock_unpoisoned(&st.home_sections) = sections;
                                if !chips_ui.is_empty() {
                                    ui.set_home_chips(ModelRc::new(VecModel::from(chips_ui)));
                                }
                                ui.set_home_shelves(ModelRc::new(VecModel::from(shelves_ui)));
                                ui.set_selected_home_chip(sel_chip.into());
                                ui.set_is_loading_home(false);
                                ui.set_is_loading_shelves(false);
                            }
                            Event::HomeSectionBrowseLoaded {
                                request_id,
                                title,
                                sections,
                            } => {
                                if st.section_req_id.load(Ordering::Acquire) == request_id
                                    && ui.get_home_section_open()
                                {
                                    let merged: Vec<YTItem> =
                                        sections.into_iter().flat_map(|s| s.items).collect();
                                    if !merged.is_empty() {
                                        let display_title = if title.trim().is_empty() {
                                            ui.get_home_section_title().to_string()
                                        } else {
                                            title
                                        };
                                        let _ = apply_home_section_yt_items(
                                            &ui,
                                            &display_title,
                                            &merged,
                                            &st,
                                        );
                                    }
                                    ui.set_home_section_loading(false);
                                }
                            }
                            Event::SearchResults { query, tracks } => {
                                let count = tracks.len();
                                let ui_items = to_ui_items(&tracks, &st);
                                *lock_unpoisoned(&st.search) = tracks;
                                ui.set_search_query(query.as_str().into());
                                ui.set_search_results(ModelRc::new(VecModel::from(ui_items)));
                                ui.set_status_text(format!("{count} songs for '{query}'").into());
                            }
                            Event::SearchSuggestions { query, suggestions } => {
                                let items: Vec<SharedString> =
                                    suggestions.into_iter().map(Into::into).collect();
                                let empty = query.trim().is_empty() || items.is_empty();
                                ui.set_search_suggestions(ModelRc::new(VecModel::from(items)));
                                if empty {
                                    ui.set_show_suggestions(false);
                                }
                            }
                            Event::AutoplayChanged(enabled) => ui.set_autoplay(enabled),
                            Event::TrackChanged(Some(track)) => {
                                *lock_unpoisoned(&st.duration) = track.duration;
                                lock_unpoisoned(&st.lyric_timestamps).clear();
                                st.last_elapsed_sec.store(0, Ordering::Relaxed);
                                st.last_duration_sec.store(
                                    track
                                        .duration
                                        .map_or(-1, |d| d.as_secs().min(i64::MAX as u64) as i64),
                                    Ordering::Relaxed,
                                );
                                let is_liked =
                                    lock_unpoisoned(&st.liked_ids).contains(&track.video_id);
                                let song_id = track.video_id.clone();
                                ui.set_is_current_liked(is_liked);
                                ui.set_current_video_id(track.video_id.into());
                                ui.set_now_playing(track.title.into());
                                ui.set_artist_text(track.artist.into());
                                ui.set_elapsed_text("0:00".into());
                                ui.set_duration_secs(
                                    track
                                        .duration
                                        .map_or(0, |d| d.as_secs().min(i32::MAX as u64) as i32),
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
                                ui.set_active_lyric_index(-1);
                                metro_on_song_changed(&ui, &st.ctx.metro_easter_egg, &song_id);

                                let resolved_url = st.resolve_track_thumbnail_url(
                                    &song_id,
                                    track.thumbnail_url.as_deref(),
                                );
                                apply_now_playing_cover_from_cache(
                                    &ui,
                                    &st,
                                    &song_id,
                                    resolved_url.as_deref(),
                                );
                            }
                            Event::TrackChanged(None) => {
                                *lock_unpoisoned(&st.duration) = None;
                                lock_unpoisoned(&st.lyric_timestamps).clear();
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
                                ui.set_lyrics_lines(ModelRc::new(VecModel::from(
                                    Vec::<LyricLine>::new(),
                                )));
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
                                {
                                    let ts = lock_unpoisoned(&st.lyric_timestamps);
                                    if !ts.is_empty() {
                                        let pos_ms =
                                            u64::try_from(position.as_millis()).unwrap_or(u64::MAX);
                                        let idx = ts.partition_point(|&t| t <= pos_ms);
                                        let active =
                                            if idx == 0 { -1 } else { clamp_i32_usize(idx - 1) };
                                        if ui.get_active_lyric_index() != active {
                                            ui.set_active_lyric_index(active);
                                        }
                                    }
                                }
                                if let Some(total) = duration {
                                    let dur_sec = total.as_secs().min(i64::MAX as u64) as i64;
                                    if st.last_duration_sec.swap(dur_sec, Ordering::Relaxed)
                                        != dur_sec
                                    {
                                        *lock_unpoisoned(&st.duration) = Some(total);
                                        ui.set_duration_secs(
                                            total.as_secs().min(i32::MAX as u64) as i32,
                                        );
                                        ui.set_can_seek(true);
                                        ui.set_total_text(format_duration(total).into());
                                    }
                                    let secs = total.as_secs_f32();
                                    let ratio = if secs > 0.0 {
                                        (position.as_secs_f32() / secs).clamp(0.0, 1.0)
                                    } else {
                                        0.0
                                    };
                                    if (ui.get_progress() - ratio).abs() > 0.0005 {
                                        ui.set_progress(ratio);
                                    }
                                    let cur_id = ui.get_current_video_id();
                                    metro_observe_progress(&ui, cur_id.as_str(), ratio);
                                } else if st.last_duration_sec.swap(-2, Ordering::Relaxed) != -2 {
                                    *lock_unpoisoned(&st.duration) = None;
                                    ui.set_total_text("--:--".into());
                                    ui.set_duration_secs(0);
                                    ui.set_can_seek(false);
                                    ui.set_progress(0.0);
                                }
                            }
                            Event::VolumeChanged(vol) => {
                                if vol.is_finite() {
                                    let pct = (vol * 100.0).clamp(0.0, 100.0);
                                    if (ui.get_volume() - pct).abs() > 0.5 {
                                        ui.set_volume(pct);
                                    }
                                }
                            }
                            Event::QueueChanged(queue) => {
                                let ui_items = to_ui_items(&queue, &st);
                                let count = clamp_i32_usize(queue.len());
                                *lock_unpoisoned(&st.queue) = queue;
                                ui.set_queue_items(ModelRc::new(VecModel::from(ui_items)));
                                ui.set_queue_count(count);
                            }
                            Event::LyricsLoading { video_id } => {
                                if ui.get_current_video_id() == video_id.as_str() {
                                    lock_unpoisoned(&st.lyric_timestamps).clear();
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
                                        {
                                            let mut g = lock_unpoisoned(&st.lyric_timestamps);
                                            if data.is_synced {
                                                *g = data
                                                    .lines
                                                    .iter()
                                                    .map(|l| l.time_ms.unwrap_or(0))
                                                    .collect();
                                            } else {
                                                g.clear();
                                            }
                                        }
                                        let lines: Vec<LyricLine> = data
                                            .lines
                                            .into_iter()
                                            .map(|l| LyricLine {
                                                text: l.text.into(),
                                                time_ms: l.time_ms.map_or(-1, |ms| {
                                                    ms.min(i32::MAX as u64) as i32
                                                }),
                                            })
                                            .collect();
                                        ui.set_lyrics_lines(ModelRc::new(VecModel::from(lines)));
                                        ui.set_lyrics_synced(data.is_synced);
                                        ui.set_lyrics_source(data.source.into());
                                        ui.set_lyrics_error("".into());
                                    } else {
                                        lock_unpoisoned(&st.lyric_timestamps).clear();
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
                                ui.set_lrclib_fallback(enabled)
                            }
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
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::debug!(skipped, "UI event bridge lagged behind broadcast channel");
                    continue;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}