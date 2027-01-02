#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod app_store;
mod cover_art;
mod event_loop;
mod metro_slider;
mod ui_callbacks;
mod utils;
mod web;

use crate::app_store::AppStore;
use crate::event_loop::spawn_event_bridge;
use crate::metro_slider::metro_init_ui;
use crate::ui_callbacks::register_ui_callbacks;
use crate::utils::system_media_manager as mpris;
use crate::web::desktop_web_view;
use metrolist_shared::app_context::AppContext;
use metrolist_shared::auth::youtube_session::WebLoginHooks;
use metrolist_shared::model::models::Command;
use metrolist_shared::playback::player_session as engine;
use slint::ComponentHandle;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

slint::include_modules!();

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

fn main() -> Result<(), Box<dyn Error>> {
    let ctx = Arc::new(AppContext::with_web_login_hooks(WebLoginHooks::new(
        desktop_web_view::launch_webview_login,
        desktop_web_view::clear_webview_data,
    )));
    let rt = tokio::runtime::Runtime::new()?;
    let _guard = rt.enter();
    let handle = engine::start_with(Arc::clone(&ctx))?;
    mpris::start(handle.cmd_tx.clone(), handle.subscribe());

    let ui = AppWindow::new()?;
    metro_init_ui(&ui);

    let store = AppStore::new(ctx);
    register_ui_callbacks(&ui, &store, &handle.cmd_tx, rt.handle());
    spawn_event_bridge(ui.as_weak(), store, handle.subscribe(), &rt);

    handle.send(Command::RequestStatus);
    handle.send(Command::LoadHome {
        force_refresh: false,
    });

    ui.run()?;
    handle.send(Command::Quit);
    drop(_guard);
    rt.shutdown_timeout(SHUTDOWN_TIMEOUT);
    Ok(())
}
