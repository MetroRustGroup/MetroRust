pub fn uses_original_audio_track(url: &str, format_tags: Option<&str>) -> bool {
    let mut tags: Vec<String> = Vec::new();
    if let Some((_, query)) = url.split_once('?') {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("xtags=") {
                tags.push(val.to_string());
            }
        }
    }
    if let Some(ft) = format_tags {
        tags.push(ft.to_string());
    }
    let audio_contents: Vec<String> = tags
        .iter()
        .filter_map(|t| audio_content_tag(t))
        .collect();
    audio_contents.is_empty() || audio_contents.iter().all(|c| c == "original")
}

fn audio_content_tag(tags: &str) -> Option<String> {
    for part in tags.split([':', '&']) {
        if let Some(val) = part.strip_prefix("acont=") {
            return Some(val.to_string());
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsStreamVariant {
    pub url: String,
    pub bandwidth: u64,
    pub width: u32,
    pub height: u32,
    pub codecs: String,
}

pub fn parse_hls_master_playlist(master_url: &str, content: &str) -> Vec<HlsStreamVariant> {
    let mut variants = Vec::new();
    let mut current_info: Option<&str> = None;

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("#EXT-X-STREAM-INF:") {
            current_info = Some(trimmed);
        } else if !trimmed.starts_with('#') && !trimmed.is_empty() {
            if let Some(info) = current_info.take() {
                let variant_url =
                    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                        trimmed.to_string()
                    } else {
                        resolve_hls_variant_url(master_url, trimmed)
                            .unwrap_or_else(|| trimmed.to_string())
                    };
                let bandwidth = parse_hls_attr_u64(info, "BANDWIDTH=").unwrap_or(0);
                let (width, height) = parse_hls_resolution(info).unwrap_or((0, 0));
                let codecs = parse_hls_quoted_attr(info, "CODECS=\"").unwrap_or_default();
                variants.push(HlsStreamVariant {
                    url: variant_url,
                    bandwidth,
                    width,
                    height,
                    codecs,
                });
            }
        }
    }
    variants
}

fn resolve_hls_variant_url(master_url: &str, variant: &str) -> Option<String> {
    if variant.starts_with("https://") || variant.starts_with("http://") {
        return Some(variant.to_string());
    }
    let scheme_end = master_url.find("://")?;
    let after_scheme = &master_url[scheme_end + 3..];
    let slash_idx = after_scheme.find('/').unwrap_or(after_scheme.len());
    let origin = &master_url[..scheme_end + 3 + slash_idx];
    if variant.starts_with('/') {
        return Some(format!("{origin}{variant}"));
    }
    let path = &after_scheme[slash_idx..];
    let parent = path.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    Some(format!("{origin}{parent}/{variant}"))
}

fn parse_hls_attr_u64(info: &str, key: &str) -> Option<u64> {
    let idx = info.find(key)?;
    let rest = &info[idx + key.len()..];
    let end = rest.find(',').unwrap_or(rest.len());
    rest[..end].trim().parse().ok()
}

fn parse_hls_resolution(info: &str) -> Option<(u32, u32)> {
    let idx = info.find("RESOLUTION=")?;
    let rest = &info[idx + 11..];
    let end = rest.find(',').unwrap_or(rest.len());
    let (w, h) = rest[..end].trim().split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

fn parse_hls_quoted_attr(info: &str, key: &str) -> Option<String> {
    let idx = info.find(key)?;
    let rest = &info[idx + key.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hls_master_playlist() {
        let content = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000,RESOLUTION=640x360,CODECS=\"mp4a.40.2\"\nvariant_360.m3u8\n";
        let variants = parse_hls_master_playlist(
            "https://manifest.googlevideo.com/api/manifest/hls_variant/master.m3u8",
            content,
        );
        assert_eq!(variants.len(), 1);
        assert_eq!(variants[0].height, 360);
        assert_eq!(variants[0].bandwidth, 128000);
        assert_eq!(
            variants[0].url,
            "https://manifest.googlevideo.com/api/manifest/hls_variant/variant_360.m3u8"
        );
    }

    #[test]
    fn detects_dubbed_vs_original_xtags() {
        assert!(uses_original_audio_track(
            "https://rr1.googlevideo.com/videoplayback?itag=251",
            Some("acont=original")
        ));
        assert!(!uses_original_audio_track(
            "https://rr1.googlevideo.com/videoplayback?itag=251",
            Some("acont=dubbed")
        ));
    }
}
