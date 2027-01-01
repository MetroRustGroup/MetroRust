use crate::model::models::{BrowsePageData, HomeSection, YTItem};
use std::collections::HashSet;
use std::future::Future;

pub async fn load_browse_page<LS, LFS, LSH, LFSH>(
    mut current: BrowsePageData,
    seen_tokens: &HashSet<String>,
    mut load_sections: LS,
    mut load_shelf: LSH,
) -> Result<BrowsePageData, String>
where
    LS: FnMut(String) -> LFS,
    LFS: Future<Output = Result<(Vec<HomeSection>, Option<String>), String>>,
    LSH: FnMut(String) -> LFSH,
    LFSH: Future<Output = Result<(Vec<YTItem>, Option<String>), String>>,
{
    let shelf_idx = current
        .sections
        .iter()
        .position(|s| s.continuation.is_some());
    let token = match shelf_idx {
        Some(idx) => current.sections[idx].continuation.clone().unwrap_or_default(),
        None => match current.continuation.clone() {
            Some(tok) => tok,
            None => return Ok(current),
        },
    };
    let current_tok = token.clone();
    let filter_next = |next: Option<String>| -> Option<String> {
        next.filter(|t| !seen_tokens.contains(t) && t != &current_tok)
    };

    if let Some(idx) = shelf_idx {
        let (items, next_tok) = load_shelf(token).await?;
        current.sections[idx].items.extend(items);
        current.sections[idx].continuation = filter_next(next_tok);
    } else {
        let (sections, next_tok) = load_sections(token).await?;
        current.sections.extend(sections);
        if current.sections.len() > 1_000 {
            current.sections.truncate(1_000);
        }
        current.continuation = filter_next(next_tok);
    }

    Ok(current)
}
