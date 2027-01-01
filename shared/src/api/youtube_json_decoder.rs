use serde_json::{Map, Value};

const TELEMETRY_KEYS: &[&str] = &[
    "trackingParams",
    "clickTrackingParams",
    "loggingContext",
    "loggingDirectives",
];

pub fn decode_youtube_json(text: &str) -> Result<Map<String, Value>, serde_json::Error> {
    let mut val: Value = serde_json::from_str(text)?;
    strip_telemetry(&mut val);
    match val {
        Value::Object(map) => Ok(map),
        _ => Ok(Map::new()),
    }
}

fn strip_telemetry(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|k, _| !TELEMETRY_KEYS.contains(&k.as_str()));
            for child in map.values_mut() {
                strip_telemetry(child);
            }
        }
        Value::Array(arr) => {
            for item in arr {
                strip_telemetry(item);
            }
        }
        _ => {}
    }
}
