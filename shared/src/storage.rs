use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, mpsc};
use std::thread;
use std::time::Duration;

static TMP_NONCE: AtomicU64 = AtomicU64::new(1);

enum DiskOp {
    WriteAtomic { path: PathBuf, bytes: Vec<u8> },
    RemoveFile(PathBuf),
    RemoveDir(PathBuf),
    Flush(mpsc::SyncSender<()>),
}

fn disk_worker_tx() -> &'static mpsc::Sender<DiskOp> {
    static TX: OnceLock<mpsc::Sender<DiskOp>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<DiskOp>();
        if let Err(err) = thread::Builder::new()
            .name("metro-disk-io".to_string())
            .spawn(move || {
                while let Ok(op) = rx.recv() {
                    match op {
                        DiskOp::WriteAtomic { path, bytes } => {
                            let _ = write_atomic_sync(&path, &bytes);
                        }
                        DiskOp::RemoveFile(path) => {
                            let _ = fs::remove_file(path);
                        }
                        DiskOp::RemoveDir(path) => {
                            let _ = fs::remove_dir_all(path);
                        }
                        DiskOp::Flush(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            })
        {
            tracing::warn!(error = %err, "Failed to spawn background disk I/O worker");
        }
        tx
    })
}

/// Atomically writes `bytes` to `path` via a unique sibling temp file and rename.
pub fn write_atomic_sync(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let nonce = TMP_NONCE.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmp");
    let tmp_path = path.with_file_name(format!(".{file_name}.{nonce}.tmp"));
    if let Err(err) = fs::write(&tmp_path, bytes) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// Enqueues an ordered background atomic write without blocking async or UI threads.
pub fn enqueue_atomic_write(path: PathBuf, bytes: Vec<u8>) {
    if let Err(mpsc::SendError(DiskOp::WriteAtomic { path, bytes })) =
        disk_worker_tx().send(DiskOp::WriteAtomic { path, bytes })
    {
        let _ = write_atomic_sync(&path, &bytes);
    }
}

/// Enqueues an ordered background file deletion without blocking async or UI threads.
pub fn enqueue_remove_file(path: PathBuf) {
    if let Err(mpsc::SendError(DiskOp::RemoveFile(path))) =
        disk_worker_tx().send(DiskOp::RemoveFile(path))
    {
        let _ = fs::remove_file(path);
    }
}

/// Enqueues an ordered background directory tree removal without blocking async or UI threads.
pub fn enqueue_remove_dir(path: PathBuf) {
    if let Err(mpsc::SendError(DiskOp::RemoveDir(path))) =
        disk_worker_tx().send(DiskOp::RemoveDir(path))
    {
        let _ = fs::remove_dir_all(path);
    }
}

/// Waits up to `timeout` for previously queued disk operations to complete.
pub fn flush_pending_writes(timeout: Duration) {
    let (tx, rx) = mpsc::sync_channel(1);
    if disk_worker_tx().send(DiskOp::Flush(tx)).is_ok() {
        let _ = rx.recv_timeout(timeout);
    }
}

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
