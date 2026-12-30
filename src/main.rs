use rodio::{Decoder, DeviceSinkBuilder, Player};
use std::env;
use std::error::Error;
use std::fs::File;
use std::io::{self, Write};

fn main() -> Result<(), Box<dyn Error>> {
    // 1. Grab the audio file path from the first CLI argument
    let path = env::args()
        .nth(1)
        .ok_or("Usage: cargo run -- /path/to/song.mp3")?;

    // 2. Open the default audio device (must stay in scope while playing!)
    let sink_handle = DeviceSinkBuilder::open_default_sink()?;
    let player = Player::connect_new(sink_handle.mixer());

    // 3. Open and decode the file (passing File directly sets byte length metadata)
    let file = File::open(&path)?;
    let source = Decoder::try_from(file)?;
    player.append(source);

    println!("Playing: {path}");
    println!("Commands: [p]ause, [r]esume, [q]uit");

    // 4. Blocking command loop on the main thread while audio plays in the background
    let mut input = String::new();
    loop {
        print!("> ");
        io::stdout().flush()?;
        input.clear();

        if io::stdin().read_line(&mut input)? == 0 {
            break; // Ctrl+D
        }

        match input.trim() {
            "p" => {
                player.pause();
                println!("Paused");
            }
            "r" => {
                player.play();
                println!("Resumed");
            }
            "q" => {
                player.stop();
                println!("Stopped");
                break;
            }
            _ => println!("Unknown command. Use p, r, or q."),
        }
    }

    Ok(())
}