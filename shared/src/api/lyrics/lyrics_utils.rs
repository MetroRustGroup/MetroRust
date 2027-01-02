use crate::api::lyrics::{lrc_timing, mlx_json_parser, mlx_parser};
use crate::model::lyrics::{LineAlignment, LyricsTimingKind, MlxDocument, MlxLine};

pub const LINE_SELECTION_LOOK_AHEAD_MS: u64 = 100;
pub const FINAL_DYNAMIC_LINE_DURATION_MS: u64 = 5_000;
const TIME_CAP_MS: u64 = (i64::MAX as u64) - 2_000;
const LAST_LATIN_LETTER: u32 = 0x24F;
const ARTIST_NAME_SIMILARITY: f64 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LyricsAgentType {
    Person,
    Group,
    Other,
}

pub fn encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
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

/// Parses raw lyrics (MLX, JSON, or plain-text fallback) without panicking.
pub fn parse_lyrics(raw: &str, apply_offset: bool) -> Vec<MlxLine> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(mut doc) = parse_mlx_document(trimmed) {
        if apply_offset && !trimmed.starts_with('{') {
            let offset = lrc_timing::lrc_offset_ms(trimmed);
            lrc_timing::apply_lrc_offset(&mut doc, offset);
        }
        return doc.lines;
    }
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
    if lines.is_empty() {
        return String::new();
    }
    let cap: usize = lines
        .iter()
        .map(|l| {
            let bg_len = l
                .background_text
                .as_deref()
                .filter(|bg| !bg.trim().is_empty())
                .map_or(0, |bg| bg.len() + 1);
            l.text.len() + bg_len + 1
        })
        .sum();
    let mut out = String::with_capacity(cap);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&line.text);
        if let Some(bg) = line.background_text.as_deref() {
            if !bg.trim().is_empty() {
                out.push('\n');
                out.push_str(bg);
            }
        }
    }
    out
}

/// Preserves raw MLX/JSON format when editing and merges translations only when lines align.
pub fn lyrics_for_editing(raw: &str, entries: &[MlxLine]) -> String {
    if raw.trim().is_empty() {
        return raw.to_string();
    }
    let trimmed = raw.trim_start();
    // Mirror Kotlin's alignment guard against the unshifted source document.
    let Some(original_doc) = parse_mlx_document(trimmed) else {
        return raw.to_string();
    };
    let original = &original_doc.lines;
    if original.len() != entries.len()
        || original
            .iter()
            .zip(entries.iter())
            .any(|(o, e)| o.text != e.text)
    {
        return raw.to_string();
    }

    if trimmed.starts_with('{') {
        mlx_json_parser::with_translations(raw, entries)
    } else if mlx_parser::is_mlx_format(trimmed) {
        mlx_parser::with_translations(raw, entries)
    } else {
        raw.to_string()
    }
}

/// Single-pass lowercase + punctuation-to-space + whitespace collapse.
pub fn normalize_title_for_match(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pending_space = false;

    for ch in input.chars() {
        if ch.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        } else {
            pending_space = true;
        }
    }
    out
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

#[inline]
fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Matches Kotlin's `ARTIST_SEPARATOR` regex without a regex engine dependency:
/// `\s*(?:,|&|\+|/|;|\bx\b|\band\b|\bfeat\.?|\bft\.?|\bfeaturing\b|\bwith\b|\bvs\.?)\s*`
fn match_artist_separator_at(s: &str, idx: usize, prev_is_word: bool) -> Option<usize> {
    let rest = &s[idx..];
    let first = rest.chars().next()?;
    if matches!(first, ',' | '&' | '+' | '/' | ';') {
        return Some(first.len_utf8());
    }
    if prev_is_word {
        return None;
    }

    // (keyword, has_trailing_dot) — longest match first.
    const KEYWORDS: &[(&str, bool)] = &[
        ("featuring", false),
        ("feat.", true),
        ("feat", false),
        ("with", false),
        ("and", false),
        ("ft.", true),
        ("ft", false),
        ("vs.", true),
        ("vs", false),
        ("x", false),
    ];

    let rest_bytes = rest.as_bytes();
    for &(kw, has_dot) in KEYWORDS {
        let len = kw.len();
        if rest_bytes.len() >= len && rest_bytes[..len].eq_ignore_ascii_case(kw.as_bytes()) {
            let next_is_word = rest[len..].chars().next().is_some_and(is_word_char);
            if has_dot || !next_is_word {
                return Some(len);
            }
        }
    }
    None
}

fn split_artists(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut prev_is_word = false;
    let mut i = 0usize;

    let mut push_part = |slice: &str| {
        let norm = normalize_title_for_match(slice);
        let cleaned = norm.strip_prefix("the ").unwrap_or(&norm).trim();
        if !cleaned.is_empty() && !parts.iter().any(|p: &String| p == cleaned) {
            parts.push(cleaned.to_string());
        }
    };

    while i < raw.len() {
        if let Some(sep_len) = match_artist_separator_at(raw, i, prev_is_word) {
            push_part(&raw[start..i]);
            i += sep_len;
            start = i;
            prev_is_word = false;
        } else if let Some(ch) = raw[i..].chars().next() {
            prev_is_word = is_word_char(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    push_part(&raw[start..]);
    parts
}

fn levenshtein_distance_slice<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let n = short.len();
    if n == 0 {
        return long.len();
    }

    const STACK_CAP: usize = 64;
    let mut stack_buf = [0usize; STACK_CAP];
    let mut heap_buf = Vec::new();
    let row: &mut [usize] = if n < STACK_CAP {
        &mut stack_buf[..=n]
    } else {
        heap_buf.resize(n + 1, 0);
        &mut heap_buf
    };

    for (j, cell) in row.iter_mut().enumerate() {
        *cell = j;
    }

    for (i, lc) in long.iter().enumerate() {
        let mut prev_diag = row[0];
        row[0] = i + 1;
        for (j, sc) in short.iter().enumerate() {
            let saved_up = row[j + 1];
            let cost = usize::from(lc != sc);
            row[j + 1] = (saved_up + 1).min(row[j] + 1).min(prev_diag + cost);
            prev_diag = saved_up;
        }
    }
    row[n]
}

pub fn levenshtein_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    if a.is_ascii() && b.is_ascii() {
        let max_len = a.len().max(b.len());
        if max_len == 0 {
            return 1.0;
        }
        let dist = levenshtein_distance_slice(a.as_bytes(), b.as_bytes());
        return 1.0 - (dist as f64 / max_len as f64);
    }

    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let max_len = a_chars.len().max(b_chars.len());
    if max_len == 0 {
        return 1.0;
    }
    let dist = levenshtein_distance_slice(&a_chars, &b_chars);
    1.0 - (dist as f64 / max_len as f64)
}

#[inline]
fn has_non_extended_latin(s: &str) -> bool {
    s.chars().any(|c| c.is_alphabetic() && (c as u32) > LAST_LATIN_LETTER)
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
        let q_len = qp.chars().count();
        c_parts.iter().any(|cp| {
            if qp == cp {
                return true;
            }
            // Length-difference upper bound: if min/max < 0.8, similarity cannot reach 0.8.
            let c_len = cp.chars().count();
            let (min_l, max_l) = if q_len <= c_len { (q_len, c_len) } else { (c_len, q_len) };
            if min_l * 5 < max_l * 4 {
                return false;
            }
            levenshtein_similarity(qp, cp) >= ARTIST_NAME_SIMILARITY
        })
    })
}

pub fn combined_lyrics_offset_ms(song_offset_ms: i64, global_offset_ms: i64) -> i32 {
    song_offset_ms
        .saturating_add(global_offset_ms)
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

pub fn lyrics_position_for_offset(position_ms: u64, offset_ms: i32) -> i64 {
    i64::try_from(position_ms)
        .unwrap_or(i64::MAX)
        .saturating_add(offset_ms as i64)
}

pub fn lyrics_seek_position_for_offset(line_time_ms: u64, offset_ms: i32) -> u64 {
    if offset_ms >= 0 {
        line_time_ms.saturating_sub(offset_ms as u64)
    } else {
        line_time_ms.saturating_add(offset_ms.unsigned_abs() as u64)
    }
}

/// Returns the index of the active line at `position_ms` (with +100ms look-ahead),
/// or `-1` if before the first line or `lines` is empty.
///
/// Mirrors Kotlin's: first `index` where `lines[index].time >= position + 100` returns `index - 1`.
pub fn find_current_line_index(lines: &[MlxLine], position_ms: i64) -> isize {
    if lines.is_empty() {
        return -1;
    }
    let adjusted = position_ms.saturating_add(LINE_SELECTION_LOOK_AHEAD_MS as i64);
    if adjusted <= 0 {
        return -1;
    }
    let target = adjusted as u64;
    let first_ge = lines.partition_point(|line| line.time < target);
    first_ge as isize - 1
}

/// Kotlin 1:1 signature: computes end time for a single entry with optional `final_line_duration_ms`.
pub fn get_line_end_time_for_entry(
    line: &MlxLine,
    next_line: Option<&MlxLine>,
    final_line_duration_ms: Option<u64>,
) -> u64 {
    let words_end = line.words.iter().fold(None::<u64>, |acc, w| {
        let secs = if w.end_time.is_finite() && w.end_time > 0.0 {
            w.end_time
        } else {
            0.0
        };
        let ms = (secs * 1000.0).trunc().min(TIME_CAP_MS as f64) as u64;
        Some(acc.map_or(ms, |a| a.max(ms)))
    });

    let end = match (line.end_time, words_end) {
        (Some(e), Some(w)) => e.max(w),
        (Some(e), None) => e,
        (None, Some(w)) => w,
        (None, None) => match next_line {
            Some(next) => next.time,
            None => match final_line_duration_ms {
                Some(dur) => line.time.saturating_add(dur),
                None => TIME_CAP_MS,
            },
        },
    };
    end.min(TIME_CAP_MS)
}

pub fn get_line_end_time(
    lines: &[MlxLine],
    index: usize,
    final_line_duration_ms: u64,
) -> u64 {
    let Some(line) = lines.get(index) else {
        return TIME_CAP_MS;
    };
    get_line_end_time_for_entry(line, lines.get(index + 1), Some(final_line_duration_ms))
}

pub fn text_alignment(lyrics_text_position: &str) -> LineAlignment {
    if lyrics_text_position.eq_ignore_ascii_case("LEFT") {
        LineAlignment::Start
    } else if lyrics_text_position.eq_ignore_ascii_case("RIGHT") {
        LineAlignment::End
    } else {
        LineAlignment::Center
    }
}

/// Full 1:1 port of Kotlin's `assignLineAlignments` with zero heap allocations.
pub fn assign_line_alignments_with_options<F>(
    lines: &mut [MlxLine],
    agent_type_of: F,
    respect_agent_positioning: bool,
    base_alignment: LineAlignment,
) where
    F: Fn(&str) -> Option<LyricsAgentType>,
{
    let mut current_side_is_left = true;
    let mut last_person_idx: Option<usize> = None;
    let mut multiple_singers = false;
    let mut right_count = 0usize;
    let mut total_count = 0usize;

    for i in 0..lines.len() {
        let align = if let Some(singer_id) = lines[i].agent.as_deref() {
            let kind = agent_type_of(singer_id).unwrap_or_else(|| {
                if singer_id == "v1000" || singer_id.starts_with('g') {
                    LyricsAgentType::Group
                } else if singer_id == "v2000" || singer_id.starts_with('o') {
                    LyricsAgentType::Other
                } else {
                    LyricsAgentType::Person
                }
            });

            match kind {
                LyricsAgentType::Group => LineAlignment::Center,
                _ if !respect_agent_positioning => base_alignment,
                _ => {
                    match last_person_idx {
                        None => {
                            current_side_is_left = kind != LyricsAgentType::Other;
                        }
                        Some(prev_idx) => {
                            if lines[prev_idx].agent.as_deref() != Some(singer_id) {
                                multiple_singers = true;
                                current_side_is_left = !current_side_is_left;
                            }
                        }
                    }
                    last_person_idx = Some(i);
                    if current_side_is_left {
                        LineAlignment::Start
                    } else {
                        LineAlignment::End
                    }
                }
            }
        } else {
            base_alignment
        };

        if lines[i].agent.is_some() && align != LineAlignment::Center {
            total_count += 1;
            if align == LineAlignment::End {
                right_count += 1;
            }
        }
        lines[i].alignment = Some(align);
    }

    if respect_agent_positioning
        && total_count > 0
        && (!multiple_singers || (right_count as f32 / total_count as f32) >= 0.85_f32)
    {
        for line in lines.iter_mut() {
            if line.agent.is_none() {
                continue;
            }
            line.alignment = match line.alignment {
                Some(LineAlignment::Start) => Some(if multiple_singers {
                    LineAlignment::End
                } else {
                    base_alignment
                }),
                Some(LineAlignment::End) => Some(if multiple_singers {
                    LineAlignment::Start
                } else {
                    base_alignment
                }),
                other => other,
            };
        }
    }
}

pub fn assign_line_alignments(lines: &mut [MlxLine], base_alignment: LineAlignment) {
    assign_line_alignments_with_options(lines, |_| None, true, base_alignment);
}

pub fn has_playback_timing(lines: &[MlxLine]) -> bool {
    lyrics_timing_kind(lines) != LyricsTimingKind::Unsynced
}

pub fn lyrics_timing_kind(lines: &[MlxLine]) -> LyricsTimingKind {
    if lines.iter().any(|line| {
        line.words
            .iter()
            .any(|w| !w.is_line_timed && w.end_time > w.start_time)
    }) {
        return LyricsTimingKind::WordSynced;
    }

    let mut first_time: Option<u64> = None;
    let mut non_empty_count = 0usize;
    let mut single_has_timing = false;

    for line in lines {
        let is_meaningful = !line.text.trim().is_empty()
            || line
                .background_text
                .as_deref()
                .is_some_and(|bg| !bg.trim().is_empty())
            || !line.words.is_empty();
        if !is_meaningful {
            continue;
        }
        non_empty_count += 1;
        match first_time {
            None => {
                first_time = Some(line.time);
                single_has_timing = line.time > 0 || line.end_time.unwrap_or(0) > 0;
            }
            Some(ft) => {
                if line.time != ft {
                    return LyricsTimingKind::LineSynced;
                }
            }
        }
    }

    if non_empty_count == 1 && single_has_timing {
        LyricsTimingKind::LineSynced
    } else {
        LyricsTimingKind::Unsynced
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::lyrics::MlxWord;

    #[test]
    fn artist_matching_parity() {
        assert!(lyrics_artists_match("Sabrina Carpenter", "Sabrina Carpenter"));
        assert!(lyrics_artists_match("The Chainsmokers feat. Halsey", "Chainsmokers"));
        assert!(lyrics_artists_match("Artist (feat.Guest)", "Guest"));
        assert!(lyrics_artists_match("YOASOBI", "夜遊び"));
        assert!(!lyrics_artists_match("Adele", "Drake"));
        // Must NOT false-match via substring shortcut.
        assert!(!lyrics_artists_match("John", "Elton John"));
        assert!(!lyrics_artists_match("The Features", "ures"));
    }

    #[test]
    fn find_current_line_index_exact_boundary() {
        let lines = vec![
            MlxLine { time: 1000, text: "one".into(), ..Default::default() },
            MlxLine { time: 2500, text: "two".into(), ..Default::default() },
        ];
        assert_eq!(find_current_line_index(&lines, 500), -1);
        // Exact boundary: 900 + 100 == 1000 -> Kotlin returns index - 1 == -1.
        assert_eq!(find_current_line_index(&lines, 900), -1);
        assert_eq!(find_current_line_index(&lines, 901), 0);
        assert_eq!(find_current_line_index(&lines, 950), 0);
        assert_eq!(find_current_line_index(&lines, 2400), 0);
        assert_eq!(find_current_line_index(&lines, 2401), 1);
    }

    #[test]
    fn to_plain_text_preserves_empty_and_skips_blank_bg() {
        let lines = vec![
            MlxLine {
                text: "line 1".into(),
                background_text: Some("   ".into()),
                ..Default::default()
            },
            MlxLine {
                text: "".into(),
                ..Default::default()
            },
            MlxLine {
                text: "line 2".into(),
                background_text: Some("(bg)".into()),
                ..Default::default()
            },
        ];
        assert_eq!(to_plain_text(&lines), "line 1\n\nline 2\n(bg)");
    }

    #[test]
    fn assign_line_alignments_toggles_and_preserves_agentless() {
        let mut lines = vec![
            MlxLine { agent: Some("v1".into()), ..Default::default() },
            MlxLine { agent: Some("v2".into()), ..Default::default() },
            MlxLine { agent: Some("v3".into()), ..Default::default() },
            MlxLine { agent: Some("v1".into()), ..Default::default() },
            MlxLine { agent: None, ..Default::default() },
        ];
        assign_line_alignments(&mut lines, LineAlignment::End);
        assert_eq!(lines[0].alignment, Some(LineAlignment::Start));
        assert_eq!(lines[1].alignment, Some(LineAlignment::End));
        assert_eq!(lines[2].alignment, Some(LineAlignment::Start));
        // Kotlin toggles on singer change (v3 -> v1), giving End, not Start.
        assert_eq!(lines[3].alignment, Some(LineAlignment::End));
        // Agentless line stays base_alignment.
        assert_eq!(lines[4].alignment, Some(LineAlignment::End));
    }

    #[test]
    fn timing_kind_includes_bg_and_words() {
        let lines = vec![
            MlxLine {
                time: 0,
                text: "".into(),
                background_text: Some("ooh".into()),
                ..Default::default()
            },
            MlxLine {
                time: 2000,
                text: "yeah".into(),
                ..Default::default()
            },
        ];
        assert_eq!(lyrics_timing_kind(&lines), LyricsTimingKind::LineSynced);
        assert!(has_playback_timing(&lines));

        let word_lines = vec![MlxLine {
            time: 1000,
            text: "hi".into(),
            words: vec![MlxWord {
                text: "hi".into(),
                start_time: 1.0,
                end_time: 1.5,
                ..Default::default()
            }],
            ..Default::default()
        }];
        assert_eq!(lyrics_timing_kind(&word_lines), LyricsTimingKind::WordSynced);
    }

    #[test]
    fn get_line_end_time_truncates_like_kotlin() {
        let lines = vec![MlxLine {
            time: 1000,
            words: vec![MlxWord {
                text: "w".into(),
                start_time: 1.0,
                end_time: 1.9999,
                ..Default::default()
            }],
            ..Default::default()
        }];
        // (1.9999 * 1000.0).toLong() == 1999 in Kotlin.
        assert_eq!(get_line_end_time(&lines, 0, FINAL_DYNAMIC_LINE_DURATION_MS), 1999);
    }
}