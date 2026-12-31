use std::path::PathBuf;

pub mod audio_cache_budget;
pub mod audio_range_download;
pub mod audio_storage;
pub mod downloaded_playlists;
pub mod fragmented_mp4_duration;
pub mod ios_download_queue;
pub mod read_through_audio;
pub mod resizable_image_disk_cache;
pub mod storage_usage;

/// Cross-platform persistent app data directory (`~/.local/share/metrorust` or `%APPDATA%\metrorust`).
pub fn app_data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("AppData").join("Roaming"))
        })
        .unwrap_or_else(std::env::temp_dir);

    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
        })
        .unwrap_or_else(std::env::temp_dir);

    base.join("metrorust")
}

/// Cross-platform app cache directory (`~/.cache/metrorust` or `%LOCALAPPDATA%\metrorust\cache`).
pub fn app_cache_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("AppData").join("Local"))
        })
        .unwrap_or_else(std::env::temp_dir);

    #[cfg(not(target_os = "windows"))]
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);

    #[cfg(target_os = "windows")]
    {
        base.join("metrorust").join("cache")
    }
    #[cfg(not(target_os = "windows"))]
    {
        base.join("metrorust")
    }
}
