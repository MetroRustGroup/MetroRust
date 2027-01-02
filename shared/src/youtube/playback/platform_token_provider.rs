use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use crate::youtube::playback::token_failure_cooldown::TokenFailureCooldown;
use std::sync::Arc;
use std::future::Future;
use std::pin::Pin;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenProviderKind {
    Session,
    WebView,
    External,
}

impl TokenProviderKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Session => "SESSION",
            Self::WebView => "WEBVIEW",
            Self::External => "EXTERNAL",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenProviderCapabilities {
    pub providers: Vec<TokenProviderKind>,
    pub uses_web_view: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoTokenRequest {
    pub video_id: Option<String>,
    pub visitor_data: Option<String>,
    pub cookie: Option<String>,
}

pub trait TokenProvider: Send + Sync {
    fn capabilities(&self) -> TokenProviderCapabilities;

    fn get_po_token<'a>(
        &'a self,
        request: &'a PoTokenRequest,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>>;

    fn invalidate_attestation<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// Desktop token provider backed by session PO tokens and failure cooldown tracking.
pub struct PlatformTokenProvider {
    cooldown: Mutex<TokenFailureCooldown>,
    static_po_token: Mutex<Option<String>>,
}

impl Default for PlatformTokenProvider {
    fn default() -> Self {
        Self::new(None, Arc::new(PlaybackNetworkStateStore::default()))
    }
}

impl PlatformTokenProvider {
    pub fn new(
        initial_po_token: Option<String>,
        network_state: Arc<PlaybackNetworkStateStore>,
    ) -> Self {
        Self {
            cooldown: Mutex::new(TokenFailureCooldown::new(network_state)),
            static_po_token: Mutex::new(initial_po_token),
        }
    }

    pub async fn set_po_token(&self, token: Option<String>) {
        *self.static_po_token.lock().await = token.filter(|t| !t.trim().is_empty());
        if self.static_po_token.lock().await.is_some() {
            self.cooldown.lock().await.reset();
        }
    }

    pub async fn record_token_failure(&self, visitor_data: Option<&str>, cookie: Option<&str>) {
        self.cooldown
            .lock()
            .await
            .record_failure(visitor_data, cookie);
    }
}

impl TokenProvider for PlatformTokenProvider {
    fn capabilities(&self) -> TokenProviderCapabilities {
        TokenProviderCapabilities {
            providers: vec![TokenProviderKind::Session],
            uses_web_view: false,
        }
    }

    fn get_po_token<'a>(
        &'a self,
        request: &'a PoTokenRequest,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async move {
            let mut cd = self.cooldown.lock().await;
            if cd.is_cooling_down(request.visitor_data.as_deref(), request.cookie.as_deref()) {
                return None;
            }
            drop(cd);
            self.static_po_token.lock().await.clone()
        })
    }

    fn invalidate_attestation<'a>(
        &'a self,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            *self.static_po_token.lock().await = None;
            self.cooldown.lock().await.reset();
        })
    }
}
