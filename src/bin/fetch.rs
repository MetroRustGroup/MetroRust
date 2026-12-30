use innertube_rs::{FormatFilter, FormatType, Innertube, QualityPreference, SearchResultItem};
use std::env;
use std::error::Error;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    // Join all CLI args so you don't need quotes around multi-word searches
    let query = env::args().skip(1).collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return Err("Usage: cargo run --bin fetch -- <song name>".into());
    }

    println!("Initializing InnerTube client...");
    let yt = Innertube::new().await?;

    println!("Searching for: {query}\n");
    let results = yt.search(&query, None).await?;

    let videos: Vec<_> = results
        .items
        .into_iter()
        .filter_map(|item| match item {
            SearchResultItem::Video(v) => Some(v),
            _ => None,
        })
        .take(5)
        .collect();

    if videos.is_empty() {
        return Err("No matching tracks found.".into());
    }

    for (i, v) in videos.iter().enumerate() {
        println!("{}. {} [{}]", i + 1, v.title, v.video_id);
    }

    // Resolve metadata + audio-only stream URL for the top result
    let top = &videos[0];
    let info = yt.get_video_info(&top.video_id).await?;
    if let Some(details) = info.video_details {
        println!("\n--- Top Match ---");
        println!("Title:    {}", details.title);
        println!("Author:   {}", details.author);
        println!("Duration: {}s", details.length_seconds);
    }

    let filter = FormatFilter {
        format_type: FormatType::AudioOnly,
        quality: QualityPreference::Highest,
        container: None,
    };

    let stream_url = yt.get_stream_url(&top.video_id, &filter).await?;
    let format_hint = if stream_url.contains("audio%2Fmp4") {
        "M4A / AAC (playable directly by rodio)"
    } else if stream_url.contains("audio%2Fwebm") {
        "WebM / Opus (will need M4A filter or Opus decoder in Chunk 3)"
    } else {
        "Other"
    };

    println!("Format:   {format_hint}");
    println!("\nStream URL:\n{stream_url}");

    Ok(())
}