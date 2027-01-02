use crate::api::lyrics::lyrics_error::LyricsError;
use crate::api::lyrics::lyrics_response::{DEFAULT_LYRICS_MAX_BYTES, read_lyrics_text};
use crate::api::lyrics::lyrics_utils::{encode_uri_component, lyrics_timing_kind};
use crate::api::lyrics::mlx_parser;
use crate::api::lyrics::xml_parser::{XmlChild, XmlNode, parse_xml};
use crate::model::lyrics::{
    LyricsProviderKind, LyricsResult, LyricsTimingKind, MlxAgent, MlxDocument, MlxLine,
    MlxMetadata, MlxWord,
};
use crate::network::http_client_provider::HttpClientProvider;
use serde::Deserialize;
use std::collections::HashSet;

const MAX_TTML_CHARS: usize = 512 * 1024;
const MAX_TTML_DEPTH: usize = 64;
const MAX_TTML_NODES: usize = 10_000;
const MAX_TTML_LINES: usize = 5_000;
const MAX_TIME_SECS: f64 = 360_000.0;

#[derive(Deserialize)]
struct BetterLyricsResponse {
    ttml: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnisonResponse {
    lyrics: Option<String>,
    format: Option<String>,
    submitter: Option<UnisonSubmitter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnisonSubmitter {
    display_name: Option<String>,
    key_id: Option<String>,
}

/// Pre-scans raw TTML before parsing, enforcing character, depth, node, and tag-balance limits.
pub fn is_ttml_within_limits(raw: &str) -> bool {
    if raw.is_empty() || raw.chars().count() > MAX_TTML_CHARS {
        return false;
    }
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut nodes = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            if raw[i..].starts_with("<!--") {
                let Some(end) = raw[i + 4..].find("-->") else {
                    return false;
                };
                i += 4 + end + 3;
                continue;
            }
            if raw[i..].starts_with("<![CDATA[") {
                let Some(end) = raw[i + 9..].find("]]>") else {
                    return false;
                };
                i += 9 + end + 3;
                continue;
            }
            if raw[i..].starts_with("<?") {
                let Some(end) = raw[i + 2..].find("?>") else {
                    return false;
                };
                i += 2 + end + 2;
                continue;
            }
            if raw[i..].starts_with("<!") {
                let Some(end) = raw[i + 2..].find('>') else {
                    return false;
                };
                i += 2 + end + 1;
                continue;
            }

            let Some(rel_gt) = raw[i + 1..].find('>') else {
                return false;
            };
            let inner = raw[i + 1..i + 1 + rel_gt].trim();
            i += 1 + rel_gt + 1;

            if inner.starts_with('/') {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            } else if inner.ends_with('/') {
                nodes += 1;
                if nodes > MAX_TTML_NODES {
                    return false;
                }
            } else {
                nodes += 1;
                depth += 1;
                if depth > MAX_TTML_DEPTH || nodes > MAX_TTML_NODES {
                    return false;
                }
            }
        } else {
            i += 1;
        }
    }

    depth == 0
}

fn parse_ttml_time(raw: &str) -> Result<f64, LyricsError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(LyricsError::Ttml("Empty TTML time".to_string()));
    }
    let secs = if let Some(stripped) = s.strip_suffix("ms") {
        stripped
            .trim()
            .parse::<f64>()
            .map_err(|_| LyricsError::Ttml(format!("Invalid ms time: {s}")))?
            / 1000.0
    } else if let Some(stripped) = s.strip_suffix('s') {
        stripped
            .trim()
            .parse::<f64>()
            .map_err(|_| LyricsError::Ttml(format!("Invalid s time: {s}")))?
    } else if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        match parts.len() {
            2 => {
                let m: f64 = parts[0]
                    .parse()
                    .map_err(|_| LyricsError::Ttml(format!("Invalid time: {s}")))?;
                let sec: f64 = parts[1]
                    .parse()
                    .map_err(|_| LyricsError::Ttml(format!("Invalid time: {s}")))?;
                m * 60.0 + sec
            }
            3 => {
                let h: f64 = parts[0]
                    .parse()
                    .map_err(|_| LyricsError::Ttml(format!("Invalid time: {s}")))?;
                let m: f64 = parts[1]
                    .parse()
                    .map_err(|_| LyricsError::Ttml(format!("Invalid time: {s}")))?;
                let sec: f64 = parts[2]
                    .parse()
                    .map_err(|_| LyricsError::Ttml(format!("Invalid time: {s}")))?;
                h * 3600.0 + m * 60.0 + sec
            }
            _ => return Err(LyricsError::Ttml(format!("Invalid time segments: {s}"))),
        }
    } else {
        s.parse::<f64>()
            .map_err(|_| LyricsError::Ttml(format!("Invalid numeric time: {s}")))?
    };

    if !secs.is_finite() || !(0.0..=MAX_TIME_SECS).contains(&secs) {
        return Err(LyricsError::Ttml(format!("Time out of bounds: {secs}")));
    }
    Ok(secs)
}

fn is_unspaced_script(c: char) -> bool {
    let code = c as u32;
    (0x3040..=0x30FF).contains(&code)
        || (0x4E00..=0x9FFF).contains(&code)
        || (0x3400..=0x4DBF).contains(&code)
        || (0xAC00..=0xD7AF).contains(&code)
        || (0x0E00..=0x0E7F).contains(&code)
        || (0xFF00..=0xFFEF).contains(&code)
}

fn append_word_text(buf: &mut String, piece: &str) {
    if piece.is_empty() {
        return;
    }
    if let (Some(last), Some(first)) = (buf.chars().last(), piece.chars().next()) {
        if !last.is_whitespace()
            && !first.is_whitespace()
            && !is_unspaced_script(last)
            && !is_unspaced_script(first)
        {
            buf.push(' ');
        }
    }
    buf.push_str(piece);
}

fn collect_words_recursive(
    node: &XmlNode,
    offset_secs: f64,
    words: &mut Vec<MlxWord>,
    plain: &mut String,
    has_missing_end: &mut bool,
    bg_parts: &mut Vec<String>,
    bg_words: &mut Vec<MlxWord>,
) {
    for child in &node.children {
        match child {
            XmlChild::Text(txt) => {
                let cleaned = txt.replace('\n', " ");
                let trimmed = cleaned.trim();
                if !trimmed.is_empty() {
                    append_word_text(plain, trimmed);
                }
            }
            XmlChild::Element(el) => {
                let local = el.local_name();
                if el.attr_local("role") == Some("x-bg") {
                    let mut bg_txt = String::new();
                    let mut bg_missing = false;
                    let mut dummy_bg = Vec::new();
                    let mut dummy_bg_words = Vec::new();
                    collect_words_recursive(
                        el,
                        offset_secs,
                        bg_words,
                        &mut bg_txt,
                        &mut bg_missing,
                        &mut dummy_bg,
                        &mut dummy_bg_words,
                    );
                    if !bg_txt.trim().is_empty() {
                        bg_parts.push(bg_txt);
                    }
                    continue;
                }

                if el.attr_local("role") == Some("x-translation")
                    || el.attr_local("role") == Some("x-roman")
                {
                    continue;
                }

                if local == "br" {
                    plain.push('\n');
                    continue;
                }

                if local == "span" {
                    if let Some(begin_raw) = el.attr("begin") {
                        if let Ok(b) = parse_ttml_time(begin_raw) {
                            let start = (b + offset_secs).max(0.0);
                            let mut text_acc = String::new();
                            let mut dummy_bg = Vec::new();
                            let mut dummy_bw = Vec::new();
                            collect_words_recursive(
                                el,
                                offset_secs,
                                &mut Vec::new(),
                                &mut text_acc,
                                has_missing_end,
                                &mut dummy_bg,
                                &mut dummy_bw,
                            );
                            let text = text_acc.trim().to_string();
                            if !text.is_empty() {
                                append_word_text(plain, &text);
                                let end = el
                                    .attr("end")
                                    .and_then(|e| parse_ttml_time(e).ok())
                                    .map(|e| (e + offset_secs).max(start));
                                match end {
                                    Some(e) => {
                                        words.push(MlxWord {
                                            text,
                                            start_time: start,
                                            end_time: e,
                                            is_line_timed: false,
                                            has_trailing_space: true,
                                        });
                                    }
                                    None => {
                                        *has_missing_end = true;
                                    }
                                }
                            }
                            continue;
                        }
                    }
                }

                collect_words_recursive(
                    el,
                    offset_secs,
                    words,
                    plain,
                    has_missing_end,
                    bg_parts,
                    bg_words,
                );
            }
        }
    }
}

/// Converts raw TTML into an `MlxDocument` using iterative stack traversal and safety limits.
pub fn parse_ttml_to_mlx(raw: &str, source: &str) -> Result<MlxDocument, LyricsError> {
    if !is_ttml_within_limits(raw) {
        return Err(LyricsError::Ttml(
            "TTML failed pre-parse safety limits".to_string(),
        ));
    }
    let root = parse_xml(raw)?;

    let mut offset_secs = 0.0f64;
    let mut agents: Vec<MlxAgent> = Vec::new();
    let mut declared_agents: HashSet<String> = HashSet::new();
    let mut songwriters: Vec<String> = Vec::new();
    let mut writer_seen: HashSet<String> = HashSet::new();
    let mut lines: Vec<MlxLine> = Vec::new();
    let mut unsynced_lines: Vec<MlxLine> = Vec::new();

    // Iterative DFS stack: (node, inherited_agent, inherited_song_part)
    let mut stack: Vec<(&XmlNode, Option<String>, Option<String>)> = vec![(&root, None, None)];

    while let Some((node, cur_agent, cur_part)) = stack.pop() {
        let local = node.local_name();

        if local == "audio" {
            if let Some(off) = node.attr_local("lyricOffset") {
                if let Ok(v) = off.parse::<f64>() {
                    offset_secs = v;
                }
            }
        } else if local == "agent" {
            if let Some(id) = node.attr_local("id") {
                let kind = node.attr("type").unwrap_or("person").to_string();
                let name = node
                    .children
                    .iter()
                    .find_map(|c| match c {
                        XmlChild::Element(el) if el.local_name() == "name" => {
                            Some(el.text_content().trim().to_string())
                        }
                        _ => None,
                    })
                    .filter(|s| !s.is_empty());
                if declared_agents.insert(id.to_string()) {
                    agents.push(MlxAgent {
                        id: id.to_string(),
                        kind,
                        name,
                    });
                }
            }
        } else if local == "songwriter" {
            let w = node.text_content().trim().to_string();
            if !w.is_empty() && writer_seen.insert(w.clone()) {
                songwriters.push(w);
            }
        } else if local == "p" {
            if lines.len() >= MAX_TTML_LINES {
                break;
            }
            let agent = node
                .attr_local("agent")
                .map(ToString::to_string)
                .or(cur_agent.clone());
            if let Some(ref ag) = agent {
                if declared_agents.insert(ag.clone()) {
                    agents.push(MlxAgent {
                        id: ag.clone(),
                        kind: if ag.eq_ignore_ascii_case("v1000") || ag.starts_with('g') {
                            "group".to_string()
                        } else {
                            "person".to_string()
                        },
                        name: None,
                    });
                }
            }
            let part = node
                .attr_local("songPart")
                .or_else(|| node.attr_local("song-part"))
                .map(ToString::to_string)
                .or(cur_part.clone());

            let mut words = Vec::new();
            let mut text = String::new();
            let mut missing_end = false;
            let mut bg_parts = Vec::new();
            let mut bg_words = Vec::new();
            collect_words_recursive(
                node,
                offset_secs,
                &mut words,
                &mut text,
                &mut missing_end,
                &mut bg_parts,
                &mut bg_words,
            );
            if missing_end {
                words.clear();
            }

            let trimmed_text = text.trim().to_string();
            let bg_text = (!bg_parts.is_empty()).then(|| bg_parts.join(" "));

            if let Some(begin_raw) = node.attr("begin") {
                if let Ok(b) = parse_ttml_time(begin_raw) {
                    let start_ms = ((b + offset_secs).max(0.0) * 1000.0).round() as u64;
                    let end_ms = node
                        .attr("end")
                        .and_then(|e| parse_ttml_time(e).ok())
                        .map(|e| ((e + offset_secs).max(0.0) * 1000.0).round() as u64)
                        .filter(|&e| e > start_ms);

                    if !trimmed_text.is_empty() || bg_text.is_some() {
                        lines.push(MlxLine {
                            time: start_ms,
                            end_time: end_ms,
                            text: trimmed_text,
                            background_text: bg_text,
                            agent,
                            song_part: part,
                            words,
                            background_words: bg_words,
                            ..Default::default()
                        });
                    }
                    continue;
                }
            }

            if !trimmed_text.is_empty() {
                unsynced_lines.push(MlxLine {
                    time: 0,
                    text: trimmed_text,
                    agent,
                    song_part: part,
                    ..Default::default()
                });
            }
            continue;
        }

        let next_agent = if local == "div" {
            node.attr_local("agent")
                .map(ToString::to_string)
                .or(cur_agent)
        } else {
            cur_agent
        };
        let next_part = if local == "div" {
            node.attr_local("songPart")
                .or_else(|| node.attr_local("song-part"))
                .map(ToString::to_string)
                .or(cur_part)
        } else {
            cur_part
        };

        for child in node.children.iter().rev() {
            if let XmlChild::Element(el) = child {
                stack.push((el, next_agent.clone(), next_part.clone()));
            }
        }
    }

    let final_lines = if !lines.is_empty() {
        lines.sort_by_key(|l| l.time);
        lines
    } else if !unsynced_lines.is_empty() {
        unsynced_lines
    } else {
        return Err(LyricsError::Ttml(
            "TTML contained no lyric lines".to_string(),
        ));
    };

    if agents.len() <= 1 {
        agents.clear();
    }

    Ok(MlxDocument {
        version: "1.0".to_string(),
        lines: final_lines,
        agents,
        songwriters,
        source: Some(source.to_string()),
        ..Default::default()
    })
}

pub async fn get_better_lyrics(
    http: &HttpClientProvider,
    title: &str,
    artist: &str,
    album: Option<&str>,
    duration_secs: Option<i64>,
) -> Result<Option<LyricsResult>, LyricsError> {
    if title.trim().is_empty() {
        return Ok(None);
    }

    let mut urls = Vec::new();
    let mut base = format!(
        "https://lyrics-api.boidu.dev/getLyrics?s={}&a={}",
        encode_uri_component(title.trim()),
        encode_uri_component(artist.trim()),
    );
    if let Some(d) = duration_secs.filter(|&d| d > 0) {
        base.push_str(&format!("&d={d}"));
    }
    if let Some(al) = album.filter(|a| !a.trim().is_empty()) {
        urls.push(format!("{base}&al={}", encode_uri_component(al.trim())));
    }
    urls.push(base);

    let client = http.client();
    for url in urls {
        let Some(body) =
            read_lyrics_text(http, &url, DEFAULT_LYRICS_MAX_BYTES, false, || {
                client.get(&url)
            })
            .await?
        else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<BetterLyricsResponse>(&body) else {
            continue;
        };
        let Some(ttml) = parsed.ttml.filter(|t| !t.trim().is_empty()) else {
            continue;
        };
        let Ok(doc) = parse_ttml_to_mlx(&ttml, "BetterLyrics") else {
            continue;
        };
        let timing_kind = lyrics_timing_kind(&doc.lines);
        let raw_mlx = mlx_parser::serialize(&doc);
        if raw_mlx.trim().is_empty() {
            continue;
        }
        return Ok(Some(LyricsResult {
            provider: LyricsProviderKind::BetterLyrics,
            provider_name: "BetterLyrics".to_string(),
            raw_lyrics: raw_mlx,
            is_synced: timing_kind != LyricsTimingKind::Unsynced,
            timing_kind,
            songwriters: doc.songwriters.clone(),
            document: Some(doc),
            curator: None,
        }));
    }
    Ok(None)
}

pub async fn get_unison_lyrics(
    http: &HttpClientProvider,
    video_id: Option<&str>,
    title: &str,
    artist: &str,
    album: Option<&str>,
    duration_secs: Option<i64>,
    is_video_context: bool,
) -> Result<Option<LyricsResult>, LyricsError> {
    let mut urls = Vec::new();
    if let Some(vid) = video_id.filter(|v| !v.trim().is_empty()) {
        urls.push((
            format!(
                "https://unison.boidu.dev/lyrics?v={}",
                encode_uri_component(vid.trim())
            ),
            is_video_context,
        ));
    }
    if !title.trim().is_empty() {
        let mut meta_url = format!(
            "https://unison.boidu.dev/lyrics?song={}&artist={}",
            encode_uri_component(title.trim()),
            encode_uri_component(artist.trim()),
        );
        if let Some(al) = album.filter(|a| !a.trim().is_empty()) {
            meta_url.push_str(&format!("&album={}", encode_uri_component(al.trim())));
        }
        if let Some(d) = duration_secs.filter(|&d| d > 0) {
            meta_url.push_str(&format!("&duration={d}"));
        }
        urls.push((meta_url, false));
    }

    let client = http.client();
    for (url, ignore_retiming) in urls {
        let Some(body) =
            read_lyrics_text(http, &url, DEFAULT_LYRICS_MAX_BYTES, false, || {
                client.get(&url)
            })
            .await?
        else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<UnisonResponse>(&body) else {
            continue;
        };
        let Some(raw) = parsed.lyrics.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let curator = parsed
            .submitter
            .and_then(|s| s.display_name.or(s.key_id))
            .filter(|s| !s.trim().is_empty());

        let fmt = parsed
            .format
            .as_deref()
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut doc = match fmt.as_str() {
            "ttml" => match parse_ttml_to_mlx(&raw, "Unison") {
                Ok(d) => d,
                Err(_) => continue,
            },
            "lrc" => match crate::api::lyrics::ku_gou_lyrics_provider::lrc_to_mlx(
                &raw,
                Some(title),
                Some(artist),
            ) {
                Some(mut d) => {
                    d.source = Some("Unison".to_string());
                    d
                }
                None => continue,
            },
            _ => MlxDocument {
                version: "1.0".to_string(),
                lines: raw
                    .lines()
                    .map(|l| MlxLine {
                        time: 0,
                        text: l.trim_end_matches('\r').to_string(),
                        ..Default::default()
                    })
                    .collect(),
                source: Some("Unison".to_string()),
                metadata: MlxMetadata {
                    title: Some(title.to_string()),
                    artist: Some(artist.to_string()),
                    curator: curator.clone(),
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        doc.ignore_retiming = ignore_retiming;
        doc.metadata.curator = curator.clone();
        let timing_kind = lyrics_timing_kind(&doc.lines);
        let raw_mlx = mlx_parser::serialize(&doc);

        return Ok(Some(LyricsResult {
            provider: LyricsProviderKind::Unison,
            provider_name: "Unison".to_string(),
            raw_lyrics: if raw_mlx.is_empty() { raw } else { raw_mlx },
            is_synced: timing_kind != LyricsTimingKind::Unsynced,
            timing_kind,
            songwriters: doc.songwriters.clone(),
            document: Some(doc),
            curator,
        }));
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttml_limits_and_word_parsing() {
        let ttml = r#"
<tt xmlns="http://www.w3.org/ns/ttml" xmlns:tts="http://www.w3.org/ns/ttml#styling">
  <body>
    <div>
      <p begin="00:01.000" end="00:03.500">
        <span begin="00:01.000" end="00:02.000">Hello</span>
        <span begin="00:02.100" end="00:03.500">world</span>
      </p>
    </div>
  </body>
</tt>"#;
        assert!(is_ttml_within_limits(ttml));
        assert!(!is_ttml_within_limits("<tt><b>unclosed</tt>"));
        let doc = parse_ttml_to_mlx(ttml, "BetterLyrics").unwrap();
        assert_eq!(doc.lines.len(), 1);
        assert_eq!(doc.lines[0].time, 1000);
        assert_eq!(doc.lines[0].end_time, Some(3500));
        assert_eq!(doc.lines[0].text, "Hello world");
        assert_eq!(doc.lines[0].words.len(), 2);
    }
}
