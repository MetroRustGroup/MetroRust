#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackErrorContext {
    pub stage: String,
    pub video_id: Option<String>,
    pub client_name: Option<String>,
    pub profile_id: Option<String>,
    pub source_name: Option<String>,
    pub code: Option<String>,
    pub recovered: Option<bool>,
    pub retry_count: Option<u32>,
}

impl PlaybackErrorContext {
    pub fn new(stage: impl Into<String>, video_id: Option<String>) -> Self {
        Self {
            stage: stage.into(),
            video_id,
            client_name: None,
            profile_id: None,
            source_name: None,
            code: None,
            recovered: None,
            retry_count: None,
        }
    }
}
