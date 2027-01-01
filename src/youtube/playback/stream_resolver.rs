use crate::model::models::SongItem;
use crate::playback::playback_failure_category::PlaybackFailureCategory;
use crate::youtube::extraction::models::content_hints::{AudioQuality, ContentHints};
use crate::youtube::playback::playback_network_state::PlaybackNetworkState;
use crate::youtube::playback::playback_resource::PlaybackResource;
use crate::youtube::playback::stream_resolve_exception::StreamResolveError;
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;

pub type ResolveFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait StreamResolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        video_id: &'a str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&'a SongItem>,
    ) -> ResolveFuture<'a, Result<PlaybackResource, StreamResolveError>>;

    fn refresh<'a>(
        &'a self,
        video_id: &'a str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&'a SongItem>,
    ) -> ResolveFuture<'a, Result<PlaybackResource, StreamResolveError>>;

    fn resolve_remote<'a>(
        &'a self,
        video_id: &'a str,
        hints: ContentHints,
        audio_quality: AudioQuality,
        source_song: Option<&'a SongItem>,
        refresh: bool,
        _excluded_profiles: HashSet<String>,
    ) -> ResolveFuture<'a, Result<PlaybackResource, StreamResolveError>> {
        if refresh {
            self.refresh(video_id, hints, audio_quality, source_song)
        } else {
            self.resolve(video_id, hints, audio_quality, source_song)
        }
    }

    fn prewarm<'a>(&'a self, _mint_po_token: bool) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }

    fn clear_playback_failures<'a>(&'a self, _video_id: &'a str) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }

    fn invalidate_network_scope<'a>(
        &'a self,
        _state: PlaybackNetworkState,
    ) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }

    fn reset_extraction_backoff<'a>(&'a self) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }

    fn invalidate_attestation<'a>(&'a self) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }

    fn refresh_player_config_after_stream_rejection<'a>(&'a self) -> ResolveFuture<'a, bool> {
        Box::pin(async { false })
    }

    fn close<'a>(&'a self) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }

    fn report_playback_failure<'a>(
        &'a self,
        _video_id: &'a str,
        _client_name: Option<&'a str>,
        _response_code: Option<u16>,
        _profile_id: Option<&'a str>,
        _hints: ContentHints,
        _category: PlaybackFailureCategory,
    ) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }

    fn report_playback_success<'a>(
        &'a self,
        _profile_id: Option<&'a str>,
        _hints: ContentHints,
    ) -> ResolveFuture<'a, ()> {
        Box::pin(async {})
    }
}
