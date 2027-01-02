use crate::api::lyrics::lrc_timing;
use crate::api::lyrics::lyrics_response::{DEFAULT_LYRICS_MAX_BYTES, read_lyrics_text};
use crate::api::lyrics::lyrics_utils::{encode_uri_component, lyrics_timing_kind};
use crate::model::lyrics::{
    LyricsProviderKind, LyricsResult, LyricsTimingKind, MlxDocument, MlxLine, MlxMetadata,
};
use crate::network::http_client_provider::HttpClientProvider;
use serde::Deserialize;

const DURATION_TOLERANCE_SECS: i64 = 8;

#[derive(Deserialize)]
struct KuGouSearchResponse {
    #[serde(default)]
    candidates: Vec<KuGouCandidate>,
}

#[derive(Deserialize)]
struct KuGouCandidate {
    id: String,
    accesskey: String,
    #[serde(default)]
    duration: i64,
}

#[derive(Deserialize)]
struct KuGouDownloadResponse {
    #[serde(default)]
    content: String,
}

fn parse_lrc_timestamp_ms(tag: &str) -> Option<u64> {
    let (mins_str, rest) = tag.split_once(':')?;
    if mins_str.is_empty() || mins_str.len() > 3 || !mins_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mins: u64 = mins_str.parse().ok()?;
    let (secs_str, frac_ms) = if let Some((s, f)) = rest.split_once(['.', ':']) {
        let f_trim = f.trim();
        let padded = match f_trim.len() {
            0 => 0,
            1 => f_trim.parse::<u64>().ok()? * 100,
            2 => f_trim.parse::<u64>().ok()? * 10,
            _ => f_trim[..3].parse::<u64>().ok()?,
        };
        (s, padded)
    } else {
        (rest, 0)
    };
    let secs: u64 = secs_str.trim().parse().ok()?;
    Some((mins * 60 + secs) * 1000 + frac_ms)
}

/// Shared LRC-to-MLX converter reused by KuGou, LRCLIB, and SimpMusic providers.
pub fn lrc_to_mlx(raw: &str, title: Option<&str>, artist: Option<&str>) -> Option<MlxDocument> {
    if raw.trim().is_empty() {
        return None;
    }
    let offset_ms = lrc_timing::lrc_offset_ms(raw);
    let mut lines = Vec::new();
    if offset_ms != 0 {
        lines.push(MlxLine {
            time: 0,
            text: format!("[offset:{offset_ms}]"),
            ..Default::default()
        });
    }

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.starts_with('[') {
            lines.push(MlxLine {
                time: 0,
                text: trimmed.to_string(),
                ..Default::default()
            });
            continue;
        }

        let mut rest = trimmed;
        let mut timestamps = Vec::new();
        while rest.starts_with('[') {
            let Some(end_idx) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..end_idx];
            if let Some(ms) = parse_lrc_timestamp_ms(tag) {
                timestamps.push(ms);
                rest = rest[end_idx + 1..].trim_start();
            } else {
                timestamps.clear();
                rest = "";
                break;
            }
        }
        if timestamps.is_empty() {
            continue;
        }
        let text = rest.trim().to_string();
        for ms in timestamps {
            lines.push(MlxLine {
                time: ms,
                text: text.clone(),
                ..Default::default()
            });
        }
    }

    if lines.is_empty() {
        return None;
    }
    lines.sort_by_key(|l| l.time);

    Some(MlxDocument {
        version: "1.0".to_string(),
        lines,
        source: Some("LRC".to_string()),
        metadata: MlxMetadata {
            title: title.map(ToString::to_string),
            artist: artist.map(ToString::to_string),
            ..Default::default()
        },
        ..Default::default()
    })
}

fn strip_outer_brackets(input: &str, open: char, close: char) -> String {
    if let (Some(start), Some(end)) = (input.find(open), input.rfind(close)) {
        if end > start {
            return format!("{}{}", input[..start].trim(), input[end + 1..].trim());
        }
    }
    input.to_string()
}

fn normalize_kugou_title(title: &str) -> String {
    let mut s = strip_outer_brackets(title, '(', ')');
    s = strip_outer_brackets(&s, '（', '）');
    s = strip_outer_brackets(&s, '【', '】');
    s = strip_outer_brackets(&s, '《', '》');
    s = strip_outer_brackets(&s, '<', '>');
    s.trim().to_string()
}

fn normalize_kugou_artist(artist: &str) -> String {
    let mut s = strip_outer_brackets(artist, '(', ')');
    for sep in [", ", "&", "和", ","] {
        s = s.replace(sep, "、");
    }
    s.trim().to_string()
}

fn duration_diff_seconds(candidate_dur: i64, query_sec: i64) -> i64 {
    let sec_diff = (candidate_dur - query_sec).abs();
    let ms_diff = (candidate_dur / 1000 - query_sec).abs();
    sec_diff.min(ms_diff)
}

fn is_credit_line(text: &str) -> bool {
    let trimmed = text.trim();
    const PREFIXES: &[&str] = &[
        "作词", "作曲", "编曲", "制作人", "混音", "录音", "监制", "母带", "吉他", "贝斯",
        "鼓", "和声", "Lyrics", "Composer", "Written by", "Arranger", "Producer", "Mixed by",
    ];
    PREFIXES.iter().any(|p| {
        trimmed
            .get(..p.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(p))
    })
}

fn decode_base64_utf8(input: &str) -> Option<String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2])?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3])?;
                out.push((c << 6) | d);
            }
        }
    }
    String::from_utf8(out).ok()
}

pub async fn get_lyrics(
    http: &HttpClientProvider,
    title: &str,
    artist: &str,
    album: Option<&str>,
    duration_secs: Option<i64>,
) -> Result<Option<LyricsResult>, String> {
    let norm_title = normalize_kugou_title(title);
    let norm_artist = normalize_kugou_artist(artist);
    let keyword = if norm_artist.is_empty() {
        norm_title.clone()
    } else {
        format!("{norm_artist} - {norm_title}")
    };

    let mut search_urls = Vec::new();
    if let Some(al) = album.filter(|a| !a.trim().is_empty()) {
        search_urls.push(format!(
            "https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}&album={}",
            encode_uri_component(&keyword),
            encode_uri_component(al),
        ));
    }
    search_urls.push(format!(
        "https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}",
        encode_uri_component(&keyword),
    ));

    let client = http.client();
    let mut chosen: Option<KuGouCandidate> = None;

    for url in search_urls {
        let Some(body) =
            read_lyrics_text(http, &url, DEFAULT_LYRICS_MAX_BYTES, false, || {
                client.get(&url)
            })
            .await
            .map_err(|e| e.to_string())?
        else {
            continue;
        };
        let Ok(parsed) = serde_json::from_str::<KuGouSearchResponse>(&body) else {
            continue;
        };
        let best = if let Some(dur) = duration_secs.filter(|&d| d > 0) {
            parsed
                .candidates
                .into_iter()
                .filter(|c| duration_diff_seconds(c.duration, dur) <= DURATION_TOLERANCE_SECS)
                .min_by_key(|c| duration_diff_seconds(c.duration, dur))
        } else {
            parsed.candidates.into_iter().next()
        };
        if best.is_some() {
            chosen = best;
            break;
        }
    }

    let Some(cand) = chosen else {
        return Ok(None);
    };

    let dl_url = format!(
        "https://lyrics.kugou.com/download?ver=1&client=pc&id={}&accesskey={}&fmt=lrc&charset=utf8",
        encode_uri_component(&cand.id),
        encode_uri_component(&cand.accesskey),
    );
    let Some(dl_body) =
        read_lyrics_text(http, &dl_url, DEFAULT_LYRICS_MAX_BYTES, false, || {
            client.get(&dl_url)
        })
        .await
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };

    let dl: KuGouDownloadResponse =
        serde_json::from_str(&dl_body).map_err(|e| format!("Invalid KuGou JSON: {e}"))?;
    let Some(decoded) = decode_base64_utf8(&dl.content) else {
        return Ok(None);
    };

    let cleaned: String = decoded
        .lines()
        .filter(|line| {
            let t = line.trim();
            if !t.starts_with('[') {
                return false;
            }
            if let Some(idx) = t.rfind(']') {
                !is_credit_line(&t[idx + 1..])
            } else {
                false
            }
        })
        .collect::<Vec<_>>()
        .join("\n");

    let Some(mut doc) = lrc_to_mlx(&cleaned, Some(title), Some(artist)) else {
        return Ok(None);
    };
    doc.source = Some("KuGou".to_string());
    let timing_kind = lyrics_timing_kind(&doc.lines);
    Ok(Some(LyricsResult {
        provider: LyricsProviderKind::KuGou,
        provider_name: "KuGou".to_string(),
        raw_lyrics: cleaned,
        is_synced: timing_kind != LyricsTimingKind::Unsynced,
        timing_kind,
        document: Some(doc),
        songwriters: Vec::new(),
        curator: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_and_lrc_to_mlx_work() {
        assert_eq!(decode_base64_utf8("SGVsbG8=").as_deref(), Some("Hello"));
        let raw = "[offset:100]\n[00:05.5][00:10.25]Chorus\n";
        let doc = lrc_to_mlx(raw, Some("Song"), Some("Artist")).unwrap();
        assert_eq!(doc.lines[0].text, "[offset:100]");
        assert_eq!(doc.lines[1].time, 5500);
        assert_eq!(doc.lines[2].time, 10250);
    }
}
