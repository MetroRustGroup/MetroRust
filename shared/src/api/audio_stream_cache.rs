use crate::api::api_error::ApiError;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;

pub(crate) const PREFETCH_BYTES: u64 = 32 * 1024;
const MAX_CACHED_AUDIO_FILES: usize = 50;

static PART_NONCE: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_part_nonce() -> u64 {
    PART_NONCE.fetch_add(1, Ordering::Relaxed)
}

pub(crate) fn audio_cache_dir() -> PathBuf {
    crate::storage::app_cache_dir().join("audio")
}

pub(crate) fn audio_cache_path_with_ext(video_id: &str, ext: &str) -> Option<PathBuf> {
    if video_id.is_empty()
        || !video_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some(audio_cache_dir().join(format!("{video_id}.{ext}")))
}

pub(crate) fn prune_audio_cache() {
    let dir = audio_cache_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime)> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if !matches!(
                path.extension().and_then(|s| s.to_str()),
                Some("m4a" | "webm")
            ) {
                return None;
            }
            let modified = e
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((path, modified))
        })
        .collect();

    if files.len() <= MAX_CACHED_AUDIO_FILES {
        return;
    }
    files.sort_by_key(|(_, mtime)| *mtime);
    let remove_count = files.len() - MAX_CACHED_AUDIO_FILES;
    for (path, _) in files.into_iter().take(remove_count) {
        let _ = fs::remove_file(path);
    }
}

pub(crate) struct DownloadState {
    pub written: u64,
    pub total: Option<u64>,
    pub done: bool,
    pub cancelled: bool,
    pub error: Option<String>,
}

pub(crate) struct DownloadInner {
    pub state: Mutex<DownloadState>,
    pub condvar: Condvar,
    pub done_notify: Notify,
    pub final_path: PathBuf,
}

#[derive(Clone)]
pub struct ActiveDownload {
    pub(crate) inner: Arc<DownloadInner>,
}

impl ActiveDownload {
    pub fn cancel(&self) {
        if let Ok(mut guard) = self.inner.state.lock() {
            guard.cancelled = true;
        }
        self.inner.condvar.notify_all();
        self.inner.done_notify.notify_waiters();
    }

    pub fn is_ready(&self) -> bool {
        self.inner
            .state
            .lock()
            .map(|g| g.done && g.error.is_none() && !g.cancelled)
            .unwrap_or(false)
    }

    pub async fn wait_ready(&self) -> Result<(PathBuf, u64), ApiError> {
        loop {
            let notified = self.inner.done_notify.notified();
            {
                let guard = self
                    .inner
                    .state
                    .lock()
                    .map_err(|_| ApiError::DownloadStatePoisoned)?;
                if guard.done {
                    let len = fs::metadata(&self.inner.final_path)
                        .map(|m| m.len())
                        .unwrap_or(guard.written);
                    return Ok((self.inner.final_path.clone(), len));
                }
                if let Some(err) = &guard.error {
                    return Err(ApiError::Client {
                        operation: "Audio stream",
                        detail: err.clone(),
                    });
                }
                if guard.cancelled {
                    return Err(ApiError::DownloadCancelled);
                }
            }
            notified.await;
        }
    }
}

pub struct StreamingFileReader {
    pub(crate) file: File,
    pub(crate) pos: u64,
    pub(crate) inner: Arc<DownloadInner>,
}

impl Read for StreamingFileReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }

        let available = {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| io::Error::other("Download state poisoned"))?;

            loop {
                if guard.cancelled {
                    return Ok(0);
                }
                if guard.written > self.pos {
                    break guard.written - self.pos;
                }
                if guard.done {
                    return Ok(0);
                }
                if let Some(err) = &guard.error {
                    return Err(io::Error::other(err.clone()));
                }
                let (next_guard, _) = self
                    .inner
                    .condvar
                    .wait_timeout(guard, Duration::from_millis(250))
                    .map_err(|_| io::Error::other("Download condvar poisoned"))?;
                guard = next_guard;
            }
        };

        let to_read = buf.len().min(available as usize);
        let n = self.file.read(&mut buf[..to_read])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for StreamingFileReader {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => self
                .pos
                .checked_add_signed(delta)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Negative seek"))?,
            SeekFrom::End(delta) => {
                let total = self
                    .inner
                    .state
                    .lock()
                    .ok()
                    .and_then(|g| g.total)
                    .ok_or_else(|| {
                        io::Error::new(io::ErrorKind::Unsupported, "Unknown stream length")
                    })?;
                total
                    .checked_add_signed(delta)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Negative seek"))?
            }
        };
        let new_pos = self.file.seek(SeekFrom::Start(target))?;
        self.pos = new_pos;
        Ok(new_pos)
    }
}

pub enum AudioStream {
    /// Complete local cache file: opens and seeks in ~2-10 ms.
    CachedFile {
        path: PathBuf,
        byte_len: u64,
        hint: &'static str,
    },
    /// Live streaming into the local cache: starts in ~200 ms and upgrades cleanly on seek.
    LiveStream {
        reader: StreamingFileReader,
        download: ActiveDownload,
        hint: &'static str,
    },
}
