use crate::model::lyrics::{MlxDocument, MlxWord};

#[inline]
fn trim_start_ascii_hspace(mut bytes: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = bytes.split_first() {
        if b == b' ' || b == b'\t' {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

#[inline]
fn trim_end_ascii_hspace(mut bytes: &[u8]) -> &[u8] {
    while let Some((&b, rest)) = bytes.split_last() {
        if b == b' ' || b == b'\t' {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

/// Matches a single line against Kotlin's:
/// `^[ \t]*\[offset:[ \t]*([+-]?\d+)[ \t]*][ \t]*\r?$` (ASCII case-insensitive).
///
/// Returns:
/// - `Some(offset)` if the line syntactically matches (returning `Some(0)` on `i64` overflow,
///   matching Kotlin's `.lastOrNull()?.toLongOrNull() ?: 0L`).
/// - `None` if the line does not match.
#[inline]
fn parse_offset_line(line: &[u8]) -> Option<i64> {
    let start_trimmed = trim_start_ascii_hspace(line);

    // Fast reject: minimum valid tag is "[offset:0]" (10 bytes).
    if start_trimmed.len() < 10
        || start_trimmed[0] != b'['
        || !start_trimmed[1..8].eq_ignore_ascii_case(b"offset:")
    {
        return None;
    }

    let trimmed = trim_end_ascii_hspace(start_trimmed);
    if trimmed.len() < 10 || *trimmed.last()? != b']' {
        return None;
    }

    let val = trim_end_ascii_hspace(trim_start_ascii_hspace(&trimmed[8..trimmed.len() - 1]));
    let digits = match val.first()? {
        b'+' | b'-' => &val[1..],
        _ => val,
    };

    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }

    // `val` is guaranteed valid ASCII (`[+-]?[0-9]+`).
    // Overflow yields `Some(0)` to match Kotlin's `.lastOrNull()?.toLongOrNull() ?: 0L`.
    let parsed = std::str::from_utf8(val)
        .ok()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    Some(parsed)
}

/// Parses standalone `[offset: ±ms]` tags from LRC text, taking the last matching occurrence.
pub fn lrc_offset_ms(raw: &str) -> i64 {
    // Scan from the end so we stop immediately on the last valid tag.
    // Splitting on both `\n` and `\r` mirrors JVM `RegexOption.MULTILINE` line boundaries
    // across `\n`, `\r\n`, and lone `\r`.
    for line in raw.as_bytes().rsplit(|&b| b == b'\n' || b == b'\r') {
        if let Some(offset) = parse_offset_line(line) {
            return offset;
        }
    }
    0
}

#[inline]
fn shift_ms(time_ms: u64, offset_ms: i64) -> u64 {
    if offset_ms >= 0 {
        time_ms.saturating_add(offset_ms as u64)
    } else {
        time_ms.saturating_sub(offset_ms.unsigned_abs())
    }
}

#[inline]
fn shift_words_in_place(words: &mut [MlxWord], offset_secs: f64) {
    for w in words {
        w.start_time = (w.start_time + offset_secs).max(0.0);
        w.end_time = (w.end_time + offset_secs).max(0.0);
    }
}

/// Applies an LRC millisecond offset in place across an `MlxDocument` with zero allocations.
///
/// Lines with `end_time.is_none() && words.is_empty() && time == 0` are preserved untouched.
pub fn apply_lrc_offset(doc: &mut MlxDocument, offset_ms: i64) {
    if offset_ms == 0 {
        return;
    }

    let offset_secs = offset_ms as f64 / 1000.0;

    for line in &mut doc.lines {
        if line.end_time.is_none() && line.words.is_empty() && line.time == 0 {
            continue;
        }

        line.time = shift_ms(line.time, offset_ms);
        if let Some(end_t) = line.end_time {
            line.end_time = Some(shift_ms(end_t, offset_ms));
        }
        shift_words_in_place(&mut line.words, offset_secs);
        shift_words_in_place(&mut line.romanized_words, offset_secs);
        // Rust model extension: keep background vocals synced when the line is shifted.
        // Remove this line if strict exclusion of `background_words` is desired.
        shift_words_in_place(&mut line.background_words, offset_secs);
    }

    for part in &mut doc.song_parts {
        part.start_ms = shift_ms(part.start_ms, offset_ms);
        // Note: Kotlin's `endMs` is nullable (`Long?`). If `MlxSongPart::end_ms` is updated
        // to `Option<u64>`, change this to `part.end_ms = part.end_ms.map(|t| shift_ms(t, offset_ms));`.
        part.end_ms = shift_ms(part.end_ms, offset_ms);
    }
}

/// Returns a cloned `MlxDocument` with an LRC millisecond offset applied.
///
/// Prefer [`apply_lrc_offset`] when you already own the document to avoid cloning.
pub fn with_lrc_offset(doc: &MlxDocument, offset_ms: i64) -> MlxDocument {
    let mut out = doc.clone();
    apply_lrc_offset(&mut out, offset_ms);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::lyrics::{MlxLine, MlxSongPart};

    #[test]
    fn lrc_offset_uses_last_standalone_tag() {
        let lrc = "  \t[offset: +250] \t\r\n[00:01.00] hi\n[OFFSET:\t-500 ]\n";
        assert_eq!(lrc_offset_ms(lrc), -500);
        assert_eq!(lrc_offset_ms("[00:01.00] no offset"), 0);
    }

    #[test]
    fn lrc_offset_rejects_inline_and_malformed_tags() {
        assert_eq!(lrc_offset_ms("[00:01.00] lyric [offset: 500]"), 0);
        assert_eq!(lrc_offset_ms("[ar:Artist][offset: 500]"), 0);
        assert_eq!(lrc_offset_ms("[offset: 500] trailing"), 0);
        assert_eq!(lrc_offset_ms("[ offset: 500]"), 0);
        assert_eq!(lrc_offset_ms("[offset : 500]"), 0);
        assert_eq!(lrc_offset_ms("\u{00A0}[offset: 500]"), 0);
        assert_eq!(lrc_offset_ms("[offset:\u{00A0}500]"), 0);
        assert_eq!(lrc_offset_ms("[offset: +]"), 0);
        assert_eq!(lrc_offset_ms("[offset: --10]"), 0);
    }

    #[test]
    fn lrc_offset_matches_kotlin_overflow_and_invalid_rules() {
        // Non-matching tag after valid tag is ignored (regex doesn't match it).
        assert_eq!(lrc_offset_ms("[offset: 100]\n[offset: nope]"), 100);
        // Overflowing numeric tag DOES match regex and becomes lastOrNull() -> toLongOrNull() ?: 0L.
        assert_eq!(
            lrc_offset_ms("[offset: 100]\n[offset: 99999999999999999999999999]"),
            0
        );
        // Extreme i64 boundaries parse cleanly.
        assert_eq!(lrc_offset_ms("[offset: -9223372036854775808]"), i64::MIN);
        assert_eq!(lrc_offset_ms("[offset: 9223372036854775807]"), i64::MAX);
        // Classic CR-only line endings.
        assert_eq!(lrc_offset_ms("[offset: 100]\r[offset: 250]\r"), 250);
    }

    #[test]
    fn with_lrc_offset_clamps_and_handles_zero_time_parity() {
        let doc = MlxDocument {
            lines: vec![
                // Unsynced / metadata line: time == 0, end_time == None, words empty -> untouched.
                MlxLine {
                    time: 0,
                    end_time: None,
                    text: "meta".into(),
                    romanized_words: vec![MlxWord {
                        text: "meta".into(),
                        start_time: 1.0,
                        end_time: 2.0,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                // Real lyric starting at 00:00.00 with words/end_time -> MUST shift time too.
                MlxLine {
                    time: 0,
                    end_time: Some(1500),
                    text: "intro".into(),
                    words: vec![MlxWord {
                        text: "intro".into(),
                        start_time: 0.0,
                        end_time: 1.5,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                // Standard line.
                MlxLine {
                    time: 1000,
                    end_time: Some(2500),
                    text: "line".into(),
                    words: vec![MlxWord {
                        text: "line".into(),
                        start_time: 1.0,
                        end_time: 2.5,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            song_parts: vec![MlxSongPart {
                name: "Verse".into(),
                start_ms: 1000,
                end_ms: 2500,
            }],
            ..Default::default()
        };

        // Positive shift verifies time == 0 synced line shifts properly while metadata line stays untouched.
        let pos = with_lrc_offset(&doc, 500);
        assert_eq!(pos.lines[0].time, 0);
        assert!((pos.lines[0].romanized_words[0].start_time - 1.0).abs() < 1e-9);
        assert_eq!(pos.lines[1].time, 500);
        assert_eq!(pos.lines[1].end_time, Some(2000));
        assert!((pos.lines[1].words[0].start_time - 0.5).abs() < 1e-9);

        // Negative shift clamps at zero without underflow.
        let neg = with_lrc_offset(&doc, -1500);
        assert_eq!(neg.lines[0].time, 0);
        assert_eq!(neg.lines[2].time, 0);
        assert_eq!(neg.lines[2].end_time, Some(1000));
        assert_eq!(neg.lines[2].words[0].start_time, 0.0);
        assert!((neg.lines[2].words[0].end_time - 1.0).abs() < 1e-6);
        assert_eq!(neg.song_parts[0].start_ms, 0);
        assert_eq!(neg.song_parts[0].end_ms, 1000);

        // Extreme negative offset (i64::MIN) does not panic or overflow.
        let extreme = with_lrc_offset(&doc, i64::MIN);
        assert_eq!(extreme.lines[2].time, 0);
        assert_eq!(extreme.song_parts[0].start_ms, 0);
    }
}