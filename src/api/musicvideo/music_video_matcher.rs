use crate::model::models::{SongItem, YTItem};

pub struct MusicVideoMatcher;

impl MusicVideoMatcher {
    pub fn find_best_match(track: &SongItem, candidates: &[YTItem]) -> Option<SongItem> {
        let target_title = normalize_title(&track.title);
        let target_artist = normalize_name(&track.artist);
        let mut best: Option<(i32, SongItem)> = None;

        for item in candidates {
            let YTItem::Song(candidate) = item else {
                continue;
            };
            if !candidate.is_video_song() || candidate.id == track.id {
                continue;
            }
            if !durations_compatible(track.duration_seconds, candidate.duration_seconds) {
                continue;
            }
            let cand_title = normalize_title(&candidate.title);
            if cand_title.is_empty() || !cand_title.contains(&target_title) {
                continue;
            }
            let mut score = if cand_title == target_title { 50 } else { 25 };
            if candidate.is_official_music_video() {
                score += 30;
            }
            let cand_artist = normalize_name(&candidate.artist);
            if !target_artist.is_empty()
                && (cand_artist.contains(&target_artist) || cand_title.contains(&target_artist))
            {
                score += 20;
            }
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, candidate.clone()));
            }
        }

        best.map(|(_, s)| s)
    }

    pub fn find_best_track_match(video: &SongItem, candidates: &[YTItem]) -> Option<SongItem> {
        if video.is_live() {
            return None;
        }
        let target_title = normalize_title(&video.title);
        let target_artist = normalize_name(&video.artist);
        let mut best: Option<(i32, SongItem)> = None;

        for item in candidates {
            let YTItem::Song(candidate) = item else {
                continue;
            };
            if candidate.is_video_song() || candidate.id == video.id {
                continue;
            }
            if !durations_compatible(video.duration_seconds, candidate.duration_seconds) {
                continue;
            }
            let cand_title = normalize_title(&candidate.title);
            if cand_title != target_title {
                continue;
            }
            let cand_artist = normalize_name(&candidate.artist);
            let mut score = 40;
            if !target_artist.is_empty() && cand_artist.contains(&target_artist) {
                score += 30;
            }
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, candidate.clone()));
            }
        }

        best.map(|(_, s)| s)
    }
}

fn durations_compatible(a: Option<u64>, b: Option<u64>) -> bool {
    match (a, b) {
        (Some(da), Some(db)) if da > 0 && db > 0 => da.abs_diff(db) <= 30,
        _ => true,
    }
}

fn normalize_title(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let cleaned = lower
        .replace("(official music video)", "")
        .replace("(official video)", "")
        .replace("[official music video]", "")
        .replace("[official video]", "")
        .replace("official music video", "")
        .replace("official video", "");
    cleaned
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_name(raw: &str) -> String {
    raw.to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
