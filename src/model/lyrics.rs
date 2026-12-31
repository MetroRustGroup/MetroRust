use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricsProviderKind {
    Auto,
    User,
    BetterLyrics,
    Unison,
    Limusic,
    LrcLib,
    Lrcred,
    SimpMusic,
    KuGou,
    Paxsenix,
    YouTube,
    YouTubeSubtitle,
    Lyprio,
}

impl LyricsProviderKind {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::User => "User",
            Self::BetterLyrics => "BetterLyrics",
            Self::Unison => "Unison",
            Self::Limusic => "Limusic",
            Self::LrcLib => "LRCLIB",
            Self::Lrcred => "Lrcred",
            Self::SimpMusic => "SimpMusic",
            Self::KuGou => "KuGou",
            Self::Paxsenix => "Paxsenix",
            Self::YouTube => "YouTube Music",
            Self::YouTubeSubtitle => "YouTube Captions",
            Self::Lyprio => "Lyprio",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LyricsTimingKind {
    #[default]
    Unsynced,
    LineSynced,
    WordSynced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LineAlignment {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MlxWord {
    pub text: String,
    pub start_time: f64,
    pub end_time: f64,
    #[serde(default)]
    pub is_line_timed: bool,
    #[serde(default)]
    pub has_trailing_space: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MlxLine {
    pub time: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_time: Option<u64>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub romanization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub song_part: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alignment: Option<LineAlignment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<MlxWord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub romanized_words: Vec<MlxWord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background_words: Vec<MlxWord>,
    #[serde(default)]
    pub is_background: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MlxAgent {
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MlxSongPart {
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MlxMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curator: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MlxDocument {
    #[serde(default = "default_mlx_version")]
    pub version: String,
    #[serde(default)]
    pub lines: Vec<MlxLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<MlxAgent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub song_parts: Vec<MlxSongPart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub songwriters: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default)]
    pub ignore_retiming: bool,
    #[serde(default)]
    pub metadata: MlxMetadata,
}

fn default_mlx_version() -> String {
    "1.0".to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct LyricsResult {
    pub provider: LyricsProviderKind,
    pub provider_name: String,
    pub raw_lyrics: String,
    pub document: Option<MlxDocument>,
    pub is_synced: bool,
    pub timing_kind: LyricsTimingKind,
    pub songwriters: Vec<String>,
    pub curator: Option<String>,
}
