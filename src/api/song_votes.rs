use crate::api::song_vote::SongVote;
use serde_json::{Map, Value};
use std::collections::HashMap;

pub fn parse_song_votes(response: &Map<String, Value>) -> HashMap<String, SongVote> {
    let mut explicit_votes = HashMap::new();
    let mut row_votes: HashMap<String, (usize, SongVote)> = HashMap::new();
    let mut row_ordinal = 0usize;

    visit_value(
        &Value::Object(response.clone()),
        &[],
        0,
        &mut row_ordinal,
        &mut explicit_votes,
        &mut row_votes,
    );

    for (id, (_, vote)) in row_votes {
        explicit_votes.insert(id, vote);
    }
    explicit_votes
}

fn first_watch_video_id(val: &Value) -> Option<&str> {
    match val {
        Value::Object(obj) => {
            if let Some(vid) = obj
                .get("watchEndpoint")
                .and_then(Value::as_object)
                .and_then(|w| w.get("videoId"))
                .and_then(Value::as_str)
            {
                return Some(vid);
            }
            for child in obj.values() {
                if let Some(vid) = first_watch_video_id(child) {
                    return Some(vid);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(first_watch_video_id),
        _ => None,
    }
}

fn visit_value(
    element: &Value,
    menu_stack: &[(Option<String>, usize)],
    own_row_ordinal: usize,
    row_ordinal: &mut usize,
    explicit_votes: &mut HashMap<String, SongVote>,
    row_votes: &mut HashMap<String, (usize, SongVote)>,
) {
    match element {
        Value::Object(obj) => {
            if let Some(like_btn) = obj.get("likeButtonRenderer").and_then(Value::as_object) {
                if let Some(status) = like_btn.get("likeStatus").and_then(Value::as_str) {
                    let vote = match status {
                        "LIKE" => Some(SongVote::Like),
                        "DISLIKE" => Some(SongVote::Dislike),
                        "INDIFFERENT" => Some(SongVote::Indifferent),
                        _ => None,
                    };
                    if let Some(vote) = vote {
                        let target = like_btn.get("target").and_then(Value::as_object);
                        let explicit_id = target
                            .and_then(|t| t.get("videoId"))
                            .and_then(Value::as_str);
                        if let Some(id) = explicit_id.filter(|s| !s.is_empty()) {
                            explicit_votes.insert(id.to_string(), vote);
                        }
                        for (ctx_id, ord) in menu_stack.iter().rev() {
                            let id = if target.is_none() {
                                ctx_id.as_deref()
                            } else {
                                explicit_id
                            };
                            if let Some(id) = id.filter(|s| !s.is_empty()) {
                                let entry = row_votes.get(id).map(|(o, _)| *o).unwrap_or(0);
                                if *ord >= entry {
                                    row_votes.insert(id.to_string(), (*ord, vote));
                                }
                            }
                        }
                    }
                }
            }

            let nested_ordinal = if obj.contains_key("musicResponsiveListItemRenderer") {
                *row_ordinal += 1;
                *row_ordinal
            } else {
                0
            };

            let mut next_stack = menu_stack.to_vec();
            if own_row_ordinal > 0 {
                let id = obj
                    .get("playlistItemData")
                    .and_then(Value::as_object)
                    .and_then(|p| p.get("videoId"))
                    .and_then(Value::as_str)
                    .or_else(|| obj.get("overlay").and_then(first_watch_video_id))
                    .map(ToString::to_string);
                next_stack.push((id, own_row_ordinal));
            }

            for (key, child) in obj {
                let stack_ref = if key == "menu" {
                    &next_stack[..]
                } else {
                    menu_stack
                };
                let child_row_ord = if key == "musicResponsiveListItemRenderer" {
                    nested_ordinal
                } else {
                    0
                };
                visit_value(
                    child,
                    stack_ref,
                    child_row_ord,
                    row_ordinal,
                    explicit_votes,
                    row_votes,
                );
            }
        }
        Value::Array(arr) => {
            for item in arr {
                visit_value(
                    item,
                    menu_stack,
                    0,
                    row_ordinal,
                    explicit_votes,
                    row_votes,
                );
            }
        }
        _ => {}
    }
}
