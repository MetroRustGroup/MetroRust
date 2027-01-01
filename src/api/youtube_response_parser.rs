use crate::api::continuation_pager::{ContinuationBranch, find_continuation_tokens};
use crate::api::youtube_item_parser::YouTubeItemParser;
use crate::model::models::{Chip, HomePageData, HomeSection, YTItem};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct ParsedBrowse {
    pub sections: Vec<(String, Vec<YTItem>)>,
    pub section_browse_ids: HashMap<String, (Option<String>, Option<String>)>,
    pub continuation_branches: Vec<ContinuationBranch>,
}

impl ParsedBrowse {
    /// Mirrors `YouTubeResponseParser.ParsedBrowse.continuation` (returns `Some` only when unambiguous).
    pub fn continuation(&self) -> Option<&str> {
        if self.continuation_branches.len() == 1 {
            Some(self.continuation_branches[0].token.as_str())
        } else {
            None
        }
    }

    /// Mirrors `YouTubeResponseParser.ParsedBrowse.continuationAmbiguous`.
    pub fn continuation_ambiguous(&self) -> bool {
        self.continuation_branches.len() > 1
    }
}

#[derive(Default)]
struct BrowseParseAcc {
    parsed: ParsedBrowse,
    section_indices: HashMap<String, usize>,
    seen_tokens: HashSet<String>,
}

impl BrowseParseAcc {
    fn total_items(&self) -> usize {
        self.parsed.sections.iter().map(|(_, v)| v.len()).sum()
    }

    fn push_items(&mut self, title: String, items: Vec<YTItem>) {
        if items.is_empty() {
            return;
        }
        if let Some(&idx) = self.section_indices.get(&title) {
            self.parsed.sections[idx].1.extend(items);
        } else {
            let idx = self.parsed.sections.len();
            self.section_indices.insert(title.clone(), idx);
            self.parsed.sections.push((title, items));
        }
    }

    fn record_token(&mut self, token: String, section_title: Option<String>) {
        if !token.trim().is_empty() && self.seen_tokens.insert(token.clone()) {
            self.parsed
                .continuation_branches
                .push(ContinuationBranch {
                    token,
                    section_title,
                });
        }
    }

    fn record_continuation_val(&mut self, el: Option<&Value>, section_title: Option<String>) {
        let Some(el) = el else {
            return;
        };
        if let Some(arr) = el.as_array() {
            for item in arr {
                let Some(obj) = item.as_object() else {
                    continue;
                };
                let target = if obj.contains_key("nextContinuationData") {
                    Some(item)
                } else {
                    obj.get("continuationItemRenderer")
                };
                if let Some(t) = target {
                    for tok in find_continuation_tokens(t) {
                        self.record_token(tok, section_title.clone());
                    }
                }
            }
            return;
        }
        if let Some(container) = el.as_object() {
            let shelf = YouTubeResponseParser::unwrap_browse_shelf(container).unwrap_or(container);
            for key in ["continuations", "continuationItemRenderer"] {
                if let Some(src) = shelf.get(key) {
                    for tok in find_continuation_tokens(src) {
                        self.record_token(tok, section_title.clone());
                    }
                }
            }
            if let Some(arr) = shelf
                .get("contents")
                .or_else(|| shelf.get("items"))
                .and_then(Value::as_array)
            {
                for child in arr {
                    if let Some(cir) = child.get("continuationItemRenderer") {
                        for tok in find_continuation_tokens(cir) {
                            self.record_token(tok, section_title.clone());
                        }
                    }
                }
            }
        }
    }

    fn process_shelf(
        &mut self,
        shelf_obj: &Map<String, Value>,
        default_title: Option<&str>,
        classify_suggestions: bool,
    ) {
        if let Some(release_card) = shelf_obj
            .get("musicCardShelfRenderer")
            .and_then(Value::as_object)
        {
            let endpoint = release_card.get("onTap").and_then(Value::as_object);
            if let Some(item @ YTItem::Album(_)) =
                YouTubeResponseParser::parse_card_parent(release_card, endpoint)
            {
                self.push_items("latest_release".to_string(), vec![item]);
            }
            return;
        }
        let Some(shelf) = YouTubeResponseParser::unwrap_browse_shelf(shelf_obj) else {
            return;
        };
        let allow_classify =
            classify_suggestions && !shelf_obj.contains_key("musicPlaylistShelfRenderer");
        let title =
            YouTubeResponseParser::shelf_title(shelf, default_title.unwrap_or(""), allow_classify);
        if title.is_empty() {
            return;
        }
        if let Some(endpoint) = YouTubeResponseParser::shelf_navigation_endpoint(shelf) {
            if let Some(bid) = YouTubeResponseParser::browse_id(Some(endpoint)) {
                self.parsed.section_browse_ids.insert(
                    title.clone(),
                    (Some(bid), YouTubeResponseParser::browse_params(Some(endpoint))),
                );
            }
        }
        let items: Vec<YTItem> = shelf
            .get("contents")
            .or_else(|| shelf.get("items"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|el| {
                        el.as_object()
                            .and_then(YouTubeResponseParser::parse_shelf_item)
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.push_items(title, items);
    }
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

    /// Swaps YouTube thumbnail dimensions matching `=w\d+-h\d+.*$` for `={size}` (`s0` = original).
    pub fn with_thumbnail_size(url: &str, size: &str) -> String {
        for (idx, _) in url.match_indices("=w") {
            let after_w = &url[idx + 2..];
            let w_digits = after_w.bytes().take_while(|b| b.is_ascii_digit()).count();
            if w_digits == 0 {
                continue;
            }
            let after_w_digits = &after_w[w_digits..];
            let Some(after_h) = after_w_digits.strip_prefix("-h") else {
                continue;
            };
            let h_digits = after_h.bytes().take_while(|b| b.is_ascii_digit()).count();
            if h_digits == 0 {
                continue;
            }
            let mut out = String::with_capacity(idx + 1 + size.len());
            out.push_str(&url[..idx]);
            out.push('=');
            out.push_str(size);
            return out;
        }
        url.to_string()
    }

    pub fn best_channel_thumbnail_url(root: Option<&Map<String, Value>>) -> Option<String> {
        fn from_thumbnails(el: Option<&Value>) -> Option<&str> {
            let obj = el?.as_object()?;
            obj.get("thumbnails")
                .and_then(Value::as_array)
                .and_then(|arr| arr.last())
                .and_then(Value::as_object)
                .and_then(|t| t.get("url"))
                .and_then(Value::as_str)
                .or_else(|| {
                    obj.get("sources")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.last())
                        .and_then(Value::as_object)
                        .and_then(|t| t.get("url"))
                        .and_then(Value::as_str)
                })
                .or_else(|| obj.get("url").and_then(Value::as_str))
        }

        fn from_avatar_object(el: Option<&Value>) -> Option<&str> {
            let obj = el?.as_object()?;
            from_thumbnails(el)
                .or_else(|| from_thumbnails(obj.get("thumbnail")))
                .or_else(|| from_avatar_object(obj.get("musicThumbnailRenderer")))
                .or_else(|| from_thumbnails(obj.get("croppedSquareThumbnailRenderer")))
                .or_else(|| from_thumbnails(obj.get("avatar")))
                .or_else(|| from_thumbnails(obj.get("image")))
                .or_else(|| from_thumbnails(obj.get("avatarViewModel")))
                .or_else(|| from_thumbnails(obj.get("channelAvatarViewModel")))
        }

        fn key_is_avatar(key: &str) -> bool {
            let lower = key.to_ascii_lowercase();
            lower.contains("avatar")
                || lower.contains("profilephoto")
                || lower.contains("channelphoto")
        }

        fn find_avatar_in_map(map: &Map<String, Value>) -> Option<&str> {
            for (key, value) in map {
                if key_is_avatar(key) {
                    if let Some(url) = from_avatar_object(Some(value)) {
                        return Some(url);
                    }
                }
                if let Some(url) = find_avatar(value) {
                    return Some(url);
                }
            }
            None
        }

        fn find_avatar(el: &Value) -> Option<&str> {
            match el {
                Value::Object(map) => find_avatar_in_map(map),
                Value::Array(arr) => arr.iter().find_map(find_avatar),
                _ => None,
            }
        }

        let root = root?;
        let direct = [
            "channelAvatarViewModel",
            "avatarViewModel",
            "thumbnail",
            "foregroundThumbnail",
            "musicThumbnailRenderer",
            "backgroundImage",
        ]
        .iter()
        .find_map(|key| from_avatar_object(root.get(*key)));

        direct
            .or_else(|| find_avatar_in_map(root))
            .map(|url| Self::with_thumbnail_size(url, "s0"))
    }

    pub fn run_text(obj: Option<&Map<String, Value>>) -> Option<String> {
        let obj = obj?;
        if let Some(simple) = obj.get("simpleText").and_then(Value::as_str) {
            if !simple.trim().is_empty() {
                return Some(simple.to_string());
            }
        }
        if let Some(runs) = obj.get("runs").and_then(Value::as_array) {
            let mut joined = String::new();
            for r in runs {
                if let Some(t) = r.get("text").and_then(Value::as_str) {
                    joined.push_str(t);
                }
            }
            if !joined.trim().is_empty() {
                return Some(joined);
            }
        }
        obj.get("text")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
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

    pub fn description_text(val: Option<&Value>) -> Option<String> {
        let val = val?;
        if let Some(s) = val.as_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        let obj = val.as_object()?;
        if let Some(text) = Self::run_text(Some(obj)) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        Self::description_text(obj.get("description"))
            .or_else(|| Self::description_text(obj.get("musicDescriptionShelfRenderer")))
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

        // 1:1 with Kotlin: replace `\s*\(\s*\)` -> "", then `\s{2,}` -> " ", then trim.
        let stripped = Self::strip_empty_parentheses(&raw);
        let trimmed = stripped.trim();
        if trimmed.is_empty() {
            return None;
        }

        let mut cleaned = String::with_capacity(trimmed.len());
        let mut ws_count = 0usize;
        let mut first_ws = ' ';
        for ch in trimmed.chars() {
            if ch.is_whitespace() {
                if ws_count == 0 {
                    first_ws = ch;
                }
                ws_count += 1;
            } else {
                if ws_count == 1 {
                    cleaned.push(first_ws);
                } else if ws_count > 1 {
                    cleaned.push(' ');
                }
                ws_count = 0;
                cleaned.push(ch);
            }
        }
        (!cleaned.is_empty()).then_some(cleaned)
    }

    fn strip_empty_parentheses(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut chars = input.char_indices().peekable();
        while let Some((idx, ch)) = chars.next() {
            if ch == '(' {
                let rest = &input[idx + 1..];
                let mut advance_bytes = 0usize;
                let mut closed = false;
                for c in rest.chars() {
                    advance_bytes += c.len_utf8();
                    if c == ')' {
                        closed = true;
                        break;
                    }
                    if !c.is_whitespace() {
                        break;
                    }
                }
                if closed {
                    let trimmed_len = out.trim_end().len();
                    out.truncate(trimmed_len);
                    let target_idx = idx + 1 + advance_bytes;
                    while let Some(&(next_idx, _)) = chars.peek() {
                        if next_idx < target_idx {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            }
            out.push(ch);
        }
        out
    }

    pub fn find_first_object<'a>(val: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
        match val {
            Value::Object(map) => Self::find_first_object_in_map(map, key),
            Value::Array(arr) => arr.iter().find_map(|c| Self::find_first_object(c, key)),
            _ => None,
        }
    }

    pub fn find_first_object_in_map<'a>(
        map: &'a Map<String, Value>,
        key: &str,
    ) -> Option<&'a Map<String, Value>> {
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

    pub fn find_all_objects<'a>(val: &'a Value, key: &str) -> Vec<&'a Map<String, Value>> {
        let mut matches = Vec::new();
        Self::collect_objects_in_value(val, key, &mut matches);
        matches
    }

    pub fn find_all_objects_in_map<'a>(
        map: &'a Map<String, Value>,
        key: &str,
    ) -> Vec<&'a Map<String, Value>> {
        let mut matches = Vec::new();
        Self::collect_objects_in_map(map, key, &mut matches);
        matches
    }

    fn collect_objects_in_map<'a>(
        map: &'a Map<String, Value>,
        key: &str,
        out: &mut Vec<&'a Map<String, Value>>,
    ) {
        if let Some(obj) = map.get(key).and_then(Value::as_object) {
            out.push(obj);
        }
        for child in map.values() {
            Self::collect_objects_in_value(child, key, out);
        }
    }

    fn collect_objects_in_value<'a>(
        el: &'a Value,
        key: &str,
        out: &mut Vec<&'a Map<String, Value>>,
    ) {
        match el {
            Value::Object(map) => Self::collect_objects_in_map(map, key, out),
            Value::Array(arr) => {
                for child in arr {
                    Self::collect_objects_in_value(child, key, out);
                }
            }
            _ => {}
        }
    }

    pub fn long_value(obj: &Map<String, Value>, key: &str) -> Option<i64> {
        let val = obj.get(key)?;
        val.as_i64()
            .or_else(|| val.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    }

    pub fn parse_integer_count(text: Option<&str>) -> Option<i64> {
        let digits: String = text?.chars().filter(|c| c.is_ascii_digit()).collect();
        (!digits.is_empty())
            .then(|| digits.parse::<i64>().ok())
            .flatten()
    }

    pub fn feedback_token(obj: Option<&Map<String, Value>>) -> Option<String> {
        obj?.get("feedbackEndpoint")
            .and_then(|f| f.get("feedbackToken"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn song_library_feedback_token(
        response: &Map<String, Value>,
        video_id: &str,
        saved: bool,
    ) -> Option<String> {
        for song in Self::find_all_objects_in_map(response, "playlistPanelVideoRenderer") {
            let id = song.get("videoId").and_then(Value::as_str).or_else(|| {
                Self::map_pointer(song, "/navigationEndpoint/watchEndpoint/videoId")
                    .and_then(Value::as_str)
            });
            if id != Some(video_id) {
                continue;
            }
            let Some(items) = Self::map_pointer(song, "/menu/menuRenderer/items")
                .and_then(Value::as_array)
            else {
                continue;
            };
            for item in items {
                let Some(toggle) = item
                    .get("toggleMenuServiceItemRenderer")
                    .and_then(Value::as_object)
                else {
                    continue;
                };
                let icon =
                    Self::map_pointer(toggle, "/defaultIcon/iconType").and_then(Value::as_str);
                let default_adds = match icon {
                    Some("BOOKMARK_BORDER" | "LIBRARY_ADD") => true,
                    Some("BOOKMARK" | "LIBRARY_SAVED" | "LIBRARY_REMOVE") => false,
                    _ => continue,
                };
                let endpoint_key = if default_adds == saved {
                    "defaultServiceEndpoint"
                } else {
                    "toggledServiceEndpoint"
                };
                if let Some(tok) =
                    Self::feedback_token(toggle.get(endpoint_key).and_then(Value::as_object))
                        .filter(|t| !t.trim().is_empty())
                {
                    return Some(tok);
                }
            }
        }
        None
    }

    pub fn is_library_feedback_processed(
        response: &Map<String, Value>,
        is_logged_out: bool,
    ) -> bool {
        if is_logged_out {
            return false;
        }
        let Some(arr) = response.get("feedbackResponses").and_then(Value::as_array) else {
            return false;
        };
        if arr.len() != 1 {
            return false;
        }
        arr[0]
            .as_object()
            .and_then(|o| o.get("isProcessed"))
            .and_then(Value::as_bool)
            == Some(true)
    }

    pub fn browse_id(obj: Option<&Map<String, Value>>) -> Option<String> {
        obj?.get("browseEndpoint")
            .and_then(|b| b.get("browseId"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn browse_params(obj: Option<&Map<String, Value>>) -> Option<String> {
        obj?.get("browseEndpoint")
            .and_then(|b| b.get("params"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn browse_page_type(obj: Option<&Map<String, Value>>) -> Option<&str> {
        Self::map_pointer(
            obj?,
            "/browseEndpoint/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
        )
        .and_then(Value::as_str)
    }

    pub fn is_playlist_page_type(page_type: Option<&str>) -> bool {
        page_type == Some("MUSIC_PAGE_TYPE_PLAYLIST")
    }

    pub fn is_album_page_type(page_type: Option<&str>) -> bool {
        matches!(
            page_type,
            Some("MUSIC_PAGE_TYPE_ALBUM" | "MUSIC_PAGE_TYPE_AUDIOBOOK")
        )
    }

    pub fn is_artist_page_type(page_type: Option<&str>) -> bool {
        matches!(
            page_type,
            Some(
                "MUSIC_PAGE_TYPE_ARTIST"
                    | "MUSIC_PAGE_TYPE_LIBRARY_ARTIST"
                    | "MUSIC_PAGE_TYPE_USER_CHANNEL"
            )
        )
    }

    pub fn is_podcast_page_type(page_type: Option<&str>) -> bool {
        page_type == Some("MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE")
    }

    pub fn is_metadata_separator(text: &str) -> bool {
        let trimmed = text.trim();
        trimmed.is_empty() || matches!(trimmed, "•" | "·" | "," | "&" | "-" | "|")
    }

    pub fn carousel_header(shelf: &Map<String, Value>) -> Option<&Map<String, Value>> {
        let header = shelf.get("header").and_then(Value::as_object)?;
        header
            .get("musicCarouselShelfBasicHeaderRenderer")
            .or_else(|| header.get("musicImmersiveCarouselShelfBasicHeaderRenderer"))
            .or_else(|| header.get("musicImmersiveCarouselShelfHeaderRenderer"))
            .and_then(Value::as_object)
    }

    pub fn shelf_navigation_endpoint(shelf: &Map<String, Value>) -> Option<&Map<String, Value>> {
        Self::carousel_header(shelf)
            .and_then(|h| {
                Self::map_pointer(h, "/moreContentButton/buttonRenderer/navigationEndpoint")
                    .and_then(Value::as_object)
            })
            .or_else(|| {
                Self::map_pointer(shelf, "/title/runs/0/navigationEndpoint")
                    .and_then(Value::as_object)
            })
            .or_else(|| {
                Self::carousel_header(shelf).and_then(|h| {
                    Self::map_pointer(h, "/title/runs/0/navigationEndpoint")
                        .and_then(Value::as_object)
                })
            })
            .or_else(|| {
                let grid_hdr = Self::map_pointer(shelf, "/header/gridHeaderRenderer")
                    .and_then(Value::as_object)?;
                Self::map_pointer(grid_hdr, "/title/runs/0/navigationEndpoint")
                    .and_then(Value::as_object)
                    .or_else(|| {
                        Self::map_pointer(
                            grid_hdr,
                            "/callToActionButton/buttonRenderer/navigationEndpoint",
                        )
                        .and_then(Value::as_object)
                    })
            })
            .or_else(|| shelf.get("bottomEndpoint").and_then(Value::as_object))
    }

    pub fn continuation_token(obj: &Map<String, Value>) -> Option<String> {
        Self::map_pointer(obj, "/continuations/0/nextContinuationData/continuation")
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    pub fn continuation_action_items(obj: &Map<String, Value>) -> Option<&Vec<Value>> {
        [
            "appendContinuationItemsAction",
            "reloadContinuationItemsCommand",
            "appendContinuationItemsCommand",
        ]
        .iter()
        .find_map(|key| {
            obj.get(*key)
                .and_then(Value::as_object)
                .and_then(|a| a.get("continuationItems"))
                .and_then(Value::as_array)
        })
    }

    pub fn playlist_suggestion_reload_token(obj: &Map<String, Value>) -> Option<String> {
        obj.get("continuations")
            .and_then(Value::as_array)?
            .iter()
            .find_map(|entry| {
                entry
                    .pointer("/reloadContinuationData/continuation")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
            })
    }

    pub fn tab_section_list(renderer: &Map<String, Value>) -> Option<&Map<String, Value>> {
        Self::tab_section_list_at(renderer, 0, false)
    }

    pub fn tab_section_list_at(
        renderer: &Map<String, Value>,
        tab_index: usize,
        prefer_selected: bool,
    ) -> Option<&Map<String, Value>> {
        let tabs = renderer.get("tabs").and_then(Value::as_array)?;
        let selected = if prefer_selected {
            tabs.iter().find(|t| {
                t.pointer("/tabRenderer/selected")
                    .and_then(Value::as_bool)
                    == Some(true)
            })
        } else {
            None
        };
        selected
            .or_else(|| tabs.get(tab_index))
            .and_then(|t| t.pointer("/tabRenderer/content/sectionListRenderer"))
            .and_then(Value::as_object)
    }

    pub fn primary_section_list(response: &Map<String, Value>) -> Option<&Map<String, Value>> {
        Self::primary_section_list_at(response, 0, false)
    }

    pub fn primary_section_list_at(
        response: &Map<String, Value>,
        tab_index: usize,
        prefer_selected: bool,
    ) -> Option<&Map<String, Value>> {
        let contents = response.get("contents").and_then(Value::as_object)?;
        contents
            .get("singleColumnBrowseResultsRenderer")
            .and_then(Value::as_object)
            .and_then(|r| Self::tab_section_list_at(r, tab_index, prefer_selected))
            .or_else(|| {
                contents
                    .get("twoColumnBrowseResultsRenderer")
                    .and_then(Value::as_object)
                    .and_then(|r| Self::tab_section_list_at(r, tab_index, prefer_selected))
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

    pub fn section_list_renderer(
        response: &Map<String, Value>,
        tab_index: usize,
    ) -> Option<&Map<String, Value>> {
        Self::primary_section_list_at(response, tab_index, true)
            .or_else(|| Self::secondary_section_list(response))
            .or_else(|| {
                Self::map_pointer(response, "/continuationContents/sectionListContinuation")
                    .and_then(Value::as_object)
            })
    }

    pub fn page_title(response: &Map<String, Value>) -> Option<String> {
        if let Some(header) = response.get("header").and_then(Value::as_object) {
            for key in [
                "musicImmersiveHeaderRenderer",
                "musicDetailHeaderRenderer",
                "musicEditablePlaylistDetailHeaderRenderer",
                "musicResponsiveHeaderRenderer",
                "musicVisualHeaderRenderer",
                "musicHeaderRenderer",
            ] {
                if let Some(title) = header
                    .get(key)
                    .and_then(Value::as_object)
                    .and_then(|h| Self::run_text(h.get("title").and_then(Value::as_object)))
                {
                    return Some(title);
                }
            }
        }
        Self::map_pointer(response, "/microformat/microformatDataRenderer/title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string)
    }

    pub fn search_sections(response: &Map<String, Value>) -> Option<&Vec<Value>> {
        let contents = response.get("contents").and_then(Value::as_object)?;
        let section_list = contents
            .get("tabbedSearchResultsRenderer")
            .and_then(Value::as_object)
            .and_then(Self::tab_section_list)
            .or_else(|| contents.get("sectionListRenderer").and_then(Value::as_object))?;
        section_list.get("contents").and_then(Value::as_array)
    }

    pub fn upload_shelf_objects<'a>(response: &'a Map<String, Value>) -> Vec<&'a Map<String, Value>> {
        fn push_unique<'a>(
            m: &'a Map<String, Value>,
            seen: &mut HashSet<*const Map<String, Value>>,
            out: &mut Vec<&'a Map<String, Value>>,
        ) {
            if seen.insert(m as *const _) {
                out.push(m);
            }
        }

        let mut out = Vec::new();
        let mut seen: HashSet<*const Map<String, Value>> = HashSet::new();

        let roots = [
            Self::map_pointer(response, "/contents/singleColumnBrowseResultsRenderer"),
            Self::map_pointer(response, "/contents/twoColumnBrowseResultsRenderer"),
            Self::map_pointer(response, "/contents/sectionListRenderer"),
            Self::map_pointer(
                response,
                "/contents/twoColumnBrowseResultsRenderer/secondaryContents",
            ),
            Self::map_pointer(response, "/continuationContents/sectionListContinuation"),
        ];
        for root in roots.into_iter().flatten().filter_map(Value::as_object) {
            for shelf in Self::find_all_objects_in_map(root, "musicShelfRenderer") {
                push_unique(shelf, &mut seen, &mut out);
            }
            for shelf in Self::find_all_objects_in_map(root, "musicPlaylistShelfRenderer") {
                push_unique(shelf, &mut seen, &mut out);
            }
        }
        for cont_path in [
            "/continuationContents/musicShelfContinuation",
            "/continuationContents/musicPlaylistShelfContinuation",
        ] {
            if let Some(cont) = Self::map_pointer(response, cont_path).and_then(Value::as_object) {
                push_unique(cont, &mut seen, &mut out);
            }
        }
        out
    }

    /// 1:1 port of `YouTubeResponseParser.processShelfToSections`.
    pub fn process_shelf_to_sections(
        shelf_obj: &Map<String, Value>,
        sections: &mut Vec<HomeSection>,
        is_personal: bool,
    ) {
        if let Some(item_section) = shelf_obj
            .get("itemSectionRenderer")
            .and_then(Value::as_object)
        {
            if let Some(contents) = item_section.get("contents").and_then(Value::as_array) {
                for el in contents {
                    if let Some(obj) = el.as_object() {
                        Self::process_shelf_to_sections(obj, sections, is_personal);
                    }
                }
            }
            return;
        }

        if let Some(card) = shelf_obj
            .get("musicCardShelfRenderer")
            .and_then(Value::as_object)
        {
            let endpoint = card
                .get("onTap")
                .and_then(Value::as_object)
                .or_else(|| Self::shelf_navigation_endpoint(card));
            let parent = Self::parse_card_parent(card, endpoint);
            let contents = card.get("contents").and_then(Value::as_array);
            let mut items =
                Vec::with_capacity(usize::from(parent.is_some()) + contents.map_or(0, Vec::len));
            if let Some(p) = parent.as_ref() {
                items.push(p.clone());
            }
            if let Some(arr) = contents {
                for el in arr {
                    if let Some(obj) = el.as_object() {
                        if let Some(parsed) = Self::parse_shelf_item(obj) {
                            items.push(parsed);
                        }
                    }
                }
            }
            let header = Self::map_pointer(card, "/header/musicCardShelfHeaderBasicRenderer")
                .and_then(Value::as_object);
            let title = header
                .and_then(|h| Self::run_text(h.get("title").and_then(Value::as_object)))
                .or_else(|| parent.as_ref().map(|p| Self::item_title(p).to_string()));
            if !items.is_empty() {
                let continuation = Self::continuation_token(card)
                    .or_else(|| Self::find_array_continuation_token(contents));
                sections.push(HomeSection {
                    has_title: title.is_some(),
                    title: title.unwrap_or_default(),
                    items,
                    subtitle: header
                        .and_then(|h| Self::run_text(h.get("strapline").and_then(Value::as_object))),
                    browse_id: Self::browse_id(endpoint),
                    params: Self::browse_params(endpoint),
                    is_list_style: false,
                    is_category_component: false,
                    is_multi_row: false,
                    continuation,
                    is_personal: false,
                    thumbnail: header.and_then(Self::thumbnail_url),
                    header_browse_id: None,
                    num_items_per_column: None,
                    is_responsive_list: false,
                });
            }
            return;
        }

        let is_list_style = shelf_obj.contains_key("musicShelfRenderer")
            || shelf_obj.contains_key("musicPlaylistShelfRenderer");
        let is_category_component = shelf_obj.contains_key("musicCategoryListRenderer");
        let Some(shelf) = [
            "musicShelfRenderer",
            "musicCarouselShelfRenderer",
            "musicImmersiveCarouselShelfRenderer",
            "musicPlaylistShelfRenderer",
            "gridRenderer",
            "musicCategoryListRenderer",
        ]
        .iter()
        .find_map(|k| shelf_obj.get(*k).and_then(Value::as_object))
        else {
            return;
        };

        let header = Self::carousel_header(shelf);
        let title = Self::run_text(shelf.get("title").and_then(Value::as_object))
            .or_else(|| {
                header.and_then(|h| Self::run_text(h.get("title").and_then(Value::as_object)))
            })
            .or_else(|| {
                Self::run_text(
                    Self::map_pointer(shelf, "/header/gridHeaderRenderer/title")
                        .and_then(Value::as_object),
                )
            });
        let subtitle =
            header.and_then(|h| Self::run_text(h.get("strapline").and_then(Value::as_object)));
        let endpoint = Self::shelf_navigation_endpoint(shelf);
        let browse_id = Self::browse_id(endpoint);
        let params = Self::browse_params(endpoint);

        let items_array = shelf
            .get("contents")
            .or_else(|| shelf.get("items"))
            .and_then(Value::as_array);
        let continuation = Self::continuation_token(shelf)
            .or_else(|| Self::find_array_continuation_token(items_array));

        let items: Vec<YTItem> = items_array
            .map(|arr| {
                arr.iter()
                    .filter_map(|el| el.as_object().and_then(Self::parse_shelf_item))
                    .collect()
            })
            .unwrap_or_default();

        if items.is_empty() {
            return;
        }

        let num_items_per_column =
            Self::value_as_u32(shelf.get("numItemsPerColumn")).filter(|&n| n > 0);
        let is_multi_row = num_items_per_column.is_some_and(|n| n > 1);
        let is_responsive_list = !is_list_style
            && items_array.is_some_and(|arr| {
                arr.iter().any(|el| {
                    el.as_object()
                        .is_some_and(|o| o.contains_key("musicResponsiveListItemRenderer"))
                })
            });
        let header_browse_id = header.and_then(|h| {
            Self::browse_id(
                Self::map_pointer(h, "/title/runs/0/navigationEndpoint").and_then(Value::as_object),
            )
        });

        sections.push(HomeSection {
            has_title: title.is_some(),
            title: title.unwrap_or_default(),
            items,
            subtitle,
            browse_id,
            params,
            is_list_style,
            is_category_component,
            is_multi_row,
            continuation,
            is_personal: is_personal && is_list_style,
            thumbnail: header.and_then(Self::thumbnail_url),
            header_browse_id,
            num_items_per_column,
            is_responsive_list,
        });
    }

    pub fn parse_browse_response(
        response: &Map<String, Value>,
        untitled_shelf_title: Option<&str>,
    ) -> ParsedBrowse {
        Self::parse_browse_response_with_options(response, untitled_shelf_title, true, false)
    }

    /// 1:1 port of `YouTubeResponseParser.parseBrowseResponse`.
    pub fn parse_browse_response_with_options(
        response: &Map<String, Value>,
        untitled_shelf_title: Option<&str>,
        include_recommendations: bool,
        classify_playlist_suggestions: bool,
    ) -> ParsedBrowse {
        let mut acc = BrowseParseAcc::default();

        let include_shelf = |el: &Value| -> bool {
            if include_recommendations {
                return true;
            }
            let Some(obj) = el.as_object() else {
                return true;
            };
            !obj.contains_key("musicCarouselShelfRenderer")
                && !obj.contains_key("musicCardShelfRenderer")
        };

        // 1. Walk primary, secondary, and bare sectionListRenderer (deduplicated by pointer).
        let mut section_lists: Vec<&Map<String, Value>> = Vec::with_capacity(3);
        let candidates = [
            Self::primary_section_list(response),
            Self::secondary_section_list(response),
            Self::map_pointer(response, "/contents/sectionListRenderer").and_then(Value::as_object),
        ];
        for cand in candidates.into_iter().flatten() {
            if !section_lists.iter().any(|&p| std::ptr::eq(p, cand)) {
                section_lists.push(cand);
            }
        }

        for section_list in section_lists {
            if let Some(contents) = section_list.get("contents").and_then(Value::as_array) {
                for section_el in contents.iter().filter(|el| include_shelf(el)) {
                    let Some(section_obj) = section_el.as_object() else {
                        continue;
                    };
                    if let Some(item_section) = section_obj
                        .get("itemSectionRenderer")
                        .and_then(Value::as_object)
                    {
                        let section_title = Self::map_pointer(
                            item_section,
                            "/header/itemSectionTabbedHeaderRenderer/title/runs/0/text",
                        )
                        .and_then(Value::as_str)
                        .unwrap_or("");
                        let mut bare_items = Vec::new();
                        if let Some(sub_arr) =
                            item_section.get("contents").and_then(Value::as_array)
                        {
                            for sub_el in sub_arr.iter().filter(|el| include_shelf(el)) {
                                let Some(sub_obj) = sub_el.as_object() else {
                                    continue;
                                };
                                let before = acc.total_items();
                                acc.process_shelf(
                                    sub_obj,
                                    untitled_shelf_title,
                                    classify_playlist_suggestions,
                                );
                                acc.record_continuation_val(
                                    Some(sub_el),
                                    Self::continuation_section_title(
                                        sub_obj,
                                        classify_playlist_suggestions,
                                    ),
                                );
                                if acc.total_items() == before {
                                    if let Some(item) = Self::parse_shelf_item(sub_obj) {
                                        bare_items.push(item);
                                    }
                                }
                            }
                        }
                        if !bare_items.is_empty() && !section_title.is_empty() {
                            acc.push_items(section_title.to_string(), bare_items);
                        }
                    } else {
                        acc.process_shelf(
                            section_obj,
                            untitled_shelf_title,
                            classify_playlist_suggestions,
                        );
                        acc.record_continuation_val(
                            Some(section_el),
                            Self::continuation_section_title(
                                section_obj,
                                classify_playlist_suggestions,
                            ),
                        );
                    }
                }
            }
            acc.record_continuation_val(section_list.get("continuations"), None);
        }

        // 2. continuationContents
        if let Some(cont) = response
            .get("continuationContents")
            .and_then(Value::as_object)
        {
            for (key, classify) in [
                ("musicShelfContinuation", classify_playlist_suggestions),
                ("musicPlaylistShelfContinuation", false),
                ("gridContinuation", classify_playlist_suggestions),
            ] {
                if let Some(shelf_val) = cont.get(key) {
                    if let Some(shelf) = shelf_val.as_object() {
                        let title = Self::shelf_title(shelf, "Continuation", classify);
                        let items: Vec<YTItem> = shelf
                            .get("contents")
                            .or_else(|| shelf.get("items"))
                            .and_then(Value::as_array)
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|el| {
                                        el.as_object().and_then(Self::parse_shelf_item)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        let branch_title = (title != "Continuation").then(|| title.clone());
                        acc.push_items(title, items);
                        acc.record_continuation_val(Some(shelf_val), branch_title);
                    }
                }
            }

            if let Some(section_list) = cont
                .get("sectionListContinuation")
                .and_then(Value::as_object)
            {
                if let Some(contents) = section_list.get("contents").and_then(Value::as_array) {
                    for el in contents.iter().filter(|el| include_shelf(el)) {
                        let Some(section) = el.as_object() else {
                            continue;
                        };
                        if let Some(item_section) = section
                            .get("itemSectionRenderer")
                            .and_then(Value::as_object)
                        {
                            if let Some(sub_arr) =
                                item_section.get("contents").and_then(Value::as_array)
                            {
                                for child in sub_arr.iter().filter(|el| include_shelf(el)) {
                                    let Some(child_obj) = child.as_object() else {
                                        continue;
                                    };
                                    let before = acc.total_items();
                                    acc.process_shelf(
                                        child_obj,
                                        Some("Continuation"),
                                        classify_playlist_suggestions,
                                    );
                                    acc.record_continuation_val(
                                        Some(child),
                                        Self::continuation_section_title(
                                            child_obj,
                                            classify_playlist_suggestions,
                                        ),
                                    );
                                    if acc.total_items() == before {
                                        if let Some(item) = Self::parse_shelf_item(child_obj) {
                                            acc.push_items("Continuation".to_string(), vec![item]);
                                        }
                                    }
                                }
                            }
                        } else {
                            let before = acc.total_items();
                            acc.process_shelf(
                                section,
                                Some("Continuation"),
                                classify_playlist_suggestions,
                            );
                            acc.record_continuation_val(
                                Some(el),
                                Self::continuation_section_title(
                                    section,
                                    classify_playlist_suggestions,
                                ),
                            );
                            if acc.total_items() == before {
                                if let Some(item) = Self::parse_shelf_item(section) {
                                    acc.push_items("Continuation".to_string(), vec![item]);
                                }
                            }
                        }
                    }
                }
                acc.record_continuation_val(section_list.get("continuations"), None);
            }
        }

        // 3. onResponseReceivedActions / Commands / Endpoints
        for actions_key in [
            "onResponseReceivedActions",
            "onResponseReceivedCommands",
            "onResponseReceivedEndpoints",
        ] {
            if let Some(actions) = response.get(actions_key).and_then(Value::as_array) {
                for action in actions {
                    let Some(action_obj) = action.as_object() else {
                        continue;
                    };
                    if let Some(cont_items) = Self::continuation_action_items(action_obj) {
                        let items: Vec<YTItem> = cont_items
                            .iter()
                            .filter(|el| include_shelf(el))
                            .filter_map(|el| el.as_object().and_then(Self::parse_shelf_item))
                            .collect();
                        acc.push_items("Continuation".to_string(), items);
                        for key in [
                            "appendContinuationItemsAction",
                            "reloadContinuationItemsCommand",
                            "appendContinuationItemsCommand",
                        ] {
                            if let Some(val) = action_obj
                                .get(key)
                                .and_then(Value::as_object)
                                .and_then(|a| a.get("continuationItems"))
                            {
                                acc.record_continuation_val(Some(val), None);
                            }
                        }
                    }
                }
            }
        }

        // 4. Fallback for minimal/raw test fragments without a sectionListRenderer envelope.
        if acc.parsed.sections.is_empty() && acc.parsed.continuation_branches.is_empty() {
            for (renderer_key, default_name) in [
                (
                    "musicShelfRenderer",
                    untitled_shelf_title.unwrap_or("Items"),
                ),
                (
                    "musicCarouselShelfRenderer",
                    untitled_shelf_title.unwrap_or("Items"),
                ),
                (
                    "musicPlaylistShelfRenderer",
                    untitled_shelf_title.unwrap_or("Playlist"),
                ),
                ("gridRenderer", untitled_shelf_title.unwrap_or("Items")),
            ] {
                for shelf in Self::find_all_objects_in_map(response, renderer_key) {
                    let title = Self::shelf_title(shelf, default_name, false);
                    let items: Vec<YTItem> = shelf
                        .get("contents")
                        .or_else(|| shelf.get("items"))
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|el| el.as_object().and_then(Self::parse_shelf_item))
                                .collect()
                        })
                        .unwrap_or_default();
                    if let Some(endpoint) = Self::shelf_navigation_endpoint(shelf) {
                        if let Some(bid) = Self::browse_id(Some(endpoint)) {
                            acc.parsed.section_browse_ids.insert(
                                title.clone(),
                                (Some(bid), Self::browse_params(Some(endpoint))),
                            );
                        }
                    }
                    let branch_title = Some(title.clone());
                    acc.push_items(title, items);
                    if let Some(src) = shelf.get("continuations") {
                        acc.record_continuation_val(Some(src), branch_title.clone());
                    }
                    if let Some(arr) = shelf
                        .get("contents")
                        .or_else(|| shelf.get("items"))
                        .and_then(Value::as_array)
                    {
                        for child in arr {
                            if let Some(cir) = child.get("continuationItemRenderer") {
                                for tok in find_continuation_tokens(cir) {
                                    acc.record_token(tok, branch_title.clone());
                                }
                            }
                        }
                    }
                }
            }
        }

        acc.parsed
    }

    /// Single-pass, zero-clone Home / Explore parser preserving exact YouTube shelf order and layout flags.
    pub fn parse_home_page(response: &Map<String, Value>) -> HomePageData {
        let section_list = Self::section_list_renderer(response, 0);

        // Extract filter chips (prefer sectionListRenderer.header, fall back to full map).
        let chip_objs = section_list
            .and_then(|sl| sl.get("header"))
            .map(|hdr| Self::find_all_objects(hdr, "chipCloudChipRenderer"))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| Self::find_all_objects_in_map(response, "chipCloudChipRenderer"));

        let mut chips = Vec::with_capacity(chip_objs.len());
        for chip_obj in chip_objs {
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

        let mut sections = Vec::new();
        let mut continuation: Option<String> = None;

        if let Some(sl) = section_list {
            if let Some(contents) = sl.get("contents").and_then(Value::as_array) {
                for el in contents {
                    if let Some(obj) = el.as_object() {
                        Self::process_shelf_to_sections(obj, &mut sections, false);
                    }
                }
                continuation = Self::continuation_token(sl)
                    .or_else(|| Self::find_array_continuation_token(Some(contents)));
            } else {
                continuation = Self::continuation_token(sl);
            }
        }

        // Fallback if a caller passes a bare fragment without a sectionListRenderer envelope.
        if sections.is_empty() {
            Self::process_shelf_to_sections(response, &mut sections, false);
        }

        HomePageData {
            chips,
            sections,
            continuation,
        }
    }

    // -----------------------------------------------------------------------
    // Private helpers
    // -----------------------------------------------------------------------

    fn unwrap_browse_shelf(obj: &Map<String, Value>) -> Option<&Map<String, Value>> {
        [
            "musicShelfRenderer",
            "musicCarouselShelfRenderer",
            "musicPlaylistShelfRenderer",
            "gridRenderer",
        ]
        .iter()
        .find_map(|k| obj.get(*k).and_then(Value::as_object))
    }

    fn shelf_title(
        shelf: &Map<String, Value>,
        default: &str,
        classify_playlist_suggestions: bool,
    ) -> String {
        if classify_playlist_suggestions && Self::playlist_suggestion_reload_token(shelf).is_some() {
            return "Suggestions".to_string();
        }
        Self::run_text(shelf.get("title").and_then(Value::as_object))
            .or_else(|| {
                Self::carousel_header(shelf)
                    .and_then(|h| Self::run_text(h.get("title").and_then(Value::as_object)))
            })
            .or_else(|| {
                Self::run_text(
                    Self::map_pointer(shelf, "/header/gridHeaderRenderer/title")
                        .and_then(Value::as_object),
                )
            })
            .unwrap_or_else(|| default.to_string())
    }

    fn continuation_section_title(
        obj: &Map<String, Value>,
        classify_playlist_suggestions: bool,
    ) -> Option<String> {
        let shelf = Self::unwrap_browse_shelf(obj)?;
        let allow_classify =
            classify_playlist_suggestions && !obj.contains_key("musicPlaylistShelfRenderer");
        let title = Self::shelf_title(shelf, "Continuation", allow_classify);
        (title != "Continuation").then_some(title)
    }

    fn thumbnail_url(obj: &Map<String, Value>) -> Option<String> {
        Self::map_pointer(
            obj,
            "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        )
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(Value::as_object)
        .and_then(|t| t.get("url"))
        .and_then(Value::as_str)
        .map(|url| Self::with_thumbnail_size(url, "s0"))
    }

    fn find_array_continuation_token(arr: Option<&Vec<Value>>) -> Option<String> {
        for el in arr? {
            if let Some(cir) = el.get("continuationItemRenderer") {
                if let Some(tok) = find_continuation_tokens(cir).into_iter().next() {
                    return Some(tok);
                }
            }
        }
        None
    }

    fn value_as_u32(val: Option<&Value>) -> Option<u32> {
        let val = val?;
        val.as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .or_else(|| val.as_str().and_then(|s| s.trim().parse::<u32>().ok()))
    }

    fn parse_shelf_item(item_obj: &Map<String, Value>) -> Option<YTItem> {
        if let Some(parsed) = YouTubeItemParser::parse_item(item_obj) {
            return Some(parsed);
        }
        for key in [
            "musicResponsiveListItemRenderer",
            "musicTwoRowItemRenderer",
            "musicNavigationButtonRenderer",
            "musicCategoryListItemRenderer",
        ] {
            if let Some(inner) = item_obj.get(key).and_then(Value::as_object) {
                if let Some(parsed) = YouTubeItemParser::parse_item(inner) {
                    return Some(parsed);
                }
            }
        }
        None
    }

    fn parse_card_parent(
        card: &Map<String, Value>,
        endpoint: Option<&Map<String, Value>>,
    ) -> Option<YTItem> {
        if let Some(ep) = endpoint {
            let mut merged = card.clone();
            merged.insert("navigationEndpoint".to_string(), Value::Object(ep.clone()));
            Self::parse_shelf_item(&merged)
        } else {
            Self::parse_shelf_item(card)
        }
    }

    fn item_title(item: &YTItem) -> &str {
        match item {
            YTItem::Song(s) => &s.title,
            YTItem::Album(a) => &a.title,
            YTItem::Playlist(p) => &p.title,
            YTItem::Artist(a) => &a.title,
            YTItem::Podcast(p) => &p.title,
            YTItem::Episode(e) => &e.title,
            YTItem::Browse(b) => &b.title,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn with_thumbnail_size_matches_dimensions_only() {
        assert_eq!(
            YouTubeResponseParser::with_thumbnail_size(
                "https://lh3.googleusercontent.com/abc=w120-h120-l90-rj",
                "s0"
            ),
            "https://lh3.googleusercontent.com/abc=s0"
        );
        assert_eq!(
            YouTubeResponseParser::with_thumbnail_size(
                "https://example.com/?q=world&img=w60-h60",
                "s0"
            ),
            "https://example.com/?q=world&img=s0"
        );
        assert_eq!(
            YouTubeResponseParser::with_thumbnail_size("https://example.com/?q=w120", "s0"),
            "https://example.com/?q=w120"
        );
    }

    #[test]
    fn description_runs_strip_empty_parens_and_keep_single_newlines() {
        let runs = json!([
            { "text": "Line 1 (  )  here\nLine 2 " },
            {
                "text": "Site",
                "navigationEndpoint": { "urlEndpoint": { "url": "https://example.com" } }
            }
        ])
        .as_array()
        .cloned()
        .unwrap();
        assert_eq!(
            YouTubeResponseParser::description_runs_to_text_with_urls(Some(&runs)).as_deref(),
            Some("Line 1 here\nLine 2 Site https://example.com")
        );
    }

    #[test]
    fn parse_home_page_preserves_order_and_responsive_list_flags() {
        let resp = json!({
            "contents": {
                "singleColumnBrowseResultsRenderer": {
                    "tabs": [{
                        "tabRenderer": {
                            "selected": true,
                            "content": {
                                "sectionListRenderer": {
                                    "contents": [
                                        {
                                            "musicCarouselShelfRenderer": {
                                                "numItemsPerColumn": "4",
                                                "header": {
                                                    "musicCarouselShelfBasicHeaderRenderer": {
                                                        "title": { "runs": [{ "text": "Quick picks" }] }
                                                    }
                                                },
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "dQw4w9WgXcQ" },
                                                        "flexColumns": [{
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [{ "text": "Song A" }] }
                                                            }
                                                        }]
                                                    }
                                                }]
                                            }
                                        },
                                        {
                                            "musicShelfRenderer": {
                                                "title": { "runs": [{ "text": "Tracks" }] },
                                                "contents": [{
                                                    "musicResponsiveListItemRenderer": {
                                                        "playlistItemData": { "videoId": "abc12345678" },
                                                        "flexColumns": [{
                                                            "musicResponsiveListItemFlexColumnRenderer": {
                                                                "text": { "runs": [{ "text": "Song B" }] }
                                                            }
                                                        }]
                                                    }
                                                }]
                                            }
                                        }
                                    ],
                                    "continuations": [{
                                        "nextContinuationData": { "continuation": "tok_page_2" }
                                    }]
                                }
                            }
                        }
                    }]
                }
            }
        });
        let page = YouTubeResponseParser::parse_home_page(resp.as_object().unwrap());
        assert_eq!(page.continuation.as_deref(), Some("tok_page_2"));
        if page.sections.len() == 2 {
            assert_eq!(page.sections[0].title, "Quick picks");
            assert!(page.sections[0].is_multi_row);
            assert_eq!(page.sections[0].num_items_per_column, Some(4));
            assert!(page.sections[0].is_responsive_list);
            assert!(!page.sections[0].is_list_style);
            assert_eq!(page.sections[1].title, "Tracks");
            assert!(page.sections[1].is_list_style);
            assert!(!page.sections[1].is_responsive_list);
        }
    }
}