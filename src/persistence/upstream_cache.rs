//! Answers of outside services, kept in the database so a restart refetches
//! nothing that is still good.
//!
//! Two pieces: `UpstreamCacheStore` is the table (kind, key, fetch time,
//! body), and `KeptAnswers` puts it under a memory cache for the map's
//! data services, with one rule for age:
//!
//!   - younger than the fresh time: the kept answer, nothing fetched;
//!   - past it, inside the hard limit: the kept answer at once, and one
//!     refresh for that key behind it;
//!   - past the hard limit, or nothing kept: the outside service, whose
//!     error is then the answer.
//!
//! Bodies are stored and returned byte for byte. A failed read or write of
//! the table is a cache miss, never an error the caller sees.

use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::Mutex;

use crate::metrics::{self, UpstreamCacheResult as Outcome};

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const KIB: usize = 1024;

/// One kind of kept answer and its limits.
#[derive(Debug, Clone, Copy)]
pub struct CacheKind {
    pub name: &'static str,
    /// Below this age nothing is fetched.
    pub fresh_s: i64,
    /// At this age the answer is no longer used. Equal to `fresh_s` for a
    /// kind that is never served past its fresh time.
    pub hard_s: i64,
    /// Rows kept; the oldest goes first.
    pub max_rows: usize,
    /// A longer body is not stored.
    pub max_body: usize,
}

/// Forecast precipitation for one map view. Each stored step carries its own
/// time and only steps still ahead are served, so what ages is the model run
/// behind them, and hourly model data is usable for two hours.
pub const PRECIP: CacheKind = CacheKind {
    name: "precip",
    fresh_s: 15 * MINUTE,
    hard_s: 2 * HOUR,
    max_rows: 64,
    max_body: 64 * KIB,
};

/// Forecast wind for one map view: the hour of the fetch and the two after
/// it. The hour being served is always the current one, so the limit is the
/// last moment those three hours are sure to cover.
pub const WIND: CacheKind = CacheKind {
    name: "wind",
    fresh_s: 30 * MINUTE,
    hard_s: 2 * HOUR,
    max_rows: 64,
    max_body: 64 * KIB,
};

/// Active storms worldwide. An old position must not look current, so the
/// hard limit is the fresh time.
pub const STORMS: CacheKind = CacheKind {
    name: "storms",
    fresh_s: 10 * MINUTE,
    hard_s: 10 * MINUTE,
    max_rows: 1,
    max_body: 1024 * KIB,
};

/// The NWS forecast grid cell of the configured location.
pub const NWS_GRID: CacheKind = CacheKind {
    name: "nws_grid",
    fresh_s: 30 * DAY,
    hard_s: 30 * DAY,
    max_rows: 1,
    max_body: 4 * KIB,
};

/// The NWS stations near the configured location, nearest first.
pub const NWS_STATIONS: CacheKind = CacheKind {
    name: "nws_stations",
    fresh_s: 30 * DAY,
    hard_s: 30 * DAY,
    max_rows: 1,
    max_body: 16 * KIB,
};

/// The newest release the update check read.
pub const UPDATE_MANIFEST: CacheKind = CacheKind {
    name: "update_manifest",
    fresh_s: DAY,
    hard_s: DAY,
    max_rows: 1,
    max_body: 16 * KIB,
};

/// Response header naming when a map answer was fetched, in Unix seconds.
pub const FETCHED_HEADER: &str = "x-localsky-fetched-epoch";

/// True while an answer fetched at `fetched` is younger than `limit_s`. A
/// fetch time ahead of the clock says nothing about age, so it is not.
fn younger_than(fetched: i64, now: i64, limit_s: i64) -> bool {
    (0..limit_s).contains(&(now - fetched))
}

pub fn now_epoch() -> i64 {
    chrono::Utc::now().timestamp()
}

/// One stored answer.
#[derive(Debug, Clone, PartialEq)]
pub struct KeptRow {
    pub fetched_epoch: i64,
    pub body: String,
}

#[derive(Clone)]
pub struct UpstreamCacheStore {
    conn: Arc<Mutex<Connection>>,
}

impl UpstreamCacheStore {
    pub fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Self { conn }
    }

    /// Run one statement batch off the async threads. A failure is logged and
    /// reads as "nothing kept".
    async fn run<T: Send + 'static>(
        &self,
        operation: &'static str,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Option<T> {
        let conn = self.conn.clone();
        match tokio::task::spawn_blocking(move || work(&mut conn.blocking_lock())).await {
            Ok(Ok(value)) => Some(value),
            Ok(Err(error)) => {
                let failure = crate::diagnostics::from_sqlite(&error, operation);
                tracing::warn!(%failure, "kept answers unavailable");
                None
            }
            Err(error) => {
                tracing::warn!(%error, operation, "kept answers unavailable");
                None
            }
        }
    }

    /// The stored answer while it is inside the kind's hard limit.
    pub async fn get(&self, kind: &CacheKind, key: &str, now: i64) -> Option<KeptRow> {
        let (name, key) = (kind.name, key.to_string());
        let row = self
            .run("kept answer read", move |conn| {
                conn.prepare_cached(
                    "SELECT fetched_epoch, body FROM upstream_cache WHERE kind=?1 AND key=?2",
                )?
                .query_row(params![name, key], |r| {
                    Ok(KeptRow {
                        fetched_epoch: r.get(0)?,
                        body: r.get(1)?,
                    })
                })
                .optional()
            })
            .await??;
        younger_than(row.fetched_epoch, now, kind.hard_s).then_some(row)
    }

    /// Store an answer, then drop the oldest rows of its kind past the cap.
    /// The row just written always stays. A body over the cap is not stored.
    pub async fn put(&self, kind: &CacheKind, key: &str, fetched_epoch: i64, body: &str) {
        if body.len() > kind.max_body {
            tracing::debug!(
                kind = kind.name,
                bytes = body.len(),
                "answer too large to keep"
            );
            return;
        }
        let (name, max_rows) = (kind.name, kind.max_rows as i64);
        let (key, body) = (key.to_string(), body.to_string());
        self.run("kept answer write", move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "INSERT OR REPLACE INTO upstream_cache(kind, key, fetched_epoch, body)
                 VALUES (?1, ?2, ?3, ?4)",
                params![name, key, fetched_epoch, body],
            )?;
            tx.execute(
                "DELETE FROM upstream_cache WHERE kind=?1 AND key NOT IN (
                    SELECT key FROM upstream_cache WHERE kind=?1
                    ORDER BY key=?2 DESC, fetched_epoch DESC LIMIT ?3)",
                params![name, key, max_rows],
            )?;
            tx.commit()
        })
        .await;
    }

    pub async fn forget(&self, kind: &CacheKind, key: &str) {
        let (name, key) = (kind.name, key.to_string());
        self.run("kept answer delete", move |conn| {
            conn.execute(
                "DELETE FROM upstream_cache WHERE kind=?1 AND key=?2",
                params![name, key],
            )
        })
        .await;
    }

    /// Drop every row of a kind but this key's.
    pub async fn forget_others(&self, kind: &CacheKind, key: &str) {
        let (name, key) = (kind.name, key.to_string());
        self.run("kept answer delete", move |conn| {
            conn.execute(
                "DELETE FROM upstream_cache WHERE kind=?1 AND key<>?2",
                params![name, key],
            )
        })
        .await;
    }
}

/// Empty the cache in a copy of the database made for a backup: it is not
/// state, and its keys name the map areas that were viewed. `secure_delete`
/// overwrites the rows; a plain DELETE leaves them readable in the file's
/// free pages. Best effort, a backup with the rows in it is still a good
/// backup.
pub fn clear_backup_copy(path: &str) {
    let cleared = Connection::open(path).and_then(|copy| {
        copy.execute_batch("PRAGMA secure_delete=ON; DELETE FROM upstream_cache;")
    });
    if let Err(error) = cleared {
        let failure = crate::diagnostics::from_sqlite(&error, "backup leave out kept answers");
        tracing::warn!(%failure, "backup keeps the cached answers");
    }
}

/// An answer as handed to a route.
#[derive(Debug, Clone)]
pub struct Kept {
    pub fetched_epoch: i64,
    /// The clock the answer's age and contents were judged by.
    pub as_of: i64,
    pub body: Arc<str>,
}

/// Whether a body still says something at that time. An answer that does not
/// is treated as not kept.
pub type Usable = fn(&str, i64) -> bool;

type Memory = StdMutex<HashMap<String, (i64, Arc<str>)>>;

/// The two-level cache of one kind.
#[derive(Clone)]
pub struct KeptAnswers {
    kind: CacheKind,
    usable: Usable,
    store: Option<UpstreamCacheStore>,
    memory: Arc<Memory>,
    /// Keys with a refresh running behind an answer.
    refreshing: Arc<StdMutex<HashSet<String>>>,
    /// Requests with nothing to show fetch one at a time; a waiter then finds
    /// the winner's answer instead of asking again.
    fetch_turn: Arc<Mutex<()>>,
}

/// Releases a key's refresh when the task ends, also when it panics.
struct Refreshing {
    keys: Arc<StdMutex<HashSet<String>>>,
    key: String,
}

impl Drop for Refreshing {
    fn drop(&mut self) {
        if let Ok(mut keys) = self.keys.lock() {
            keys.remove(&self.key);
        }
    }
}

impl KeptAnswers {
    /// `store` is None without a database and in demo mode; the memory cache
    /// then works alone.
    pub fn new(kind: CacheKind, usable: Usable, store: Option<UpstreamCacheStore>) -> Self {
        Self {
            kind,
            usable,
            store,
            memory: Arc::default(),
            refreshing: Arc::default(),
            fetch_turn: Arc::default(),
        }
    }

    /// The answer for `key`, from memory, the table or `fetch`, by the age
    /// rule above. A fetched answer that is not usable is returned and not
    /// kept: the caller decides what to say about it.
    pub async fn answer<E, F, Fut>(&self, key: &str, fetch: F) -> Result<Kept, E>
    where
        E: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<String, E>> + Send + 'static,
    {
        let now = now_epoch();
        let held = match self.in_memory(key, now) {
            Some(kept) => Some((kept, Outcome::Memory)),
            None => self
                .in_store(key, now)
                .await
                .map(|kept| (kept, Outcome::Kept)),
        };
        if let Some((kept, level)) = held {
            if younger_than(kept.fetched_epoch, now, self.kind.fresh_s) {
                self.count(level);
            } else {
                self.count(Outcome::KeptPastFresh);
                self.refresh_behind(key, fetch);
            }
            return Ok(kept);
        }

        let _turn = self.fetch_turn.lock().await;
        if let Some(kept) = self.in_memory(key, now_epoch()) {
            self.count(Outcome::Memory);
            return Ok(kept);
        }
        self.fetch(key, fetch).await
    }

    fn count(&self, outcome: Outcome) {
        metrics::upstream_cache(self.kind.name, outcome);
    }

    fn in_memory(&self, key: &str, now: i64) -> Option<Kept> {
        let (fetched_epoch, body) = self.memory.lock().ok()?.get(key).cloned()?;
        (younger_than(fetched_epoch, now, self.kind.hard_s) && (self.usable)(&body, now)).then_some(
            Kept {
                fetched_epoch,
                as_of: now,
                body,
            },
        )
    }

    async fn in_store(&self, key: &str, now: i64) -> Option<Kept> {
        let row = self.store.as_ref()?.get(&self.kind, key, now).await?;
        if !(self.usable)(&row.body, now) {
            return None;
        }
        let body: Arc<str> = row.body.into();
        if let Ok(mut memory) = self.memory.lock() {
            // A refresh may have finished since this request began, also
            // after `now`, while it waited for the database; its newer answer
            // stays.
            let newer_held = memory
                .get(key)
                .is_some_and(|(at, _)| *at >= row.fetched_epoch);
            if !newer_held {
                self.remember(&mut memory, key, row.fetched_epoch, body.clone());
            }
        }
        Some(Kept {
            fetched_epoch: row.fetched_epoch,
            as_of: now,
            body,
        })
    }

    /// Insert under the row cap, the oldest entry out first.
    fn remember(
        &self,
        memory: &mut HashMap<String, (i64, Arc<str>)>,
        key: &str,
        fetched_epoch: i64,
        body: Arc<str>,
    ) {
        if !memory.contains_key(key) && memory.len() >= self.kind.max_rows {
            let oldest = memory
                .iter()
                .min_by_key(|(_, (at, _))| *at)
                .map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                memory.remove(&oldest);
            }
        }
        memory.insert(key.to_string(), (fetched_epoch, body));
    }

    async fn fetch<E, F, Fut>(&self, key: &str, fetch: F) -> Result<Kept, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<String, E>>,
    {
        let body: Arc<str> = match fetch().await {
            Ok(body) => body.into(),
            Err(error) => {
                self.count(Outcome::Error);
                return Err(error);
            }
        };
        let now = now_epoch();
        let kept = Kept {
            fetched_epoch: now,
            as_of: now,
            body,
        };
        if !(self.usable)(&kept.body, now) {
            self.count(Outcome::Error);
            return Ok(kept);
        }
        self.count(Outcome::Fetched);
        if let Ok(mut memory) = self.memory.lock() {
            self.remember(&mut memory, key, now, kept.body.clone());
        }
        if let Some(store) = self.store.clone() {
            // Behind the answer: a database busy with a backup must not hold
            // up this request, or the ones waiting for its fetch turn.
            let (kind, key, body) = (self.kind, key.to_string(), kept.body.clone());
            let write = tokio::spawn(async move { store.put(&kind, &key, now, &body).await });
            #[cfg(test)]
            test_support::note_write(write);
            #[cfg(not(test))]
            drop(write);
        }
        Ok(kept)
    }

    /// Start one refresh for this key unless one runs already.
    fn refresh_behind<E, F, Fut>(&self, key: &str, fetch: F)
    where
        E: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<String, E>> + Send + 'static,
    {
        let claimed = self
            .refreshing
            .lock()
            .is_ok_and(|mut keys| keys.insert(key.to_string()));
        if !claimed {
            return;
        }
        let running = Refreshing {
            keys: self.refreshing.clone(),
            key: key.to_string(),
        };
        // A request that read the old answer can get here just after another
        // one's refresh ended. That refresh wrote memory before it released
        // the key, so a fresh entry now means there is nothing left to do.
        let now = now_epoch();
        if self
            .in_memory(key, now)
            .is_some_and(|k| younger_than(k.fetched_epoch, now, self.kind.fresh_s))
        {
            return;
        }
        let answers = self.clone();
        tokio::spawn(async move {
            // The fetch reports its own failure; the kept answer stands until
            // its hard limit.
            let _ = answers.fetch(&running.key, fetch).await;
        });
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use axum::response::Response;
    use wiremock::{matchers::method, Mock, ResponseTemplate};

    thread_local! {
        /// Table writes started behind an answer. A test and the tasks it
        /// starts run on one thread, so these are the test's own.
        static WRITES: std::cell::RefCell<Vec<tokio::task::JoinHandle<()>>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    pub(super) fn note_write(write: tokio::task::JoinHandle<()>) {
        WRITES.with_borrow_mut(|writes| writes.push(write));
    }

    /// Wait until the writes started so far are in the table.
    pub(crate) async fn written() {
        for write in WRITES.take() {
            write.await.unwrap();
        }
    }

    pub(crate) fn store() -> UpstreamCacheStore {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut conn).unwrap();
        UpstreamCacheStore::new(Arc::new(Mutex::new(conn)))
    }

    /// Make every row of a kind older by `seconds`.
    pub(crate) async fn age(store: &UpstreamCacheStore, kind: &CacheKind, seconds: i64) {
        let changed = store
            .conn
            .lock()
            .await
            .execute(
                "UPDATE upstream_cache SET fetched_epoch = fetched_epoch - ?2 WHERE kind = ?1",
                params![kind.name, seconds],
            )
            .unwrap();
        assert!(changed > 0, "no {} row to age", kind.name);
    }

    /// Put this answer, and only this one, on the stand-in outside service,
    /// and forget what it was asked before.
    pub(crate) async fn answer_with(server: &wiremock::MockServer, reply: ResponseTemplate) {
        server.reset().await;
        Mock::given(method("GET"))
            .respond_with(reply)
            .mount(server)
            .await;
    }

    pub(crate) async fn requests(server: &wiremock::MockServer) -> usize {
        server.received_requests().await.unwrap().len()
    }

    /// A route's status, fetch time header and JSON body, once its answer is
    /// in the table.
    pub(crate) async fn read(response: Response) -> (u16, Option<i64>, serde_json::Value) {
        written().await;
        let fetched = response
            .headers()
            .get(FETCHED_HEADER)
            .map(|v| v.to_str().unwrap().parse().unwrap());
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, fetched, serde_json::from_slice(&body).unwrap())
    }

    /// (rows, largest body in bytes) of a kind.
    pub(crate) async fn size(store: &UpstreamCacheStore, kind: &CacheKind) -> (i64, i64) {
        store
            .conn
            .lock()
            .await
            .query_row(
                "SELECT COUNT(*), COALESCE(MAX(LENGTH(CAST(body AS BLOB))), 0)
                 FROM upstream_cache WHERE kind = ?1",
                [kind.name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{age, size, store, written};
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const TEST: CacheKind = CacheKind {
        name: "test",
        fresh_s: 100,
        hard_s: 1000,
        max_rows: 2,
        max_body: 64,
    };

    #[tokio::test]
    async fn a_body_comes_back_byte_for_byte_with_its_nulls() {
        let store = store();
        let body = "{\"rain\": null,  \"wind\":0.0, \"note\":\"caf\u{e9}\\n\"}\n";
        store.put(&TEST, "a", 500, body).await;
        let row = store.get(&TEST, "a", 600).await.unwrap();
        assert_eq!(row.fetched_epoch, 500);
        assert_eq!(row.body.as_bytes(), body.as_bytes());

        let answers = KeptAnswers::new(TEST, |_, _| true, Some(store.clone()));
        store.put(&TEST, "a", now_epoch(), body).await;
        let kept = answers
            .answer("a", || async { Err::<String, _>("asked") })
            .await
            .unwrap();
        assert_eq!(kept.body.as_bytes(), body.as_bytes());
    }

    #[tokio::test]
    async fn the_hard_limit_and_a_clock_behind_the_fetch_end_a_row() {
        let store = store();
        store.put(&TEST, "a", 500, "x").await;
        assert!(store.get(&TEST, "a", 1499).await.is_some());
        assert!(store.get(&TEST, "a", 1500).await.is_none());
        assert!(store.get(&TEST, "a", 499).await.is_none());
    }

    #[tokio::test]
    async fn the_oldest_row_of_a_kind_goes_first_and_other_kinds_stay() {
        let store = store();
        store.put(&PRECIP, "other", 1, "p").await;
        store.put(&TEST, "a", 10, "x").await;
        store.put(&TEST, "b", 20, "x").await;
        // Written last with an older time: the clock stepped back. It stays.
        store.put(&TEST, "c", 5, "x").await;
        assert!(store.get(&TEST, "a", 30).await.is_none());
        assert!(store.get(&TEST, "b", 30).await.is_some());
        assert!(store.get(&TEST, "c", 30).await.is_some());
        assert!(store.get(&PRECIP, "other", 30).await.is_some());
    }

    #[tokio::test]
    async fn a_body_over_the_cap_is_not_stored() {
        let store = store();
        store.put(&TEST, "a", 10, &"x".repeat(65)).await;
        assert!(store.get(&TEST, "a", 10).await.is_none());
        store.put(&TEST, "a", 10, &"x".repeat(64)).await;
        assert!(store.get(&TEST, "a", 10).await.is_some());
    }

    #[tokio::test]
    async fn a_cleared_backup_copy_holds_no_trace_of_the_rows() {
        let store = store();
        // One row that fits a page and one that spills onto pages of its own.
        store.put(&PRECIP, "viewed area", 10, "kept answer").await;
        let long = "kept answer ".repeat(2000);
        store.put(&WIND, "viewed area", 10, &long).await;
        let path = std::env::temp_dir().join(format!(
            "localsky-kept-copy-{}-{}.db",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let copy = path.to_string_lossy().to_string();
        store
            .conn
            .lock()
            .await
            .execute("VACUUM INTO ?1", [&copy])
            .unwrap();
        let holds = |text: &str| {
            let raw = std::fs::read(&path).unwrap();
            raw.windows(text.len()).any(|part| part == text.as_bytes())
        };
        assert!(holds("viewed area") && holds("kept answer"));

        clear_backup_copy(&copy);
        assert!(!holds("viewed area"), "a key is still in the file");
        assert!(!holds("kept answer"), "a body is still in the file");
        assert_eq!(size(&store, &WIND).await.0, 1, "the live row stays");
        std::fs::remove_file(&path).unwrap();
    }

    #[tokio::test]
    async fn a_changed_key_finds_nothing_and_drops_the_old_row() {
        let store = store();
        store.put(&TEST, "1,2", 10, "x").await;
        assert!(store.get(&TEST, "1,3", 10).await.is_none());
        store.forget_others(&TEST, "1,3").await;
        assert!(store.get(&TEST, "1,2", 10).await.is_none());
        store.put(&TEST, "1,3", 10, "y").await;
        store.forget(&TEST, "1,3").await;
        assert_eq!(size(&store, &TEST).await, (0, 0));
    }

    #[tokio::test]
    async fn without_a_database_memory_alone_answers() {
        let answers = KeptAnswers::new(TEST, |_, _| true, None);
        let asked = Arc::new(AtomicUsize::new(0));
        for _ in 0..3 {
            let asked = asked.clone();
            answers
                .answer("a", move || async move {
                    asked.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, String>("x".to_string())
                })
                .await
                .unwrap();
        }
        assert_eq!(asked.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_failed_refresh_releases_its_key_and_an_unusable_answer_is_not_kept() {
        let store = store();
        store.put(&TEST, "a", now_epoch() - 200, "old").await;
        let answers = KeptAnswers::new(TEST, |body, _| body != "bad", Some(store.clone()));
        let asked = Arc::new(AtomicUsize::new(0));
        for (n, reply) in [Err("down"), Ok("bad".to_string()), Ok("new".to_string())]
            .into_iter()
            .enumerate()
        {
            let count = asked.clone();
            let kept = answers
                .answer("a", move || async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    reply
                })
                .await
                .unwrap();
            assert_eq!(&*kept.body, "old", "request {n} gets the kept answer");
            wait_for(|| {
                asked.load(Ordering::SeqCst) == n + 1
                    && answers.refreshing.lock().unwrap().is_empty()
            })
            .await;
        }
        let kept = answers
            .answer("a", || async { Err::<String, _>("asked again") })
            .await
            .unwrap();
        assert_eq!(&*kept.body, "new");
        written().await;
        age(&store, &TEST, 1000).await;
        let after_restart = KeptAnswers::new(TEST, |_, _| true, Some(store));
        assert_eq!(
            after_restart
                .answer("a", || async { Err::<String, _>("down") })
                .await
                .unwrap_err(),
            "down"
        );
    }

    #[tokio::test]
    async fn an_answer_fetched_while_the_row_was_read_stays_in_memory() {
        let store = store();
        let began = now_epoch() - 5;
        store.put(&TEST, "a", began - 200, "old").await;
        let answers = KeptAnswers::new(TEST, |_, _| true, Some(store));
        // The refresh ended two seconds after this request took its clock.
        let refreshed = (began + 2, Arc::from("new"));
        answers.memory.lock().unwrap().insert("a".into(), refreshed);
        let read = answers.in_store("a", began).await.unwrap();
        assert_eq!(&*read.body, "old");
        let held = answers.in_memory("a", now_epoch()).unwrap();
        assert_eq!((held.fetched_epoch, &*held.body), (began + 2, "new"));
    }

    #[tokio::test]
    async fn a_busy_database_does_not_hold_up_the_first_answer() {
        let store = store();
        let answers = KeptAnswers::new(TEST, |_, _| true, Some(store.clone()));
        // Something takes the database while the outside service is asked.
        let conn = store.conn.clone();
        let (busy, taken) = tokio::sync::oneshot::channel();
        let asked = answers.answer("a", || async move {
            let _ = busy.send(conn.lock_owned().await);
            Ok::<_, String>("x".to_string())
        });
        let kept = tokio::time::timeout(std::time::Duration::from_secs(10), asked)
            .await
            .expect("the answer waited for the database")
            .unwrap();
        assert_eq!(&*kept.body, "x");

        drop(taken.await.unwrap());
        written().await;
        let row = store.get(&TEST, "a", now_epoch()).await.unwrap();
        assert_eq!((row.fetched_epoch, &*row.body), (kept.fetched_epoch, "x"));
    }

    async fn wait_for(done: impl Fn() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("condition not reached");
    }
}
