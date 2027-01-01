use std::fmt;

#[derive(Debug, Clone, Copy, Default)]
pub struct PlaylistChannelRequiredError;

impl fmt::Display for PlaylistChannelRequiredError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("A YouTube channel is required to make a playlist public or unlisted.")
    }
}

impl std::error::Error for PlaylistChannelRequiredError {}
