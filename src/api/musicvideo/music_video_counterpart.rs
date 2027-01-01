use crate::model::models::SongItem;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterpartSegment {
    pub source_start_ms: u64,
    pub target_start_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CounterpartPositionMap {
    pub segments: Vec<CounterpartSegment>,
}

impl CounterpartPositionMap {
    pub fn mapped_position(&self, position_ms: u64) -> Option<u64> {
        for seg in &self.segments {
            if position_ms < seg.source_start_ms {
                return Some(seg.target_start_ms);
            }
            let offset = position_ms - seg.source_start_ms;
            if offset < seg.duration_ms {
                return Some(seg.target_start_ms + offset);
            }
        }
        self.segments
            .last()
            .map(|s| s.target_start_ms + s.duration_ms)
    }

    pub fn map_position(&self, position_ms: u64) -> u64 {
        self.mapped_position(position_ms).unwrap_or(position_ms)
    }

    pub fn reversed(&self) -> Self {
        Self {
            segments: self
                .segments
                .iter()
                .map(|s| CounterpartSegment {
                    source_start_ms: s.target_start_ms,
                    target_start_ms: s.source_start_ms,
                    duration_ms: s.duration_ms,
                })
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CounterpartResolutionSource {
    Authoritative,
    AlbumRelease,
    Heuristic,
}

impl CounterpartResolutionSource {
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Authoritative => "Authoritative (/next)",
            Self::AlbumRelease => "Album Release",
            Self::Heuristic => "Heuristic Search",
        }
    }
}

#[derive(Debug, Clone)]
pub struct MusicVideoCounterpart {
    pub source_video_id: String,
    pub target_video_id: String,
    pub target_music_video_type: Option<String>,
    pub position_map: Option<CounterpartPositionMap>,
    pub target_song: Option<SongItem>,
}

pub fn parse_music_video_counterpart(
    response: &Value,
    source_video_id: &str,
) -> Option<MusicVideoCounterpart> {
    let mut wrappers = Vec::new();
    collect_objects(response, "playlistPanelVideoWrapperRenderer", &mut wrappers);

    for wrapper in wrappers {
        let Some(primary_holder) = wrapper.get("primaryRenderer") else {
            continue;
        };
        let Some(primary_id) = panel_video_id(primary_holder) else {
            continue;
        };
        let Some(counterparts) = wrapper.get("counterpart").and_then(Value::as_array) else {
            continue;
        };
        for entry in counterparts {
            let Some(counterpart_holder) = entry.get("counterpartRenderer") else {
                continue;
            };
            let Some(counterpart_id) = panel_video_id(counterpart_holder) else {
                continue;
            };
            let forward = source_video_id == primary_id;
            if !forward && source_video_id != counterpart_id {
                continue;
            }
            let target_id = if forward { counterpart_id } else { primary_id };
            if target_id == source_video_id {
                continue;
            }
            let segments = parse_segments(entry, forward);
            return Some(MusicVideoCounterpart {
                source_video_id: source_video_id.to_string(),
                target_video_id: target_id.to_string(),
                target_music_video_type: None,
                position_map: (!segments.is_empty()).then_some(CounterpartPositionMap { segments }),
                target_song: None,
            });
        }
    }
    None
}

fn panel_video_id(holder: &Value) -> Option<&str> {
    holder
        .pointer("/playlistPanelVideoRenderer/videoId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

fn parse_segments(counterpart: &Value, forward: bool) -> Vec<CounterpartSegment> {
    let mut segs: Vec<CounterpartSegment> = counterpart
        .pointer("/segmentMap/segment")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|el| {
                    let primary = el
                        .get("primaryVideoStartTimeMilliseconds")
                        .and_then(Value::as_u64)?;
                    let cp = el
                        .get("counterpartVideoStartTimeMilliseconds")
                        .and_then(Value::as_u64)?;
                    let duration = el.get("durationMilliseconds").and_then(Value::as_u64)?;
                    Some(CounterpartSegment {
                        source_start_ms: if forward { primary } else { cp },
                        target_start_ms: if forward { cp } else { primary },
                        duration_ms: duration,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    segs.sort_by_key(|s| s.source_start_ms);
    segs
}

fn collect_objects<'a>(val: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match val {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                out.push(found);
            }
            for child in map.values() {
                collect_objects(child, key, out);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                collect_objects(item, key, out);
            }
        }
        _ => {}
    }
}
