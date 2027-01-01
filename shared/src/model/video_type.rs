#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MusicVideoType {
    Omv,
    Ugc,
    Video,
    Live,
    Atv,
    PodcastEpisode,
    Unknown,
}

const OMV_MARKERS: &[&str] = &["OMV", "OFFICIAL_SOURCE_MUSIC_VIDEO", "OFFICIAL_SOURCE"];
const UGC_MARKERS: &[&str] = &["UGC", "USER_GENERATED"];
const VIDEO_MARKERS: &[&str] = &["VIDEO", "VIDEOS"];
const LIVE_MARKERS: &[&str] = &["LIVE"];
const ATV_MARKERS: &[&str] = &["ATV"];
const PODCAST_MARKERS: &[&str] = &["PODCAST_EPISODE", "PODCAST"];

pub fn parse_music_video_type(raw: Option<&str>) -> MusicVideoType {
    let upper = raw.unwrap_or("").trim().to_ascii_uppercase();
    if upper.is_empty() {
        return MusicVideoType::Unknown;
    }
    let normalized = upper.strip_prefix("MUSIC_VIDEO_TYPE_").unwrap_or(&upper);
    if OMV_MARKERS.iter().any(|m| normalized.contains(m)) {
        MusicVideoType::Omv
    } else if UGC_MARKERS.iter().any(|m| normalized.contains(m)) {
        MusicVideoType::Ugc
    } else if ATV_MARKERS.iter().any(|m| normalized.contains(m)) {
        MusicVideoType::Atv
    } else if PODCAST_MARKERS.iter().any(|m| normalized.contains(m)) {
        MusicVideoType::PodcastEpisode
    } else if LIVE_MARKERS.iter().any(|m| normalized.contains(m)) {
        MusicVideoType::Live
    } else if VIDEO_MARKERS.iter().any(|m| normalized.contains(m)) {
        MusicVideoType::Video
    } else {
        MusicVideoType::Unknown
    }
}

pub fn is_video_type(raw: Option<&str>) -> bool {
    matches!(
        parse_music_video_type(raw),
        MusicVideoType::Omv | MusicVideoType::Ugc | MusicVideoType::Video | MusicVideoType::Live
    )
}

pub fn is_live_type(raw: Option<&str>) -> bool {
    parse_music_video_type(raw) == MusicVideoType::Live
}

pub fn is_official_video_type(raw: Option<&str>) -> bool {
    parse_music_video_type(raw) == MusicVideoType::Omv
}

pub fn is_uploaded_type(raw: Option<&str>) -> bool {
    raw.map(|s| s.trim().eq_ignore_ascii_case("MUSIC_VIDEO_TYPE_PRIVATELY_OWNED_TRACK"))
        .unwrap_or(false)
}
