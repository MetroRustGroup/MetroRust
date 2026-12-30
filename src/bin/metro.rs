use metro_cli::engine::{self, Command, Event};
use std::error::Error;
use std::time::Duration;
use tokio::io::{self, AsyncBufReadExt, BufReader};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut handle = engine::start()?;

    // Print engine events in the background
    tokio::spawn(async move {
        while let Some(evt) = handle.evt_rx.recv().await {
            match evt {
                Event::NowPlaying(t) => println!("\n▶ Now playing: {}", t.title),
                Event::Queued(t) => println!("\n+ Queued: {}", t.title),
                Event::State(s) => println!("\n• {s}"),
                Event::Error(e) => eprintln!("\n! {e}"),
            }
        }
    });

    println!("Metrolist Rust Engine CLI");
    println!("Commands: add <song> | p | r | n | vol <0-100> | seek <secs> | s | q");

    let mut lines = BufReader::new(io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let input = line.trim();
        if input.is_empty() {
            continue;
        }

        let mut parts = input.splitn(2, ' ');
        let cmd = parts.next().unwrap_or("");
        let arg = parts.next().unwrap_or("").trim();

        match cmd {
            "add" if !arg.is_empty() => {
                let _ = handle.cmd_tx.send(Command::Add(arg.to_string()));
            }
            "p" => {
                let _ = handle.cmd_tx.send(Command::Pause);
            }
            "r" => {
                let _ = handle.cmd_tx.send(Command::Resume);
            }
            "n" => {
                let _ = handle.cmd_tx.send(Command::Next);
            }
            "vol" => match arg.parse::<f32>() {
                Ok(v) => {
                    let _ = handle.cmd_tx.send(Command::SetVolume(v / 100.0));
                }
                Err(_) => println!("Usage: vol <0-100>"),
            },
            "seek" => match arg.parse::<u64>() {
                Ok(secs) => {
                    let _ = handle.cmd_tx.send(Command::Seek(Duration::from_secs(secs)));
                }
                Err(_) => println!("Usage: seek <seconds>"),
            },
            "s" => {
                let _ = handle.cmd_tx.send(Command::Status);
            }
            "q" => {
                let _ = handle.cmd_tx.send(Command::Quit);
                break;
            }
            _ => println!("Unknown command. Use: add <song>, p, r, n, vol <0-100>, seek <secs>, s, q"),
        }
    }

    Ok(())
}