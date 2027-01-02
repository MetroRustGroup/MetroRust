use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub(crate) const SCHEMA_VERSION: i32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct StoredTrack {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration_ms: Option<u64>,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct HistoryEntry {
    pub track: StoredTrack,
    pub played_at_secs: u64,
    #[serde(default)]
    pub sort_order: i64,
}

#[derive(Debug, Default)]
pub(crate) struct LoadedLibraryState {
    pub tracks: HashMap<String, StoredTrack>,
    pub liked: Vec<StoredTrack>,
    pub history: Vec<HistoryEntry>,
    pub play_counts: HashMap<String, u32>,
    pub min_liked_order: i64,
    pub min_history_order: i64,
    pub max_history_order: i64,
}

pub(crate) enum DbMutation {
    RecordPlay {
        track: StoredTrack,
        played_at_secs: u64,
        sort_order: i64,
        replace_head: bool,
    },
    UpdateTrackMetadata {
        track: StoredTrack,
    },
    SetLiked {
        track: StoredTrack,
        liked: bool,
        sort_order: Option<i64>,
    },
    ClearHistory,
    MergeRemoteLiked {
        entries: Vec<(StoredTrack, i64)>,
    },
    MergeRemoteHistory {
        upserts: Vec<StoredTrack>,
        entries: Vec<HistoryEntry>,
    },
}

enum WorkerMsg {
    Mutate(DbMutation),
    Flush(mpsc::SyncSender<()>),
}

pub(crate) struct SqliteWriter {
    tx: mpsc::Sender<WorkerMsg>,
    handle: Option<thread::JoinHandle<()>>,
}

impl SqliteWriter {
    pub fn spawn(conn: Connection) -> Self {
        let (tx, rx) = mpsc::channel::<WorkerMsg>();
        let handle = thread::Builder::new()
            .name("metro-sqlite".to_string())
            .spawn(move || {
                let mut conn = conn;
                while let Ok(msg) = rx.recv() {
                    match msg {
                        WorkerMsg::Mutate(op) => {
                            if let Err(err) = apply_mutation(&mut conn, &op) {
                                tracing::warn!(error = %err, "SQLite library mutation failed");
                            }
                        }
                        WorkerMsg::Flush(ack) => {
                            let _ = ack.send(());
                        }
                    }
                }
            })
            .ok();
        Self { tx, handle }
    }

    pub fn send(&self, op: DbMutation) {
        let _ = self.tx.send(WorkerMsg::Mutate(op));
    }

    pub fn flush(&self, timeout: Duration) {
        let (ack_tx, ack_rx) = mpsc::sync_channel(1);
        if self.tx.send(WorkerMsg::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(timeout);
        }
    }
}

impl Drop for SqliteWriter {
    fn drop(&mut self) {
        let (dummy_tx, _) = mpsc::channel();
        self.tx = dummy_tx;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct LegacyLibraryData {
    #[serde(default)]
    liked: Vec<StoredTrack>,
    #[serde(default)]
    history: Vec<HistoryEntry>,
    #[serde(default)]
    play_counts: HashMap<String, u32>,
    #[serde(default)]
    tracks: HashMap<String, StoredTrack>,
}

pub(crate) fn library_db_path() -> PathBuf {
    crate::storage::app_data_dir().join("library.db")
}

pub(crate) fn legacy_library_json_path() -> PathBuf {
    crate::storage::app_data_dir().join("library.json")
}

pub(crate) fn open_and_load(
    db_path: &Path,
    legacy_json_path: Option<&Path>,
) -> rusqlite::Result<(LoadedLibraryState, Connection)> {
    if let Some(parent) = db_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut conn = Connection::open(db_path)?;
    configure_connection(&conn)?;
    run_migrations(&mut conn)?;

    if let Some(json_path) = legacy_json_path
        && is_db_empty(&conn)?
        && json_path.exists()
    {
        import_legacy_json(&mut conn, json_path)?;
    }

    let state = load_state_from_conn(&conn)?;
    Ok((state, conn))
}

fn configure_connection(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(())
}

fn run_migrations(conn: &mut Connection) -> rusqlite::Result<()> {
    let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }

    let tx = conn.transaction()?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS tracks (
            video_id TEXT PRIMARY KEY NOT NULL,
            title TEXT NOT NULL,
            artist TEXT NOT NULL,
            duration_ms INTEGER,
            thumbnail_url TEXT
        );
        CREATE TABLE IF NOT EXISTS liked_tracks (
            video_id TEXT PRIMARY KEY NOT NULL REFERENCES tracks(video_id) ON DELETE CASCADE,
            sort_order INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_liked_tracks_order ON liked_tracks(sort_order ASC);
        CREATE TABLE IF NOT EXISTS play_history (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            video_id TEXT NOT NULL REFERENCES tracks(video_id) ON DELETE CASCADE,
            played_at_secs INTEGER NOT NULL,
            sort_order INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_play_history_order ON play_history(sort_order ASC);
        CREATE INDEX IF NOT EXISTS idx_play_history_played_at ON play_history(played_at_secs DESC);
        CREATE TABLE IF NOT EXISTS track_play_counts (
            video_id TEXT PRIMARY KEY NOT NULL REFERENCES tracks(video_id) ON DELETE CASCADE,
            play_count INTEGER NOT NULL
        );",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

fn is_db_empty(conn: &Connection) -> rusqlite::Result<bool> {
    let tracks: i64 = conn.query_row("SELECT COUNT(*) FROM tracks", [], |row| row.get(0))?;
    let liked: i64 = conn.query_row("SELECT COUNT(*) FROM liked_tracks", [], |row| row.get(0))?;
    let history: i64 =
        conn.query_row("SELECT COUNT(*) FROM play_history", [], |row| row.get(0))?;
    Ok(tracks == 0 && liked == 0 && history == 0)
}

fn import_legacy_json(conn: &mut Connection, json_path: &Path) -> rusqlite::Result<()> {
    let Ok(raw) = fs::read_to_string(json_path) else {
        return Ok(());
    };
    let Ok(mut legacy) = serde_json::from_str::<LegacyLibraryData>(&raw) else {
        return Ok(());
    };

    for t in &legacy.liked {
        if !t.video_id.is_empty() {
            legacy.tracks.entry(t.video_id.clone()).or_insert_with(|| t.clone());
        }
    }
    for e in &legacy.history {
        if !e.track.video_id.is_empty() {
            legacy
                .tracks
                .entry(e.track.video_id.clone())
                .or_insert_with(|| e.track.clone());
        }
    }

    let tx = conn.transaction()?;
    for t in legacy.tracks.values() {
        if !t.video_id.is_empty() {
            upsert_track_tx(&tx, t)?;
        }
    }

    let mut seen_liked = HashSet::new();
    for (idx, t) in legacy.liked.iter().enumerate() {
        if t.video_id.is_empty() || !seen_liked.insert(t.video_id.as_str()) {
            continue;
        }
        tx.execute(
            "INSERT INTO liked_tracks (video_id, sort_order) VALUES (?1, ?2)
             ON CONFLICT(video_id) DO UPDATE SET sort_order = excluded.sort_order",
            params![t.video_id, idx as i64],
        )?;
    }

    for (idx, entry) in legacy.history.iter().enumerate() {
        if entry.track.video_id.is_empty() {
            continue;
        }
        tx.execute(
            "INSERT INTO play_history (video_id, played_at_secs, sort_order) VALUES (?1, ?2, ?3)",
            params![
                entry.track.video_id,
                entry.played_at_secs.min(i64::MAX as u64) as i64,
                idx as i64
            ],
        )?;
    }

    for (video_id, &count) in &legacy.play_counts {
        if video_id.is_empty() || count == 0 || !legacy.tracks.contains_key(video_id) {
            continue;
        }
        tx.execute(
            "INSERT INTO track_play_counts (video_id, play_count) VALUES (?1, ?2)
             ON CONFLICT(video_id) DO UPDATE SET play_count = excluded.play_count",
            params![video_id, count as i64],
        )?;
    }
    tx.commit()?;

    let migrated_path = json_path.with_extension("json.migrated");
    if let Err(err) = fs::rename(json_path, &migrated_path) {
        tracing::warn!(error = %err, "Migrated library.json to library.db, could not rename legacy JSON");
    } else {
        tracing::info!(
            from = %json_path.display(),
            to = %migrated_path.display(),
            "Migrated legacy library.json to SQLite"
        );
    }
    Ok(())
}

fn load_state_from_conn(conn: &Connection) -> rusqlite::Result<LoadedLibraryState> {
    let mut state = LoadedLibraryState::default();

    {
        let mut stmt = conn.prepare(
            "SELECT video_id, title, artist, duration_ms, thumbnail_url FROM tracks",
        )?;
        let rows = stmt.query_map([], row_to_stored_track)?;
        for row in rows {
            let track = row?;
            state.tracks.insert(track.video_id.clone(), track);
        }
    }

    {
        let mut stmt = conn.prepare(
            "SELECT t.video_id, t.title, t.artist, t.duration_ms, t.thumbnail_url, l.sort_order
             FROM liked_tracks l
             JOIN tracks t ON t.video_id = l.video_id
             ORDER BY l.sort_order ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut min_order: Option<i64> = None;
        while let Some(row) = rows.next()? {
            let track = row_to_stored_track(row)?;
            let order: i64 = row.get(5)?;
            min_order = Some(min_order.map_or(order, |cur| cur.min(order)));
            state.liked.push(track);
        }
        state.min_liked_order = min_order.unwrap_or(0);
    }

    {
        let mut stmt = conn.prepare(
            "SELECT t.video_id, t.title, t.artist, t.duration_ms, t.thumbnail_url, h.played_at_secs, h.sort_order
             FROM play_history h
             JOIN tracks t ON t.video_id = h.video_id
             ORDER BY h.sort_order ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut min_order: Option<i64> = None;
        let mut max_order: Option<i64> = None;
        while let Some(row) = rows.next()? {
            let track = row_to_stored_track(row)?;
            let played_at_secs: i64 = row.get(5)?;
            let sort_order: i64 = row.get(6)?;
            min_order = Some(min_order.map_or(sort_order, |cur| cur.min(sort_order)));
            max_order = Some(max_order.map_or(sort_order, |cur| cur.max(sort_order)));
            state.history.push(HistoryEntry {
                track,
                played_at_secs: u64::try_from(played_at_secs).unwrap_or(0),
                sort_order,
            });
        }
        state.min_history_order = min_order.unwrap_or(0);
        state.max_history_order = max_order.unwrap_or(0);
    }

    {
        let mut stmt = conn.prepare("SELECT video_id, play_count FROM track_play_counts")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let count: i64 = row.get(1)?;
            if count > 0 {
                state
                    .play_counts
                    .insert(id, u32::try_from(count).unwrap_or(u32::MAX));
            }
        }
    }

    Ok(state)
}

fn row_to_stored_track(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredTrack> {
    let dur: Option<i64> = row.get(3)?;
    Ok(StoredTrack {
        video_id: row.get(0)?,
        title: row.get(1)?,
        artist: row.get(2)?,
        duration_ms: dur.and_then(|d| u64::try_from(d).ok()),
        thumbnail_url: row.get(4)?,
    })
}

fn upsert_track_tx(conn: &Connection, t: &StoredTrack) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO tracks (video_id, title, artist, duration_ms, thumbnail_url)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(video_id) DO UPDATE SET
            title = CASE WHEN excluded.title != '' THEN excluded.title ELSE tracks.title END,
            artist = CASE WHEN excluded.artist != '' THEN excluded.artist ELSE tracks.artist END,
            duration_ms = COALESCE(excluded.duration_ms, tracks.duration_ms),
            thumbnail_url = COALESCE(excluded.thumbnail_url, tracks.thumbnail_url)",
        params![
            t.video_id,
            t.title,
            t.artist,
            t.duration_ms.and_then(|d| i64::try_from(d).ok()),
            t.thumbnail_url,
        ],
    )?;
    Ok(())
}

fn apply_mutation(conn: &mut Connection, op: &DbMutation) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    match op {
        DbMutation::RecordPlay {
            track,
            played_at_secs,
            sort_order,
            replace_head,
        } => {
            upsert_track_tx(&tx, track)?;
            tx.execute(
                "INSERT INTO track_play_counts (video_id, play_count) VALUES (?1, 1)
                 ON CONFLICT(video_id) DO UPDATE SET play_count = track_play_counts.play_count + 1",
                params![track.video_id],
            )?;
            let ts = (*played_at_secs).min(i64::MAX as u64) as i64;
            let head_id: Option<i64> = if *replace_head {
                tx.query_row(
                    "SELECT id FROM play_history ORDER BY sort_order ASC LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?
            } else {
                None
            };
            if let Some(id) = head_id {
                tx.execute(
                    "UPDATE play_history SET played_at_secs = ?1 WHERE id = ?2",
                    params![ts, id],
                )?;
            } else {
                tx.execute(
                    "INSERT INTO play_history (video_id, played_at_secs, sort_order) VALUES (?1, ?2, ?3)",
                    params![track.video_id, ts, sort_order],
                )?;
            }
        }
        DbMutation::UpdateTrackMetadata { track } => {
            upsert_track_tx(&tx, track)?;
        }
        DbMutation::SetLiked {
            track,
            liked,
            sort_order,
        } => {
            if *liked {
                upsert_track_tx(&tx, track)?;
                let order = sort_order.unwrap_or(0);
                tx.execute(
                    "INSERT INTO liked_tracks (video_id, sort_order) VALUES (?1, ?2)
                     ON CONFLICT(video_id) DO UPDATE SET sort_order = excluded.sort_order",
                    params![track.video_id, order],
                )?;
            } else {
                tx.execute(
                    "DELETE FROM liked_tracks WHERE video_id = ?1",
                    params![track.video_id],
                )?;
            }
        }
        DbMutation::ClearHistory => {
            tx.execute("DELETE FROM play_history", [])?;
        }
        DbMutation::MergeRemoteLiked { entries } => {
            for (track, order) in entries {
                upsert_track_tx(&tx, track)?;
                tx.execute(
                    "INSERT INTO liked_tracks (video_id, sort_order) VALUES (?1, ?2)
                     ON CONFLICT(video_id) DO UPDATE SET sort_order = excluded.sort_order",
                    params![track.video_id, order],
                )?;
            }
        }
        DbMutation::MergeRemoteHistory { upserts, entries } => {
            for track in upserts {
                upsert_track_tx(&tx, track)?;
            }
            for entry in entries {
                tx.execute(
                    "INSERT INTO play_history (video_id, played_at_secs, sort_order) VALUES (?1, ?2, ?3)",
                    params![
                        entry.track.video_id,
                        entry.played_at_secs.min(i64::MAX as u64) as i64,
                        entry.sort_order
                    ],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}
