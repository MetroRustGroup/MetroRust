use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LyricsTranslationOutcome {
    Failed(String),
    NothingToTranslate,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LyricsTranslationProgress {
    pub lines: HashSet<usize>,
    pub background_lines: HashSet<usize>,
    pub is_translating: bool,
    pub outcome: Option<LyricsTranslationOutcome>,
}

impl LyricsTranslationProgress {
    pub fn finished(&self) -> Self {
        Self {
            lines: HashSet::new(),
            background_lines: HashSet::new(),
            is_translating: false,
            outcome: self.outcome.clone(),
        }
    }
}
