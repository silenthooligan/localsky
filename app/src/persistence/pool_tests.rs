//! The rule of `pool.rs` on real files: what waits for the writer and what does
//! not, what a valve depends on is synced, and a backup taken during writes.

use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::NaiveDate;
use tokio::time::timeout;

use super::*;
use crate::persistence::forecast_archive::{ArchiveQuery, ForecastArchiveStore};
use crate::persistence::{
    ActiveRunsStore, ForecastObservationsStore, HistoryDb, NewRun, Reading, RunsStore,
    SensorHistoryStore, VerdictHistoryStore,
};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("localsky-pool-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The files whose name begins like this.
    fn files(&self, name: &str) -> Vec<String> {
        let mut files: Vec<String> = std::fs::read_dir(&self.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|file| file.starts_with(name))
            .collect();
        files.sort();
        files
    }

    fn database(&self) -> Database {
        HistoryDb::open(self.file("irrigation.db"))
            .unwrap()
            .with_readers()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn memory() -> Database {
    let mut conn = Connection::open_in_memory().unwrap();
    crate::persistence::run_migrations(&mut conn).unwrap();
    Arc::new(Mutex::new(conn)).into()
}

/// A table of random bytes, which nothing reads.
fn fill(conn: &Connection, rows: u32, bytes: u32) {
    conn.execute_batch(&format!(
        "CREATE TABLE filler(b BLOB);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows})
         INSERT INTO filler SELECT randomblob({bytes}) FROM n;"
    ))
    .unwrap();
}

/// A backup to that file, on a thread of its own.
fn backup(
    writer: Arc<Mutex<Connection>>,
    to: &Path,
) -> tokio::task::JoinHandle<Result<(), Box<Failure>>> {
    let to = to.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || copy_for_backup(&writer, &to))
}

fn run(start_epoch: i64) -> NewRun {
    NewRun {
        session_id: Some(format!("run-{start_epoch}")),
        zone_slug: "beds".into(),
        controller_id: "main".into(),
        start_epoch,
        planned_duration_s: 600,
        source: "manual".into(),
        skip_reason: None,
        et0_mm: None,
        etc_mm: None,
        cycle_index: None,
        cycle_count: None,
    }
}

const ROWS: i64 = 200_000;

/// Whether a deadline row gets through while a query over `ROWS` rows stands in
/// the middle of the table. The query goes on only when that is decided, so a
/// row that has to wait for it does not get through, however long the patience.
async fn armed_beside_a_long_read(db: &Database, patience: Duration) -> bool {
    let reader = db.reader();
    let (halfway, reading) = tokio::sync::oneshot::channel();
    let (go_on, told) = std::sync::mpsc::channel::<()>();
    let query = tokio::task::spawn_blocking(move || {
        let conn = reader.blocking_lock();
        let mut query = conn
            .prepare("SELECT value FROM sensor_history ORDER BY epoch")
            .unwrap();
        let mut rows = query.query([]).unwrap();
        let mut halfway = Some(halfway);
        let mut seen = 0;
        while rows.next().unwrap().is_some() {
            seen += 1;
            if seen == ROWS / 2 {
                halfway.take().unwrap().send(()).unwrap();
                told.recv().unwrap();
            }
        }
        seen
    });
    reading.await.unwrap();

    let ledger = ActiveRunsStore::new(db.writer());
    let armed = ledger.arm("beds".into(), "main".into(), 100, 700);
    let armed = timeout(patience, armed).await;
    go_on.send(()).unwrap();
    assert_eq!(query.await.unwrap(), ROWS, "the query read one whole state");
    armed.map(Result::unwrap).is_ok()
}

#[tokio::test]
async fn a_deadline_is_written_while_somebody_reads_a_long_history() {
    let dir = Folder::new("long-read");
    let db = dir.database();
    db.lock()
        .await
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO sensor_history(epoch, source_id, key, value)
             SELECT i, 'gw', 'air_temp_f', 70.0 FROM n",
            [ROWS],
        )
        .unwrap();

    // One connection for everything, as it was: the row waits for the query.
    let one = Database::from(db.writer());
    assert!(!armed_beside_a_long_read(&one, Duration::from_secs(1)).await);

    // Here a row that waits for the query waits forever. The minute only ends
    // such a run; it measures nothing.
    let armed = armed_beside_a_long_read(&db, Duration::from_secs(60)).await;
    assert!(armed, "the row waited for the query");
}

/// Every read for a page is answered while the writer is taken, and what
/// decides about water waits for it.
#[tokio::test]
async fn pages_read_beside_the_writer_and_decisions_wait_for_it() {
    let dir = Folder::new("rule");
    let db = dir.database();
    let runs = RunsStore::new(db.clone());
    let sensors = SensorHistoryStore::new(db.clone());
    runs.insert_completed(run(100), 700, 600, None)
        .await
        .unwrap();
    let reading = Reading {
        epoch: 100,
        source_id: "gw".into(),
        key: "soilmoisture1".into(),
        value: 40.0,
    };
    sensors.insert(reading.clone()).await.unwrap();

    let only = std::slice::from_ref(&reading);
    let held = db.writer().lock_owned().await;
    let day = NaiveDate::from_ymd_opt(2026, 7, 1).unwrap();
    let shown = async {
        // A read on another connection sees the last commit.
        assert_eq!(runs.window(0, 1_000).await.unwrap().len(), 1);
        runs.daily().window(0, 1_000).await.unwrap();

        let verdicts = VerdictHistoryStore::new(db.clone());
        verdicts.window(0, 1_000).await.unwrap();
        verdicts.accuracy_window(0, 1_000).await.unwrap();
        verdicts.for_date("2026-07-01".into()).await.unwrap();

        let (gw, key) = (|| "gw".to_string(), || "soilmoisture1".to_string());
        let found = sensors.series(key(), 0, 1_000, 10).await.unwrap();
        assert_eq!(found, only);
        let found = sensors.series_for_channel(gw(), key(), 0, 1_000, 10).await;
        assert_eq!(found.unwrap(), only);
        let found = sensors.last_value(gw(), key()).await.unwrap();
        assert_eq!(found, Some(reading.clone()));
        assert_eq!(sensors.soil_channels().await.unwrap(), only);
        assert_eq!(sensors.latest_for_source(gw()).await.unwrap(), only);
        // /api/health asks this one, and a health check has seconds to answer.
        let seen = sensors.last_seen_per_source(vec![gw()]).await.unwrap();
        assert_eq!(seen["gw"], 100);

        let archive = ForecastArchiveStore::new(db.clone());
        let query = ArchiveQuery {
            track: "merged".into(),
            from: 0,
            to: 1_000,
            lead_h: None,
            after: None,
            limit: 10,
        };
        archive.query(query).await.unwrap();

        let rain = ForecastObservationsStore::new(db.clone());
        rain.range(day, day).await.unwrap();
        rain.recent(30).await.unwrap();
    };
    timeout(Duration::from_secs(20), shown)
        .await
        .expect("a page waited for the writer");

    let short = Duration::from_millis(200);
    let ledger = ActiveRunsStore::new(db.writer());
    assert!(timeout(short, ledger.armed()).await.is_err());
    // The engine and the schedulers get the writer alone, so the same method
    // reads there for them.
    let deciding = RunsStore::new(db.writer());
    assert!(timeout(short, deciding.window(0, 1_000)).await.is_err());
    let commands = runs.commands();
    let asked = commands.attribution("beds", "main", 100, 200);
    assert!(timeout(short, asked).await.is_err());
    drop(held);
    assert_eq!(deciding.window(0, 1_000).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_reader_cannot_write_and_an_idle_one_is_taken_first() {
    let dir = Folder::new("readers");
    let db = dir.database();
    let taken: Vec<_> = (0..READERS).map(|_| db.reader()).collect();
    for (i, reader) in taken.iter().enumerate() {
        assert!(!Arc::ptr_eq(reader, &db.writer()));
        let others = &taken[i + 1..];
        assert!(others.iter().all(|other| !Arc::ptr_eq(reader, other)));
        let conn = reader.lock().await;
        let number = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(number("PRAGMA query_only"), 1);
        assert_eq!(number("PRAGMA busy_timeout"), 5_000);
        conn.execute("DELETE FROM active_runs", [])
            .expect_err("a reader must not write");
    }
    // All are taken: the next read shares one instead of taking the writer.
    assert!(!Arc::ptr_eq(&db.reader(), &db.writer()));
}

#[tokio::test]
async fn a_database_in_memory_has_the_writer_only() {
    let db = memory();
    assert!(Arc::ptr_eq(&db.reader(), &db.writer()));
    let beside = Database::beside(db.writer());
    assert!(Arc::ptr_eq(&beside.reader(), &db.writer()));
}

#[test]
fn a_setting_that_fails_is_logged_by_its_name() {
    use tracing_subscriber::prelude::*;
    let (layer, ring) = crate::logring::layer();
    let _listening = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
    // While only one subscriber exists, a test on another thread that reaches a
    // line first settles for all that nobody listens.
    let _second = tracing::dispatcher::Dispatch::new(tracing_subscriber::registry());

    let dir = Folder::new("settings");
    let conn = Connection::open(dir.file("plain.db")).unwrap();
    assert!(prepare_writer(&conn));
    assert_eq!(ring.recent(10), Vec::<String>::new());

    // SQLite changes neither of the two inside a transaction.
    let conn = Connection::open(dir.file("other.db")).unwrap();
    conn.execute_batch("BEGIN; CREATE TABLE t(x);").unwrap();
    assert!(!prepare_writer(&conn));
    let lines = ring.recent(10);
    for pragma in ["journal_mode", "synchronous"] {
        let named = |line: &String| line.contains("WARN") && line.contains(pragma);
        assert!(lines.iter().any(named), "{pragma}: {lines:?}");
    }
}

/// A trigger notes the `synchronous` setting each write is made with: 2 is
/// FULL, 1 is NORMAL.
#[tokio::test]
async fn what_a_valve_depends_on_is_synced_and_nothing_else() {
    let dir = Folder::new("synced");
    let db = dir.database();
    {
        let conn = db.lock().await;
        conn.execute_batch("CREATE TEMP TABLE seen(what TEXT, level INTEGER);")
            .unwrap();
        for table in ["active_runs", "watering_commands", "runs"] {
            for event in ["INSERT", "UPDATE", "DELETE"] {
                conn.execute_batch(&format!(
                    "CREATE TEMP TRIGGER note_{table}_{event} AFTER {event} ON main.{table}
                     BEGIN INSERT INTO seen SELECT '{table} {event}', synchronous
                           FROM pragma_synchronous; END;"
                ))
                .unwrap();
            }
        }
    }
    let seen = || async {
        let conn = db.lock().await;
        let seen = conn
            .prepare("SELECT what, level FROM seen ORDER BY rowid")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<(String, i64)>>>()
            .unwrap();
        conn.execute("DELETE FROM seen", []).unwrap();
        let after = conn.query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0));
        assert_eq!(after.unwrap(), 1, "the setting went back");
        seen
    };
    let all = |what: &str, level: i64| vec![(what.to_string(), level)];

    let ledger = ActiveRunsStore::new(db.writer());
    let arm = || ledger.arm("beds".into(), "main".into(), 100, 700);
    arm().await.unwrap();
    assert_eq!(seen().await, all("active_runs INSERT", 2));
    arm().await.unwrap();
    assert_eq!(seen().await, all("active_runs UPDATE", 2));
    let row = ledger.armed_for("beds").await.unwrap();
    ledger.put("beds", row).await.unwrap();
    assert_eq!(seen().await, all("active_runs INSERT", 2));
    ledger.disarm("beds").await.unwrap();
    assert_eq!(seen().await, all("active_runs DELETE", 2));
    arm().await.unwrap();
    ledger.clear_for_controllers(&["main"]).await.unwrap();
    arm().await.unwrap();
    ledger.clear_all().await.unwrap();
    let levels: Vec<i64> = seen().await.into_iter().map(|(_, level)| level).collect();
    assert_eq!(levels, [2, 2, 2, 2]);

    let runs = RunsStore::new(db.writer());
    let id = runs.commands().request(run(100)).await.unwrap();
    assert_eq!(seen().await, all("watering_commands INSERT", 2));
    runs.commands().finish(id, Some((100, 600))).await.unwrap();
    assert_eq!(seen().await, all("watering_commands UPDATE", 2));
    runs.truncate_active("beds", 200).await.unwrap();
    assert_eq!(seen().await, all("watering_commands UPDATE", 2));

    runs.insert_completed(run(100), 700, 600, None)
        .await
        .unwrap();
    assert_eq!(seen().await, all("runs INSERT", 1));
}

/// This shows that the commit is in the write-ahead log, not that the log
/// survives a power cut: that takes a disk that loses what was not synced.
#[tokio::test]
async fn a_committed_deadline_is_there_after_a_close_without_a_checkpoint() {
    let dir = Folder::new("reopen");
    let db = dir.database();
    db.lock()
        .await
        .set_db_config(
            rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
            true,
        )
        .unwrap();
    let ledger = ActiveRunsStore::new(db.writer());
    ledger
        .arm("beds".into(), "main".into(), 100, 700)
        .await
        .unwrap();
    drop((ledger, db));

    // The file alone does not have the row, so nothing wrote the log back.
    let bare = dir.file("without-log.db");
    std::fs::copy(dir.file("irrigation.db"), &bare).unwrap();
    let conn = Connection::open(&bare).unwrap();
    let armed = conn.query_row("SELECT COUNT(*) FROM active_runs", [], |r| {
        r.get::<_, i64>(0)
    });
    assert_ne!(armed.ok(), Some(1));

    let due = ActiveRunsStore::new(dir.database().writer())
        .due(700)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].off_deadline_epoch, 700);
}

/// 60 MB, so that many writes come back while the file is copied. A write that
/// had to wait for the copy would find all of them there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_taken_while_writes_go_on_is_one_whole_state() {
    const MEGABYTES: u32 = 60;
    let dir = Folder::new("backup");
    let db = dir.database();
    {
        let conn = db.lock().await;
        conn.execute_batch(
            "INSERT INTO upstream_cache VALUES ('wind', 'an area viewed before', 1, 'answer');
             DELETE FROM upstream_cache;
             INSERT INTO upstream_cache VALUES ('wind', 'a viewed area', 1, 'answer');",
        )
        .unwrap();
        fill(&conn, MEGABYTES, 1_000_000);
    }

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let beside = Arc::new(AtomicUsize::new(0));
    let writing = {
        let (runs, stop, beside) = (RunsStore::new(db.writer()), stop.clone(), beside.clone());
        // The copy as far as it is written, if one is being made.
        let copying = dir.file("copy.db.whole");
        let copied = move || std::fs::metadata(&copying).ok().map(|file| file.len());
        let whole = u64::from(MEGABYTES) * 1_000_000;
        tokio::spawn(async move {
            let mut written = 0;
            while !stop.load(Ordering::Relaxed) {
                let begun = copied().is_some();
                written += 1;
                runs.insert_completed(run(written), written + 600, 600, None)
                    .await
                    .unwrap();
                if begun && copied().is_some_and(|size| size < whole) {
                    beside.fetch_add(1, Ordering::Relaxed);
                }
            }
            written
        })
    };
    let count = || async {
        let conn = db.lock().await;
        conn.query_row("SELECT COUNT(*) FROM runs", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    while count().await < 20 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let to = dir.file("copy.db");
    let mut before = 0;
    // The first one is enough, unless a busy machine gave the writes no turn.
    for _ in 0..10 {
        before = count().await;
        backup(db.writer(), &to).await.unwrap().unwrap();
        if beside.load(Ordering::Relaxed) > 0 {
            break;
        }
    }
    let after = count().await;
    stop.store(true, Ordering::Relaxed);
    writing.await.unwrap();
    let beside = beside.load(Ordering::Relaxed);
    assert!(beside > 0, "every write waited for the copy");

    let files = dir.files("copy.db");
    assert_eq!(files, ["copy.db"], "one file, and nothing left beside it");
    let raw = std::fs::read(&to).unwrap();
    for area in ["a viewed area", "an area viewed before"] {
        let kept = raw.windows(area.len()).any(|part| part == area.as_bytes());
        assert!(!kept, "the copy holds {area}");
    }
    let copy = Connection::open(&to).unwrap();
    let text = |sql: &str| copy.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
    assert_eq!(text("PRAGMA integrity_check"), "ok");
    assert_eq!(text("PRAGMA journal_mode"), "delete");
    let held: i64 = copy
        .query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))
        .unwrap();
    assert!((before..=after).contains(&held), "{before} {held} {after}");
}

/// Outside WAL mode a connection that reads holds up every commit. The writer
/// here does not wait for the lock of another connection, so a write that meets
/// one fails, however short the copy is.
#[tokio::test]
async fn a_deadline_is_written_during_a_backup_of_a_file_outside_wal_mode() {
    let dir = Folder::new("rollback");
    let mut conn = Connection::open(dir.file("irrigation.db")).unwrap();
    crate::persistence::run_migrations(&mut conn).unwrap();
    fill(&conn, 5_000, 1_000);
    conn.busy_timeout(Duration::ZERO).unwrap();
    let mode = conn.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0));
    assert_eq!(mode.unwrap(), "delete");

    let writer = Arc::new(Mutex::new(conn));
    let ledger = ActiveRunsStore::new(writer.clone());
    let made = backup(writer, &dir.file("copy.db"));
    loop {
        let last = made.is_finished();
        ledger
            .arm("beds".into(), "main".into(), 100, 700)
            .await
            .expect("a deadline was refused during a backup");
        if last {
            break;
        }
    }
    made.await.unwrap().unwrap();
}

/// Only where an open file can be moved away: then it cannot be opened again.
#[cfg(unix)]
#[tokio::test]
async fn a_backup_without_a_connection_of_its_own_is_made_by_the_writer() {
    let dir = Folder::new("no-second");
    let db = dir.database();
    ActiveRunsStore::new(db.writer())
        .arm("beds".into(), "main".into(), 100, 700)
        .await
        .unwrap();
    std::fs::rename(dir.file("irrigation.db"), dir.file("moved.db")).unwrap();

    let to = dir.file("copy.db");
    backup(db.writer(), &to).await.unwrap().unwrap();
    let copy = ActiveRunsStore::new(Arc::new(Mutex::new(Connection::open(&to).unwrap())));
    assert_eq!(copy.armed().await.unwrap().len(), 1);
}

/// A damaged page passes the copy and stops the step after it, as a full disk
/// can, with both files begun.
#[tokio::test]
async fn a_backup_that_fails_leaves_no_file_behind() {
    const PAGE: usize = 4096;
    let dir = Folder::new("failed");
    let file = dir.file("irrigation.db");
    {
        let db = HistoryDb::open(file.clone()).unwrap().handle();
        let conn = db.lock().await;
        fill(&conn, 5_000, 1_000);
    }
    let mut raw = std::fs::read(&file).unwrap();
    let middle = raw.len() / 2 / PAGE * PAGE;
    raw[middle..middle + PAGE].fill(0);
    std::fs::write(&file, raw).unwrap();

    let db = HistoryDb::open(file).unwrap().handle();
    backup(db, &dir.file("copy.db"))
        .await
        .unwrap()
        .expect_err("the page is damaged");
    assert_eq!(dir.files("copy.db"), Vec::<String>::new());
}

/// A backup leaves the house. One that could not be cleared of the answers of
/// outside services, whose names say which areas were looked at, is not made.
#[tokio::test]
async fn a_backup_that_still_holds_the_kept_answers_is_an_error() {
    let dir = Folder::new("not-cleared");
    let db = dir.database();
    db.lock()
        .await
        .execute_batch(
            "INSERT INTO upstream_cache VALUES ('wind', 'a viewed area', 1, 'answer');
             CREATE TRIGGER keep BEFORE DELETE ON upstream_cache
             BEGIN SELECT RAISE(ABORT, 'kept'); END;",
        )
        .unwrap();
    backup(db.writer(), &dir.file("copy.db"))
        .await
        .unwrap()
        .expect_err("the answers are still in the copy");
    assert_eq!(dir.files("copy.db"), Vec::<String>::new());
}

/// What the sync costs, for the record: nothing is asserted about time. Written
/// past the test runner, which keeps the output of a test that passes.
#[tokio::test]
async fn two_hundred_deadlines_with_and_without_the_sync() {
    use std::io::Write;
    const WRITES: u32 = 200;
    let dir = Folder::new("cost");
    let db = dir.database();
    let started = Instant::now();
    for i in 0..WRITES {
        let writer = db.writer();
        tokio::task::spawn_blocking(move || {
            writer.blocking_lock().execute(
                "INSERT INTO active_runs VALUES (?1, 'main', 100, 700)",
                [format!("before_{i}")],
            )
        })
        .await
        .unwrap()
        .unwrap();
    }
    let before = started.elapsed();

    let ledger = ActiveRunsStore::new(db.writer());
    let started = Instant::now();
    for i in 0..WRITES {
        ledger
            .arm(format!("after_{i}"), "main".into(), 100, 700)
            .await
            .unwrap();
    }
    let after = started.elapsed();
    assert_eq!(ledger.armed().await.unwrap().len(), 2 * WRITES as usize);
    let _ = writeln!(
        std::io::stderr(),
        "MEASURED {WRITES} deadline rows: {before:?} with synchronous=NORMAL, \
         {after:?} with FULL ({:?} more per row)",
        after.saturating_sub(before) / WRITES
    );
}
