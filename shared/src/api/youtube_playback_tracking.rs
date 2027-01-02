use crate::auth::youtube_session::YouTubeAuthSession;
use crate::network::http_client_provider::HttpClientProvider;
use crate::youtube::playback::playback_tracking_data::PlaybackTrackingData;
use innertube_rs::Innertube;
use innertube_rs::models::video::GetVideoInfoOptions;

pub struct YouTubePlaybackTracking;

impl YouTubePlaybackTracking {
    pub fn playback_reporting_account_key(session: Option<&YouTubeAuthSession>) -> Option<String> {
        let sess = session?;
        let identity = sess.data_sync_id.as_deref().filter(|s| !s.trim().is_empty())?;
        Some(format!("datasync:{identity}:{}", sess.auth_user))
    }

    pub fn is_playback_reporting_enabled(
        session: Option<&YouTubeAuthSession>,
        ytm_sync: bool,
        pause_listen_history: bool,
    ) -> bool {
        session.is_some() && ytm_sync && !pause_listen_history
    }

    pub async fn get_playback_tracking(
        yt: &Innertube,
        video_id: &str,
        cpn: &str,
    ) -> Option<PlaybackTrackingData> {
        let options = GetVideoInfoOptions {
            client: Some("YTMUSIC".to_string()),
            ..Default::default()
        };
        let info = yt.get_basic_info(video_id, Some(&options)).await.ok()?;
        let pt = info.player_response.playback_tracking?;
        Some(PlaybackTrackingData {
            playback_url: pt.videostats_playback_url.and_then(|u| u.base_url),
            watchtime_url: pt.videostats_watchtime_url.and_then(|u| u.base_url),
            atr_url: None,
            client_playback_nonce: cpn.to_string(),
            client_name: "WEB_REMIX".to_string(),
            client_version: String::new(),
        })
    }

    pub fn normalize_playback_stats_url(value: &str) -> Option<&str> {
        if !value.starts_with("https://") {
            return None;
        }
        let rest = &value[8..];
        let (host, path_and_query) = rest.split_once('/')?;
        if host != "music.youtube.com" && host != "s.youtube.com" {
            return None;
        }
        let path = path_and_query.split('?').next().unwrap_or("");
        if path == "api/stats/playback" || path == "api/stats/watchtime" {
            Some(value)
        } else {
            None
        }
    }

    pub async fn send_tracking_ping(
        http: &HttpClientProvider,
        session: &YouTubeAuthSession,
        url: &str,
    ) -> bool {
        let Some(valid_url) = Self::normalize_playback_stats_url(url) else {
            return false;
        };
        let host = if valid_url.contains("music.youtube.com") {
            "music.youtube.com"
        } else {
            "s.youtube.com"
        };
        if http.offline_guard().ensure_allowed(host).is_err() {
            return false;
        }
        let mut req = http
            .client()
            .get(valid_url)
            .header("cookie", &session.cookie)
            .header("origin", "https://music.youtube.com");
        if let Some(auth) = session.authorization_header("https://music.youtube.com") {
            req = req.header("authorization", auth);
        }
        req.send().await.is_ok_and(|r| r.status().is_success())
    }
}
