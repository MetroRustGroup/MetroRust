use crate::app_store::{
    AppStore, apply_home_section_tracks, apply_home_section_yt_items, send_indexed_track,
};
use crate::cover_art::spawn_cover_fetch;
use crate::metro_slider::{metro_end_drag_at, register_metro_callbacks};
use crate::{AppWindow, HomeCardUi, TrackItem};
use metrorust_shared::db::history_store::StatisticsPeriod;
use metrorust_shared::model::models::{Command, Track};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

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
        let (tx, w, st) = (tx.clone(), ui.as_weak(), Arc::clone(store));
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
        let (w, st) = (ui.as_weak(), Arc::clone(store));
        ui.on_open_speed_dial_section(move || {
            st.next_section_req();
            if let (Some(ui), Ok(tracks)) = (w.upgrade(), st.speed_dial.lock()) {
                apply_home_section_tracks(&ui, "Speed dial", &tracks, &st);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(store));
        ui.on_open_listen_again_section(move || {
            st.next_section_req();
            if let (Some(ui), Ok(tracks)) = (w.upgrade(), st.history.lock()) {
                apply_home_section_tracks(&ui, "Listen again", &tracks, &st);
            }
        });
    }
    {
        let (w, st) = (ui.as_weak(), Arc::clone(store));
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
            if let Ok(g) = st.section_songs.lock()
                && !g.is_empty()
            {
                let _ = tx.send(Command::PlayTracks(g.clone()));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_shuffle_home_section(move || {
            if let Ok(g) = st.section_songs.lock()
                && !g.is_empty()
            {
                let _ = tx.send(Command::ShuffleTracks(g.clone()));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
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
        let (tx, w, st) = (tx.clone(), ui.as_weak(), Arc::clone(store));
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
                (matches!(card.kind.as_str(), "song" | "video" | "episode")
                    && !card.id.is_empty())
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
                    if filtered.is_empty() {
                        pool.iter().collect()
                    } else {
                        filtered
                    }
                }
                None => pool.iter().collect(),
            };
            let mut rng = metrorust_shared::playback::spread_shuffle::SimpleRng::from_time();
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
        let (tx, st) = (tx.clone(), Arc::clone(store));
        ui.on_play_all_liked(move || {
            if let Ok(g) = st.liked.lock()
                && !g.is_empty()
            {
                let _ = tx.send(Command::PlayTracks(g.clone()));
            }
        });
    }
    {
        let (tx, st) = (tx.clone(), Arc::clone(store));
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
        let (tx, st, w) = (tx.clone(), Arc::clone(store), ui.as_weak());
        ui.on_seek_to(move |ratio| {
            if !ratio.is_finite() {
                return;
            }
            let clamped = ratio.clamp(0.0, 1.0);
            if let Some(ui) = w.upgrade() {
                metro_end_drag_at(&ui, clamped);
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
}
