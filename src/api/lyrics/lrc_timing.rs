use crate::model::lyrics::{MlxDocument, MlxWord};

/// Parses `[offset: ±ms]` tags from LRC text, taking the last valid occurrence.
pub fn lrc_offset_ms(raw: &str) -> i64 {
    let mut last_offset = 0i64;
    for raw_line in raw.lines() {
        let line = raw_line.trim_end_matches('\r').trim();
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'[' {
                if let Some(rel_end) = line[i + 1..].find(']') {
                    let tag = line[i + 1..i + 1 + rel_end].trim();
                    if let Some((key, val)) = tag.split_once(':') {
                        if key.trim().eq_ignore_ascii_case("offset") {
                            if let Ok(parsed) = val.trim().parse::<i64>() {
                                last_offset = parsed;
                            }
                        }
                    }
                    i += 1 + rel_end + 1;
                    continue;
                }
            }
            i += 1;
        }
    }
    last_offset
}

fn shift_ms(time_ms: u64, offset_ms: i64) -> u64 {
    if offset_ms >= 0 {
        time_ms.saturating_add(offset_ms as u64)
    } else {
        time_ms.saturating_sub(offset_ms.unsigned_abs())
    }
}

fn shift_words(words: &[MlxWord], offset_secs: f64) -> Vec<MlxWord> {
    words
        .iter()
        .map(|w| {
            let mut nw = w.clone();
            nw.start_time = (nw.start_time + offset_secs).max(0.0);
            nw.end_time = (nw.end_time + offset_secs).max(0.0);
            nw
        })
        .collect()
}

/// Applies an LRC millisecond offset across an `MlxDocument`.
///
/// Lines at `time == 0`, missing `end_time`, and empty word lists are preserved untouched.
pub fn with_lrc_offset(doc: &MlxDocument, offset_ms: i64) -> MlxDocument {
    if offset_ms == 0 {
        return doc.clone();
    }

    let offset_secs = offset_ms as f64 / 1000.0;
    let mut out = doc.clone();

    for line in &mut out.lines {
        if line.time > 0 {
            line.time = shift_ms(line.time, offset_ms);
        }
        if let Some(end_t) = line.end_time {
            line.end_time = Some(shift_ms(end_t, offset_ms));
        }
        if !line.words.is_empty() {
            line.words = shift_words(&line.words, offset_secs);
        }
        if !line.romanized_words.is_empty() {
            line.romanized_words = shift_words(&line.romanized_words, offset_secs);
        }
        if !line.background_words.is_empty() {
            line.background_words = shift_words(&line.background_words, offset_secs);
        }
    }

    for part in &mut out.song_parts {
        part.start_ms = shift_ms(part.start_ms, offset_ms);
        part.end_ms = shift_ms(part.end_ms, offset_ms);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::lyrics::{MlxLine, MlxSongPart};

    #[test]
    fn lrc_offset_uses_last_tag() {
        let lrc = "[offset: 250]\r\n[00:01.00] hi\n[OFFSET:-500]\n";
        assert_eq!(lrc_offset_ms(lrc), -500);
        assert_eq!(lrc_offset_ms("[00:01.00] no offset"), 0);
    }

    #[test]
    fn with_lrc_offset_clamps_and_skips_zero_time() {
        let doc = MlxDocument {
            lines: vec![
                MlxLine {
                    time: 0,
                    end_time: None,
                    text: "meta".into(),
                    ..Default::default()
                },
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

        let shifted = with_lrc_offset(&doc, -1500);
        assert_eq!(shifted.lines[0].time, 0);
        assert_eq!(shifted.lines[1].time, 0);
        assert_eq!(shifted.lines[1].end_time, Some(1000));
        assert_eq!(shifted.lines[1].words[0].start_time, 0.0);
        assert!((shifted.lines[1].words[0].end_time - 1.0).abs() < 1e-6);
        assert_eq!(shifted.song_parts[0].start_ms, 0);
        assert_eq!(shifted.song_parts[0].end_ms, 1000);
    }
}
