use crate::api::youtube_repository::YouTubeSource;
use crate::auth::auth_manager;
use crate::auth::youtube_session::YouTubeAuthSession;
use crate::network::http_client_provider::HttpClientProvider;
use crate::playback::player_session::{InternalEvent, SearchAction};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;

const DEFAULT_SEARCH_LIMIT: usize = 10;
const DEFAULT_SUGGESTIONS_LIMIT: usize = 7;
const SUGGESTION_DEBOUNCE: Duration = Duration::from_millis(180);

pub(crate) fn spawn_search(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    query: String,
    action: SearchAction,
) {
    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    tokio::spawn(async move {
        match source.search(&query, DEFAULT_SEARCH_LIMIT).await {
            Ok(tracks) => {
                let _ = internal_tx.send(InternalEvent::SearchDone {
                    query,
                    tracks,
                    action,
                });
            }
            Err(error) => {
                let _ = internal_tx.send(InternalEvent::SearchFailed {
                    query,
                    error: error.to_string(),
                });
            }
        }
    });
}

pub(crate) fn spawn_suggestions(
    source: &Arc<YouTubeSource>,
    internal_tx: &mpsc::UnboundedSender<InternalEvent>,
    suggest_counter: &Arc<AtomicU64>,
    query: String,
) {
    let suggest_id = suggest_counter.fetch_add(1, Ordering::AcqRel) + 1;
    let trimmed = query.trim().to_string();

    if trimmed.is_empty() {
        let _ = internal_tx.send(InternalEvent::SuggestionsDone {
            suggest_id,
            query: String::new(),
            suggestions: Vec::new(),
        });
        return;
    }

    let source = Arc::clone(source);
    let internal_tx = internal_tx.clone();
    let counter = Arc::clone(suggest_counter);

    tokio::spawn(async move {
        tokio::time::sleep(SUGGESTION_DEBOUNCE).await;
        if counter.load(Ordering::Acquire) != suggest_id {
            return;
        }

        if let Ok(suggestions) = source
            .get_search_suggestions(&trimmed, DEFAULT_SUGGESTIONS_LIMIT)
            .await
        {
            if counter.load(Ordering::Acquire) == suggest_id {
                let _ = internal_tx.send(InternalEvent::SuggestionsDone {
                    suggest_id,
                    query: trimmed,
                    suggestions,
                });
            }
        }
    });
}

pub(crate) fn spawn_youtube_sync(
    http: &HttpClientProvider,
    session: YouTubeAuthSession,
    internal_tx: mpsc::UnboundedSender<InternalEvent>,
) {
    let http = http.clone();
    tokio::spawn(async move {
        let (acc_res, liked_res, hist_res) = tokio::join!(
            auth_manager::fetch_account_info(&http, &session),
            auth_manager::fetch_liked_songs(&http, &session, 200),
            auth_manager::fetch_remote_history(&http, &session, 100),
        );

        let mut errs = Vec::new();
        let profile = match acc_res {
            Ok(p) => Some(p),
            Err(e) => {
                errs.push(e.to_string());
                None
            }
        };
        let liked = match liked_res {
            Ok(list) => list,
            Err(e) => {
                errs.push(e.to_string());
                Vec::new()
            }
        };
        let history = match hist_res {
            Ok(list) => list,
            Err(e) => {
                errs.push(e.to_string());
                Vec::new()
            }
        };
        let error = (!errs.is_empty()).then(|| errs.join(" | "));
        let _ = internal_tx.send(InternalEvent::YouTubeSyncDone {
            session,
            profile,
            liked,
            history,
            error,
        });
    });
}
