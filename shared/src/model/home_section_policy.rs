use crate::model::builtin_playlist::speed_dial_item_id;
use crate::model::models::{HomeSection, YTItem};
use std::collections::{HashMap, HashSet};

pub fn is_desktop_home_discovery_section(
    section: &HomeSection,
    user_playlist_ids: &HashSet<String>,
) -> bool {
    if !section.has_title
        || section
            .browse_id
            .as_deref()
            .is_some_and(|b| b.starts_with("FEmusic_library"))
    {
        return false;
    }
    !is_library_section(section, user_playlist_ids)
}

pub fn is_library_section(section: &HomeSection, user_playlist_ids: &HashSet<String>) -> bool {
    let browse = section.browse_id.as_deref();
    if browse == Some("VLSE") {
        return true;
    }
    if let Some(b) = browse {
        let lower = b.to_ascii_lowercase();
        if lower.contains("library")
            || lower.starts_with("femusic_liked")
            || lower.starts_with("femusic_history")
        {
            return true;
        }
    }
    let all_playlists = !section.items.is_empty()
        && section
            .items
            .iter()
            .all(|i| matches!(i, YTItem::Playlist(_)));
    if section.is_personal && all_playlists {
        return true;
    }
    if all_playlists {
        if let Some(b) = browse {
            if b.starts_with("FEmusic_community")
                || b.starts_with("FEmusic_charts")
                || b.starts_with("FEmusic_new_releases")
                || b.starts_with("FEmusic_listening_review")
                || b.starts_with("FEmusic_immersive")
            {
                return false;
            }
        }
        if section
            .items
            .iter()
            .any(|i| matches!(i, YTItem::Playlist(p) if p.is_editable))
        {
            return true;
        }
        if !user_playlist_ids.is_empty() {
            let canonical: HashSet<String> = user_playlist_ids
                .iter()
                .map(|id| speed_dial_item_id(id))
                .collect();
            if section
                .items
                .iter()
                .any(|i| canonical.contains(&canonical_home_item_id(i)))
            {
                return true;
            }
        }
    }
    false
}

pub fn without_regional_charts(sections: Vec<HomeSection>, signed_in: bool) -> Vec<HomeSection> {
    if !signed_in {
        return sections;
    }
    sections
        .into_iter()
        .filter(|s| {
            !s.browse_id
                .as_deref()
                .is_some_and(|b| b.starts_with("FEmusic_charts"))
        })
        .collect()
}

pub fn canonical_home_item_id(item: &YTItem) -> String {
    match item {
        YTItem::Playlist(p) => {
            if let Some(b) = crate::model::builtin_playlist::BuiltinPlaylist::from_id(&p.id) {
                return b.id().to_string();
            }
        }
        YTItem::Browse(b) => {
            if let Some(params) = b.params.as_deref().filter(|s| !s.is_empty()) {
                return format!("{}_{}", b.id, params);
            }
        }
        _ => {}
    }
    item.id()
        .strip_prefix("VL")
        .unwrap_or(item.id())
        .strip_prefix("MPREb_")
        .unwrap_or(item.id().strip_prefix("VL").unwrap_or(item.id()))
        .to_string()
}

pub fn merge_and_deduplicate_home_sections(
    sections: Vec<HomeSection>,
    user_playlist_ids: &HashSet<String>,
) -> Vec<HomeSection> {
    let mut result: Vec<HomeSection> = Vec::new();
    let mut first_library_idx: Option<usize> = None;
    let mut seen_destinations: HashMap<(String, Option<String>), usize> = HashMap::new();
    let mut seen_titles: HashMap<String, usize> = HashMap::new();

    for mut section in sections {
        let mut seen_ids = HashSet::new();
        section
            .items
            .retain(|item| seen_ids.insert(canonical_home_item_id(item)));
        if section.items.is_empty() {
            continue;
        }

        let dest = section
            .browse_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|id| {
                (
                    id.to_string(),
                    section
                        .params
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string),
                )
            });
        let title_key = {
            let t = section.title.trim().to_lowercase();
            (!t.is_empty()).then_some(t)
        };

        if is_library_section(&section, user_playlist_ids)
            && section.items.iter().all(|i| !i.is_podcast())
        {
            if let Some(idx) = first_library_idx {
                let mut existing_ids: HashSet<String> = result[idx]
                    .items
                    .iter()
                    .map(canonical_home_item_id)
                    .collect();
                for item in section.items {
                    if existing_ids.insert(canonical_home_item_id(&item)) {
                        result[idx].items.push(item);
                    }
                }
            } else {
                let idx = result.len();
                first_library_idx = Some(idx);
                if let Some(d) = dest.clone() {
                    seen_destinations.insert(d, idx);
                }
                if dest.as_ref().is_none_or(|(_, p)| p.is_none()) {
                    if let Some(tk) = title_key {
                        seen_titles.insert(tk, idx);
                    }
                }
                result.push(section);
            }
            continue;
        }

        let existing_idx = dest
            .as_ref()
            .and_then(|d| seen_destinations.get(d).copied())
            .or_else(|| {
                if dest.as_ref().is_none_or(|(_, p)| p.is_none()) {
                    title_key.as_deref().and_then(|tk| seen_titles.get(tk).copied())
                } else {
                    None
                }
            });

        if let Some(idx) = existing_idx {
            let mut existing_ids: HashSet<String> = result[idx]
                .items
                .iter()
                .map(canonical_home_item_id)
                .collect();
            for item in section.items {
                if existing_ids.insert(canonical_home_item_id(&item)) {
                    result[idx].items.push(item);
                }
            }
        } else {
            let idx = result.len();
            if let Some(d) = dest.clone() {
                seen_destinations.insert(d, idx);
            }
            if dest.as_ref().is_none_or(|(_, p)| p.is_none()) {
                if let Some(tk) = title_key {
                    seen_titles.entry(tk).or_insert(idx);
                }
            }
            result.push(section);
        }
    }

    result
}
