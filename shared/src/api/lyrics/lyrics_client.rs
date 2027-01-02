use crate::api::lyrics::lyrics_error::LyricsError;
use crate::api::lyrics::{
    better_lyrics_provider, ku_gou_lyrics_provider, lrc_lib_lyrics_provider,
    simp_music_lyrics_provider, youtube_lyrics_provider,
};
use crate::model::lyrics::{LyricsProviderKind, LyricsResult};
use crate::network::http_client_provider::HttpClientProvider;
use crate::network::http_failure_log::with_quiet_http_failures;
use innertube_rs::Innertube;

#[derive(Debug, Clone)]
pub struct LyricsQuery {
    pub video_id: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration_ms: Option<i64>,
    pub is_video_context: bool,
    pub single_attempt: bool,
}

pub struct LyricsClient<'a> {
    pub yt: Option<&'a Innertube>,
    pub http: &'a HttpClientProvider,
    pub has_lyprio: bool,
}

impl<'a> LyricsClient<'a> {
    pub fn new(yt: Option<&'a Innertube>, http: &'a HttpClientProvider) -> Self {
        Self {
            yt,
            http,
            has_lyprio: false,
        }
    }

    pub async fn get_lyrics(
        &self,
        provider: LyricsProviderKind,
        query: &LyricsQuery,
    ) -> Result<Option<LyricsResult>, LyricsError> {
        let dur_secs = query.duration_ms.filter(|&d| d > 0).map(|d| d / 1000);
        with_quiet_http_failures(async move {
            match provider {
                LyricsProviderKind::Auto | LyricsProviderKind::User => Ok(None),
                LyricsProviderKind::BetterLyrics => {
                    better_lyrics_provider::get_better_lyrics(
                        self.http,
                        &query.title,
                        &query.artist,
                        query.album.as_deref(),
                        dur_secs,
                    )
                    .await
                }
                LyricsProviderKind::Unison => {
                    better_lyrics_provider::get_unison_lyrics(
                        self.http,
                        query.video_id.as_deref(),
                        &query.title,
                        &query.artist,
                        query.album.as_deref(),
                        dur_secs,
                        query.is_video_context,
                    )
                    .await
                }
                LyricsProviderKind::LrcLib => {
                    lrc_lib_lyrics_provider::get_lyrics(
                        self.http,
                        &query.title,
                        &query.artist,
                        query.album.as_deref(),
                        query.duration_ms,
                        query.single_attempt,
                    )
                    .await
                }
                LyricsProviderKind::SimpMusic => {
                    let Some(vid) = query.video_id.as_deref().filter(|v| !v.is_empty()) else {
                        return Ok(None);
                    };
                    simp_music_lyrics_provider::get_lyrics(self.http, vid, query.duration_ms).await
                }
                LyricsProviderKind::KuGou => {
                    ku_gou_lyrics_provider::get_lyrics(
                        self.http,
                        &query.title,
                        &query.artist,
                        query.album.as_deref(),
                        dur_secs,
                    )
                    .await
                }
                LyricsProviderKind::YouTube => {
                    let Some(vid) = query.video_id.as_deref().filter(|v| !v.is_empty()) else {
                        return Ok(None);
                    };
                    youtube_lyrics_provider::get_lyrics(self.http, self.yt, vid).await
                }
                LyricsProviderKind::Lyprio => {
                    if !self.has_lyprio {
                        return Ok(None);
                    }
                    Ok(None)
                }
                // Future providers (Limusic, Lrcred, Paxsenix, YouTubeSubtitle)
                LyricsProviderKind::Limusic
                | LyricsProviderKind::Lrcred
                | LyricsProviderKind::Paxsenix
                | LyricsProviderKind::YouTubeSubtitle => Ok(None),
            }
        })
        .await
    }

    pub async fn get_lyrics_results(
        &self,
        provider: LyricsProviderKind,
        query: &LyricsQuery,
    ) -> Result<Vec<LyricsResult>, LyricsError> {
        match self.get_lyrics(provider, query).await? {
            Some(res) => Ok(vec![res]),
            None => Ok(Vec::new()),
        }
    }
}
