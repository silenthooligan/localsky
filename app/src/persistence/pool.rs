//! The connections of the database: one that writes, and a few that only read.
//!
//! The file is in WAL mode, where a reader works on the state of the last
//! commit and neither waits for a writer nor holds one up. So a page that
//! reads a year of history does it beside the connection that arms a shutoff
//! deadline, not in front of it.
//!
//! The rule for which one a read takes: **a read that only shows history to a
//! person goes to a reader. A read whose answer decides a valve command, a
//! deadline, a restore or a migration stays on the writer**, in line behind the
//! writes before it. Two things carry the rule, and a read needs both to
//! go to a reader:
//!
//! - the store method asks for one (`Database::reader`); what does not ask gets
//!   the writer;
//! - the store was made from a `Database` with readers. Boot hands that to the
//!   pages and the tuning report (`Storage::history`), and the writer alone to
//!   the engine, the schedulers, the dispatcher and the reaper
//!   (`Storage::history_conn`). The same `RunsStore::window` therefore reads
//!   beside the writer for the History page and on it for a daily ceiling.
//!
//! In one place a setting is written from such a read: when a person applies
//! what the tuning report advises, `POST /config/zones/apply` makes the report
//! again on a reader and writes the zone's setting from it. That is sound: each
//! statement on a reader sees every commit that was finished before it began,
//! and the advice a person dismissed is read on the writer.
//!
//! An in-memory database has one connection, so there every read is on the
//! writer. The same holds for a file that cannot be put in WAL mode, where a
//! reader would stand in the way of a commit.

use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, OpenFlags};
use tokio::sync::Mutex;

use crate::diagnostics::from_sqlite;
use crate::failure::{Failure, FailureCode};

use super::bundle::{remove, Removed};

/// One long query, a page and a chart beside it. Each has its own page cache
/// (2 MB at most), and a fourth reader waits for one of these.
const READERS: usize = 3;

/// How long a statement waits for another connection's lock before it fails.
const BUSY_WAIT: Duration = Duration::from_secs(5);

const BACKUP: &str = "database backup copy";

/// The database as a store holds it. It stands for the connection that writes:
/// `lock` and `blocking_lock` are the writer's, and only `reader` is not.
#[derive(Clone, Debug)]
pub struct Database {
    // Dropped first: the writer, closed last, folds the log into the file.
    readers: Option<Arc<Readers>>,
    writer: Arc<Mutex<Connection>>,
}

#[derive(Debug)]
struct Readers {
    connections: Vec<Arc<Mutex<Connection>>>,
    next: AtomicUsize,
}

impl Database {
    /// The writer with readers beside it, where the database allows them. It
    /// never fails: without a reader the reads go to the writer.
    pub(super) fn beside(writer: Arc<Mutex<Connection>>) -> Self {
        // At a start nobody else has the writer. If somebody did, reads would
        // go to it, which is slower and never wrong.
        let path = writer.try_lock().ok().and_then(|conn| wal_file(&conn));
        let Some(path) = path else {
            return writer.into();
        };
        let mut connections = Vec::with_capacity(READERS);
        for _ in 0..READERS {
            match open_reader(&path) {
                Ok(reader) => connections.push(Arc::new(Mutex::new(reader))),
                Err(error) => {
                    tracing::warn!(
                        failure = %from_sqlite(&error, "database reader open"),
                        readers = connections.len(),
                        "a connection for reading history could not be opened"
                    );
                    break;
                }
            }
        }
        let readers = (!connections.is_empty()).then(|| {
            Arc::new(Readers {
                connections,
                next: AtomicUsize::new(0),
            })
        });
        Self { readers, writer }
    }

    /// The connection that writes, for a store that has no other use.
    pub fn writer(&self) -> Arc<Mutex<Connection>> {
        self.writer.clone()
    }

    /// A connection for a read that only shows history (the rule is at the top
    /// of this file): an idle reader, else the next in turn, else the writer.
    pub(super) fn reader(&self) -> Arc<Mutex<Connection>> {
        let Some(readers) = &self.readers else {
            return self.writer.clone();
        };
        let all = &readers.connections;
        // Whoever took one holds a second reference until the read is done.
        all.iter()
            .find(|reader| Arc::strong_count(reader) == 1)
            .unwrap_or_else(|| &all[readers.next.fetch_add(1, Ordering::Relaxed) % all.len()])
            .clone()
    }
}

/// A single connection: no readers.
impl From<Arc<Mutex<Connection>>> for Database {
    fn from(writer: Arc<Mutex<Connection>>) -> Self {
        Self {
            readers: None,
            writer,
        }
    }
}

impl Deref for Database {
    type Target = Arc<Mutex<Connection>>;

    fn deref(&self) -> &Self::Target {
        &self.writer
    }
}

/// Put a connection that writes in the state every one of them has. A setting
/// that fails is logged by name and stops nothing: without persistence no zone
/// waters at all. Returns whether the file is in WAL mode.
pub fn prepare_writer(conn: &Connection) -> bool {
    let logged = |pragma: &str, error: &rusqlite::Error| {
        tracing::warn!(
            pragma,
            failure = %from_sqlite(error, "database pragma"),
            "a database setting could not be made"
        );
    };
    // Wait out a concurrent writer instead of failing the statement. The
    // refresher + the chatty Ecowitt/webhook ingest contend on this file;
    // without a busy timeout a SQLITE_BUSY drops a reading or a decision row.
    if let Err(error) = conn.busy_timeout(BUSY_WAIT) {
        logged("busy_timeout", &error);
    }
    let mode = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0));
    if let Err(error) = conn.pragma_update(None, "synchronous", "NORMAL") {
        logged("synchronous", &error);
    }
    match mode {
        Ok::<String, _>(mode) if mode == "wal" => true,
        Ok(mode) => {
            // SQLite answers with the mode it kept, and that is no error.
            if mode != "memory" {
                tracing::warn!(
                    pragma = "journal_mode",
                    mode,
                    "the database file could not be put in WAL mode; reading history and \
                     writing wait for each other"
                );
            }
            false
        }
        Err(error) => {
            logged("journal_mode", &error);
            false
        }
    }
}

/// A connection that cannot write. Its settings are its safety, so one that
/// fails gives no reader.
fn open_reader(path: &str) -> rusqlite::Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_WAIT)?;
    conn.pragma_update(None, "query_only", 1)?;
    Ok(conn)
}

/// The file, if it is in WAL mode.
fn wal_file(conn: &Connection) -> Option<String> {
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .ok()?;
    file_of(conn).filter(|_| mode == "wal")
}

/// The file behind a connection, or None for a database in memory.
fn file_of(conn: &Connection) -> Option<String> {
    conn.path().filter(|p| !p.is_empty()).map(str::to_string)
}

/// While this lives, a commit is on the disk before it returns: for the writes a
/// valve depends on. With `synchronous=NORMAL` a commit in WAL mode is not
/// synced, so a power cut can take the newest ones back; `FULL` syncs the log.
///
/// The setting changes on the one writer, between two transactions. A second
/// writing connection kept at `FULL` would have to wait for the write lock of
/// the first, up to `BUSY_WAIT`, and could then fail: a deadline must not. A
/// setting that cannot be made is logged, and the row is written all the same.
pub(super) struct Durable<'a> {
    conn: &'a Connection,
    before: i64,
}

impl<'a> Durable<'a> {
    const FULL: i64 = 2;

    pub(super) fn on(conn: &'a Connection) -> Self {
        let before = conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap_or(1);
        let durable = Self { conn, before };
        if before < Self::FULL {
            durable.sync(Self::FULL);
        }
        durable
    }

    fn sync(&self, level: i64) {
        if let Err(error) = self.conn.pragma_update(None, "synchronous", level) {
            tracing::warn!(
                pragma = "synchronous",
                level,
                failure = %from_sqlite(&error, "database pragma"),
                "a database setting could not be made"
            );
        }
    }
}

impl Drop for Durable<'_> {
    fn drop(&mut self) {
        if self.before < Self::FULL {
            self.sync(self.before);
        }
    }
}

/// Copy the database to a new file for a backup. SQLite's online backup copies
/// the whole file in one step, which is one read transaction, so the copy is the
/// state of one moment and the writes that go on meanwhile are not in it. (In
/// several steps it would start over after each write from another connection.)
///
/// A file in WAL mode is copied over a connection of its own, and nothing waits
/// for it. In any other mode such a connection holds up every commit until it is
/// done, and a deadline that waits longer than `BUSY_WAIT` is not written at all.
/// There the writer copies, and what wants to write waits for its turn. So it is
/// for a database in memory, and for a file that cannot be opened once more.
///
/// That copy has every page of the database: also the kept answers of outside
/// services, and in the free part the ones that were deleted. So it is made
/// beside `to`, the answers are cleared, and `VACUUM INTO` writes what is left:
/// one plain file without a log. A backup that fails leaves no file behind, and
/// one that still held those answers fails.
pub fn copy_for_backup(writer: &Mutex<Connection>, to: &str) -> Result<(), Box<Failure>> {
    let failed = |error: rusqlite::Error| Box::new(from_sqlite(&error, BACKUP));
    let whole = Removed(format!("{to}.whole").into());
    remove(Path::new(to));
    remove(&whole.0);
    let writer = writer.blocking_lock();
    match wal_file(&writer).map(|path| open_reader(&path)) {
        Some(Ok(own)) => {
            drop(writer);
            copy_whole(&own, &whole.0)?;
        }
        no_other => {
            if let Some(Err(error)) = no_other {
                tracing::warn!(
                    failure = %from_sqlite(&error, "database reader open"),
                    "a connection for the backup could not be opened; writes wait until the \
                     database is copied"
                );
            }
            copy_whole(&writer, &whole.0)?;
            drop(writer);
        }
    }
    super::upstream_cache::clear_backup_copy(&whole.0).map_err(failed)?;
    Connection::open(&whole.0)
        .and_then(|copy| copy.execute("VACUUM INTO ?1", [to]))
        .map_err(|error| {
            remove(Path::new(to));
            failed(error)
        })?;
    Ok(())
}

fn copy_whole(from: &Connection, to: &Path) -> Result<(), Box<Failure>> {
    let failed = |error: rusqlite::Error| Box::new(from_sqlite(&error, BACKUP));
    let mut copy = Connection::open(to).map_err(failed)?;
    let step = Backup::new(from, &mut copy)
        .and_then(|backup| backup.step(-1))
        .map_err(failed)?;
    if step == StepResult::Done {
        return Ok(());
    }
    // SQLITE_LOCKED or SQLITE_BUSY: the whole file was asked for in one step.
    let mut failure = Failure::new(FailureCode::Sqlite, BACKUP);
    failure.sqlite_code = Some(if step == StepResult::Locked { 6 } else { 5 });
    Err(Box::new(failure))
}

#[cfg(test)]
#[path = "pool_tests.rs"]
mod tests;
