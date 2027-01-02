use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub(crate) const SCHEMA_VERSION: i32 = 1;
const MAX_BATCH_MUTATIONS: usize = 64;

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

impl DbMutation {
    fn name(&self) -> &'static str {
        match self {
            Self::RecordPlay { .. } => "RecordPlay",
            Self::UpdateTrackMetadata { .. } => "UpdateTrackMetadata",
            Self::SetLiked { .. } => "SetLiked",
            Self::ClearHistory => "ClearHistory",
            Self::MergeRemoteLiked { .. } => "MergeRemoteLiked",
            Self::MergeRemoteHistory { .. } => "MergeRemoteHistory",
        }
    }

    fn is_noop(&self) -> bool {
        match self {
            Self::RecordPlay { track, .. }
            | Self::UpdateTrackMetadata { track }
            | Self::SetLiked { track, .. } => track.video_id.trim().is_empty(),
            Self::ClearHistory => false,
            Self::MergeRemoteLiked { entries } => entries.is_empty(),
            Self::MergeRemoteHistory { upserts, entries } => {
                upserts.is_empty() && entries.is_empty()
            }
        }
    }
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
        let handle = match thread::Builder::new()
            .name("metro-sqlite".to_string())
            .spawn(move || run_worker_loop(conn, rx))
        {
            Ok(h) => Some(h),
            Err(err) => {
                tracing::error!(error = %err, "Failed to spawn SQLite writer thread");
                None
            }
        };
        Self { tx, handle }
    }

    pub fn send(&self, op: DbMutation) {
        if op.is_noop() {
            return;
        }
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

fn run_worker_loop(mut conn: Connection, rx: mpsc::Receiver<WorkerMsg>) {
    let mut batch: Vec<DbMutation> = Vec::with_capacity(8);
    let mut pending_flushes: Vec<mpsc::SyncSender<()>> = Vec::with_capacity(2);

    while let Ok(first) = rx.recv() {
        batch.clear();
        pending_flushes.clear();

        match first {
            WorkerMsg::Mutate(op) => {
                if !op.is_noop() {
                    batch.push(op);
                }
            }
            WorkerMsg::Flush(ack) => pending_flushes.push(ack),
        }

        // Drain immediately queued messages so bursts commit in one WAL transaction.
        while batch.len() < MAX_BATCH_MUTATIONS {
            match rx.try_recv() {
                Ok(WorkerMsg::Mutate(op)) => {
                    if !op.is_noop() {
                        batch.push(op);
                    }
                }
                Ok(WorkerMsg::Flush(ack)) => {
                    pending_flushes.push(ack);
                    break;
                }
                Err(_) => break,
            }
        }

        apply_mutation_batch(&mut conn, &batch);

        for ack in pending_flushes.drain(..) {
            let _ = ack.send(());
        }
    }

    let _ = conn.execute_batch("PRAGMA optimize;");
}

fn apply_mutation_batch(conn: &mut Connection, ops: &[DbMutation]) {
    match ops {
        [] => {}
        [single] => {
            if let Err(err) = apply_mutation(conn, single) {
                tracing::warn!(
                    mutation = single.name(),
                    error = %err,
                    "SQLite library mutation failed"
                );
            }
        }
        many => {
            let mut tx = match conn.transaction() {
                Ok(tx) => tx,
                Err(err) => {
                    tracing::warn!(error = %err, "Failed to open SQLite batch transaction");
                    return;
                }
            };
            for op in many {
                match tx.savepoint() {
                    Ok(sp) => match apply_mutation_tx(&sp, op) {
                        Ok(()) => {
                            if let Err(err) = sp.commit() {
                                tracing::warn!(
                                    mutation = op.name(),
                                    error = %err,
                                    "SQLite savepoint release failed"
                                );
                            }
                        }
                        Err(err) => {
                            tracing::warn!(
                                mutation = op.name(),
                                error = %err,
                                "SQLite library mutation failed"
                            );
                        }
                    },
                    Err(err) => {
                        tracing::warn!(
                            mutation = op.name(),
                            error = %err,
                            "Failed to create SQLite savepoint"
                        );
                    }
                }
            }
            if let Err(err) = tx.commit() {
                tracing::warn!(error = %err, "SQLite batch transaction commit failed");
            }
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

    let state = load_state_from_conn(&mut conn)?;
    Ok((state, conn))
}

fn configure_connection(conn: &Connection) -> rusqlite::Result<()> {
    // Set busy_timeout first so WAL mode negotiation waits instead of failing immediately.
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    conn.pragma_update(None, "cache_size", -8_000)?;
    Ok(())
}

fn run_migrations(conn: &mut Connection) -> rusqlite::Result<()> {
    let version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version < SCHEMA_VERSION {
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
            CREATE INDEX IF NOT EXISTS idx_play_history_video_id ON play_history(video_id);
            CREATE TABLE IF NOT EXISTS track_play_counts (
                video_id TEXT PRIMARY KEY NOT NULL REFERENCES tracks(video_id) ON DELETE CASCADE,
                play_count INTEGER NOT NULL
            );",
        )?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
    } else {
        // Backfill the FK index on pre-existing v1 databases without taking a write lock once present.
        let has_video_idx: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'idx_play_history_video_id')",
            [],
            |row| row.get(0),
        )?;
        if !has_video_idx {
            conn.execute(
                "CREATE INDEX IF NOT EXISTS idx_play_history_video_id ON play_history(video_id)",
                [],
            )?;
        }
    }
    Ok(())
}

fn is_db_empty(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM tracks LIMIT 1)
            AND NOT EXISTS(SELECT 1 FROM liked_tracks LIMIT 1)
            AND NOT EXISTS(SELECT 1 FROM play_history LIMIT 1)
            AND NOT EXISTS(SELECT 1 FROM track_play_counts LIMIT 1)",
        [],
        |row| row.get(0),
    )
}

fn import_legacy_json(conn: &mut Connection, json_path: &Path) -> rusqlite::Result<()> {
    let raw = match fs::read_to_string(json_path) {
        Ok(raw) => raw,
        Err(err) => {
            tracing::warn!(path = %json_path.display(), error = %err, "Failed to read legacy library.json");
            return Ok(());
        }
    };
    let mut legacy = match serde_json::from_str::<LegacyLibraryData>(&raw) {
        Ok(data) => data,
        Err(err) => {
            tracing::warn!(path = %json_path.display(), error = %err, "Failed to parse legacy library.json");
            return Ok(());
        }
    };

    for t in &legacy.liked {
        if !t.video_id.trim().is_empty() {
            legacy
                .tracks
                .entry(t.video_id.clone())
                .or_insert_with(|| t.clone());
        }
    }
    for e in &legacy.history {
        if !e.track.video_id.trim().is_empty() {
            legacy
                .tracks
                .entry(e.track.video_id.clone())
                .or_insert_with(|| e.track.clone());
        }
    }

    let tx = conn.transaction()?;
    let mut inserted_tracks: HashSet<String> = HashSet::with_capacity(legacy.tracks.len());
    for t in legacy.tracks.values() {
        if !t.video_id.trim().is_empty() {
            upsert_track_tx(&tx, t)?;
            inserted_tracks.insert(t.video_id.clone());
        }
    }

    {
        let mut insert_liked = tx.prepare(
            "INSERT INTO liked_tracks (video_id, sort_order) VALUES (?1, ?2)
             ON CONFLICT(video_id) DO UPDATE SET sort_order = excluded.sort_order",
        )?;
        let mut seen_liked: HashSet<&str> = HashSet::with_capacity(legacy.liked.len());
        for (idx, t) in legacy.liked.iter().enumerate() {
            if t.video_id.trim().is_empty()
                || !inserted_tracks.contains(&t.video_id)
                || !seen_liked.insert(t.video_id.as_str())
            {
                continue;
            }
            insert_liked.execute(params![t.video_id, idx as i64])?;
        }
    }

    {
        let mut insert_history = tx.prepare(
            "INSERT INTO play_history (video_id, played_at_secs, sort_order) VALUES (?1, ?2, ?3)",
        )?;
        for (idx, entry) in legacy.history.iter().enumerate() {
            if entry.track.video_id.trim().is_empty()
                || !inserted_tracks.contains(&entry.track.video_id)
            {
                continue;
            }
            insert_history.execute(params![
                entry.track.video_id,
                entry.played_at_secs.min(i64::MAX as u64) as i64,
                idx as i64
            ])?;
        }
    }

    {
        let mut insert_count = tx.prepare(
            "INSERT INTO track_play_counts (video_id, play_count) VALUES (?1, ?2)
             ON CONFLICT(video_id) DO UPDATE SET play_count = excluded.play_count",
        )?;
        for (video_id, &count) in &legacy.play_counts {
            if video_id.trim().is_empty() || count == 0 || !inserted_tracks.contains(video_id) {
                continue;
            }
            insert_count.execute(params![video_id, count as i64])?;
        }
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

fn load_state_from_conn(conn: &mut Connection) -> rusqlite::Result<LoadedLibraryState> {
    // Single deferred read transaction ensures snapshot consistency across all 4 tables.
    let tx = conn.transaction()?;
    let mut state = LoadedLibraryState::default();

    {
        let mut stmt = tx.prepare(
            "SELECT video_id, title, artist, duration_ms, thumbnail_url FROM tracks",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let track = row_to_stored_track(row)?;
            state.tracks.insert(track.video_id.clone(), track);
        }
    }

    // Resolve liked & history tracks via O(1) in-memory map lookup instead of SQLite JOINs.
    {
        let mut stmt = tx.prepare(
            "SELECT video_id, sort_order FROM liked_tracks ORDER BY sort_order ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut min_order: Option<i64> = None;
        while let Some(row) = rows.next()? {
            let video_id: String = row.get(0)?;
            let order: i64 = row.get(1)?;
            if let Some(track) = state.tracks.get(&video_id) {
                min_order = Some(min_order.map_or(order, |cur| cur.min(order)));
                state.liked.push(track.clone());
            }
        }
        state.min_liked_order = min_order.unwrap_or(0);
    }

    {
        let mut stmt = tx.prepare(
            "SELECT video_id, played_at_secs, sort_order
             FROM play_history
             ORDER BY sort_order ASC, id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut min_order: Option<i64> = None;
        let mut max_order: Option<i64> = None;
        while let Some(row) = rows.next()? {
            let video_id: String = row.get(0)?;
            let played_at_secs: i64 = row.get(1)?;
            let sort_order: i64 = row.get(2)?;
            if let Some(track) = state.tracks.get(&video_id) {
                min_order = Some(min_order.map_or(sort_order, |cur| cur.min(sort_order)));
                max_order = Some(max_order.map_or(sort_order, |cur| cur.max(sort_order)));
                state.history.push(HistoryEntry {
                    track: track.clone(),
                    played_at_secs: u64::try_from(played_at_secs).unwrap_or(0),
                    sort_order,
                });
            }
        }
        state.min_history_order = min_order.unwrap_or(0);
        state.max_history_order = max_order.unwrap_or(0);
    }

    {
        let mut stmt = tx.prepare("SELECT video_id, play_count FROM track_play_counts")?;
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
        duration_ms: dur.and_then(|d| u64::try_from(d).ok()).filter(|&d| d > 0),
        thumbnail_url: row
            .get::<_, Option<String>>(4)?
            .filter(|s| !s.trim().is_empty()),
    })
}

fn upsert_track_tx(conn: &Connection, t: &StoredTrack) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(
        "INSERT INTO tracks (video_id, title, artist, duration_ms, thumbnail_url)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(video_id) DO UPDATE SET
            title = CASE WHEN TRIM(excluded.title) != '' THEN excluded.title ELSE tracks.title END,
            artist = CASE WHEN TRIM(excluded.artist) != '' THEN excluded.artist ELSE tracks.artist END,
            duration_ms = COALESCE(excluded.duration_ms, tracks.duration_ms),
            thumbnail_url = COALESCE(excluded.thumbnail_url, tracks.thumbnail_url)",
    )?;
    let duration_ms = t
        .duration_ms
        .filter(|&d| d > 0)
        .and_then(|d| i64::try_from(d).ok());
    let thumbnail_url = t
        .thumbnail_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    stmt.execute(params![
        t.video_id,
        t.title,
        t.artist,
        duration_ms,
        thumbnail_url,
    ])?;
    Ok(())
}

fn apply_mutation(conn: &mut Connection, op: &DbMutation) -> rusqlite::Result<()> {
    if op.is_noop() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    apply_mutation_tx(&tx, op)?;
    tx.commit()?;
    Ok(())
}

fn apply_mutation_tx(tx: &Connection, op: &DbMutation) -> rusqlite::Result<()> {
    match op {
        DbMutation::RecordPlay {
            track,
            played_at_secs,
            sort_order,
            replace_head,
        } => {
            if track.video_id.trim().is_empty() {
                return Ok(());
            }
            upsert_track_tx(tx, track)?;
            {
                let mut count_stmt = tx.prepare(
                    "INSERT INTO track_play_counts (video_id, play_count) VALUES (?1, 1)
                     ON CONFLICT(video_id) DO UPDATE SET play_count = track_play_counts.play_count + 1",
                )?;
                count_stmt.execute(params![track.video_id])?;
            }
            let ts = (*played_at_secs).min(i64::MAX as u64) as i64;
            let matching_head_id: Option<i64> = if *replace_head {
                let mut head_stmt = tx.prepare(
                    "SELECT id, video_id FROM play_history ORDER BY sort_order ASC, id ASC LIMIT 1",
                )?;
                head_stmt
                    .query_row([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))
                    .optional()?
                    .and_then(|(id, vid)| (vid == track.video_id).then_some(id))
            } else {
                None
            };
            if let Some(id) = matching_head_id {
                let mut upd = tx.prepare(
                    "UPDATE play_history SET played_at_secs = ?1 WHERE id = ?2",
                )?;
                upd.execute(params![ts, id])?;
            } else {
                let mut ins = tx.prepare(
                    "INSERT INTO play_history (video_id, played_at_secs, sort_order) VALUES (?1, ?2, ?3)",
                )?;
                ins.execute(params![track.video_id, ts, sort_order])?;
            }
        }
        DbMutation::UpdateTrackMetadata { track } => {
            if !track.video_id.trim().is_empty() {
                upsert_track_tx(tx, track)?;
            }
        }
        DbMutation::SetLiked {
            track,
            liked,
            sort_order,
        } => {
            if track.video_id.trim().is_empty() {
                return Ok(());
            }
            if *liked {
                upsert_track_tx(tx, track)?;
                let order = sort_order.unwrap_or(0);
                let mut stmt = tx.prepare(
                    "INSERT INTO liked_tracks (video_id, sort_order) VALUES (?1, ?2)
                     ON CONFLICT(video_id) DO UPDATE SET sort_order = excluded.sort_order",
                )?;
                stmt.execute(params![track.video_id, order])?;
            } else {
                let mut stmt = tx.prepare("DELETE FROM liked_tracks WHERE video_id = ?1")?;
                stmt.execute(params![track.video_id])?;
            }
        }
        DbMutation::ClearHistory => {
            tx.execute("DELETE FROM play_history", [])?;
        }
        DbMutation::MergeRemoteLiked { entries } => {
            let mut liked_stmt = tx.prepare(
                "INSERT INTO liked_tracks (video_id, sort_order) VALUES (?1, ?2)
                 ON CONFLICT(video_id) DO UPDATE SET sort_order = excluded.sort_order",
            )?;
            for (track, order) in entries {
                if track.video_id.trim().is_empty() {
                    continue;
                }
                upsert_track_tx(tx, track)?;
                liked_stmt.execute(params![track.video_id, order])?;
            }
        }
        DbMutation::MergeRemoteHistory { upserts, entries } => {
            let mut upserted: HashSet<&str> =
                HashSet::with_capacity(upserts.len().saturating_add(entries.len()));
            for track in upserts {
                if !track.video_id.trim().is_empty() {
                    upsert_track_tx(tx, track)?;
                    upserted.insert(track.video_id.as_str());
                }
            }
            let mut insert_history = tx.prepare(
                "INSERT INTO play_history (video_id, played_at_secs, sort_order) VALUES (?1, ?2, ?3)",
            )?;
            for entry in entries {
                if entry.track.video_id.trim().is_empty() {
                    continue;
                }
                // Guarantee the parent row exists in `tracks` before inserting into `play_history`.
                if upserted.insert(entry.track.video_id.as_str()) {
                    upsert_track_tx(tx, &entry.track)?;
                }
                insert_history.execute(params![
                    entry.track.video_id,
                    entry.played_at_secs.min(i64::MAX as u64) as i64,
                    entry.sort_order
                ])?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: &str, title: &str) -> StoredTrack {
        StoredTrack {
            video_id: id.to_string(),
            title: title.to_string(),
            artist: "Artist".to_string(),
            duration_ms: Some(180_000),
            thumbnail_url: Some("https://example.com/t.jpg".to_string()),
        }
    }

    fn open_in_memory() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        run_migrations(&mut conn).unwrap();
        conn
    }

    #[test]
    fn merge_remote_history_upserts_missing_parent_tracks() {
        let mut conn = open_in_memory();
        let op = DbMutation::MergeRemoteHistory {
            upserts: vec![],
            entries: vec![HistoryEntry {
                track: sample_track("vid_remote_1", "Remote Song"),
                played_at_secs: 1_700_000_000,
                sort_order: 0,
            }],
        };
        apply_mutation(&mut conn, &op).expect("should satisfy FK constraint");

        let state = load_state_from_conn(&mut conn).unwrap();
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].track.video_id, "vid_remote_1");
        assert!(state.tracks.contains_key("vid_remote_1"));
    }

    #[test]
    fn upsert_preserves_valid_metadata_against_blank_or_zero_updates() {
        let mut conn = open_in_memory();
        apply_mutation(
            &mut conn,
            &DbMutation::UpdateTrackMetadata {
                track: sample_track("vid_1", "Real Title"),
            },
        )
        .unwrap();
        apply_mutation(
            &mut conn,
            &DbMutation::UpdateTrackMetadata {
                track: StoredTrack {
                    video_id: "vid_1".to_string(),
                    title: "   ".to_string(),
                    artist: "".to_string(),
                    duration_ms: Some(0),
                    thumbnail_url: Some("".to_string()),
                },
            },
        )
        .unwrap();

        let state = load_state_from_conn(&mut conn).unwrap();
        let track = state.tracks.get("vid_1").unwrap();
        assert_eq!(track.title, "Real Title");
        assert_eq!(track.artist, "Artist");
        assert_eq!(track.duration_ms, Some(180_000));
        assert_eq!(
            track.thumbnail_url.as_deref(),
            Some("https://example.com/t.jpg")
        );
    }

    #[test]
    fn record_play_replace_head_only_updates_matching_head_track() {
        let mut conn = open_in_memory();
        apply_mutation(
            &mut conn,
            &DbMutation::RecordPlay {
                track: sample_track("vid_a", "A"),
                played_at_secs: 100,
                sort_order: 0,
                replace_head: false,
            },
        )
        .unwrap();
        // Mismatched head: should insert instead of overwriting vid_a's timestamp.
        apply_mutation(
            &mut conn,
            &DbMutation::RecordPlay {
                track: sample_track("vid_b", "B"),
                played_at_secs: 200,
                sort_order: -1,
                replace_head: true,
            },
        )
        .unwrap();
        // Matching head (vid_b is now at sort_order -1): should update timestamp in place.
        apply_mutation(
            &mut conn,
            &DbMutation::RecordPlay {
                track: sample_track("vid_b", "B"),
                played_at_secs: 250,
                sort_order: -2,
                replace_head: true,
            },
        )
        .unwrap();

        let state = load_state_from_conn(&mut conn).unwrap();
        assert_eq!(state.history.len(), 2);
        assert_eq!(state.history[0].track.video_id, "vid_b");
        assert_eq!(state.history[0].played_at_secs, 250);
        assert_eq!(state.history[1].track.video_id, "vid_a");
        assert_eq!(state.history[1].played_at_secs, 100);
        assert_eq!(state.play_counts.get("vid_b"), Some(&2));
    }

    #[test]
    fn sqlite_writer_batches_and_flushes_cleanly() {
        let conn = open_in_memory();
        let writer = SqliteWriter::spawn(conn);
        writer.send(DbMutation::SetLiked {
            track: sample_track("vid_1", "One"),
            liked: true,
            sort_order: Some(0),
        });
        writer.send(DbMutation::MergeRemoteHistory {
            upserts: vec![],
            entries: vec![HistoryEntry {
                track: sample_track("vid_2", "Two"),
                played_at_secs: 500,
                sort_order: 1,
            }],
        });
        writer.flush(Duration::from_secs(2));
        drop(writer);
    }
}