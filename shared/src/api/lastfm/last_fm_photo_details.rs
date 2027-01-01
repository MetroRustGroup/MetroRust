use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastFmPhotoDetails {
    pub title: Option<String>,
    pub description: Option<String>,
    pub author_name: Option<String>,
    pub author_profile_url: Option<String>,
    pub author_avatar_url: Option<String>,
    pub upload_date: Option<String>,
}

pub fn parse_photo_details(html: &str) -> Option<LastFmPhotoDetails> {
    let title = extract_section_text(html, "gallery-image-title");
    let description = extract_section_text(html, "gallery-image-description");
    let uploaded_by = extract_section_html(html, "gallery-image-uploaded-by");
    let (author_name, author_profile_url) = uploaded_by
        .as_deref()
        .and_then(extract_author_link)
        .unwrap_or((None, None));

    if title.is_none() && description.is_none() && author_name.is_none() {
        return None;
    }

    Some(LastFmPhotoDetails {
        title,
        description,
        author_name,
        author_profile_url,
        author_avatar_url: None,
        upload_date: None,
    })
}

fn extract_section_html(html: &str, class_name: &str) -> Option<String> {
    let marker = format!("class=\"");
    let mut search_start = 0usize;
    while let Some(pos) = html[search_start..].find(&marker) {
        let abs = search_start + pos + marker.len();
        let Some(quote_end) = html[abs..].find('"') else {
            break;
        };
        let classes = &html[abs..abs + quote_end];
        if classes.split_whitespace().any(|c| c == class_name) {
            let after_tag = html[abs + quote_end..].find('>')?;
            let content_start = abs + quote_end + after_tag + 1;
            let content_end = html[content_start..].find("</")?;
            return Some(html[content_start..content_start + content_end].to_string());
        }
        search_start = abs + quote_end;
    }
    None
}

fn extract_section_text(html: &str, class_name: &str) -> Option<String> {
    let raw = extract_section_html(html, class_name)?;
    clean_html_text(&raw)
}

fn extract_author_link(fragment: &str) -> Option<(Option<String>, Option<String>)> {
    let href_idx = fragment.find("href=\"/user/")?;
    let user_start = href_idx + "href=\"/user/".len();
    let user_end = fragment[user_start..].find('"')?;
    let username = fragment[user_start..user_start + user_end]
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let tag_end = fragment[user_start + user_end..].find('>')?;
    let text_start = user_start + user_end + tag_end + 1;
    let text_end = fragment[text_start..].find("</a>")?;
    let author_name = clean_html_text(&fragment[text_start..text_start + text_end]);
    let profile_url = (!username.is_empty()).then(|| format!("https://www.last.fm/user/{username}"));
    Some((author_name, profile_url))
}

fn clean_html_text(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    let normalized = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then_some(normalized)
}
