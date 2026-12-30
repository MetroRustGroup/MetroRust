use innertube_rs::{FormatFilter, FormatType, Innertube, QualityPreference, SearchResultItem};
use rodio::{Decoder, DeviceSinkBuilder, Player};
use std::env;
use std::error::Error;
use std::io::{self, Write};
use stream_download::http::reqwest::Client as ReqwestClient;
use stream_download::http::{Client, HttpStream, RANGE_HEADER_KEY, format_range_header_bytes};
use stream_download::source::{DecodeError, SourceStream};
use stream_download::storage::temp::TempStorageProvider;
use stream_download::{Settings, StreamDownload};

#[derive(Debug)]
struct RangeClient(ReqwestClient);

impl Client for RangeClient {
    type Url = <ReqwestClient as Client>::Url;
    type Headers = <ReqwestClient as Client>::Headers;
    type Response = <ReqwestClient as Client>::Response;
    type Error = <ReqwestClient as Client>::Error;

    fn create() -> Self {
        Self(ReqwestClient::create())
    }

    async fn get(&self, url: &Self::Url) -> Result<Self::Response, Self::Error> {
        self.0
            .get(url.clone())
            .header(RANGE_HEADER_KEY, format_range_header_bytes(0, None))
            .send()
            .await
    }

    async fn get_range(
        &self,
        url: &Self::Url,
        start: u64,
        end: Option<u64>,
    ) -> Result<Self::Response, Self::Error> {
        self.0
            .get(url.clone())
            .header(RANGE_HEADER_KEY, format_range_header_bytes(start, end))
            .send()
            .await
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let query = env::args().skip(1).collect::<Vec<_>>().join(" ");
    if query.is_empty() {
        return Err("Usage: cargo run --bin play -- <song name>".into());
    }

    // 1. Search and grab the top video match
    println!("Searching for: {query}...");
    let yt = Innertube::new().await?;
    let results = yt.search(&query, None).await?;

    let top = results
        .items
        .into_iter()
        .find_map(|item| match item {
            SearchResultItem::Video(v) => Some(v),
            _ => None,
        })
        .ok_or("No matching tracks found.")?;

    // 2. Request the highest-quality M4A (AAC) audio-only stream
    let filter = FormatFilter {
        format_type: FormatType::AudioOnly,
        quality: QualityPreference::Highest,
        container: Some("mp4".to_string()),
    };

    let stream_url = yt.get_stream_url(&top.video_id, &filter).await?;
    let byte_len: Option<u64> = stream_url
        .split(['?', '&'])
        .find_map(|param| param.strip_prefix("clen="))
        .and_then(|val| val.parse().ok());

    println!(
        "Buffering: {} [{}] (bytes: {:?})",
        top.title, top.video_id, byte_len
    );
    // 3. Start streaming into a local temp cache on the Tokio runtime
    // 3. Start streaming with a Range header so YouTube's CDN accepts the request
    let stream = HttpStream::<RangeClient>::create(stream_url.parse()?).await?;
    let reader = match StreamDownload::from_stream(
        stream,
        TempStorageProvider::new(),
        Settings::default(),
    )
    .await
    {
        Ok(reader) => reader,
        Err(e) => Err(e.decode_error().await)?,
    };

    // 4. Decode and control playback on a blocking thread so Tokio stays free to download
    let handle = tokio::task::spawn_blocking(move || -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut sink_handle = DeviceSinkBuilder::open_default_sink()?;
        sink_handle.log_on_drop(false);
        let player = Player::connect_new(sink_handle.mixer());

        let mut builder = Decoder::builder()
            .with_data(reader)
            .with_hint("mp4")
            .with_seekable(true);

        if let Some(len) = byte_len {
            builder = builder.with_byte_len(len);
        }

        let source = builder.build()?;

        player.append(source);

        println!("Playing! Commands: [p]ause, [r]esume, [q]uit");

        let mut input = String::new();
        loop {
            print!("> ");
            io::stdout().flush()?;
            input.clear();

            if io::stdin().read_line(&mut input)? == 0 {
                break;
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
    });

    handle.await?.map_err(|e| e as Box<dyn Error>)?;
    Ok(())
}