pub fn parse_duration_seconds(text: Option<&str>) -> Option<u64> {
    let trimmed = text?.trim();
    let parts: Vec<&str> = trimmed.split([':', '.']).collect();
    if !(2..=3).contains(&parts.len()) || parts[1..].iter().any(|p| p.len() != 2) {
        return None;
    }
    let values: Vec<u64> = parts.iter().map(|p| p.parse::<u64>().ok()).collect::<Option<_>>()?;
    if values[1..].iter().any(|&v| v > 59) {
        return None;
    }
    Some(values.into_iter().fold(0u64, |acc, v| acc * 60 + v))
}

pub fn playlist_id_from_canonical_url(url: &str) -> Option<String> {
    let query = url.split_once('?')?.1.split('#').next().unwrap_or("");
    for param in query.split('&') {
        if let Some((k, v)) = param.split_once('=') {
            let trimmed = v.trim();
            if k == "list" && !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}
