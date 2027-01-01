use std::collections::BTreeMap;

pub fn playback_log_platform_details() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    map.insert("platform".to_string(), "desktop".to_string());
    map.insert("os".to_string(), std::env::consts::OS.to_string());
    map.insert("arch".to_string(), std::env::consts::ARCH.to_string());
    map.insert("appVersion".to_string(), env!("CARGO_PKG_VERSION").to_string());
    map
}
