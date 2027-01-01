use crate::model::lyrics::{LyricsResult, MlxLine};

#[derive(Debug, Clone)]
pub struct LyricsProviderGroup {
    pub provider_name: String,
    pub expanded: bool,
    pub loading: bool,
    pub results: Option<Vec<LyricsResult>>,
    pub failed: bool,
}

impl LyricsProviderGroup {
    pub fn has_results(&self) -> bool {
        !self.loading && self.results.as_ref().is_some_and(|r| !r.is_empty())
    }
}

pub fn lyrics_result_preview(lines: &[MlxLine], has_timing: bool) -> String {
    lines
        .iter()
        .map(|line| {
            if !has_timing {
                line.text.clone()
            } else {
                let time = line.time;
                let minutes = time / 60_000;
                let seconds = (time / 1_000) % 60;
                let hundredths = (time % 1_000) / 10;
                format!("[{minutes:02}:{seconds:02}.{hundredths:02}] {}", line.text)
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}
