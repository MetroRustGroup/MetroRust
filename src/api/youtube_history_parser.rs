use crate::api::continuation_pager::{
    BranchingParsedPage, ContinuationBranch, continuation_action_items, find_continuation_tokens,
};
use crate::api::youtube_item_parser::YouTubeItemParser;
use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::{SongItem, YTItem};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YouTubeHistoryEntry {
    pub song: SongItem,
    pub played_text: String,
    pub feedback_token: Option<String>,
}

pub struct YouTubeHistoryParser;

impl YouTubeHistoryParser {
    fn history_feedback_token(renderer: &Map<String, Value>) -> Option<String> {
        let menu_items = YouTubeResponseParser::map_pointer(renderer, "/menu/menuRenderer/items")
            .and_then(Value::as_array)?;
        for item in menu_items {
            let entry = item
                .get("menuServiceItemRenderer")
                .or_else(|| item.get("toggleMenuServiceItemRenderer"))
                .and_then(Value::as_object)?;
            let icon = YouTubeResponseParser::map_pointer(entry, "/icon/iconType")
                .or_else(|| YouTubeResponseParser::map_pointer(entry, "/defaultIcon/iconType"))
                .and_then(Value::as_str);
            if icon != Some("REMOVE_FROM_HISTORY") {
                continue;
            }
            if let Some(tok) = YouTubeResponseParser::feedback_token(
                entry.get("serviceEndpoint").and_then(Value::as_object),
            )
            .or_else(|| {
                YouTubeResponseParser::feedback_token(
                    entry.get("defaultServiceEndpoint").and_then(Value::as_object),
                )
            })
            .or_else(|| {
                YouTubeResponseParser::feedback_token(
                    entry.get("toggledServiceEndpoint").and_then(Value::as_object),
                )
            }) {
                return Some(tok);
            }
        }
        None
    }

    fn history_shelf_title(shelf: &Map<String, Value>) -> Option<String> {
        YouTubeResponseParser::run_text(shelf.get("title").and_then(Value::as_object))
            .or_else(|| {
                YouTubeResponseParser::run_text(
                    YouTubeResponseParser::map_pointer(
                        shelf,
                        "/header/musicShelfBasicHeaderRenderer/title",
                    )
                    .and_then(Value::as_object),
                )
            })
            .or_else(|| {
                YouTubeResponseParser::run_text(
                    YouTubeResponseParser::map_pointer(
                        shelf,
                        "/header/musicCarouselShelfBasicHeaderRenderer/title",
                    )
                    .and_then(Value::as_object),
                )
            })
            .or_else(|| {
                YouTubeResponseParser::run_text(
                    YouTubeResponseParser::map_pointer(shelf, "/header/musicHeaderRenderer/title")
                        .and_then(Value::as_object),
                )
            })
    }

    pub fn parse_history_response(
        response: &Map<String, Value>,
        inherited_played_text: Option<&str>,
    ) -> BranchingParsedPage<YouTubeHistoryEntry> {
        let mut items = Vec::new();
        let mut continuations = Vec::new();
        let val = Value::Object(response.clone());

        let mut add_item = |obj: &Map<String, Value>, played: Option<&str>| {
            let renderer = obj
                .get("musicResponsiveListItemRenderer")
                .or_else(|| obj.get("musicTwoRowItemRenderer"))
                .and_then(Value::as_object)
                .unwrap_or(obj);
            if let Some(YTItem::Song(song)) = YouTubeItemParser::parse_item(renderer) {
                items.push(YouTubeHistoryEntry {
                    song,
                    played_text: played.unwrap_or("").to_string(),
                    feedback_token: Self::history_feedback_token(renderer),
                });
            }
        };

        for shelf in YouTubeResponseParser::find_all_objects(&val, "musicShelfRenderer") {
            let played = Self::history_shelf_title(shelf)
                .or_else(|| inherited_played_text.map(ToString::to_string));
            for tok in find_continuation_tokens(&Value::Object(shelf.clone())) {
                continuations.push(ContinuationBranch {
                    token: tok,
                    section_title: played.clone(),
                });
            }
            if let Some(contents) = shelf.get("contents").and_then(Value::as_array) {
                for el in contents {
                    if let Some(obj) = el.as_object() {
                        add_item(obj, played.as_deref());
                    }
                }
            }
        }

        if let Some(cont) =
            YouTubeResponseParser::map_pointer(response, "/continuationContents/musicShelfContinuation")
                .and_then(Value::as_object)
        {
            let played = Self::history_shelf_title(cont)
                .or_else(|| inherited_played_text.map(ToString::to_string));
            for tok in find_continuation_tokens(&Value::Object(cont.clone())) {
                continuations.push(ContinuationBranch {
                    token: tok,
                    section_title: played.clone(),
                });
            }
            if let Some(contents) = cont.get("contents").and_then(Value::as_array) {
                for el in contents {
                    if let Some(obj) = el.as_object() {
                        add_item(obj, played.as_deref());
                    }
                }
            }
        }

        for key in [
            "onResponseReceivedActions",
            "onResponseReceivedCommands",
            "onResponseReceivedEndpoints",
        ] {
            if let Some(actions) = response.get(key).and_then(Value::as_array) {
                for el in actions {
                    if let Some(obj) = el.as_object() {
                        if let Some(cont_items) = continuation_action_items(obj) {
                            let played = inherited_played_text.map(ToString::to_string);
                            for item in cont_items {
                                if let Some(item_obj) = item.as_object() {
                                    add_item(item_obj, played.as_deref());
                                }
                            }
                        }
                    }
                }
            }
        }

        BranchingParsedPage {
            items,
            continuations,
        }
    }
}
