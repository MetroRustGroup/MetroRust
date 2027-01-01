use serde_json::{Map, Value};

pub fn is_live_player_response(
    response: &Map<String, Value>,
    fallback_duration_seconds: Option<u64>,
) -> bool {
    let details = response.get("videoDetails").and_then(Value::as_object);
    let duration = details
        .and_then(|d| d.get("lengthSeconds"))
        .and_then(Value::as_str)
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&d| d > 0)
        .or_else(|| fallback_duration_seconds.filter(|&d| d > 0));

    let live_flags = [
        details.and_then(|d| d.get("isLive")).and_then(Value::as_bool),
        details
            .and_then(|d| d.get("isLiveNow"))
            .and_then(Value::as_bool),
        find_first_object(&Value::Object(response.clone()), "liveBroadcastDetails")
            .and_then(|b| b.get("isLiveNow"))
            .and_then(Value::as_bool),
    ];

    if live_flags.contains(&Some(true)) {
        return true;
    }

    let streaming_data = response.get("streamingData").and_then(Value::as_object);
    let hls_only = streaming_data
        .and_then(|sd| sd.get("hlsManifestUrl"))
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
        && streaming_data
            .and_then(|sd| sd.get("formats"))
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
        && streaming_data
            .and_then(|sd| sd.get("adaptiveFormats"))
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty);

    !live_flags.contains(&Some(false)) && duration.is_none() && hls_only
}

fn find_first_object<'a>(val: &'a Value, key: &str) -> Option<&'a Map<String, Value>> {
    match val {
        Value::Object(map) => {
            if let Some(found) = map.get(key).and_then(Value::as_object) {
                return Some(found);
            }
            for child in map.values() {
                if let Some(found) = find_first_object(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => arr.iter().find_map(|c| find_first_object(c, key)),
        _ => None,
    }
}
