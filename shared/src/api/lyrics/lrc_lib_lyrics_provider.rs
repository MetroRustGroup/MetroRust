use crate::api::lyrics::ku_gou_lyrics_provider::lrc_to_mlx;
use crate::api::lyrics::lyrics_error::LyricsError;
use crate::api::lyrics::lyrics_response::{DEFAULT_LYRICS_MAX_BYTES, read_lyrics_text};
use crate::api::lyrics::lyrics_utils::{
    encode_uri_component, lyrics_artists_match, lyrics_timing_kind, normalize_title_for_match,
};
use crate::api::lyrics::mlx_parser;
use crate::model::lyrics::{
    LyricsProviderKind, LyricsResult, LyricsTimingKind, MlxDocument, MlxLine, MlxMetadata,
    MlxWord,
};
use crate::network::http_client_provider::HttpClientProvider;
use serde::Deserialize;

const DURATION_TOLERANCE_MS: i64 = 10_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibSearchItem {
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    artist_name: String,
    album_name: Option<String>,
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
    lyricsfile: Option<String>,
    #[serde(default)]
    has_word_sync: bool,
}

#[derive(Default)]
struct YamlWord {
    text: String,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
}

#[derive(Default)]
struct YamlLine {
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    text: Option<String>,
    words: Vec<YamlWord>,
}

fn unquote_yaml(s: &str) -> String {
    let t = s.trim();
    if (t.starts_with('"') && t.ends_with('"') && t.len() >= 2)
        || (t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2)
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn parse_yaml_line_kv(kv: &str, line: &mut YamlLine, in_words: &mut bool) {
    let Some((k, v)) = kv.split_once(':') else {
        return;
    };
    let key = k.trim();
    let val = v.trim();
    match key {
        "start_ms" => line.start_ms = val.parse::<u64>().ok(),
        "end_ms" => line.end_ms = val.parse::<u64>().ok(),
        "text" => line.text = Some(unquote_yaml(val)),
        "words" => *in_words = true,
        _ => {}
    }
}

fn parse_yaml_word_kv(kv: &str, word: &mut YamlWord) {
    let Some((k, v)) = kv.split_once(':') else {
        return;
    };
    let key = k.trim();
    let val = v.trim();
    match key {
        "text" => word.text = unquote_yaml(val),
        "start_ms" => word.start_ms = val.parse::<u64>().ok(),
        "end_ms" => word.end_ms = val.parse::<u64>().ok(),
        _ => {}
    }
}

/// Converts LRCLIB's draft YAML `lyricsfile` format into an `MlxDocument`.
pub fn lyricsfile_to_mlx(
    yaml: &str,
    title: Option<&str>,
    artist: Option<&str>,
) -> Option<MlxDocument> {
    let mut version: Option<String> = None;
    let mut instrumental = false;
    let mut raw_lines: Vec<YamlLine> = Vec::new();
    let mut cur_line: Option<YamlLine> = None;
    let mut cur_word: Option<YamlWord> = None;
    let mut in_lines = false;
    let mut in_words = false;
    let mut in_metadata = false;

    let flush_word = |cl: &mut Option<YamlLine>, cw: &mut Option<YamlWord>| {
        if let (Some(line), Some(word)) = (cl.as_mut(), cw.take()) {
            line.words.push(word);
        }
    };
    let flush_line =
        |cl: &mut Option<YamlLine>, cw: &mut Option<YamlWord>, out: &mut Vec<YamlLine>| {
            flush_word(cl, cw);
            if let Some(line) = cl.take() {
                out.push(line);
            }
        };

    for raw in yaml.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw.len() - raw.trim_start().len();
        if indent == 0 {
            flush_line(&mut cur_line, &mut cur_word, &mut raw_lines);
            in_lines = trimmed == "lines:";
            in_metadata = trimmed == "metadata:";
            in_words = false;
            if let Some(v) = trimmed.strip_prefix("version:") {
                version = Some(unquote_yaml(v));
            }
            continue;
        }

        if in_metadata {
            if let Some(val) = trimmed.strip_prefix("instrumental:") {
                instrumental = val.trim().eq_ignore_ascii_case("true");
            }
            continue;
        }

        if !in_lines {
            continue;
        }

        if let Some(after_dash) = trimmed.strip_prefix("- ") {
            if indent <= 4 && !in_words {
                flush_line(&mut cur_line, &mut cur_word, &mut raw_lines);
                let mut yl = YamlLine::default();
                in_words = false;
                parse_yaml_line_kv(after_dash, &mut yl, &mut in_words);
                cur_line = Some(yl);
                continue;
            }
            if in_words {
                flush_word(&mut cur_line, &mut cur_word);
                let mut yw = YamlWord::default();
                parse_yaml_word_kv(after_dash, &mut yw);
                cur_word = Some(yw);
                continue;
            }
        }

        if in_words {
            if let Some(cw) = cur_word.as_mut() {
                parse_yaml_word_kv(trimmed, cw);
                continue;
            }
        }

        if let Some(cl) = cur_line.as_mut() {
            if trimmed == "words:" {
                in_words = true;
            } else {
                in_words = false;
                parse_yaml_line_kv(trimmed, cl, &mut in_words);
            }
        }
    }
    flush_line(&mut cur_line, &mut cur_word, &mut raw_lines);

    if version.as_deref() != Some("1.0") || instrumental {
        return None;
    }

    let mut lines = Vec::new();
    for rl in raw_lines {
        let start_ms = rl.start_ms.unwrap_or(0);
        let line_end = rl.end_ms;
        let mut words: Vec<MlxWord> = Vec::new();
        let mut assembled = String::new();

        for (idx, rw) in rl.words.iter().enumerate() {
            if rw.text.trim().is_empty() {
                if let Some(prev) = words.last_mut() {
                    prev.has_trailing_space = true;
                }
                continue;
            }
            if rw.text.chars().next().is_some_and(char::is_whitespace) {
                if let Some(prev) = words.last_mut() {
                    prev.has_trailing_space = true;
                }
            }
            let word_start_ms = rw.start_ms.unwrap_or(start_ms);
            let next_start_ms = rl.words.get(idx + 1).and_then(|nw| nw.start_ms);
            let word_end_ms = rw
                .end_ms
                .or(next_start_ms)
                .or(line_end)
                .unwrap_or_else(|| word_start_ms.saturating_add(500));

            let has_trailing_ws = rw.text.chars().last().is_some_and(char::is_whitespace);
            let clean_text = rw.text.trim().to_string();
            if !assembled.is_empty() && words.last().is_some_and(|w| w.has_trailing_space) {
                assembled.push(' ');
            }
            assembled.push_str(&clean_text);
            words.push(MlxWord {
                text: clean_text,
                start_time: word_start_ms as f64 / 1000.0,
                end_time: word_end_ms.max(word_start_ms) as f64 / 1000.0,
                is_line_timed: false,
                has_trailing_space: has_trailing_ws,
            });
        }

        let text = rl
            .text
            .filter(|t| !t.trim().is_empty())
            .unwrap_or(assembled);
        if text.trim().is_empty() {
            continue;
        }
        lines.push(MlxLine {
            time: start_ms,
            end_time: line_end,
            text,
            words,
            ..Default::default()
        });
    }

    if lines.is_empty() {
        return None;
    }
    lines.sort_by_key(|l| l.time);

    let doc = MlxDocument {
        version: "1.0".to_string(),
        lines,
        source: Some("LRCLIB".to_string()),
        metadata: MlxMetadata {
            title: title.map(ToString::to_string),
            artist: artist.map(ToString::to_string),
            ..Default::default()
        },
        ..Default::default()
    };
    let serialized = mlx_parser::serialize(&doc);
    if !mlx_parser::is_mlx_format(&serialized) {
        return None;
    }
    Some(doc)
}

fn strip_decorators(input: &str) -> String {
    let mut s = input.to_string();
    loop {
        let prev = s.clone();
        if let (Some(a), Some(b)) = (s.find('('), s.find(')')) {
            if b > a {
                s = format!("{} {}", s[..a].trim(), s[b + 1..].trim());
            }
        }
        if let (Some(a), Some(b)) = (s.find('['), s.find(']')) {
            if b > a {
                s = format!("{} {}", s[..a].trim(), s[b + 1..].trim());
            }
        }
        if s == prev {
            break;
        }
    }
    let lower = s.to_lowercase();
    for marker in [" feat.", " feat ", " ft.", " ft ", " with "] {
        if let Some(idx) = lower.find(marker) {
            s = s[..idx].to_string();
            break;
        }
    }
    s.trim().to_string()
}

fn clean_core_title(title: &str) -> String {
    normalize_title_for_match(&strip_decorators(title))
}

fn has_disqualifying_variant(query_title: &str, candidate_title: &str) -> bool {
    const VARIANTS: &[&str] = &[
        "instrumental",
        "karaoke",
        "remix",
        "sped up",
        "slowed",
        "nightcore",
        "8d",
        "live",
        "acoustic",
        "cover",
    ];
    let q_low = query_title.to_lowercase();
    let c_low = candidate_title.to_lowercase();
    VARIANTS
        .iter()
        .any(|v| c_low.contains(v) && !q_low.contains(v))
}

fn has_lyrics_content(item: &LrcLibSearchItem) -> bool {
    (item.has_word_sync
        && item
            .lyricsfile
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty()))
        || item
            .synced_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        || item
            .plain_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
}

async fn search_lrclib(
    http: &HttpClientProvider,
    title: &str,
    artist: Option<&str>,
    album: Option<&str>,
    duration_secs: Option<u64>,
    single_attempt: bool,
) -> Result<Vec<LrcLibSearchItem>, LyricsError> {
    let mut url = format!(
        "https://lrclib.net/api/search?track_name={}",
        encode_uri_component(title)
    );
    if let Some(a) = artist.filter(|s| !s.trim().is_empty()) {
        url.push_str(&format!("&artist_name={}", encode_uri_component(a)));
    }
    if let Some(al) = album.filter(|s| !s.trim().is_empty()) {
        url.push_str(&format!("&album_name={}", encode_uri_component(al)));
    }
    if let Some(d) = duration_secs.filter(|&d| d > 0) {
        url.push_str(&format!("&duration={d}"));
    }

    let client = http.client();
    let Some(body) =
        read_lyrics_text(http, &url, DEFAULT_LYRICS_MAX_BYTES, single_attempt, || {
            client
                .get(&url)
                .header("User-Agent", format!("MetroRust/{}", env!("CARGO_PKG_VERSION")))
        })
        .await?
    else {
        return Ok(Vec::new());
    };

    if body.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_str::<Vec<LrcLibSearchItem>>(&body).unwrap_or_default())
}

fn select_best_candidate<'a>(
    items: &'a [LrcLibSearchItem],
    query_title: &str,
    query_artist: &str,
    query_album: Option<&str>,
    duration_ms: Option<i64>,
) -> Option<&'a LrcLibSearchItem> {
    let norm_q_title = normalize_title_for_match(query_title);
    let core_q_title = clean_core_title(query_title);
    let norm_q_artist = normalize_title_for_match(query_artist);
    let norm_q_album = query_album.map(normalize_title_for_match).unwrap_or_default();

    let mut filtered: Vec<&LrcLibSearchItem> = items
        .iter()
        .filter(|item| !item.instrumental && has_lyrics_content(item))
        .filter(|item| {
            if let (Some(q_ms), Some(c_secs)) = (duration_ms.filter(|&d| d > 0), item.duration) {
                let c_ms = (c_secs * 1000.0).round() as i64;
                (c_ms - q_ms).abs() <= DURATION_TOLERANCE_MS
            } else {
                true
            }
        })
        .filter(|item| {
            let norm_c_title = normalize_title_for_match(&item.track_name);
            let core_c_title = clean_core_title(&item.track_name);
            norm_c_title == norm_q_title
                || (!core_q_title.is_empty()
                    && core_c_title == core_q_title
                    && !has_disqualifying_variant(query_title, &item.track_name))
        })
        .filter(|item| {
            query_artist.trim().is_empty() || lyrics_artists_match(query_artist, &item.artist_name)
        })
        .collect();

    if filtered.is_empty() {
        return None;
    }

    // 6-tier ranking matching LrcLibLyricsProvider.kt
    filtered.sort_by_key(|item| {
        let exact_title = normalize_title_for_match(&item.track_name) == norm_q_title;
        let exact_artist = norm_q_artist.is_empty()
            || normalize_title_for_match(&item.artist_name) == norm_q_artist;
        let exact_album = !norm_q_album.is_empty()
            && item
                .album_name
                .as_deref()
                .map(normalize_title_for_match)
                .is_some_and(|a| a == norm_q_album);
        let dur_delta = match (duration_ms.filter(|&d| d > 0), item.duration) {
            (Some(q_ms), Some(c_secs)) => ((c_secs * 1000.0).round() as i64 - q_ms).abs(),
            _ => i64::MAX / 2,
        };
        let has_word = item.has_word_sync
            && item
                .lyricsfile
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
        let has_synced = item
            .synced_lyrics
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());

        (
            std::cmp::Reverse(exact_title),
            std::cmp::Reverse(exact_artist),
            std::cmp::Reverse(exact_album),
            dur_delta,
            std::cmp::Reverse(has_word),
            std::cmp::Reverse(has_synced),
        )
    });

    filtered.into_iter().next()
}

pub async fn get_lyrics(
    http: &HttpClientProvider,
    title: &str,
    artist: &str,
    album: Option<&str>,
    duration_ms: Option<i64>,
    single_attempt: bool,
) -> Result<Option<LyricsResult>, LyricsError> {
    let trimmed_title = title.trim();
    if trimmed_title.is_empty() {
        return Ok(None);
    }
    let dur_secs = duration_ms
        .filter(|&d| d > 0)
        .map(|d| (d as u64 + 500) / 1000);
    let artist_opt = (!artist.trim().is_empty()).then_some(artist.trim());

    let items =
        search_lrclib(http, trimmed_title, artist_opt, album, dur_secs, single_attempt).await?;
    let mut matched = if select_best_candidate(&items, trimmed_title, artist, album, duration_ms).is_some() {
        Some(items)
    } else {
        None
    };

    if matched.is_none() && !single_attempt {
        let clean_title = strip_decorators(trimmed_title);
        let clean_artist = strip_decorators(artist);
        if clean_title != trimmed_title || clean_artist != artist || album.is_some() {
            let retry_artist = (!clean_artist.trim().is_empty()).then_some(clean_artist.as_str());
            let retry_items = search_lrclib(
                http,
                &clean_title,
                retry_artist,
                None,
                dur_secs,
                single_attempt,
            )
            .await?;
            if select_best_candidate(&retry_items, &clean_title, &clean_artist, None, duration_ms)
                .is_some()
            {
                matched = Some(retry_items);
            }
        }
    }

    let Some(pool) = matched else {
        return Ok(None);
    };
    let clean_t = strip_decorators(trimmed_title);
    let clean_a = strip_decorators(artist);
    let cand = select_best_candidate(&pool, trimmed_title, artist, album, duration_ms)
        .or_else(|| select_best_candidate(&pool, &clean_t, &clean_a, None, duration_ms));
    let Some(cand) = cand else {
        return Ok(None);
    };

    // Format priority: YAML lyricsfile -> synced LRC -> plain
    if cand.has_word_sync {
        if let Some(yaml) = cand.lyricsfile.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(mut doc) = lyricsfile_to_mlx(yaml, Some(trimmed_title), Some(artist)) {
                doc.source = Some("LRCLIB".to_string());
                let timing_kind = lyrics_timing_kind(&doc.lines);
                let raw_mlx = mlx_parser::serialize(&doc);
                return Ok(Some(LyricsResult {
                    provider: LyricsProviderKind::LrcLib,
                    provider_name: "LRCLIB".to_string(),
                    raw_lyrics: raw_mlx,
                    document: Some(doc),
                    is_synced: timing_kind != LyricsTimingKind::Unsynced,
                    timing_kind,
                    songwriters: Vec::new(),
                    curator: None,
                }));
            }
        }
    }

    if let Some(synced) = cand
        .synced_lyrics
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        if let Some(mut doc) = lrc_to_mlx(synced, Some(trimmed_title), Some(artist)) {
            doc.source = Some("LRCLIB".to_string());
            let timing_kind = lyrics_timing_kind(&doc.lines);
            return Ok(Some(LyricsResult {
                provider: LyricsProviderKind::LrcLib,
                provider_name: "LRCLIB".to_string(),
                raw_lyrics: synced.to_string(),
                document: Some(doc),
                is_synced: timing_kind != LyricsTimingKind::Unsynced,
                timing_kind,
                songwriters: Vec::new(),
                curator: None,
            }));
        }
    }

    if let Some(plain) = cand
        .plain_lyrics
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let lines: Vec<MlxLine> = plain
            .lines()
            .map(|l| MlxLine {
                time: 0,
                text: l.trim_end_matches('\r').to_string(),
                ..Default::default()
            })
            .collect();
        let doc = MlxDocument {
            version: "1.0".to_string(),
            lines,
            source: Some("LRCLIB".to_string()),
            metadata: MlxMetadata {
                title: Some(trimmed_title.to_string()),
                artist: Some(artist.to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        return Ok(Some(LyricsResult {
            provider: LyricsProviderKind::LrcLib,
            provider_name: "LRCLIB".to_string(),
            raw_lyrics: plain.to_string(),
            document: Some(doc),
            is_synced: false,
            timing_kind: LyricsTimingKind::Unsynced,
            songwriters: Vec::new(),
            curator: None,
        }));
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyricsfile_yaml_converts_words_and_spaces() {
        let yaml = "\
version: \"1.0\"
metadata:
  instrumental: false
lines:
  - start_ms: 1000
    end_ms: 2500
    words:
      - text: \"Hello \"
        start_ms: 1000
        end_ms: 1500
      - text: \"world\"
        start_ms: 1600
";
        let doc = lyricsfile_to_mlx(yaml, Some("Song"), Some("Artist")).unwrap();
        assert_eq!(doc.lines.len(), 1);
        assert_eq!(doc.lines[0].text, "Hello world");
        assert_eq!(doc.lines[0].words.len(), 2);
        assert!(doc.lines[0].words[0].has_trailing_space);
        assert!((doc.lines[0].words[1].end_time - 2.5).abs() < 1e-6);
    }
}
