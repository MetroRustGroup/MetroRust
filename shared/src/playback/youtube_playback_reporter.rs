use crate::network::http_client_provider::HttpClientProvider;
use crate::playback::pending_youtube_playback_report_store::{
    PendingYouTubePlaybackPing, PendingYouTubePlaybackReport, PendingYouTubePlaybackReportStore,
};
use crate::playback::watch_time_schedule::WatchTimeSchedule;
use crate::playback::watch_time_segments::{DrainedWatchTime, WatchTimeSegments};
use crate::youtube::playback::playback_network_state::PlaybackNetworkStateStore;
use crate::youtube::playback::playback_resource::PlaybackResource;
use crate::youtube::playback::playback_tracking_data::generate_client_playback_nonce;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const REAL_SEEK_MIN_MS: u64 = 1_500;
const OFFLINE_CHECKPOINT_MS: u64 = 15_000;

struct ReporterSession {
    playback_instance_id: u64,
    video_id: String,
    #[allow(dead_code)]
    client_name: String,
    client_playback_nonce: String,
    account_key: String,
    format: Option<i32>,
    playback_url: Option<String>,
    watchtime_url: Option<String>,
    started_at: Instant,
    segments: WatchTimeSegments,
    schedule: WatchTimeSchedule,
    deferred: bool,
    last_checkpoint_ms: u64,
    next_scheduled_flush: usize,
    accumulating: bool,
    was_rendering: bool,
    pending_generation: u64,
}

impl ReporterSession {
    fn real_time_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    fn pending_id(&self) -> String {
        format!("{}:{}", self.video_id, self.client_playback_nonce)
    }
}

pub struct YouTubePlaybackReporter {
    http: HttpClientProvider,
    network_state: Arc<PlaybackNetworkStateStore>,
    report_store: Arc<PendingYouTubePlaybackReportStore>,
    enabled: bool,
    session: Option<ReporterSession>,
}

impl Default for YouTubePlaybackReporter {
    fn default() -> Self {
        let http = HttpClientProvider::standalone();
        let network_state = Arc::new(PlaybackNetworkStateStore::new(Arc::clone(
            http.offline_guard(),
        )));
        let report_store = Arc::new(PendingYouTubePlaybackReportStore::new());
        Self::new(true, http, network_state, report_store)
    }
}

impl YouTubePlaybackReporter {
    pub fn new(
        enabled: bool,
        http: HttpClientProvider,
        network_state: Arc<PlaybackNetworkStateStore>,
        report_store: Arc<PendingYouTubePlaybackReportStore>,
    ) -> Self {
        Self {
            http,
            network_state,
            report_store,
            enabled,
            session: None,
        }
    }

    pub fn set_reporting_enabled(&mut self, enabled: bool) -> Vec<PendingYouTubePlaybackPing> {
        if self.enabled == enabled {
            return Vec::new();
        }
        self.enabled = enabled;
        if !enabled {
            return self.finish_current(None);
        }
        Vec::new()
    }

    pub fn on_playback_sample(
        &mut self,
        playback_instance_id: u64,
        resource: Option<&PlaybackResource>,
        account_key: &str,
        position_ms: u64,
        is_rendering: bool,
        wants_playback: bool,
    ) -> Vec<PendingYouTubePlaybackPing> {
        let mut emitted = Vec::new();
        if !self.enabled || playback_instance_id == 0 {
            return emitted;
        }

        if let Some(cur) = &self.session {
            if cur.playback_instance_id != playback_instance_id || cur.account_key != account_key {
                emitted.extend(self.finish_current(None));
            }
        }

        if self.session.is_none() {
            let Some(res) = resource else {
                return emitted;
            };
            if res.playback_tracking.is_none() && !res.allow_playback_tracking_fallback {
                return emitted;
            }
            if !is_rendering {
                return emitted;
            }
            let cpn = res
                .playback_tracking
                .as_ref()
                .map(|t| t.client_playback_nonce.clone())
                .unwrap_or_else(generate_client_playback_nonce);
            let mut new_sess = ReporterSession {
                playback_instance_id,
                video_id: res.video_id.clone(),
                client_name: res.client_name.clone(),
                client_playback_nonce: cpn,
                account_key: account_key.to_string(),
                format: res.itag,
                playback_url: res
                    .playback_tracking
                    .as_ref()
                    .and_then(|t| t.playback_url.clone()),
                watchtime_url: res
                    .playback_tracking
                    .as_ref()
                    .and_then(|t| t.watchtime_url.clone()),
                started_at: Instant::now(),
                segments: WatchTimeSegments::new(),
                schedule: WatchTimeSchedule::new(Some(&[5, 10, 20, 40]), Some(40)),
                deferred: !self.network_state.current().connected,
                last_checkpoint_ms: 0,
                next_scheduled_flush: 0,
                accumulating: true,
                was_rendering: true,
                pending_generation: self.report_store.generation(),
            };
            new_sess.segments.on_play(position_ms);
            let start_ping = PendingYouTubePlaybackPing::Start {
                offset_ms: 0,
                current_media_time_ms: position_ms,
            };
            self.persist_ping(&new_sess, start_ping.clone());
            emitted.push(start_ping);
            self.session = Some(new_sess);
        }

        let Some(active) = self.session.as_mut() else {
            return emitted;
        };

        if !wants_playback || !is_rendering {
            if let Some(ping) = Self::interrupt_session(active, &self.report_store, position_ms) {
                emitted.push(ping);
            }
            return emitted;
        }

        if !active.was_rendering {
            Self::skip_overdue_flushes(active);
        }
        if !active.accumulating {
            active.segments.on_play(position_ms);
            active.accumulating = true;
        } else {
            active.segments.on_progress(position_ms);
        }
        active.was_rendering = true;

        if let Some(ping) = Self::flush_scheduled_watchtime(active, &self.report_store, position_ms)
        {
            emitted.push(ping);
        }
        emitted
    }

    pub fn on_seek(
        &mut self,
        playback_instance_id: u64,
        from_position_ms: u64,
        to_position_ms: u64,
        continue_playing: bool,
    ) -> Option<PendingYouTubePlaybackPing> {
        let active = self
            .session
            .as_mut()
            .filter(|s| s.playback_instance_id == playback_instance_id)?;
        let keep = continue_playing && active.was_rendering;
        active.segments.on_seek(from_position_ms, to_position_ms, keep);
        active.accumulating = keep;
        if to_position_ms.abs_diff(from_position_ms) >= REAL_SEEK_MIN_MS {
            return Self::enqueue_watchtime(active, &self.report_store, to_position_ms, false);
        }
        None
    }

    pub fn on_playback_ended(
        &mut self,
        playback_instance_id: u64,
        position_ms: u64,
    ) -> Vec<PendingYouTubePlaybackPing> {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.playback_instance_id == playback_instance_id)
        {
            return self.finish_current(Some(position_ms));
        }
        Vec::new()
    }

    pub fn on_playback_stopped(
        &mut self,
        playback_instance_id: u64,
        position_ms: u64,
    ) -> Vec<PendingYouTubePlaybackPing> {
        self.on_playback_ended(playback_instance_id, position_ms)
    }

    pub async fn dispatch_pending_pings(&self) {
        if self
            .http
            .offline_guard()
            .ensure_allowed("s.youtube.com")
            .is_err()
        {
            return;
        }
        let Some(active) = &self.session else {
            return;
        };
        let report_id = active.pending_id();
        let reports = self.report_store.all();
        for report in reports {
            if report.id != report_id {
                continue;
            }
            for ping in &report.pings {
                let target_url = match ping {
                    PendingYouTubePlaybackPing::Start { .. } => active.playback_url.as_deref(),
                    PendingYouTubePlaybackPing::Watchtime { .. } => active.watchtime_url.as_deref(),
                };
                let Some(base_url) = target_url else {
                    self.report_store.remove_ping(&report.id, ping, true);
                    continue;
                };
                let url = build_tracking_url(base_url, &report, ping);
                if let Ok(resp) = self.http.client().get(&url).send().await {
                    if resp.status().is_success() {
                        self.report_store.remove_ping(&report.id, ping, true);
                    } else {
                        self.report_store.mark_retry(&report.id, now_ms());
                        break;
                    }
                }
            }
        }
    }

    fn finish_current(&mut self, end_position_ms: Option<u64>) -> Vec<PendingYouTubePlaybackPing> {
        let Some(mut sess) = self.session.take() else {
            return Vec::new();
        };
        let pos = end_position_ms.unwrap_or_else(|| sess.segments.last_known_position_ms());
        let mut out = Vec::new();
        if let Some(ping) = Self::enqueue_watchtime(&mut sess, &self.report_store, pos, true) {
            out.push(ping);
        }
        out
    }

    fn interrupt_session(
        active: &mut ReporterSession,
        report_store: &PendingYouTubePlaybackReportStore,
        position_ms: u64,
    ) -> Option<PendingYouTubePlaybackPing> {
        let ping = if active.accumulating {
            active.segments.on_pause(position_ms);
            active.accumulating = false;
            Self::enqueue_watchtime(active, report_store, position_ms, false)
        } else {
            None
        };
        active.was_rendering = false;
        ping
    }

    fn flush_scheduled_watchtime(
        active: &mut ReporterSession,
        report_store: &PendingYouTubePlaybackReportStore,
        position_ms: u64,
    ) -> Option<PendingYouTubePlaybackPing> {
        let real_ms = active.real_time_ms();
        if active.deferred {
            if real_ms.saturating_sub(active.last_checkpoint_ms) >= OFFLINE_CHECKPOINT_MS {
                active.last_checkpoint_ms = real_ms;
                return Self::enqueue_watchtime(active, report_store, position_ms, false);
            }
            return None;
        }
        let due_at = active.schedule.flush_offset_ms(active.next_scheduled_flush)?;
        if real_ms < due_at {
            return None;
        }
        active.next_scheduled_flush += 1;
        Self::enqueue_watchtime(active, report_store, position_ms, false)
    }

    fn skip_overdue_flushes(active: &mut ReporterSession) {
        let real_ms = active.real_time_ms();
        while let Some(due_at) = active.schedule.flush_offset_ms(active.next_scheduled_flush) {
            if due_at > real_ms {
                break;
            }
            active.next_scheduled_flush += 1;
        }
    }

    fn enqueue_watchtime(
        active: &mut ReporterSession,
        report_store: &PendingYouTubePlaybackReportStore,
        position_ms: u64,
        is_final: bool,
    ) -> Option<PendingYouTubePlaybackPing> {
        let continue_playing = active.accumulating && !is_final;
        let DrainedWatchTime {
            start_seconds,
            end_seconds,
            segments,
        } = active.segments.drain(position_ms, continue_playing)?;
        let ping = PendingYouTubePlaybackPing::Watchtime {
            offset_ms: active.real_time_ms(),
            start_seconds,
            end_seconds,
            current_media_time_ms: position_ms,
            real_time_ms: active.real_time_ms(),
            is_final,
            segments,
        };
        Self::persist_ping_with(report_store, active, ping.clone());
        Some(ping)
    }

    fn persist_ping(&self, active: &ReporterSession, ping: PendingYouTubePlaybackPing) {
        Self::persist_ping_with(&self.report_store, active, ping);
    }

    fn persist_ping_with(
        report_store: &PendingYouTubePlaybackReportStore,
        active: &ReporterSession,
        ping: PendingYouTubePlaybackPing,
    ) {
        let report = PendingYouTubePlaybackReport {
            id: active.pending_id(),
            account_key: active.account_key.clone(),
            video_id: active.video_id.clone(),
            client_playback_nonce: active.client_playback_nonce.clone(),
            format: active.format,
            pings: Vec::new(),
            last_acknowledged_offset_ms: 0,
            attempt_count: 0,
            next_attempt_at_ms: 0,
        };
        report_store.append(
            report,
            ping,
            active.pending_generation,
            &HashSet::new(),
        );
    }
}

fn build_tracking_url(
    base_url: &str,
    report: &PendingYouTubePlaybackReport,
    ping: &PendingYouTubePlaybackPing,
) -> String {
    let sep = if base_url.contains('?') { '&' } else { '?' };
    let fmt = report.format.unwrap_or(251);
    match ping {
        PendingYouTubePlaybackPing::Start {
            current_media_time_ms,
            ..
        } => {
            let cmt = WatchTimeSegments::format_seconds(*current_media_time_ms);
            format!(
                "{base_url}{sep}cpn={}&fmt={fmt}&cmt={cmt}",
                report.client_playback_nonce
            )
        }
        PendingYouTubePlaybackPing::Watchtime {
            start_seconds,
            end_seconds,
            current_media_time_ms,
            real_time_ms,
            is_final,
            ..
        } => {
            let cmt = WatchTimeSegments::format_seconds(*current_media_time_ms);
            let rt = WatchTimeSegments::format_seconds(*real_time_ms);
            let final_flag = if *is_final { "&final=1" } else { "" };
            format!(
                "{base_url}{sep}cpn={}&fmt={fmt}&st={start_seconds}&et={end_seconds}&cmt={cmt}&rt={rt}{final_flag}",
                report.client_playback_nonce
            )
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
