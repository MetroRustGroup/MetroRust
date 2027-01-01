use crate::model::lyrics::{MlxDocument, MlxLine};

pub fn parse(raw: &str) -> Option<MlxDocument> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('{') {
        return None;
    }
    serde_json::from_str::<MlxDocument>(trimmed).ok()
}

pub fn serialize(doc: &MlxDocument) -> String {
    serde_json::to_string(doc).unwrap_or_default()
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
