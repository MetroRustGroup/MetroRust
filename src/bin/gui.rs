use metro_cli::engine::{self, Command, Event};
use std::error::Error;

slint::slint! {
    import { Button, LineEdit, Slider, VerticalBox, HorizontalBox } from "std-widgets.slint";

    export component AppWindow inherits Window {
        title: "Metrolist";
        min-width: 500px;
        min-height: 240px;
        background: #121212;

        in-out property <string> now-playing: "Nothing playing";
        in-out property <string> status-text: "Search for a song to start";
        in-out property <bool> is-paused: false;
        in-out property <float> volume: 100;

        callback add-song(string);
        callback toggle-pause();
        callback next-track();
        callback volume-changed(float);

        VerticalBox {
            padding: 20px;
            spacing: 16px;

            // Search bar
            HorizontalBox {
                spacing: 8px;
                search-input := LineEdit {
                    placeholder-text: "Search YouTube Music...";
                    accepted(text) => {
                        if text != "" {
                            root.add-song(text);
                            self.text = "";
                        }
                    }
                }
                Button {
                    text: "Play / Queue";
                    clicked => {
                        if search-input.text != "" {
                            root.add-song(search-input.text);
                            search-input.text = "";
                        }
                    }
                }
            }

            // Now playing card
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
                    Text {
                        text: root.status-text;
                        color: #aaaaaa;
                        font-size: 13px;
                        overflow: elide;
                    }
                }
            }

            // Playback controls & volume
            HorizontalBox {
                spacing: 10px;
                alignment: center;
                Button {
                    text: root.is-paused ? "Resume" : "Pause";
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
    // 1. Start Tokio runtime and launch our Chunk 4 audio engine on it
    let rt = tokio::runtime::Runtime::new()?;
    let _guard = rt.enter();
    let mut handle = engine::start()?;

    // 2. Create the Slint window
    let ui = AppWindow::new()?;

    // 3. Wire UI callbacks -> Engine commands
    let cmd_tx = handle.cmd_tx.clone();
    ui.on_add_song(move |query| {
        let _ = cmd_tx.send(Command::Add(query.to_string()));
    });

    let cmd_tx = handle.cmd_tx.clone();
    let ui_weak = ui.as_weak();
    ui.on_toggle_pause(move || {
        if let Some(ui) = ui_weak.upgrade() {
            if ui.get_is_paused() {
                let _ = cmd_tx.send(Command::Resume);
                ui.set_is_paused(false);
            } else {
                let _ = cmd_tx.send(Command::Pause);
                ui.set_is_paused(true);
            }
        }
    });

    let cmd_tx = handle.cmd_tx.clone();
    ui.on_next_track(move || {
        let _ = cmd_tx.send(Command::Next);
    });

    let cmd_tx = handle.cmd_tx.clone();
    ui.on_volume_changed(move |vol| {
        let _ = cmd_tx.send(Command::SetVolume(vol / 100.0));
    });

    // 4. Forward Engine events -> Slint UI thread
    let ui_weak = ui.as_weak();
    rt.spawn(async move {
        while let Some(evt) = handle.evt_rx.recv().await {
            let ui_weak = ui_weak.clone();
            let _ = ui_weak.upgrade_in_event_loop(move |ui| match evt {
                Event::NowPlaying(track) => {
                    ui.set_now_playing(track.title.into());
                    ui.set_status_text("Playing".into());
                    ui.set_is_paused(false);
                }
                Event::Queued(track) => {
                    ui.set_status_text(format!("Queued: {}", track.title).into());
                }
                Event::State(msg) => {
                    ui.set_status_text(msg.into());
                }
                Event::Error(err) => {
                    ui.set_status_text(format!("Error: {err}").into());
                }
            });
        }
    });

    // 5. Run the GUI event loop on the main thread
    ui.run()?;
    let _ = handle.cmd_tx.send(Command::Quit);
    Ok(())
}