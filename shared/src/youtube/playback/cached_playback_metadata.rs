use crate::youtube::playback::playback_resource::PlaybackResource;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedFormatMetadata {
    pub id: String,
    pub itag: i32,
    pub mime_type: String,
    pub codecs: String,
    pub bitrate: i32,
    pub sample_rate: Option<i32>,
    pub content_length: u64,
    pub loudness_db: Option<f64>,
    pub perceptual_loudness_db: Option<f64>,
}

pub fn to_cached_format_metadata(
    resource: &PlaybackResource,
    id: &str,
    mime_type: Option<&str>,
    content_length_bytes: u64,
) -> Option<CachedFormatMetadata> {
    let itag = resource.itag?;
    let stored_mime = mime_type
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let codecs = resource
        .codecs
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let bitrate = resource.bitrate?;

    Some(CachedFormatMetadata {
        id: id.to_string(),
        itag,
        mime_type: stored_mime,
        codecs,
        bitrate,
        sample_rate: resource.sample_rate,
        content_length: content_length_bytes,
        loudness_db: resource.loudness_db,
        perceptual_loudness_db: resource.perceptual_loudness_db,
    })
}

pub fn with_cached_format(
    mut resource: PlaybackResource,
    format: Option<&CachedFormatMetadata>,
) -> PlaybackResource {
    if let Some(fmt) = format {
        resource.itag = Some(fmt.itag);
        resource.mime_type = Some(fmt.mime_type.clone());
        resource.codecs = Some(fmt.codecs.clone());
        resource.bitrate = Some(fmt.bitrate);
        resource.sample_rate = fmt.sample_rate;
        resource.loudness_db = fmt.loudness_db;
        resource.perceptual_loudness_db = fmt.perceptual_loudness_db;
        resource.content_length_bytes = Some(fmt.content_length);
    }
    resource
}
