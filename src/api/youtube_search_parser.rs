use crate::api::youtube_item_parser::YouTubeItemParser;
use crate::api::youtube_response_parser::YouTubeResponseParser;
use crate::model::models::YTItem;
use serde_json::{Map, Value};

pub struct YouTubeSearchParser;

impl YouTubeSearchParser {
    pub fn parse_card_shelf_item(card_shelf: &Map<String, Value>) -> Option<YTItem> {
        let mut synthetic = Map::new();
        if let Some(title) = card_shelf.get("title") {
            synthetic.insert("title".to_string(), title.clone());
        }
        let nav = card_shelf.get("onTap").cloned().or_else(|| {
            YouTubeResponseParser::map_pointer(card_shelf, "/title/runs/0/navigationEndpoint")
                .cloned()
        });
        if let Some(nav_val) = nav {
            synthetic.insert("navigationEndpoint".to_string(), nav_val);
        }
        if let Some(thumb) = card_shelf.get("thumbnail") {
            synthetic.insert("thumbnail".to_string(), thumb.clone());
        }
        if let Some(sub) = card_shelf.get("subtitle") {
            synthetic.insert("subtitle".to_string(), sub.clone());
        }
        if let Some(badges) = card_shelf.get("badges") {
            synthetic.insert("badges".to_string(), badges.clone());
        }
        if let Some(sub_badges) = card_shelf.get("subtitleBadges") {
            synthetic.insert("subtitleBadges".to_string(), sub_badges.clone());
        }
        YouTubeItemParser::parse_item(&synthetic)
    }

    pub fn parse_search_response(response: &Map<String, Value>) -> Vec<YTItem> {
        let mut items = Vec::new();
        let Some(contents) = YouTubeResponseParser::search_sections(response) else {
            return items;
        };

        for section in contents {
            let Some(sec_obj) = section.as_object() else {
                continue;
            };
            if let Some(card_shelf) = sec_obj
                .get("musicCardShelfRenderer")
                .and_then(Value::as_object)
            {
                if let Some(card_item) = Self::parse_card_shelf_item(card_shelf) {
                    items.push(card_item);
                }
                if let Some(arr) = card_shelf.get("contents").and_then(Value::as_array) {
                    for el in arr {
                        if let Some(parsed) = el.as_object().and_then(YouTubeItemParser::parse_item) {
                            items.push(parsed);
                        }
                    }
                }
                continue;
            }
            if let Some(shelf) = sec_obj.get("musicShelfRenderer").and_then(Value::as_object) {
                if let Some(arr) = shelf.get("contents").and_then(Value::as_array) {
                    for el in arr {
                        if let Some(parsed) = el.as_object().and_then(YouTubeItemParser::parse_item) {
                            items.push(parsed);
                        }
                    }
                }
            } else if let Some(item_sec) =
                sec_obj.get("itemSectionRenderer").and_then(Value::as_object)
            {
                if let Some(arr) = item_sec.get("contents").and_then(Value::as_array) {
                    for el in arr {
                        if let Some(parsed) = el.as_object().and_then(YouTubeItemParser::parse_item) {
                            items.push(parsed);
                        }
                    }
                }
            }
        }
        items
    }
}
