use metrolist_shared::model::models::{Command, Event};
#[cfg(target_os = "linux")]
use metrolist_shared::model::models::PlaybackStatus;
#[cfg(target_os = "linux")]
use mpris_server::{Metadata, PlaybackStatus as MprisStatus, Player};
use tokio::sync::{broadcast, mpsc};

#[cfg(target_os = "linux")]
pub fn start(cmd_tx: mpsc::UnboundedSender<Command>, mut evt_rx: broadcast::Receiver<Event>) {
    std::thread::Builder::new()
        .name("metro-mpris".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!(error = %e, "MPRIS runtime error");
                    return;
                }
            };

            let local = tokio::task::LocalSet::new();
            local.block_on(&rt, async move {
                let player = match Player::builder("com.metrolist.desktop")
                    .identity("Metrolist")
                    .can_play(true)
                    .can_pause(true)
                    .can_go_next(true)
                    .can_go_previous(true)
                    .can_control(true)
                    .build()
                    .await
                {
                    Ok(p) => p,
                    Err(e) => {
                        tracing::error!(error = %e, "Failed to start MPRIS server");
                        return;
                    }
                };

                let tx = cmd_tx.clone();
                player.connect_play(move |_| {
                    let _ = tx.send(Command::Resume);
                });

                let tx = cmd_tx.clone();
                player.connect_pause(move |_| {
                    let _ = tx.send(Command::Pause);
                });

                let tx = cmd_tx.clone();
                player.connect_play_pause(move |_| {
                    let _ = tx.send(Command::TogglePause);
                });

                let tx = cmd_tx.clone();
                player.connect_next(move |_| {
                    let _ = tx.send(Command::Next);
                });

                let tx = cmd_tx.clone();
                player.connect_previous(move |_| {
                    let _ = tx.send(Command::Previous);
                });

                tokio::task::spawn_local(player.run());

                loop {
                    match evt_rx.recv().await {
                        Ok(Event::TrackChanged(Some(track))) => {
                            let mut builder = Metadata::builder().title(&track.title);
                            if !track.artist.is_empty() {
                                builder = builder.artist([track.artist.as_str()]);
                            }
                            if let Some(art_url) = &track.thumbnail_url {
                                builder = builder.art_url(art_url);
                            }
                            let _ = player.set_metadata(builder.build()).await;
                        }
                        Ok(Event::TrackChanged(None)) => {
                            let _ = player.set_metadata(Metadata::builder().build()).await;
                        }
                        Ok(Event::PlaybackStateChanged(status)) => {
                            let mpris_status = match status {
                                PlaybackStatus::Playing => MprisStatus::Playing,
                                PlaybackStatus::Paused => MprisStatus::Paused,
                                PlaybackStatus::Stopped | PlaybackStatus::Loading => {
                                    MprisStatus::Stopped
                                }
                            };
                            let _ = player.set_playback_status(mpris_status).await;
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        })
        .ok();
}

#[cfg(not(target_os = "linux"))]
pub fn start(_cmd_tx: mpsc::UnboundedSender<Command>, _evt_rx: broadcast::Receiver<Event>) {}