// Opening the database.
//
// One file holds every table LocalSky keeps: runs, verdict history,
// sensor readings, active-run deadlines, config snapshots, push
// subscriptions. This opens it, sets the pragmas every reader depends on
// and applies the versioned migrations, with a copy of the file made first
// (`update_copy.rs`); the stores beside it own the tables themselves. It also
// gives the free part of the file back to the disk, at a start and nowhere else
// (`shrink`).

use anyhow::{Context, Result};
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

/// A file is shrunk when at least half of it is free and that is at least
/// this many bytes. Less is filled again soon enough.
const SHRINK_FREE_BYTES: i64 = 50_000_000;
/// How long SQLite may build the small copy. Only that part can be stopped:
/// writing the copy back is not, and took one and a half times as long where
/// it was measured.
const SHRINK_LIMIT: Duration = Duration::from_secs(10);
/// Days before a next attempt, whatever became of the last one.
const SHRINK_AGAIN_DAYS: i64 = 30;

/// Give the free part of the file back to the disk, if there is much of it.
/// Returns the size before and after in bytes, or None when there is nothing to
/// do. Nothing can be stored while it runs, so it waits while old readings are
/// still to be moved, and while a valve may be open: closing that comes first.
///
/// `user_version`, a number in the file's header that nothing else uses, keeps
/// the day of the last attempt. It is written before the attempt, so that a
/// start that was cut off, or killed, is not followed by another like it.
fn shrink(
    conn: &mut Connection,
    today: i64,
    limit: Duration,
) -> rusqlite::Result<Option<(i64, i64)>> {
    let number = |conn: &Connection, sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0));
    let page = number(conn, "PRAGMA page_size")?;
    let pages = number(conn, "PRAGMA page_count")?;
    let free = number(conn, "PRAGMA freelist_count")?;
    if free * page < SHRINK_FREE_BYTES || free * 2 < pages {
        return Ok(None);
    }
    // `active_runs` is the ledger of commanded valves; an open row in `runs`
    // is how earlier releases marked a run.
    let wait = number(
        conn,
        "SELECT EXISTS(SELECT 1 FROM sensor_history)
             OR EXISTS(SELECT 1 FROM active_runs)
             OR EXISTS(SELECT 1 FROM runs WHERE status IN ('running', 'intended'))",
    )?;
    let last = number(conn, "PRAGMA user_version")?;
    if wait != 0 || (last != 0 && today - last < SHRINK_AGAIN_DAYS) {
        return Ok(None);
    }
    conn.pragma_update(None, "user_version", today.max(1))?;
    let until = Instant::now() + limit;
    conn.progress_handler(1_000, Some(move || Instant::now() >= until))?;
    let done = conn.execute_batch("VACUUM");
    conn.progress_handler(0, None::<fn() -> bool>)?;
    // The write-ahead log grew by the size of the copy: empty it either way.
    let log = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    done.and(log)?;
    let after = number(conn, "PRAGMA page_count")?;
    Ok(Some((pages * page, after * page)))
}

pub struct HistoryDb {
    conn: Arc<Mutex<Connection>>,
}

impl HistoryDb {
    /// Open or create the SQLite file at the given path and run all
    /// versioned migrations. Idempotent: re-opening an already-migrated
    /// database is a no-op. For a start: it removes what a backup that was cut
    /// off left behind.
    pub fn open(path: PathBuf) -> Result<Self> {
        Self::open_with(path, super::bundle::free_space, super::update_copy::LIMIT)
    }

    /// With the room on the disk and the time for a copy before an update.
    pub(super) fn open_with(
        path: PathBuf,
        free_space: super::bundle::FreeSpace,
        limit: Duration,
    ) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        super::bundle::remove_leftovers(&path);
        let mut conn =
            Connection::open(&path).with_context(|| format!("open sqlite at {path:?}"))?;
        super::prepare_writer(&conn);
        let before = super::update_copy::take(&conn, &path, free_space, limit);
        // Apply v2 migrations. This evolves a legacy v0.1 database to
        // the v2 schema in-place (runs gets zone_slug etc; decisions
        // gets renamed to verdict_history) and creates fresh tables on
        // a clean install.
        let applied = crate::persistence::run_migrations(&mut conn)
            .with_context(|| "applying schema migrations")?;
        before.went_through();
        if !applied.is_empty() {
            tracing::info!(applied = ?applied, "applied schema migrations");
        }
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Give the free part of the file back to the disk. For a start, before
    /// anything else has the file open and before a controller is touched. It
    /// never fails a start: whatever goes wrong, the file is as it was.
    pub fn shrink(&mut self) {
        // Somebody else has the connection: this is no longer the start.
        let Some(conn) = Arc::get_mut(&mut self.conn).map(Mutex::get_mut) else {
            return;
        };
        let started = Instant::now();
        let today = chrono::Utc::now().timestamp() / 86_400;
        match shrink(conn, today, SHRINK_LIMIT) {
            Ok(Some((before, after))) => tracing::info!(
                before_mb = before / 1_000_000,
                after_mb = after / 1_000_000,
                seconds = started.elapsed().as_secs_f32(),
                "gave the free part of the database file back to the disk"
            ),
            Ok(None) => {}
            Err(error) => tracing::warn!(
                failure = %crate::diagnostics::from_sqlite(&error, "database shrink"),
                seconds = started.elapsed().as_secs_f32(),
                "the free part of the database file could not be given back to the disk; the \
                 file is as it was, and LocalSky tries again in {SHRINK_AGAIN_DAYS} days"
            ),
        }
    }

    /// The connection that writes.
    pub fn handle(&self) -> Arc<Mutex<Connection>> {
        self.conn.clone()
    }

    /// The same connection with readers beside it (`pool.rs`). They are opened
    /// here, so call it once, after `shrink`.
    pub fn with_readers(&self) -> super::Database {
        super::Database::beside(self.handle())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::{Reading, SensorHistoryStore};

    const TODAY: i64 = 20_000;
    const LONG: Duration = Duration::from_secs(600);

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("localsky-shrink-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open(path: &std::path::Path) -> Connection {
        let db = HistoryDb::open(path.to_path_buf()).unwrap();
        Arc::into_inner(db.conn).unwrap().into_inner()
    }

    /// A database with `free` megabytes of free pages, `used` megabytes of
    /// something else, and readings, which it returns.
    async fn roomy(path: &std::path::Path, free: i64, used: i64) -> Vec<Reading> {
        let db = HistoryDb::open(path.to_path_buf()).unwrap();
        let store = SensorHistoryStore::new(db.handle());
        let readings: Vec<Reading> = (0..20_000)
            .map(|i| Reading {
                epoch: 1_700_000_000 + i / 4,
                source_id: "gw".into(),
                key: format!("soilmoisture{}", i % 4),
                value: (i % 97) as f64,
            })
            .collect();
        store.insert_many(readings.clone()).await.unwrap();
        let conn = db.conn.lock().await;
        for (table, megabytes) in [("used", used), ("gone", free)] {
            conn.execute_batch(&format!(
                "CREATE TABLE filler_{table}(b BLOB);
                 WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {megabytes})
                 INSERT INTO filler_{table} SELECT zeroblob(1000000) FROM n;"
            ))
            .unwrap();
        }
        conn.execute_batch("DROP TABLE filler_gone").unwrap();
        drop(conn);
        stored(&store).await
    }

    async fn stored(store: &SensorHistoryStore) -> Vec<Reading> {
        let mut all = Vec::new();
        for i in 0..4 {
            let key = format!("soilmoisture{i}");
            all.extend(store.series(key, 0, i64::MAX, 100_000).await.unwrap());
        }
        all
    }

    async fn stored_in(conn: Connection) -> Vec<Reading> {
        stored(&SensorHistoryStore::new(Arc::new(Mutex::new(conn)))).await
    }

    fn megabytes(path: &std::path::Path) -> u64 {
        std::fs::metadata(path).unwrap().len() / 1_000_000
    }

    #[tokio::test]
    async fn a_start_gives_the_free_part_back_and_keeps_every_reading() {
        let dir = folder("whole");
        let path = dir.join("irrigation.db");
        let readings = roomy(&path, 60, 0).await;
        assert_eq!(readings.len(), 20_000);

        let mut db = HistoryDb::open(path.clone()).unwrap();
        assert!(megabytes(&path) >= 60);
        db.shrink();
        assert!(megabytes(&path) < 5, "{} MB", megabytes(&path));
        assert_eq!(
            stored(&SensorHistoryStore::new(db.handle())).await,
            readings
        );
        drop(db);
        assert_eq!(stored_in(open(&path)).await, readings);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While a valve may be open, while readings are left to move, and when
    /// there is little to win, the file is not touched and no attempt counts.
    #[tokio::test]
    async fn a_start_leaves_the_file_alone_when_something_comes_first() {
        let dir = folder("not-now");
        for (case, free, used, first) in [
            (
                "a commanded valve",
                60,
                0,
                "INSERT INTO active_runs VALUES ('yard', 'main', 1, 2)",
            ),
            (
                "a run in flight",
                60,
                0,
                "INSERT INTO runs(zone_slug, start_epoch, status) VALUES ('yard', 1, 'running')",
            ),
            (
                "a run about to start",
                60,
                0,
                "INSERT INTO runs(zone_slug, start_epoch, status) VALUES ('yard', 1, 'intended')",
            ),
            (
                "readings left to move",
                60,
                0,
                "INSERT INTO sensor_history VALUES (1, 'gw', 'soilmoisture1', 1.0)",
            ),
            ("a small file", 40, 0, ""),
            ("a file mostly in use", 60, 70, ""),
        ] {
            let path = dir.join(format!("{case}.db"));
            roomy(&path, free, used).await;
            let mut conn = open(&path);
            conn.execute_batch(first).unwrap();
            assert_eq!(shrink(&mut conn, TODAY, LONG).unwrap(), None, "{case}");
            let tried: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(tried, 0, "{case}");
            assert!(megabytes(&path) >= 40, "{case}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_attempt_that_was_cut_off_changes_nothing_and_is_not_repeated_soon() {
        let dir = folder("cut-off");
        let path = dir.join("irrigation.db");
        let readings = roomy(&path, 60, 0).await;
        let before = megabytes(&path);

        let mut conn = open(&path);
        shrink(&mut conn, TODAY, Duration::ZERO).expect_err("the time was up at once");
        let whole: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(whole, "ok");
        assert_eq!(megabytes(&path), before);
        assert_eq!(megabytes(&dir.join("irrigation.db-wal")), 0);
        // The connection works on, without the limit.
        assert_eq!(stored_in(conn).await, readings);

        // Later starts: not the next one, nor one with its clock set back.
        for today in [TODAY, TODAY + 29, 1] {
            let mut conn = open(&path);
            assert_eq!(shrink(&mut conn, today, LONG).unwrap(), None, "{today}");
        }
        assert_eq!(megabytes(&path), before);
        let mut conn = open(&path);
        assert!(shrink(&mut conn, TODAY + 30, LONG).unwrap().is_some());
        assert!(megabytes(&path) < 5);
        assert_eq!(stored_in(conn).await, readings);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
