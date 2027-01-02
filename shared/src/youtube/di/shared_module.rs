use crate::app_context::AppContext;
use crate::youtube::logging::metrolist_inner_tube_logger::MetrolistInnerTubeLogger;
use crate::youtube::lyrics::inner_tube_lyrics_api::InnerTubeLyricsApi;
use crate::youtube::playback::default_stream_resolver::DefaultStreamResolver;
use crate::youtube::playback::local_audio_source::LocalAudioSource;
use crate::youtube::playback::metrolist_player_config_repository::MetrolistPlayerConfigRepository;
use crate::youtube::playback::platform_token_provider::PlatformTokenProvider;
use crate::youtube::strategy::client_health_tracker::ClientHealthTracker;
use innertube_rs::Innertube;
use std::sync::Arc;

pub struct SharedYouTubeModule {
    pub logger: MetrolistInnerTubeLogger,
    pub player_config_repo: Arc<MetrolistPlayerConfigRepository>,
    pub client_health_tracker: Arc<ClientHealthTracker>,
    pub token_provider: Arc<PlatformTokenProvider>,
    pub stream_resolver: Arc<DefaultStreamResolver>,
    pub lyrics_api: InnerTubeLyricsApi,
}

impl SharedYouTubeModule {
    pub fn new(
        yt: Arc<Innertube>,
        ctx: &AppContext,
        local_audio_source: Option<Arc<dyn LocalAudioSource>>,
    ) -> Self {
        let client_health_tracker = Arc::new(ClientHealthTracker::new());
        let token_provider = Arc::new(PlatformTokenProvider::new(
            yt.session.po_token.clone(),
            Arc::clone(&ctx.network_state),
        ));
        let stream_resolver = Arc::new(DefaultStreamResolver::new(
            Arc::clone(&yt),
            ctx.http.clone(),
            Arc::clone(&ctx.network_state),
            Some(token_provider.clone()),
            Arc::clone(&client_health_tracker),
            local_audio_source,
        ));
        let lyrics_api = InnerTubeLyricsApi::new(yt, ctx.http.clone());
        Self {
            logger: MetrolistInnerTubeLogger::new(Arc::clone(&ctx.event_log)),
            player_config_repo: Arc::clone(&ctx.player_config_repo),
            client_health_tracker,
            token_provider,
            stream_resolver,
            lyrics_api,
        }
    }
}
