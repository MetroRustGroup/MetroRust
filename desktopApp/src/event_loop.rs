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
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::broadcast;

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
                            for (idx, sec) in
                                sections.iter().filter(|s| !s.items.is_empty()).enumerate()
                            {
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
                        Event::LibraryUpdated {
                            liked,
                            history,
                            speed_dial,
                        } => {
                            let new_set: HashSet<String> =
                                liked.iter().map(|t| t.video_id.clone()).collect();
                            if let Ok(mut g) = st.liked_ids.lock() {
                                *g = new_set.clone();
                            }
                            ui.set_is_current_liked(
                                new_set.contains(ui.get_current_video_id().as_str()),
                            );
                            ui.set_liked_count(liked.len() as i32);
                            ui.set_liked_tracks(ModelRc::new(VecModel::from(to_ui_items(
                                &liked, &st,
                            ))));
                            ui.set_history_tracks(ModelRc::new(VecModel::from(to_ui_items(
                                &history, &st,
                            ))));
                            ui.set_speed_dial_tracks(ModelRc::new(VecModel::from(to_ui_items(
                                &speed_dial,
                                &st,
                            ))));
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
                                item.artist =
                                    format!("{} • {} {label}", s.track.artist, s.play_count).into();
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
                        Event::HomeSectionBrowseLoaded {
                            request_id,
                            title,
                            sections,
                        } => {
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
                                track
                                    .duration
                                    .map(format_duration)
                                    .unwrap_or_else(|| "0:00".into())
                                    .into(),
                            );
                            ui.set_progress(0.0);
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
                                if st.last_duration_sec.swap(dur_sec, Ordering::Relaxed) != dur_sec
                                {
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
                                metro_observe_progress(&ui, cur_id.as_str(), ratio);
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
                                    if let Ok(mut g) = st.lyric_timestamps.lock() {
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
                                            time_ms: l
                                                .time_ms
                                                .map_or(-1, |ms| ms.min(i32::MAX as u64) as i32),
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
                                    ui.set_lyrics_lines(ModelRc::new(VecModel::from(
                                        Vec::<LyricLine>::new(),
                                    )));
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
}
