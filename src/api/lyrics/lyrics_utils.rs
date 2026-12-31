use crate::api::lyrics::{lrc_timing, mlx_json_parser, mlx_parser};
use crate::model::lyrics::{LineAlignment, LyricsTimingKind, MlxDocument, MlxLine};

pub const LINE_SELECTION_LOOK_AHEAD_MS: u64 = 100;
pub const FINAL_DYNAMIC_LINE_DURATION_MS: u64 = 5_000;
const TIME_CAP_MS: u64 = u64::MAX - 2_000;

pub fn encode_uri_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            b' ' => out.push_str("%20"),
            b => {
                use std::fmt::Write;
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

pub fn parse_mlx_document(raw: &str) -> Option<MlxDocument> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('{') {
        mlx_json_parser::parse(trimmed)
    } else {
        mlx_parser::parse(trimmed)
    }
}

/// Parses raw lyrics (MLX, JSON, or plain/LRC fallback) without throwing.
pub fn parse_lyrics(raw: &str, apply_offset: bool) -> Vec<MlxLine> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(doc) = parse_mlx_document(trimmed) {
        let adjusted = if apply_offset {
            let offset = lrc_timing::lrc_offset_ms(trimmed);
            lrc_timing::with_lrc_offset(&doc, offset)
        } else {
            doc
        };
        return adjusted.lines;
    }
    // Plain text fallback
    trimmed
        .lines()
        .map(|line| MlxLine {
            time: 0,
            text: line.trim_end_matches('\r').to_string(),
            ..Default::default()
        })
        .collect()
}

pub fn to_plain_text(lines: &[MlxLine]) -> String {
    let mut out = Vec::new();
    for line in lines {
        if !line.text.is_empty() {
            out.push(line.text.clone());
        }
        if let Some(bg) = &line.background_text {
            if !bg.is_empty() {
                out.push(bg.clone());
            }
        }
    }
    out.join("\n")
}

/// Preserves raw MLX/JSON format when editing and merges missing translations.
pub fn lyrics_for_editing(raw: &str, entries: &[MlxLine]) -> String {
    let trimmed = raw.trim_start();
    if trimmed.starts_with('{') {
        mlx_json_parser::with_translations(raw, entries)
    } else if mlx_parser::is_mlx_format(trimmed) {
        mlx_parser::with_translations(raw, entries)
    } else {
        to_plain_text(entries)
    }
}

pub fn normalize_title_for_match(input: &str) -> String {
    input
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c.is_whitespace() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn is_custom_lyrics_query(
    query_title: &str,
    query_artist: &str,
    track_title: &str,
    track_artist: &str,
) -> bool {
    normalize_title_for_match(query_title) != normalize_title_for_match(track_title)
        || normalize_title_for_match(query_artist) != normalize_title_for_match(track_artist)
}

fn split_artists(raw: &str) -> Vec<String> {
    let mut normalized = raw.to_lowercase();
    for word in [" featuring ", " feat. ", " feat ", " ft. ", " ft ", " with ", " vs. ", " vs ", " and ", " x "] {
        normalized = normalized.replace(word, ",");
    }
    normalized
        .split([',', '&', '+', '/', ';', '、'])
        .map(|part| {
            let trimmed = part.trim();
            trimmed.strip_prefix("the ").unwrap_or(trimmed).trim().to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn levenshtein_similarity(a: &str, b: &str) -> f64 {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let max_len = a_chars.len().max(b_chars.len());
    if max_len == 0 {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    1.0 - (prev[b_chars.len()] as f64 / max_len as f64)
}

fn has_non_extended_latin(s: &str) -> bool {
    s.chars().any(|c| c.is_alphabetic() && (c as u32) > 0x24F)
}

pub fn lyrics_artists_match(query_artist: &str, candidate_artist: &str) -> bool {
    let q_parts = split_artists(query_artist);
    let c_parts = split_artists(candidate_artist);
    if q_parts.is_empty() || c_parts.is_empty() {
        return true;
    }
    if q_parts.iter().any(|p| has_non_extended_latin(p))
        || c_parts.iter().any(|p| has_non_extended_latin(p))
    {
        return true;
    }
    q_parts.iter().any(|qp| {
        c_parts.iter().any(|cp| {
            qp == cp
                || (qp.len() >= 4 && cp.contains(qp.as_str()))
                || (cp.len() >= 4 && qp.contains(cp.as_str()))
                || levenshtein_similarity(qp, cp) >= 0.8
        })
    })
}

pub fn combined_lyrics_offset_ms(song_offset_ms: i64, global_offset_ms: i64) -> i32 {
    song_offset_ms
        .saturating_add(global_offset_ms)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

pub fn lyrics_position_for_offset(position_ms: u64, offset_ms: i32) -> i64 {
    (position_ms as i64).saturating_add(offset_ms as i64)
}

pub fn lyrics_seek_position_for_offset(line_time_ms: u64, offset_ms: i32) -> u64 {
    (line_time_ms as i64)
        .saturating_sub(offset_ms as i64)
        .max(0) as u64
}

pub fn find_current_line_index(lines: &[MlxLine], position_ms: i64) -> isize {
    if lines.is_empty() {
        return -1;
    }
    let adjusted = position_ms.saturating_add(LINE_SELECTION_LOOK_AHEAD_MS as i64);
    if adjusted < lines[0].time as i64 {
        return -1;
    }
    let mut found = 0isize;
    for (idx, line) in lines.iter().enumerate() {
        if (line.time as i64) <= adjusted {
            found = idx as isize;
        } else {
            break;
        }
    }
    found
}

pub fn get_line_end_time(
    lines: &[MlxLine],
    index: usize,
    final_line_duration_ms: u64,
) -> u64 {
    let line = &lines[index];
    let word_end_ms = line
        .words
        .iter()
        .map(|w| (w.end_time.max(0.0) * 1000.0).round() as u64)
        .max();
    let explicit_end = line.end_time.into_iter().chain(word_end_ms).max();
    let end = if let Some(e) = explicit_end {
        e
    } else if let Some(next) = lines.get(index + 1) {
        next.time
    } else {
        line.time.saturating_add(final_line_duration_ms)
    };
    end.min(TIME_CAP_MS)
}

pub fn assign_line_alignments(
    lines: &mut [MlxLine],
    base_alignment: LineAlignment,
) {
    let mut first_singer: Option<String> = None;
    let mut next_toggle = LineAlignment::Start;
    let mut singer_align = std::collections::HashMap::<String, LineAlignment>::new();

    for line in lines.iter_mut() {
        let Some(agent) = line.agent.as_deref() else {
            line.alignment = Some(base_alignment);
            continue;
        };
        let lower = agent.to_ascii_lowercase();
        if lower == "v1000" || lower.starts_with('g') || lower == "group" {
            line.alignment = Some(LineAlignment::Center);
            continue;
        }
        if let Some(&existing) = singer_align.get(agent) {
            line.alignment = Some(existing);
            continue;
        }
        let assigned = if first_singer.is_none() {
            first_singer = Some(agent.to_string());
            if lower == "other" || lower == "v2000" || lower.starts_with('o') {
                next_toggle = LineAlignment::Start;
                LineAlignment::End
            } else {
                next_toggle = LineAlignment::End;
                LineAlignment::Start
            }
        } else {
            let cur = next_toggle;
            next_toggle = if cur == LineAlignment::Start {
                LineAlignment::End
            } else {
                LineAlignment::Start
            };
            cur
        };
        singer_align.insert(agent.to_string(), assigned);
        line.alignment = Some(assigned);
    }

    if singer_align.len() <= 1 {
        for line in lines.iter_mut() {
            if line.alignment != Some(LineAlignment::Center) {
                line.alignment = Some(base_alignment);
            }
        }
        return;
    }

    let non_center: Vec<LineAlignment> = lines
        .iter()
        .filter_map(|l| l.alignment)
        .filter(|&a| a != LineAlignment::Center)
        .collect();
    if !non_center.is_empty() {
        let end_count = non_center.iter().filter(|&&a| a == LineAlignment::End).count();
        if end_count * 100 >= non_center.len() * 85 {
            for line in lines.iter_mut() {
                line.alignment = match line.alignment {
                    Some(LineAlignment::Start) => Some(LineAlignment::End),
                    Some(LineAlignment::End) => Some(LineAlignment::Start),
                    other => other,
                };
            }
        }
    }
}

pub fn lyrics_timing_kind(lines: &[MlxLine]) -> LyricsTimingKind {
    let has_word = lines.iter().any(|line| {
        line.words
            .iter()
            .any(|w| !w.is_line_timed && w.end_time > w.start_time)
    });
    if has_word {
        return LyricsTimingKind::WordSynced;
    }

    let non_empty: Vec<&MlxLine> = lines.iter().filter(|l| !l.text.trim().is_empty()).collect();
    if non_empty.len() == 1 {
        let l = non_empty[0];
        if l.time > 0 || l.end_time.is_some_and(|e| e > 0) {
            return LyricsTimingKind::LineSynced;
        }
    } else if non_empty.len() > 1 {
        let first_t = non_empty[0].time;
        if non_empty.iter().any(|l| l.time != first_t) {
            return LyricsTimingKind::LineSynced;
        }
    }

    LyricsTimingKind::Unsynced
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artist_matching_and_timing_kind() {
        assert!(lyrics_artists_match("Sabrina Carpenter", "Sabrina Carpenter"));
        assert!(lyrics_artists_match("The Chainsmokers feat. Halsey", "Chainsmokers"));
        assert!(lyrics_artists_match("YOASOBI", "夜遊び"));
        assert!(!lyrics_artists_match("Adele", "Drake"));

        let lines = vec![
            MlxLine {
                time: 1000,
                text: "one".into(),
                ..Default::default()
            },
            MlxLine {
                time: 2500,
                text: "two".into(),
                ..Default::default()
            },
        ];
        assert_eq!(lyrics_timing_kind(&lines), LyricsTimingKind::LineSynced);
        assert_eq!(find_current_line_index(&lines, 950), 0); // +100ms look-ahead
        assert_eq!(find_current_line_index(&lines, 500), -1);
    }
}
