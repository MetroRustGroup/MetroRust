use crate::api::continuation_pager::{
    ParsedPage, continuation_action_items, find_continuation_token, normalized_continuation,
};
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::future::Future;

pub struct BrowseContinuationPager<F, P> {
    load_response: F,
    item_parser: P,
}

impl<F, Fut, P, T> BrowseContinuationPager<F, P>
where
    F: FnMut(String, bool) -> Fut,
    Fut: Future<Output = Result<Map<String, Value>, String>>,
    P: Fn(&Map<String, Value>) -> Option<T>,
{
    pub fn new(load_response: F, item_parser: P) -> Self {
        Self {
            load_response,
            item_parser,
        }
    }

    pub async fn load_page(&mut self, token: String, set_login: bool) -> Result<ParsedPage<T>, String> {
        let response = (self.load_response)(token, set_login).await?;
        let mut items = Vec::new();
        let next = self.parse_page(&response, &mut items);
        Ok(ParsedPage {
            items,
            continuation: normalized_continuation(next.as_deref()),
            continuation_ambiguous: false,
        })
    }

    pub async fn collect_page(
        &mut self,
        initial_token: Option<&str>,
        max_pages: usize,
        set_login: bool,
    ) -> ParsedPage<T> {
        let mut items = Vec::new();
        let mut token = normalized_continuation(initial_token);
        let mut seen = HashSet::new();
        let mut pages = 0usize;

        while let Some(tok) = token {
            if pages >= max_pages {
                token = Some(tok);
                break;
            }
            if !seen.insert(tok.clone()) {
                return ParsedPage {
                    items,
                    continuation: None,
                    continuation_ambiguous: true,
                };
            }
            let Ok(page) = self.load_page(tok.clone(), set_login).await else {
                return ParsedPage {
                    items,
                    continuation: Some(tok),
                    continuation_ambiguous: false,
                };
            };
            items.extend(page.items);
            pages += 1;
            token = page.continuation;
        }

        if let Some(ref tok) = token {
            if seen.contains(tok) {
                return ParsedPage {
                    items,
                    continuation: None,
                    continuation_ambiguous: true,
                };
            }
        }

        ParsedPage {
            items,
            continuation: token,
            continuation_ambiguous: false,
        }
    }

    fn parse_page(&self, response: &Map<String, Value>, items: &mut Vec<T>) -> Option<String> {
        let mut next: Option<String> = None;

        if let Some(cc) = response
            .get("continuationContents")
            .and_then(Value::as_object)
        {
            let shelf = cc
                .get("musicPlaylistShelfContinuation")
                .or_else(|| cc.get("musicShelfContinuation"))
                .or_else(|| cc.get("gridContinuation"))
                .and_then(Value::as_object);
            if let Some(shelf_obj) = shelf {
                let shelf_items = shelf_obj
                    .get("contents")
                    .or_else(|| shelf_obj.get("items"))
                    .and_then(Value::as_array);
                if let Some(arr) = shelf_items {
                    for el in arr {
                        if let Some(obj) = el.as_object() {
                            if let Some(parsed) = (self.item_parser)(obj) {
                                items.push(parsed);
                            }
                        }
                    }
                    next = next_continuation_token(shelf_obj)
                        .or_else(|| find_continuation_token(&Value::Array(arr.clone())));
                }
            } else if let Some(slc) = cc.get("sectionListContinuation") {
                next = find_continuation_token(slc);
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
                            for item in cont_items {
                                if let Some(item_obj) = item.as_object() {
                                    if let Some(parsed) = (self.item_parser)(item_obj) {
                                        items.push(parsed);
                                    }
                                }
                            }
                            if let Some(tok) =
                                find_continuation_token(&Value::Array(cont_items.clone()))
                            {
                                next = Some(tok);
                            }
                        }
                    }
                }
            }
        }
        next
    }
}

fn next_continuation_token(shelf: &Map<String, Value>) -> Option<String> {
    shelf
        .get("continuations")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.pointer("/nextContinuationData/continuation"))
        .and_then(Value::as_str)
        .map(ToString::to_string)
}
