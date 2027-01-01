#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaybackBenchmarkCase {
    Normal,
    Explicit,
    Kids,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackBenchmarkSample {
    pub video_id: String,
    pub case: PlaybackBenchmarkCase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackBenchmarkConfig {
    pub samples: Vec<PlaybackBenchmarkSample>,
    pub selected_profiles: Vec<String>,
    pub anonymous_session: bool,
    pub include_automatic_selection: bool,
    pub playback_window_per_case_ms: u64,
    pub seek_offset_ms: u64,
    pub seek_settle_timeout_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaybackBenchmarkProgress {
    pub completed_cases: usize,
    pub total_cases: usize,
    pub active_profile_id: Option<String>,
    pub active_case: Option<PlaybackBenchmarkCase>,
    pub running: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackBenchmarkStatus {
    Passed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackBenchmarkAssertions {
    pub exactly_one_profile_attempt: bool,
    pub requested_profile_used: bool,
    pub player_response_usable: bool,
    pub no_http_4xx_or_media_failure: bool,
    pub stable_duration: bool,
    pub playback_advanced: bool,
    pub seek_settled: bool,
    pub one_logical_nonce: bool,
    pub non_overlapping_watchtime: bool,
    pub final_recorded: bool,
    pub single_view_start: bool,
}

impl PlaybackBenchmarkAssertions {
    pub fn passed(&self) -> bool {
        self.exactly_one_profile_attempt
            && self.requested_profile_used
            && self.player_response_usable
            && self.no_http_4xx_or_media_failure
            && self.stable_duration
            && self.playback_advanced
            && self.seek_settled
            && self.single_view_start
            && self.one_logical_nonce
            && self.non_overlapping_watchtime
            && self.final_recorded
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackBenchmarkCaseResult {
    pub profile_id: String,
    pub case: PlaybackBenchmarkCase,
    pub sample_id: String,
    pub nonce: String,
    pub status: PlaybackBenchmarkStatus,
    pub assertions: PlaybackBenchmarkAssertions,
    pub duration_ms: Option<u64>,
    pub advanced_ms: Option<u64>,
    pub forward_seek_ms: Option<u64>,
    pub backward_seek_ms: Option<u64>,
    pub recorded_watchtime_ms: u64,
    pub final_recorded: bool,
    pub attempted_profile_ids: Vec<String>,
    pub media_statuses: Vec<u16>,
    pub failure_category: Option<String>,
    pub failure_type: Option<String>,
    pub selected_client_name: Option<String>,
    pub selected_profile_id: Option<String>,
    pub transport: Option<String>,
    pub used_po_token: bool,
    pub used_authenticated_watch_page: bool,
    pub player_response_attempts: u32,
    pub fallback_hops: u32,
    pub resolution_ms: Option<u64>,
    pub preparation_ms: Option<u64>,
    pub first_media_response_ms: Option<u64>,
    pub time_to_playback_start_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackBenchmarkReport {
    pub results: Vec<PlaybackBenchmarkCaseResult>,
    pub cancelled: bool,
    pub anonymous_session: bool,
}
