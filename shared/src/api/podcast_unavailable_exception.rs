use std::fmt;

#[derive(Debug, Clone)]
pub struct PodcastUnavailableError {
    pub signed_out: bool,
}

impl PodcastUnavailableError {
    pub fn new(signed_out: bool) -> Self {
        Self { signed_out }
    }

    pub fn message_key(&self) -> &'static str {
        if self.signed_out {
            "podcast_unavailable_signed_out"
        } else {
            "unable_to_load_podcast"
        }
    }
}

impl fmt::Display for PodcastUnavailableError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Podcast response has no content signed_out={}", self.signed_out)
    }
}

impl std::error::Error for PodcastUnavailableError {}
