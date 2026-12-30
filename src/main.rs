use metro_cli::engine;
use metro_cli::models::{Command, Event, PlaybackStatus};
use metro_cli::mpris;
use std::error::Error;
use std::time::Duration;

fn format_duration(d: Duration) -> String {
    let secs = d.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

slint::slint! {
    #[edition = "1.19"]
    import { Button, LineEdit, Slider, VerticalBox, HorizontalBox } from "std-widgets.slint";
    import { Button, LineEdit, Slider, VerticalBox, HorizontalBox } from "std-widgets.slint";

    export component AppWindow inherits Window {
        title: "MetroRust";
        min-width: 540px;
        min-height: 260px;
        background: #121212;

        in-out property <string> now-playing: "Nothing playing";
        in-out property <string> artist-text: "";
        in-out property <string> status-text: "Search for a song to start";
        in-out property <string> progress-text: "";
        in-out property <int> queue-count: 0;
        in-out property <bool> is-paused: true;
        in-out property <float> volume: 100;

        callback play-song(string);
        callback enqueue-song(string);
        callback toggle-pause();
        callback prev-track();
        callback next-track();
        callback volume-changed(float);

        VerticalBox {
            padding: 20px;
            spacing: 16px;

            HorizontalBox {
                spacing: 8px;
                search-input := LineEdit {
                    placeholder-text: "Search YouTube Music...";
                    accepted(text) => {
                        if text != "" {
                            root.play-song(text);
                            self.text = "";
                        }
                    }
                }
                Button {
                    text: "Play";
                    clicked => {
                        if search-input.text != "" {
                            root.play-song(search-input.text);
                            search-input.text = "";
                        }
                    }
                }
                Button {
                    text: "Queue";
                    clicked => {
                        if search-input.text != "" {
                            root.enqueue-song(search-input.text);
                            search-input.text = "";
                        }
                    }
                }
            }

            Rectangle {
                background: #1e1e1e;
                border-radius: 12px;
                VerticalBox {
                    padding: 16px;
                    spacing: 6px;
                    Text {
                        text: root.now-playing;
                        color: #ffffff;
                        font-size: 18px;
                        font-weight: 600;
                        overflow: elide;
                    }
                    if root.artist-text != "" : Text {
                        text: root.artist-text;
                        color: #cccccc;
                        font-size: 14px;
                        overflow: elide;
                    }
                    HorizontalBox {
                        padding: 0px;
                        Text {
                            text: root.status-text + (root.queue-count > 0 ? "  •  Queue: " + root.queue-count : "");
                            color: #aaaaaa;
                            font-size: 13px;
                            overflow: elide;
                        }
                        Text {
                            text: root.progress-text;
                            color: #aaaaaa;
                            font-size: 13px;
                            horizontal-alignment: right;
                        }
                    }
                }
            }

            HorizontalBox {
                spacing: 10px;
                alignment: center;
                Button {
                    text: "Prev";
                    clicked => { root.prev-track(); }
                }
                Button {
                    text: root.is-paused ? "Play" : "Pause";
                    clicked => { root.toggle-pause(); }
                }
                Button {
                    text: "Next";
                    clicked => { root.next-track(); }
                }
                Text {
                    text: "Vol";
                    color: #cccccc;
                    vertical-alignment: center;
                }
                Slider {
                    minimum: 0;
                    maximum: 100;
                    value <=> root.volume;
                    changed(val) => { root.volume-changed(val); }
                }
            }
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let rt = tokio::runtime::Runtime::new()?;
    let _guard = rt.enter();
    let handle = engine::start()?;

    // MPRIS subscribes directly to the engine broadcast channel
    mpris::start(handle.cmd_tx.clone(), handle.subscribe());

    let ui = AppWindow::new()?;

    let tx = handle.cmd_tx.clone();
    ui.on_play_song(move |query| {
        let _ = tx.send(Command::PlayQuery(query.to_string()));
    });

    let tx = handle.cmd_tx.clone();
    ui.on_enqueue_song(move |query| {
        let _ = tx.send(Command::EnqueueQuery(query.to_string()));
    });

    let tx = handle.cmd_tx.clone();
    ui.on_toggle_pause(move || {
        let _ = tx.send(Command::TogglePause);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_prev_track(move || {
        let _ = tx.send(Command::Previous);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_next_track(move || {
        let _ = tx.send(Command::Next);
    });

    let tx = handle.cmd_tx.clone();
    ui.on_volume_changed(move |vol| {
        let _ = tx.send(Command::SetVolume(vol / 100.0));
    });

    let ui_weak = ui.as_weak();
    let mut evt_rx = handle.subscribe();
    rt.spawn(async move {
        loop {
            match evt_rx.recv().await {
                Ok(evt) => {
                    let ui_weak = ui_weak.clone();
                    let _ = ui_weak.upgrade_in_event_loop(move |ui| match evt {
                        Event::TrackChanged(Some(track)) => {
                            ui.set_now_playing(track.title.into());
                            ui.set_artist_text(track.artist.into());
                        }
                        Event::TrackChanged(None) => {
                            ui.set_now_playing("Nothing playing".into());
                            ui.set_artist_text("".into());
                            ui.set_progress_text("".into());
                        }
                        Event::PlaybackStateChanged(status) => match status {
                            PlaybackStatus::Stopped => {
                                ui.set_status_text("Stopped".into());
                                ui.set_is_paused(true);
                            }
                            PlaybackStatus::Loading => {
                                ui.set_status_text("Buffering...".into());
                                ui.set_is_paused(false);
                            }
                            PlaybackStatus::Playing => {
                                ui.set_status_text("Playing".into());
                                ui.set_is_paused(false);
                            }
                            PlaybackStatus::Paused => {
                                ui.set_status_text("Paused".into());
                                ui.set_is_paused(true);
                            }
                        },
                        Event::Progress { position, duration } => {
                            let label = match duration {
                                Some(total) => format!(
                                    "{} / {}",
                                    format_duration(position),
                                    format_duration(total)
                                ),
                                None => format_duration(position),
                            };
                            ui.set_progress_text(label.into());
                        }
                        Event::VolumeChanged(vol) => {
                            let pct = vol * 100.0;
                            if (ui.get_volume() - pct).abs() > 0.5 {
                                ui.set_volume(pct);
                            }
                        }
                        Event::QueueChanged(queue) => {
                            ui.set_queue_count(queue.len() as i32);
                        }
                        Event::Error(err) => {
                            ui.set_status_text(format!("Error: {err}").into());
                        }
                        Event::SearchResults { .. } => {}
                    });
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    ui.run()?;
    handle.send(Command::Quit);
    Ok(())
}