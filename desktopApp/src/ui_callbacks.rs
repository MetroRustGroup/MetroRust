use crate::app_store::{
    AppStore, apply_home_section_tracks, apply_home_section_yt_items, send_indexed_track,
};
use crate::cover_art::spawn_cover_fetch;
use crate::metro_slider::{metro_end_drag_at, register_metro_callbacks};
use crate::{AppWindow, HomeCardUi, TrackItem};
use metrorust_shared::db::history_store::StatisticsPeriod;
use metrorust_shared::model::models::{Command, Track};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;

#[inline]
fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[inline]
fn trimmed_non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

pub(crate) fn register_ui_callbacks(
    ui: &AppWindow,
    store: &Arc<AppStore>,
    tx: &mpsc::UnboundedSender<Command>,
    rt_handle: &tokio::runtime::Handle,
) {
    register_metro_callbacks(ui);

    // --- Search, Auth, Stats & Song Context Menu ---
    {
        let (tx, w) = (tx.clone(), ui.as_weak());
        ui.on_search(move |query| {
            let trimmed = query.trim();
            if trimmed.is_empty() {
                if let Some(ui) = w.upgrade() {
                    ui.set_show_suggestions(false);
                }
                return;
            }
            if let Some(ui) = w.upgrade() {
                ui.set_search_query(trimmed.into());
                ui.set_show_suggestions(false);
                ui.set_status_text(format!("Searching '{trimmed}'...").into());
            }
            let _ = tx.send(Command::Search(trimmed.to_string()));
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
            let (tx, st) = (tx.clone(), Arc::clone(store));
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
            if let Some(clean) = trimmed_non_empty(cookie.as_str()) {
                let _ = tx.send(Command::SignInYouTube(clean));
            }
        });
    }

    // --- Home & Section Browse Navigation ---
    {
        let (tx, w, st) = (tx.clone(), ui.as_weak(), Arc::clone(store));
        ui.on_refresh_home(move || {
            st.speed_dial_dirty.store(true, Ordering::Release);
            st.next_section_req();
            if let Some(ui) = w.upgrade() {
                ui.set_home_section_open(false);
                ui.set_home_section_loading(false);
                ui.set_is_loading_home(true);
                ui.set_status_text("Refreshing suggestions...".into());
            }
            let _ = tx.send(Command::LoadHome {
                force_refresh: true,
            });
        });
    }
    {
        let (tx, w, st) = (tx.clone(), ui.as_weak(), Arc::clone(store));
        ui.on_home_chip_activated(move |title, params| {
            st.next_section_req();
            let clean_title = trimmed_non_empty(title.as_str());
            let clean_params = trimmed_non_empty(params.as_str());
            if let Some(ui) = w.upgrade() {
                ui.set_home_section_open(false);
                ui.set_home_section_loading(false);
                ui.set_is_loading_shelves(true);
                ui.set_status_text(match clean_title.as_deref() {
                    Some(t) => format!("Loading {t}...").into(),
                    None => "Loading home feed...".into(),
                });
            }
            let _ = tx.send(Command::LoadHomeChip {
                chip_title: clean_title,
                params: clean_params,
            });
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(store));
        ui.on_open_speed_dial_section(move || {
            st.next_section_req();
            if let Some(ui) = w.upgrade() {
                let tracks = lock_unpoisoned(&st.speed_dial).clone();
                apply_home_section_tracks(&ui, "Speed dial", &tracks, &st);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(store));
        ui.on_open_listen_again_section(move || {
            st.next_section_req();
            if let Some(ui) = w.upgrade() {
                let tracks = lock_unpoisoned(&st.history).clone();
                apply_home_section_tracks(&ui, "Listen again", &tracks, &st);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(store));
        ui.on_open_home_picks_section(move || {
            st.next_section_req();
            if let Some(ui) = w.upgrade() {
                let tracks = lock_unpoisoned(&st.home).clone();
                let chip = ui.get_selected_home_chip();
                let title = if chip.trim().is_empty() {
                    "Trending songs for you".to_string()
                } else {
                    format!("{} picks", chip.trim())
                };
                apply_home_section_tracks(&ui, &title, &tracks, &st);
            }
        });
    }
    {
        let (tx, w, st, rth) = (
            tx.clone(),
            ui.as_weak(),
            Arc::clone(store),
            rt_handle.clone(),
        );
        ui.on_open_home_section(move |sidx| {
            let (Some(ui), Ok(idx)) = (w.upgrade(), usize::try_from(sidx)) else {
                return;
            };
            let sec = lock_unpoisoned(&st.home_sections).get(idx).cloned();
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
                .map(str::trim)
                .filter(|id| !id.is_empty() && !id.starts_with("UC"));
            if let Some(browse_id) = bid {
                ui.set_home_section_loading(true);
                let _ = tx.send(Command::FetchHomeSectionBrowse {
                    request_id: req_id,
                    browse_id: browse_id.to_string(),
                    params: sec.params.as_deref().and_then(trimmed_non_empty),
                    title: sec.title,
                });
            } else {
                ui.set_home_section_loading(false);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(store));
        ui.on_close_home_section(move || {
            st.next_section_req();
            if let Some(ui) = w.upgrade() {
                ui.set_home_section_open(false);
                ui.set_home_section_loading(false);
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_play_home_section_all(move || {
            let tracks = lock_unpoisoned(&st.section_songs).clone();
            if !tracks.is_empty() {
                let _ = tx.send(Command::PlayTracks(tracks));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_shuffle_home_section(move || {
            let tracks = lock_unpoisoned(&st.section_songs).clone();
            if !tracks.is_empty() {
                let _ = tx.send(Command::ShuffleTracks(tracks));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_play_home_section_track(move |idx| {
            let tracks = usize::try_from(idx).ok().and_then(|i| {
                let g = lock_unpoisoned(&st.section_songs);
                (i < g.len()).then(|| g[i..].to_vec())
            });
            if let Some(tracks) = tracks {
                let _ = tx.send(Command::PlayTracks(tracks));
            }
        });
    }
    {
        let (tx, w, st) = (tx.clone(), ui.as_weak(), Arc::clone(store));
        ui.on_open_home_item(move |card| {
            let id = card.id.trim();
            let title = card.title.trim();
            let params = trimmed_non_empty(card.params.as_str());

            if card.kind.as_str() == "browse" {
                if id.is_empty() {
                    return;
                }
                let req_id = st.next_section_req();
                lock_unpoisoned(&st.section_raw).clear();
                lock_unpoisoned(&st.section_songs).clear();
                if let Some(ui) = w.upgrade() {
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
                    browse_id: id.to_string(),
                    params,
                    title: title.to_string(),
                });
                return;
            }
            if id.is_empty() && title.is_empty() {
                return;
            }
            if let Some(ui) = w.upgrade() {
                ui.set_status_text(format!("Opening {title}...").into());
            }
            let thumb_url = if matches!(card.kind.as_str(), "song" | "video" | "episode") {
                st.resolve_track_thumbnail_url(id, None)
            } else {
                st.find_thumbnail_url(id)
            };
            let _ = tx.send(Command::OpenHomeItem {
                kind: card.kind.to_string(),
                id: id.to_string(),
                params,
                title: title.to_string(),
                subtitle: card.subtitle.to_string(),
                thumbnail_url: thumb_url,
            });
        });
    }

    // --- Indexed Track Callbacks ---
    macro_rules! bind_idx {
        ($cb:ident, $field:ident, $cmd:expr) => {{
            let (tx, st) = (tx.clone(), Arc::clone(store));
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
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_surprise_me(move || {
            // Snapshot at most 3 recent IDs first to avoid nested mutex locks and full-pool clones.
            let recent_snapshot = lock_unpoisoned(&st.recent_rolls).clone();
            let pick = pick_surprise_track(&st.speed_dial, &recent_snapshot)
                .or_else(|| pick_surprise_track(&st.home, &recent_snapshot));
            let Some(pick) = pick else {
                return;
            };
            {
                let mut recent = lock_unpoisoned(&st.recent_rolls);
                if recent.last().is_none_or(|id| id != &pick.video_id) {
                    recent.push(pick.video_id.clone());
                    if recent.len() > 3 {
                        recent.remove(0);
                    }
                }
            }
            let _ = tx.send(Command::PlayTrack(pick));
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_play_all_liked(move || {
            let tracks = lock_unpoisoned(&st.liked).clone();
            if !tracks.is_empty() {
                let _ = tx.send(Command::PlayTracks(tracks));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_play_queue_item(move |idx| {
            let item = usize::try_from(idx)
                .ok()
                .and_then(|i| lock_unpoisoned(&st.queue).get(i).cloned().map(|t| (i, t)));
            if let Some((i, track)) = item {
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
        let (tx, st, w) = (tx.clone(), Arc::clone(store), ui.as_weak());
        ui.on_seek_to(move |ratio| {
            if !ratio.is_finite() {
                return;
            }
            let clamped = ratio.clamp(0.0, 1.0);
            if let Some(ui) = w.upgrade() {
                metro_end_drag_at(&ui, clamped);
            }
            let total = *lock_unpoisoned(&st.duration);
            if let Some(total) = total {
                let target_secs = total.as_secs_f64() * (clamped as f64);
                if let Ok(dur) = Duration::try_from_secs_f64(target_secs) {
                    let _ = tx.send(Command::Seek(dur));
                }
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
            if let Some(ui) = w.upgrade() {
                let next = !ui.get_lrclib_fallback();
                ui.set_lrclib_fallback(next);
                let _ = tx.send(Command::SetLrclibFallback(next));
            }
        });
    }
}

/// Selects a single random track from `pool` without cloning the whole `Vec<Track>`.
fn pick_surprise_track(pool_mutex: &Mutex<Vec<Track>>, recent: &[String]) -> Option<Track> {
    let pool = lock_unpoisoned(pool_mutex);
    if pool.is_empty() {
        return None;
    }
    let mut rng = metrorust_shared::playback::spread_shuffle::SimpleRng::from_time();

    // 1. Prefer tracks not in the last 3 rolls.
    let eligible_count = pool
        .iter()
        .filter(|t| !recent.iter().any(|r| r == &t.video_id))
        .count();
    if eligible_count > 0 {
        let pick_idx = rng.gen_range(eligible_count);
        return pool
            .iter()
            .filter(|t| !recent.iter().any(|r| r == &t.video_id))
            .nth(pick_idx)
            .cloned();
    }

    // 2. If the pool is small (<= 3), still avoid repeating the immediately preceding track.
    if pool.len() > 1
        && let Some(last_id) = recent.last()
    {
        let non_last = pool.iter().filter(|t| &t.video_id != last_id).count();
        if non_last > 0 {
            let pick_idx = rng.gen_range(non_last);
            return pool
                .iter()
                .filter(|t| &t.video_id != last_id)
                .nth(pick_idx)
                .cloned();
        }
    }

    let pick_idx = rng.gen_range(pool.len());
    pool.get(pick_idx).cloned()
}