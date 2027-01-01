pub const MIN_REUSABLE_CACHED_AUDIO_BYTES: u64 = 1024;

fn base_mime(m: Option<&str>) -> Option<&str> {
    m.map(|s| s.split(';').next().unwrap_or(s))
}

/// Verifies a cached file matches stream metadata before reusing it for direct playback.
pub fn can_reuse_cached_audio(
    is_direct_file: bool,
    resource_itag: Option<i32>,
    cached_itag: Option<i32>,
    resource_mime: Option<&str>,
    cached_mime: Option<&str>,
    resource_codecs: Option<&str>,
    cached_codecs: Option<&str>,
    resource_content_length: Option<u64>,
    file_size: u64,
) -> bool {
    is_direct_file
        && resource_itag.is_some()
        && resource_itag == cached_itag
        && resource_mime.is_some()
        && base_mime(resource_mime) == base_mime(cached_mime)
        && resource_codecs == cached_codecs
        && file_size >= MIN_REUSABLE_CACHED_AUDIO_BYTES
        && resource_content_length == Some(file_size)
}
