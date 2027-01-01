use crate::model::models::SongItem;
use crate::youtube::playback::playback_resource::PlaybackResource;
use std::future::Future;
use std::pin::Pin;

pub trait LocalAudioSource: Send + Sync {
    fn resolve<'a>(
        &'a self,
        video_id: &'a str,
        song: Option<&'a SongItem>,
    ) -> Pin<Box<dyn Future<Output = Option<PlaybackResource>> + Send + 'a>>;
}
