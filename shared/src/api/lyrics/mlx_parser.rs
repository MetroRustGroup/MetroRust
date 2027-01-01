use crate::model::lyrics::{MlxDocument, MlxLine};

const MLX_PREFIX: &str = "#MLX";

pub fn is_mlx_format(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    trimmed.starts_with(MLX_PREFIX) || trimmed.starts_with('{')
}

pub fn serialize(doc: &MlxDocument) -> String {
    match serde_json::to_string(doc) {
        Ok(json) => format!("{MLX_PREFIX}1\n{json}"),
        Err(_) => String::new(),
    }
}

pub fn parse(raw: &str) -> Option<MlxDocument> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix(MLX_PREFIX) {
        let json_part = rest
            .split_once('\n')
            .map(|(_, body)| body.trim())
            .unwrap_or_else(|| rest.trim_start_matches(|c: char| c.is_ascii_digit()));
        if json_part.starts_with('{') {
            return serde_json::from_str::<MlxDocument>(json_part).ok();
        }
        return parse_mlx_lines(json_part);
    }
    if trimmed.starts_with('{') {
        return serde_json::from_str::<MlxDocument>(trimmed).ok();
    }
    None
}

fn parse_mlx_lines(body: &str) -> Option<MlxDocument> {
    let mut lines = Vec::new();
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((ts_part, text_part)) = line.split_once('|') {
            if let Ok(ms) = ts_part.trim().parse::<u64>() {
                lines.push(MlxLine {
                    time: ms,
                    text: text_part.trim().to_string(),
                    ..Default::default()
                });
                continue;
            }
        }
        lines.push(MlxLine {
            time: 0,
            text: line.to_string(),
            ..Default::default()
        });
    }
    if lines.is_empty() {
        None
    } else {
        Some(MlxDocument {
            version: "1.0".to_string(),
            lines,
            ..Default::default()
        })
    }
}

pub fn with_translations(raw: &str, entries: &[MlxLine]) -> String {
    let Some(mut doc) = parse(raw) else {
        return raw.to_string();
    };
    if doc.lines.len() != entries.len() {
        return raw.to_string();
    }
    for (dst, src) in doc.lines.iter_mut().zip(entries.iter()) {
        if dst.text != src.text {
            return raw.to_string();
        }
    }
    for (dst, src) in doc.lines.iter_mut().zip(entries.iter()) {
        if dst.translation.as_deref().is_none_or(|t| t.trim().is_empty()) {
            if let Some(tr) = &src.translation {
                if !tr.trim().is_empty() {
                    dst.translation = Some(tr.clone());
                }
            }
        }
    }
    serialize(&doc)
}
