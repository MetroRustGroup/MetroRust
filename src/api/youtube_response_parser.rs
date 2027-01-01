use crate::api::continuation_pager::{ContinuationBranch, find_continuation_tokens};
use crate::api::youtube_item_parser::YouTubeItemParser;
use crate::model::models::{Chip, HomePageData, HomeSection, YTItem};
use serde_json::{Map, Value};
use std::collections::HashMap;

#[derive(Debug, Clone, Default)]
pub struct ParsedBrowse {
    pub sections: Vec<(String, Vec<YTItem>)>,
    pub section_browse_ids: HashMap<String, (Option<String>, Option<String>)>,
    pub continuation_branches: Vec<ContinuationBranch>,
}

pub struct YouTubeResponseParser;

impl YouTubeResponseParser {
    pub fn map_pointer<'a>(map: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
        let mut segments = path.strip_prefix('/').unwrap_or(path).split('/');
        let first = segments.next()?;
        if first.is_empty() {
            return None;
        }
        let mut current = map.get(first)?;
        for seg in segments {
            current = match current {
                Value::Object(obj) => obj.get(seg)?,
                Value::Array(arr) => arr.get(seg.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        Some(current)
    }

    pub fn with_thumbnail_size(url: &str, size: &str) -> String {
        if let Some((base, _)) = url.split_once("=w") {
            format!("{base}={size}")
        } else {
            url.to_string()
        }
    }

    pub fn run_text(obj: Option<&Map<String, Value>>) -> Option<String> {
        let obj = obj?;
        if let Some(simple) = obj.get("simpleText").and_then(Value::as_str) {
            if !simple.trim().is_empty() {
                return Some(simple.to_string());
            }
        }
        if let Some(runs) = obj.get("runs").and_then(Value::as_array) {
            let joined: String = runs
                .iter()
                .filter_map(|r| r.get("text").and_then(Value::as_str))
                .collect();
            if !joined.trim().is_empty() {
                return Some(joined);
            }
        }
        obj.get("text")
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn text_content(val: Option<&Value>) -> Option<String> {
        let val = val?;
        if let Some(s) = val.as_str() {
            return Some(s.to_string());
        }
        if let Some(obj) = val.as_object() {
            return Self::run_text(Some(obj)).or_else(|| {
                obj.get("content")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            });
        }
        None
    }

    pub fn description_runs_to_text_with_urls(runs: Option<&Vec<Value>>) -> Option<String> {
        let runs = runs?;
        let mut raw = String::new();
        for run in runs {
            let text = run.get("text").and_then(Value::as_str).unwrap_or("");
            if let Some(url) = run
                .pointer("/navigationEndpoint/urlEndpoint/url")
                .and_then(Value::as_str)
            {
                if !text.trim().is_empty() && !text.contains("://") {
                    raw.push_str(text);
                    raw.push(' ');
                }
                raw.push_str(url);
            } else {
                raw.push_str(text);
            }
        }
        let cleaned = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        (!cleaned.is_empty()).then_some(cleaned)
    }

    pub fn find_first_object<'a>(val: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
        match val {
            Value::Object(map) => {
                if let Some(obj) = map.get(key).and_then(Value::as_object) {
                    return Some(obj);
                }
                for child in map.values() {
                    if let Some(found) = Self::find_first_object(child, key) {
                        return Some(found);
                    }
                }
                None
            }
            Value::Array(arr) => arr.iter().find_map(|c| Self::find_first_object(c, key)),
            _ => None,
        }
    }

    pub fn find_all_objects<'a>(val: &'a Value, key: &str) -> Vec<&'a Map<String, Value>> {
        let mut matches = Vec::new();
        fn visit<'b>(el: &'b Value, key: &str, out: &mut Vec<&'b Map<String, Value>>) {
            match el {
                Value::Object(map) => {
                    if let Some(obj) = map.get(key).and_then(Value::as_object) {
                        out.push(obj);
                    }
                    for child in map.values() {
                        visit(child, key, out);
                    }
                }
                Value::Array(arr) => {
                    for child in arr {
                        visit(child, key, out);
                    }
                }
                _ => {}
            }
        }
        visit(val, key, &mut matches);
        matches
    }

    pub fn feedback_token(obj: Option<&Map<String, Value>>) -> Option<String> {
        obj?.get("feedbackEndpoint")
            .and_then(|f| f.get("feedbackToken"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn browse_id(obj: Option<&Map<String, Value>>) -> Option<String> {
        obj?.get("browseEndpoint")
            .and_then(|b| b.get("browseId"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn is_metadata_separator(text: &str) -> bool {
        matches!(text.trim(), "•" | "·" | "," | "&" | "-" | "|")
    }

    pub fn tab_section_list(renderer: &Map<String, Value>) -> Option<&Map<String, Value>> {
        renderer
            .get("tabs")
            .and_then(Value::as_array)
            .and_then(|tabs| tabs.first())
            .and_then(|t| t.pointer("/tabRenderer/content/sectionListRenderer"))
            .and_then(Value::as_object)
    }

    pub fn primary_section_list(response: &Map<String, Value>) -> Option<&Map<String, Value>> {
        let contents = response.get("contents").and_then(Value::as_object)?;
        contents
            .get("singleColumnBrowseResultsRenderer")
            .and_then(Value::as_object)
            .and_then(Self::tab_section_list)
            .or_else(|| {
                contents
                    .get("twoColumnBrowseResultsRenderer")
                    .and_then(Value::as_object)
                    .and_then(Self::tab_section_list)
            })
            .or_else(|| contents.get("sectionListRenderer").and_then(Value::as_object))
    }

    pub fn secondary_section_list(response: &Map<String, Value>) -> Option<&Map<String, Value>> {
        Self::map_pointer(
            response,
            "/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer",
        )
        .and_then(Value::as_object)
    }

    pub fn page_title(response: &Map<String, Value>) -> Option<String> {
        let header = response.get("header").and_then(Value::as_object)?;
        for key in [
            "musicHeaderRenderer",
            "musicDetailHeaderRenderer",
            "musicResponsiveHeaderRenderer",
            "musicVisualHeaderRenderer",
            "musicImmersiveHeaderRenderer",
        ] {
            if let Some(title) = header
                .get(key)
                .and_then(Value::as_object)
                .and_then(|h| Self::run_text(h.get("title").and_then(Value::as_object)))
            {
                return Some(title);
            }
        }
        None
    }

    pub fn search_sections(response: &Map<String, Value>) -> Option<&Vec<Value>> {
        Self::map_pointer(
            response,
            "/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
        )
        .and_then(Value::as_array)
        .or_else(|| {
            Self::map_pointer(response, "/contents/sectionListRenderer/contents")
                .and_then(Value::as_array)
        })
    }

    pub fn parse_browse_response(
        response: &Map<String, Value>,
        untitled_shelf_title: Option<&str>,
    ) -> ParsedBrowse {
        let mut parsed = ParsedBrowse::default();
        let response_val = Value::Object(response.clone());

        let mut push_section = |title: String,
                                items: Vec<YTItem>,
                                browse: Option<(Option<String>, Option<String>)>| {
            if items.is_empty() {
                return;
            }
            if let Some(b) = browse {
                parsed.section_browse_ids.insert(title.clone(), b);
            }
            parsed.sections.push((title, items));
        };

        for shelf in Self::find_all_objects(&response_val, "musicShelfRenderer") {
            let title = Self::run_text(shelf.get("title").and_then(Value::as_object))
                .or_else(|| untitled_shelf_title.map(ToString::to_string))
                .unwrap_or_else(|| "Items".to_string());
            let items: Vec<YTItem> = shelf
                .get("contents")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|el| el.as_object().and_then(YouTubeItemParser::parse_item))
                        .collect()
                })
                .unwrap_or_default();
            let browse_ep =
                Self::map_pointer(shelf, "/bottomEndpoint/browseEndpoint").and_then(Value::as_object);
            let browse = browse_ep.map(|ep| {
                (
                    ep.get("browseId").and_then(Value::as_str).map(ToString::to_string),
                    ep.get("params").and_then(Value::as_str).map(ToString::to_string),
                )
            });
            for tok in find_continuation_tokens(&Value::Object(shelf.clone())) {
                parsed.continuation_branches.push(ContinuationBranch {
                    token: tok,
                    section_title: Some(title.clone()),
                });
            }
            push_section(title, items, browse);
        }

        for shelf in Self::find_all_objects(&response_val, "musicCarouselShelfRenderer") {
            let title = Self::run_text(
                Self::map_pointer(shelf, "/header/musicCarouselShelfBasicHeaderRenderer/title")
                    .and_then(Value::as_object),
            )
            .or_else(|| untitled_shelf_title.map(ToString::to_string))
            .unwrap_or_else(|| "Items".to_string());
            let items: Vec<YTItem> = shelf
                .get("contents")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|el| el.as_object().and_then(YouTubeItemParser::parse_item))
                        .collect()
                })
                .unwrap_or_default();
            let browse_ep = Self::map_pointer(
                shelf,
                "/header/musicCarouselShelfBasicHeaderRenderer/moreContentButton/buttonRenderer/navigationEndpoint/browseEndpoint",
            )
            .and_then(Value::as_object);
            let browse = browse_ep.map(|ep| {
                (
                    ep.get("browseId").and_then(Value::as_str).map(ToString::to_string),
                    ep.get("params").and_then(Value::as_str).map(ToString::to_string),
                )
            });
            push_section(title, items, browse);
        }

        for shelf in Self::find_all_objects(&response_val, "musicPlaylistShelfRenderer") {
            let title = untitled_shelf_title
                .unwrap_or("Playlist")
                .to_string();
            let items: Vec<YTItem> = shelf
                .get("contents")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|el| el.as_object().and_then(YouTubeItemParser::parse_item))
                        .collect()
                })
                .unwrap_or_default();
            for tok in find_continuation_tokens(&Value::Object(shelf.clone())) {
                parsed.continuation_branches.push(ContinuationBranch {
                    token: tok,
                    section_title: Some(title.clone()),
                });
            }
            push_section(title, items, None);
        }

        for grid in Self::find_all_objects(&response_val, "gridRenderer") {
            let title = Self::run_text(
                Self::map_pointer(grid, "/header/gridHeaderRenderer/title")
                    .and_then(Value::as_object),
            )
            .or_else(|| untitled_shelf_title.map(ToString::to_string))
            .unwrap_or_else(|| "Items".to_string());
            let items: Vec<YTItem> = grid
                .get("items")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|el| el.as_object().and_then(YouTubeItemParser::parse_item))
                        .collect()
                })
                .unwrap_or_default();
            for tok in find_continuation_tokens(&Value::Object(grid.clone())) {
                parsed.continuation_branches.push(ContinuationBranch {
                    token: tok,
                    section_title: Some(title.clone()),
                });
            }
            push_section(title, items, None);
        }

        parsed
    }

    pub fn parse_home_page(response: &Map<String, Value>) -> HomePageData {
        let mut chips = Vec::new();
        let response_val = Value::Object(response.clone());
        for chip_obj in Self::find_all_objects(&response_val, "chipCloudChipRenderer") {
            if let Some(title) = Self::run_text(chip_obj.get("text").and_then(Value::as_object)) {
                let ep = Self::map_pointer(chip_obj, "/navigationEndpoint/browseEndpoint")
                    .and_then(Value::as_object);
                chips.push(Chip {
                    title,
                    params: ep
                        .and_then(|e| e.get("params"))
                        .and_then(Value::as_str)
                        .map(ToString::to_string),
                    browse_id: ep
                        .and_then(|e| e.get("browseId"))
                        .and_then(Value::as_str)
                        .map(ToString::to_string),
                });
            }
        }
        let parsed = Self::parse_browse_response(response, None);
        let mut header_meta: HashMap<String, (Option<String>, Option<String>, Option<String>, bool, bool)> =
            HashMap::new();
        for shelf in Self::find_all_objects(&response_val, "musicCarouselShelfRenderer") {
            let hdr = match shelf
                .get("header")
                .and_then(|h| h.get("musicCarouselShelfBasicHeaderRenderer"))
                .and_then(Value::as_object)
            {
                Some(h) => h,
                None => continue,
            };
            let Some(title) = Self::run_text(hdr.get("title").and_then(Value::as_object)) else {
                continue;
            };
            let strapline = Self::run_text(hdr.get("strapline").and_then(Value::as_object));
            let thumb = Self::map_pointer(
                hdr,
                "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
            )
            .and_then(Value::as_array)
            .and_then(|arr| arr.last())
            .and_then(|t| t.get("url"))
            .and_then(Value::as_str)
            .map(ToString::to_string);
            let h_browse = Self::map_pointer(hdr, "/title/runs/0/navigationEndpoint/browseEndpoint")
                .and_then(|b| b.get("browseId"))
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let is_sub = hdr.get("numItemsPerColumn").is_some();
            header_meta.insert(title, (strapline, thumb, h_browse, is_sub, false));
        }
        for shelf in Self::find_all_objects(&response_val, "musicShelfRenderer") {
            let title = Self::run_text(shelf.get("title").and_then(Value::as_object))
                .unwrap_or_else(|| "Items".to_string());
            header_meta.entry(title).or_insert((None, None, None, false, true));
        }
        let sections = parsed
            .sections
            .into_iter()
            .map(|(title, items)| {
                let browse = parsed.section_browse_ids.get(&title).cloned();
                let meta = header_meta.get(&title);
                HomeSection {
                    title,
                    items,
                    subtitle: meta.and_then(|m| m.0.clone()),
                    browse_id: browse.as_ref().and_then(|b| b.0.clone()),
                    params: browse.and_then(|b| b.1),
                    is_list_style: meta.is_some_and(|m| m.4),
                    is_category_component: false,
                    is_multi_row: meta.is_some_and(|m| m.3),
                    continuation: None,
                    has_title: true,
                    is_personal: false,
                    thumbnail: meta.and_then(|m| m.1.clone()),
                    header_browse_id: meta.and_then(|m| m.2.clone()),
                    num_items_per_column: None,
                    is_responsive_list: false,
                }
            })
            .collect();
        let continuation = parsed
            .continuation_branches
            .into_iter()
            .next()
            .map(|b| b.token);
        HomePageData {
            chips,
            sections,
            continuation,
        }
    }
}
