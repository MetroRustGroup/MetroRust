use crate::network::http_client_provider::shared_http;
use crate::storage::app_data_dir;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEFAULT_GITHUB_REPO: &str = "mayur/MetroRust";

pub fn github_repo() -> &'static str {
    option_env!("METRORUST_GITHUB_REPO").unwrap_or(DEFAULT_GITHUB_REPO)
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub notes: String,
    pub html_url: String,
    pub appimage_url: Option<String>,
    pub is_appimage_runtime: bool,
    pub installer_url: Option<String>,
    pub can_self_install: bool,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    body: Option<String>,
    html_url: String,
    draft: Option<bool>,
    prerelease: Option<bool>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Serialize, Deserialize, Default)]
struct UpdatePrefs {
    skipped_version: Option<String>,
}

fn prefs_path() -> PathBuf {
    app_data_dir().join("update_prefs.json")
}

pub fn load_skipped_version() -> Option<String> {
    let raw = fs::read_to_string(prefs_path()).ok()?;
    serde_json::from_str::<UpdatePrefs>(&raw)
        .ok()
        .and_then(|p| p.skipped_version)
}

pub fn save_skipped_version(version: Option<&str>) {
    let path = prefs_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let prefs = UpdatePrefs {
        skipped_version: version.map(ToString::to_string),
    };
    if let Ok(json) = serde_json::to_string_pretty(&prefs) {
        let tmp_path = path.with_extension("json.tmp");
        if fs::write(&tmp_path, json).is_ok() {
            let _ = fs::rename(&tmp_path, &path);
        }
    }
}

pub fn normalize_version(v: &str) -> &str {
    v.trim().strip_prefix('v').unwrap_or(v.trim())
}

pub fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let core = normalize_version(v)
        .split(['-', '+'])
        .next()
        .unwrap_or("");
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub async fn check_for_update(current_version: &str) -> Result<Option<ReleaseInfo>, String> {
    let url = format!(
        "https://api.github.com/repos/{}/releases/latest",
        github_repo()
    );
    let resp = shared_http()
        .get(&url)
        .header("User-Agent", format!("MetroRust/{current_version}"))
        .header("Accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .map_err(|e| format!("Update check failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", resp.status()));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed to read release metadata: {e}"))?;
    let release: GithubRelease =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid release JSON: {e}"))?;

    if release.draft == Some(true) || release.prerelease == Some(true) {
        return Ok(None);
    }

    let version = normalize_version(&release.tag_name).to_string();
    if !is_newer(&version, current_version) {
        return Ok(None);
    }

    let appimage_url = release
        .assets
        .iter()
        .find(|a| a.name.ends_with("linux-x64.AppImage"))
        .or_else(|| release.assets.iter().find(|a| a.name.ends_with(".AppImage")))
        .map(|a| a.browser_download_url.clone());

    let windows_exe_url = release
        .assets
        .iter()
        .find(|a| a.name.ends_with("Installer-windows-x64.exe"))
        .or_else(|| release.assets.iter().find(|a| a.name.ends_with(".exe")))
        .map(|a| a.browser_download_url.clone());

    let is_appimage_runtime = std::env::var_os("APPIMAGE").is_some();
    let (installer_url, can_self_install) = if cfg!(target_os = "windows") {
        let can = windows_exe_url.is_some();
        (windows_exe_url, can)
    } else {
        let can = is_appimage_runtime && appimage_url.is_some();
        (appimage_url.clone(), can)
    };

    Ok(Some(ReleaseInfo {
        version,
        tag_name: release.tag_name,
        notes: release.body.unwrap_or_default(),
        html_url: release.html_url,
        appimage_url,
        is_appimage_runtime,
        installer_url,
        can_self_install,
    }))
}

pub async fn download_and_apply_update(url: &str) -> Result<PathBuf, String> {
    if cfg!(target_os = "windows") {
        download_windows_installer(url).await
    } else {
        download_and_apply_appimage(url).await
    }
}

async fn download_windows_installer(url: &str) -> Result<PathBuf, String> {
    let bytes = download_binary_asset(url).await?;
    let exe_path = std::env::temp_dir().join("MetroRust-Installer-windows-x64.exe");
    fs::write(&exe_path, &bytes)
        .map_err(|e| format!("Failed to write Windows installer: {e}"))?;
    Ok(exe_path)
}

pub async fn download_and_apply_appimage(url: &str) -> Result<PathBuf, String> {
    let appimage_path = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .ok_or_else(|| "Not running inside an AppImage".to_string())?;

    let bytes = download_binary_asset(url).await?;

    let tmp_path = appimage_path.with_extension("AppImage.part");
    fs::write(&tmp_path, &bytes)
        .map_err(|e| format!("Failed to write update file: {e}"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Failed to set executable permissions: {e}"))?;
    }

    fs::rename(&tmp_path, &appimage_path)
        .map_err(|e| format!("Failed to replace AppImage: {e}"))?;

    Ok(appimage_path)
}

async fn download_binary_asset(url: &str) -> Result<Vec<u8>, String> {
    let resp = shared_http()
        .get(url)
        .header("User-Agent", format!("MetroRust/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(180))
        .send()
        .await
        .map_err(|e| format!("Download failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("Download returned HTTP {}", resp.status()));
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Download interrupted: {e}"))?;

    if bytes.len() < 1_000_000 {
        return Err("Downloaded update package is unexpectedly small".to_string());
    }

    Ok(bytes.to_vec())
}

pub fn restart_appimage(path: &Path) -> Result<(), String> {
    std::process::Command::new(path)
        .spawn()
        .map_err(|e| format!("Failed to launch updated binary: {e}"))?;
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
    }
}
