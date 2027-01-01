use serde_json::{Map, Value};
use std::collections::HashSet;
use std::future::Future;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPage<T> {
    pub items: Vec<T>,
    pub continuation: Option<String>,
    pub continuation_ambiguous: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaginationResult<T> {
    pub items: Vec<T>,
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContinuationBranch {
    pub token: String,
    pub section_title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchingParsedPage<T> {
    pub items: Vec<T>,
    pub continuations: Vec<ContinuationBranch>,
}

pub fn normalized_continuation(token: Option<&str>) -> Option<String> {
    token
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub async fn collect_pages<T, F, Fut>(
    initial: ParsedPage<T>,
    max_requests: usize,
    mut load_next: F,
) -> PaginationResult<T>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<ParsedPage<T>, String>>,
{
    let mut items = initial.items;
    if initial.continuation_ambiguous {
        return PaginationResult {
            items,
            complete: false,
        };
    }
    let mut seen = HashSet::new();
    let mut continuation = normalized_continuation(initial.continuation.as_deref());
    let mut requests = 0usize;
    while let Some(token) = continuation {
        if !seen.insert(token.clone()) || requests >= max_requests {
            return PaginationResult {
                items,
                complete: false,
            };
        }
        let Ok(page) = load_next(token).await else {
            return PaginationResult {
                items,
                complete: false,
            };
        };
        requests += 1;
        items.extend(page.items);
        if page.continuation_ambiguous {
            return PaginationResult {
                items,
                complete: false,
            };
        }
        continuation = normalized_continuation(page.continuation.as_deref());
    }
    PaginationResult {
        items,
        complete: true,
    }
}

pub fn find_continuation_token(element: &Value) -> Option<String> {
    let tokens = find_continuation_tokens(element);
    if tokens.len() == 1 {
        tokens.into_iter().next()
    } else {
        None
    }
}

pub fn find_continuation_tokens(element: &Value) -> HashSet<String> {
    let mut tokens = HashSet::new();
    collect_continuation_tokens(element, &mut tokens);
    tokens
}

fn collect_continuation_tokens(element: &Value, tokens: &mut HashSet<String>) {
    match element {
        Value::Array(arr) => {
            for item in arr {
                collect_continuation_tokens(item, tokens);
            }
        }
        Value::Object(obj) => {
            if let Some(tok) = obj
                .get("nextContinuationData")
                .and_then(Value::as_object)
                .and_then(|d| d.get("continuation"))
                .and_then(Value::as_str)
                .and_then(|s| normalized_continuation(Some(s)))
            {
                tokens.insert(tok);
            }
            if let Some(tok) = obj
                .get("continuationCommand")
                .and_then(Value::as_object)
                .and_then(|c| c.get("token"))
                .and_then(Value::as_str)
                .and_then(|s| normalized_continuation(Some(s)))
            {
                tokens.insert(tok);
            }
            for child in obj.values() {
                collect_continuation_tokens(child, tokens);
            }
        }
        _ => {}
    }
}

pub fn continuation_action_items(obj: &Map<String, Value>) -> Option<&Vec<Value>> {
    obj.get("appendContinuationItemsAction")
        .and_then(Value::as_object)
        .and_then(|a| a.get("continuationItems"))
        .and_then(Value::as_array)
        .or_else(|| {
            obj.get("reloadContinuationItemsCommand")
                .and_then(Value::as_object)
                .and_then(|c| c.get("continuationItems"))
                .and_then(Value::as_array)
        })
}
