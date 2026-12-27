// Sensor readings: one value per source, key and second, written once.
// INSERT OR IGNORE makes a repeat harmless. The bus recorder writes them;
// the rain rebuild at a start, soil checks, tuning, /api/health and the
// Sensors pages read them.
//
// `sensor_series` holds each (source, key) once and `sensor_readings` the
// values, in one tree ordered by series and time. Up to release 1.2.3 they were
// in `sensor_history`, with both names in every row and in three indexes, at
// ten times the size. `move_old_readings` moves those rows in the background,
// oldest first, each batch in one transaction. One rule holds before, during
// and after the move:
//
//   Between the oldest and the newest reading left in `sensor_history`,
//   `sensor_readings` has none.
//
// So what is left in the old table says how far the move has come, and no mark
// has to be kept in step with it. A new reading inside that stretch of time goes
// to the old table, where a repeat meets the first copy, and any other to the
// new one (`insert_many`). Every read asks both tables in one statement
// (`both`), so it sees one state of the move, and an empty table costs it one
// look.
//
// Oldest first, because readings added in the order of time fill their pages;
// newest first left them half empty, at twice the size. The old table stays,
// empty: a backup is checked against the schema of its migrations, and release
// 1.2.3 can still open the file.
//
// Retention: chatty Ecowitt consoles post every 16 s, so a write also starts,
// at most once an hour, a prune of readings older than retention_days
// ([persistence].retention_days, default 90; 0 keeps everything).

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension, Params, TransactionBehavior};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::Mutex;

use super::Database;

/// Floor between piggybacked prune passes.
const PRUNE_INTERVAL_S: i64 = 3600;

/// How long a batch of the move aims to hold the database's write lock. The
/// number of readings in a batch follows from it, so a slow card moves fewer
/// at a time and holds the lock no longer than a fast disk.
const BATCH_HOLD: Duration = Duration::from_millis(15);
/// Fewest and most readings in a batch.
const BATCH_ROWS: (usize, usize) = (100, 20_000);
/// The move rests this many times as long as it worked.
const BATCH_REST: u32 = 4;
/// Pages of the write-ahead log that may wait for the database file. A backup
/// keeps them waiting while it reads, and the move waits with them.
const LOG_BACKLOG_PAGES: i64 = 2_000;

/// What each read asks for: the condition, then the order. The columns are
/// `epoch`, `source_id`, `key` and `value` in both tables.
type Read = (&'static str, &'static str);
const BY_KEY: Read = (
    "key = ?1 AND epoch >= ?2 AND epoch < ?3",
    "ORDER BY epoch DESC, source_id LIMIT ?4",
);
const BY_CHANNEL: Read = (
    "source_id = ?1 AND key = ?2 AND epoch >= ?3 AND epoch < ?4",
    "ORDER BY epoch LIMIT ?5",
);
const NEWEST: Read = ("source_id = ?1 AND key = ?2", "ORDER BY epoch DESC LIMIT 1");
const NEWEST_ABOVE: Read = (
    "source_id = ?1 AND key = ?2 AND value > ?3",
    "ORDER BY epoch DESC LIMIT 1",
);
const IN_RANGE: Read = (
    "key = ?1 AND epoch >= ?2 AND epoch < ?3 AND value >= 0 AND value <= ?4",
    "",
);

/// The stretch of time the old table still answers for, or nothing. Two
/// subqueries, because MIN and MAX in one SELECT read the whole table.
const LEFT_TO_MOVE: &str = "SELECT (SELECT MIN(epoch) FROM sensor_history),
                                   (SELECT MAX(epoch) FROM sensor_history)";
/// The last second of a batch.
const BATCH_END: &str = "SELECT COALESCE(
    (SELECT epoch FROM sensor_history ORDER BY epoch LIMIT 1 OFFSET ?1),
    (SELECT MAX(epoch) FROM sensor_history))";
/// The migration listed the names. This adds one that release 1.2.3 stored
/// after someone went back to it for a while. No DISTINCT: SQLite then reads a
/// whole index for it.
const BATCH_NAMES: &str = "INSERT OR IGNORE INTO sensor_series(source_id, key)
    SELECT source_id, key FROM sensor_history WHERE epoch <= ?1";
const BATCH_COPY: &str = "INSERT OR IGNORE INTO sensor_readings(series_id, epoch, value)
    SELECT s.id, h.epoch, h.value FROM sensor_history h
      CROSS JOIN sensor_series s ON s.source_id = h.source_id AND s.key = h.key
     WHERE h.epoch <= ?1 ORDER BY s.id, h.epoch";
const BATCH_DELETE: &str = "DELETE FROM sensor_history WHERE epoch <= ?1";

const PRUNE_OLD: &str = "DELETE FROM sensor_history WHERE epoch < ?1";
/// By series, so that each delete starts at the oldest reading of its series.
const PRUNE_NEW: &str = "DELETE FROM sensor_readings
    WHERE series_id IN (SELECT id FROM sensor_series) AND epoch < ?1";

/// The statement of one read, over both tables. CROSS JOIN keeps SQLite on the
/// path from the few names to the primary key of the readings.
fn both((condition, order): Read) -> String {
    format!(
        "SELECT epoch, source_id, key, value
           FROM sensor_series CROSS JOIN sensor_readings ON series_id = id
          WHERE {condition}
         UNION ALL
         SELECT epoch, source_id, key, value FROM sensor_history WHERE {condition}
         {order}"
    )
}

/// Per source: the sum of the readings `IN_RANGE` picks, and the newest.
fn totals() -> String {
    format!(
        "SELECT source_id, SUM(value), MAX(epoch) FROM ({}) GROUP BY source_id ORDER BY source_id",
        both(IN_RANGE)
    )
}

fn reading(row: &rusqlite::Row<'_>) -> rusqlite::Result<Reading> {
    Ok(Reading {
        epoch: row.get(0)?,
        source_id: row.get(1)?,
        key: row.get(2)?,
        value: row.get(3)?,
    })
}

/// The newest reading of every channel whose names meet `condition`, by source
/// and key. `sensor_series` lists the channels of both tables.
fn newest_per_channel(
    conn: &Connection,
    condition: &str,
    params: impl Params,
) -> rusqlite::Result<Vec<Reading>> {
    let channels = conn
        .prepare_cached(&format!(
            "SELECT source_id, key FROM sensor_series WHERE {condition} ORDER BY source_id, key"
        ))?
        .query_map(params, |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    let mut newest = conn.prepare_cached(&both(NEWEST))?;
    let mut out = Vec::with_capacity(channels.len());
    for (source_id, key) in channels {
        out.extend(
            newest
                .query_row(params![source_id, key], reading)
                .optional()?,
        );
    }
    Ok(out)
}

/// Move the oldest readings left in `sensor_history`, about `rows` of them and
/// always whole seconds, so that the rule at the top of this file holds after
/// it. One transaction: a stop in the middle leaves both tables as they were.
/// Returns how many moved, 0 once the old table is empty, and how long the
/// write lock was held.
fn move_batch(conn: &mut Connection, rows: usize) -> rusqlite::Result<(usize, Duration)> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let locked = Instant::now();
    let last: Option<i64> = tx
        .prepare_cached(BATCH_END)?
        .query_row([rows.saturating_sub(1) as i64], |r| r.get(0))?;
    let Some(last) = last else {
        return Ok((0, locked.elapsed()));
    };
    tx.prepare_cached(BATCH_NAMES)?.execute([last])?;
    tx.prepare_cached(BATCH_COPY)?.execute([last])?;
    let moved = tx.prepare_cached(BATCH_DELETE)?.execute([last])?;
    tx.commit()?;
    Ok((moved, locked.elapsed()))
}

/// The next batch's size, from how long the last one held the lock.
fn next_batch(rows: usize, held: Duration) -> usize {
    let next = if held > BATCH_HOLD {
        rows / 2
    } else if held < BATCH_HOLD / 2 {
        rows * 2
    } else {
        rows
    };
    next.clamp(BATCH_ROWS.0, BATCH_ROWS.1)
}

/// Write the log into the database file, so that no other write has to do it
/// for the move. Nobody waits for this. Returns the pages still in the log
/// because somebody is reading an older state.
fn flush_log(conn: &mut Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| {
        Ok(r.get::<_, i64>(1)? - r.get::<_, i64>(2)?)
    })
}

/// Megabytes of the database file: in use, and in all.
fn megabytes(conn: &mut Connection) -> rusqlite::Result<(i64, i64)> {
    let read = |pragma: &str| conn.query_row(pragma, [], |r| r.get::<_, i64>(0));
    let (pages, free, size) = (
        read("PRAGMA page_count")?,
        read("PRAGMA freelist_count")?,
        read("PRAGMA page_size")?,
    );
    Ok(((pages - free) * size / 1_000_000, pages * size / 1_000_000))
}

#[derive(Debug, Error)]
pub enum SensorHistoryError {
    #[error("sqlite: {0}")]
    Sqlite(#[source] Box<crate::failure::Failure>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub epoch: i64,
    pub source_id: String,
    pub key: String,
    pub value: f64,
}

/// What the readings of one key add up to for one source.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceTotal {
    pub source_id: String,
    pub sum: f64,
    pub newest_epoch: i64,
}

#[derive(Clone)]
pub struct SensorHistoryStore {
    conn: Database,
    /// Days of history to keep; 0 disables pruning.
    retention: Arc<arc_swap::ArcSwap<crate::config::schema::PersistenceConfig>>,
    /// Epoch of the last piggybacked prune (shared across clones).
    last_prune_epoch: Arc<AtomicI64>,
}

impl SensorHistoryStore {
    pub fn new(conn: impl Into<Database>) -> Self {
        Self {
            conn: conn.into(),
            retention: Arc::new(arc_swap::ArcSwap::from_pointee(
                crate::config::schema::PersistenceConfig::default(),
            )),
            // Start the prune clock at construction so boot doesn't pay
            // a potentially large DELETE before serving traffic; the
            // first pass lands one interval after start.
            last_prune_epoch: Arc::new(AtomicI64::new(chrono::Utc::now().timestamp())),
        }
    }

    /// Override the retention window ([persistence].retention_days).
    pub fn with_retention_days(self, days: u32) -> Self {
        self.retention
            .store(Arc::new(crate::config::schema::PersistenceConfig {
                retention_days: days,
                ..Default::default()
            }));
        self
    }

    /// Use the same live policy as config saves and the watering cleanup loop.
    pub fn with_retention_policy(
        mut self,
        policy: Arc<arc_swap::ArcSwap<crate::config::schema::PersistenceConfig>>,
    ) -> Self {
        self.retention = policy;
        self
    }

    /// Run database work off the async threads, on the connection that writes.
    async fn run<T: Send + 'static>(
        &self,
        operation: &'static str,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, SensorHistoryError> {
        Self::on(self.conn.writer(), operation, work).await
    }

    /// The same for a read that a page shows, on a reader where there is one.
    async fn read<T: Send + 'static>(
        &self,
        operation: &'static str,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, SensorHistoryError> {
        Self::on(self.conn.reader(), operation, work).await
    }

    async fn on<T: Send + 'static>(
        conn: Arc<Mutex<Connection>>,
        operation: &'static str,
        work: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, SensorHistoryError> {
        let failed = |e: &(dyn std::error::Error + 'static)| {
            SensorHistoryError::Sqlite(Box::new(crate::diagnostics::from_error(e, operation)))
        };
        tokio::task::spawn_blocking(move || work(&mut conn.blocking_lock()))
            .await
            .map_err(|e| failed(&e))?
            .map_err(|e| failed(&e))
    }

    /// Move what an earlier release stored in `sensor_history` to the smaller
    /// tables, and return when that table is empty. It works for a moment and
    /// rests four times as long, so give it a connection of its own: then a
    /// read never waits for it, and a write waits for one batch at most. Stop
    /// it anywhere and call it again.
    pub async fn move_old_readings(&self) -> Result<(), SensorHistoryError> {
        const OPERATION: &str = "sensor_history.move_old_readings";
        let (before_mb, _) = self.run(OPERATION, megabytes).await?;
        let mut rows = BATCH_ROWS.0;
        let mut moved = 0;
        loop {
            let started = Instant::now();
            let (batch, held) = self
                .run(OPERATION, move |conn| move_batch(conn, rows))
                .await?;
            if batch == 0 {
                break;
            }
            if moved == 0 {
                tracing::info!(
                    "moving stored sensor readings to a smaller table in the background; \
                     watering and pages do not wait for it"
                );
            }
            moved += batch;
            rows = next_batch(rows, held);
            let mut backlog = self.run(OPERATION, flush_log).await?;
            let worked = started.elapsed();
            while backlog > LOG_BACKLOG_PAGES {
                tokio::time::sleep(Duration::from_secs(5)).await;
                backlog = self.run(OPERATION, flush_log).await?;
            }
            tokio::time::sleep(worked * BATCH_REST).await;
        }
        if moved > 0 {
            let (after_mb, file_mb) = self.run(OPERATION, megabytes).await?;
            tracing::info!(
                readings = moved,
                before_mb,
                after_mb,
                file_mb,
                "stored sensor readings moved to the smaller table"
            );
        }
        Ok(())
    }

    pub async fn insert(&self, r: Reading) -> Result<(), SensorHistoryError> {
        self.insert_many(vec![r]).await.map(|_| ())
    }

    /// Batch insert. INSERT OR IGNORE on each row; one transaction.
    pub async fn insert_many(&self, rs: Vec<Reading>) -> Result<usize, SensorHistoryError> {
        let inserted = self
            .run("sensor_history.insert_many", move |conn| {
                // The write lock first: the move works on another connection,
                // and must not commit between the look at what is left and the write.
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                let mut inserted = 0usize;
                {
                    let (from, to): (Option<i64>, Option<i64>) =
                        tx.prepare_cached(LEFT_TO_MOVE)?
                            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    let left = from.zip(to).map(|(from, to)| from..=to);
                    let mut name = tx.prepare_cached(
                        "INSERT OR IGNORE INTO sensor_series(source_id, key) VALUES (?1, ?2)",
                    )?;
                    let mut new = tx.prepare_cached(
                        "INSERT OR IGNORE INTO sensor_readings(series_id, epoch, value)
                         SELECT id, ?3, ?4 FROM sensor_series WHERE source_id = ?1 AND key = ?2",
                    )?;
                    let mut old = tx.prepare_cached(
                        "INSERT OR IGNORE INTO sensor_history(source_id, key, epoch, value)
                         VALUES (?1, ?2, ?3, ?4)",
                    )?;
                    for r in rs {
                        name.execute(params![r.source_id, r.key])?;
                        let table = if left.as_ref().is_some_and(|l| l.contains(&r.epoch)) {
                            &mut old
                        } else {
                            &mut new
                        };
                        inserted += table.execute(params![r.source_id, r.key, r.epoch, r.value])?;
                    }
                }
                tx.commit()?;
                Ok(inserted)
            })
            .await?;
        self.maybe_prune().await;
        Ok(inserted)
    }

    /// Delete every reading older than the cutoff. Returns rows removed.
    pub async fn prune_older_than(&self, cutoff_epoch: i64) -> Result<usize, SensorHistoryError> {
        self.run("sensor_history.prune_older_than", move |conn| {
            let old = conn.execute(PRUNE_OLD, [cutoff_epoch])?;
            let new = conn.execute(PRUNE_NEW, [cutoff_epoch])?;
            Ok(old + new)
        })
        .await
    }

    /// Retention pruning, piggybacked on writes: at most one pass per
    /// PRUNE_INTERVAL_S across all clones (compare_exchange claims the
    /// slot so concurrent writers don't stampede). Failures only warn;
    /// pruning must never fail an ingest.
    async fn maybe_prune(&self) {
        let retention_days = self.retention.load().retention_days;
        if retention_days == 0 {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let last = self.last_prune_epoch.load(Ordering::Relaxed);
        if now - last < PRUNE_INTERVAL_S {
            return;
        }
        if self
            .last_prune_epoch
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let cutoff = now - i64::from(retention_days) * 86_400;
        match self.prune_older_than(cutoff).await {
            Ok(n) if n > 0 => {
                tracing::debug!(rows = n, cutoff, "sensor_history retention prune");
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("sensor_history retention prune failed: {e}"),
        }
    }

    /// All readings for a given key in [from, to). Most-recent first.
    pub async fn series(
        &self,
        key: String,
        from_epoch: i64,
        to_epoch: i64,
        limit: usize,
    ) -> Result<Vec<Reading>, SensorHistoryError> {
        self.read("sensor_history.series", move |conn| {
            conn.prepare_cached(&both(BY_KEY))?
                .query_map(params![key, from_epoch, to_epoch, limit as i64], reading)?
                .collect()
        })
        .await
    }

    /// SOURCE-SCOPED windowed series for one channel, ascending by epoch.
    /// `series()` above is key-only and collides across gateways sharing a
    /// channel id (two Ecowitt units both posting `soilmoisture1`); a
    /// `source:<id>:<key>` zone binding needs exactly this read (the
    /// store plumbing the TODO(G1 flatline) note in refresher.rs defers).
    pub async fn series_for_channel(
        &self,
        source_id: String,
        key: String,
        from_epoch: i64,
        to_epoch: i64,
        limit: usize,
    ) -> Result<Vec<Reading>, SensorHistoryError> {
        self.read("sensor_history.series_for_channel", move |conn| {
            conn.prepare_cached(&both(BY_CHANNEL))?
                .query_map(
                    params![source_id, key, from_epoch, to_epoch, limit as i64],
                    reading,
                )?
                .collect()
        })
        .await
    }

    /// Most-recent observation epoch per source_id. Used by /api/health
    /// to report which configured sources have produced data recently
    /// vs. which are stale. Returns None for source_ids that have never
    /// emitted a row.
    pub async fn last_seen_per_source(
        &self,
        source_ids: Vec<String>,
    ) -> Result<std::collections::HashMap<String, i64>, SensorHistoryError> {
        self.read("sensor_history.last_seen_per_source", move |conn| {
            let mut out = std::collections::HashMap::new();
            for id in source_ids {
                let newest = newest_per_channel(conn, "source_id = ?1", [&id])?;
                if let Some(epoch) = newest.iter().map(|r| r.epoch).max() {
                    out.insert(id, epoch);
                }
            }
            Ok(out)
        })
        .await
    }

    /// The last value for a key from a specific source. Used by the
    /// merge layer to surface "what did Tempest report 30 min ago" when
    /// the live snapshot doesn't have it.
    pub async fn last_value(
        &self,
        source_id: String,
        key: String,
    ) -> Result<Option<Reading>, SensorHistoryError> {
        self.read("sensor_history.last_value", move |conn| {
            conn.prepare_cached(&both(NEWEST))?
                .query_row(params![source_id, key], reading)
                .optional()
        })
        .await
    }

    /// The most recent reading for a channel with value strictly above
    /// `threshold`. Powers soil-probe fault detection: a probe that
    /// flatlines at exactly 0.0 keeps writing rows (so MAX(epoch) stays
    /// fresh), and the last above-threshold epoch is what tells us how
    /// long it has been dead.
    pub async fn last_value_above(
        &self,
        source_id: String,
        key: String,
        threshold: f64,
    ) -> Result<Option<Reading>, SensorHistoryError> {
        self.run("sensor_history.last_value_above", move |conn| {
            conn.prepare_cached(&both(NEWEST_ABOVE))?
                .query_row(params![source_id, key, threshold], reading)
                .optional()
        })
        .await
    }

    /// Per source, the sum of a key's readings in [from, to) and the time of
    /// the newest of them, by source. A negative or infinite value is no
    /// amount and is left out. Rebuilds the day's rain at a start.
    pub async fn totals_per_source(
        &self,
        key: String,
        from_epoch: i64,
        to_epoch: i64,
    ) -> Result<Vec<SourceTotal>, SensorHistoryError> {
        self.run("sensor_history.totals_per_source", move |conn| {
            conn.prepare_cached(&totals())?
                .query_map(params![key, from_epoch, to_epoch, f64::MAX], |r| {
                    Ok(SourceTotal {
                        source_id: r.get(0)?,
                        sum: r.get(1)?,
                        newest_epoch: r.get(2)?,
                    })
                })?
                .collect()
        })
        .await
    }

    /// Latest reading for every (source_id, key) whose key looks like a
    /// soil-moisture channel (e.g. Ecowitt `soilmoisture1..8`, or an
    /// `*_soil_moisture` mirror). Powers the zone soil-sensor picker so a
    /// user can assign any local channel to a zone. Ordered by source then
    /// key.
    pub async fn soil_channels(&self) -> Result<Vec<Reading>, SensorHistoryError> {
        self.read("sensor_history.soil_channels", |conn| {
            newest_per_channel(
                conn,
                "key LIKE 'soilmoisture%' OR key LIKE '%soil_moisture%'",
                [],
            )
        })
        .await
    }

    /// Delete every reading for one (source_id, key) channel. Powers probe
    /// REMOVAL: the Devices list and the sensor pickers derive their soil
    /// children from the latest retained reading per channel, so a removed
    /// probe whose history survives resurrects on the very next refetch (for
    /// up to the retention window). Removal therefore deletes the channel's
    /// rows; the caller enumerates sibling keys (battery/temp/EC).
    pub async fn delete_channel(
        &self,
        source_id: String,
        key: String,
    ) -> Result<usize, SensorHistoryError> {
        self.run("sensor_history.delete_channel", move |conn| {
            let channel = [&source_id, &key];
            let tx = conn.transaction()?;
            let old = tx.execute(
                "DELETE FROM sensor_history WHERE source_id = ?1 AND key = ?2",
                channel,
            )?;
            let new = tx.execute(
                "DELETE FROM sensor_readings WHERE series_id =
                   (SELECT id FROM sensor_series WHERE source_id = ?1 AND key = ?2)",
                channel,
            )?;
            tx.execute(
                "DELETE FROM sensor_series WHERE source_id = ?1 AND key = ?2",
                channel,
            )?;
            tx.commit()?;
            Ok(old + new)
        })
        .await
    }

    /// Latest value for every distinct key a source has reported, by key.
    /// Powers the Sensors page "what is this integration actually
    /// reporting right now?" view.
    pub async fn latest_for_source(
        &self,
        source_id: String,
    ) -> Result<Vec<Reading>, SensorHistoryError> {
        self.read("sensor_history.latest_for_source", move |conn| {
            newest_per_channel(conn, "source_id = ?1", [source_id])
        })
        .await
    }
}

#[cfg(test)]
#[path = "sensor_history_tests.rs"]
mod both_tables_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persistence::runner;

    async fn fresh_store() -> SensorHistoryStore {
        let mut c = Connection::open_in_memory().unwrap();
        runner::run(&mut c).unwrap();
        SensorHistoryStore::new(Arc::new(Mutex::new(c)))
    }

    #[tokio::test]
    async fn insert_then_series_roundtrip() {
        let s = fresh_store().await;
        for i in 0..5i64 {
            s.insert(Reading {
                epoch: 1000 + i * 60,
                source_id: "tempest_lan".into(),
                key: "air_temp_c".into(),
                value: 20.0 + (i as f64),
            })
            .await
            .unwrap();
        }
        let series = s
            .series("air_temp_c".into(), 1000, 2000, 100)
            .await
            .unwrap();
        assert_eq!(series.len(), 5);
        // Newest first.
        assert!(series[0].epoch > series[4].epoch);
    }

    #[tokio::test]
    async fn series_for_channel_is_source_scoped_and_ascending() {
        let s = fresh_store().await;
        // Two gateways share the channel id "soilmoisture1"; the scoped
        // read must return only the requested source's rows.
        for (src, base) in [("gw_a", 10.0), ("gw_b", 90.0)] {
            for i in 0..5i64 {
                s.insert(Reading {
                    epoch: 1000 + i * 60,
                    source_id: src.into(),
                    key: "soilmoisture1".into(),
                    value: base + i as f64,
                })
                .await
                .unwrap();
            }
        }
        let series = s
            .series_for_channel("gw_a".into(), "soilmoisture1".into(), 0, 10_000, 100)
            .await
            .unwrap();
        assert_eq!(series.len(), 5);
        assert!(series.iter().all(|r| r.source_id == "gw_a"));
        assert!(series.iter().all(|r| r.value < 50.0));
        // Ascending by epoch (the tuning reader consumes oldest-first).
        assert!(series[0].epoch < series[4].epoch);
        // Window bounds: from inclusive, to exclusive.
        let bounded = s
            .series_for_channel("gw_a".into(), "soilmoisture1".into(), 1060, 1180, 100)
            .await
            .unwrap();
        assert_eq!(bounded.len(), 2);
        assert_eq!(bounded[0].epoch, 1060);
    }

    #[tokio::test]
    async fn insert_many_in_one_tx() {
        let s = fresh_store().await;
        let rs = (0..50i64)
            .map(|i| Reading {
                epoch: 1000 + i,
                source_id: "s".into(),
                key: "k".into(),
                value: i as f64,
            })
            .collect();
        let n = s.insert_many(rs).await.unwrap();
        assert_eq!(n, 50);
    }

    #[tokio::test]
    async fn duplicate_pk_silently_ignored() {
        let s = fresh_store().await;
        let r = Reading {
            epoch: 1000,
            source_id: "s".into(),
            key: "k".into(),
            value: 1.0,
        };
        s.insert(r.clone()).await.unwrap();
        s.insert(r.clone()).await.unwrap();
        let series = s.series("k".into(), 0, 9999, 10).await.unwrap();
        assert_eq!(series.len(), 1, "pk should dedupe");
    }

    #[tokio::test]
    async fn last_seen_per_source_reports_per_id() {
        let s = fresh_store().await;
        for (src, key, epoch) in [
            ("tempest_lan", "air_temp_c", 1000i64),
            ("tempest_lan", "humidity_pct", 1100),
            ("open_meteo", "et0_today", 950),
            ("ecowitt", "soil_back_yard", 1200),
        ] {
            s.insert(Reading {
                epoch,
                source_id: src.into(),
                key: key.into(),
                value: 0.0,
            })
            .await
            .unwrap();
        }
        let res = s
            .last_seen_per_source(vec![
                "tempest_lan".into(),
                "open_meteo".into(),
                "ecowitt".into(),
                "never_emitted".into(),
            ])
            .await
            .unwrap();
        assert_eq!(
            res.get("tempest_lan"),
            Some(&1100),
            "should pick MAX(epoch) per source"
        );
        assert_eq!(res.get("open_meteo"), Some(&950));
        assert_eq!(res.get("ecowitt"), Some(&1200));
        assert_eq!(
            res.get("never_emitted"),
            None,
            "unseen sources omitted from map"
        );
    }

    #[tokio::test]
    async fn soil_channels_finds_soil_keys_only() {
        let s = fresh_store().await;
        for (src, key, epoch, val) in [
            ("ecowitt", "soilmoisture1", 1000i64, 40.0),
            ("ecowitt", "soilmoisture1", 1100, 42.0), // newer wins
            ("ecowitt", "soilmoisture2", 1050, 55.0),
            ("ecowitt", "tempf", 1100, 70.0), // not soil -> excluded
            ("zigbee", "back_yard_soil_moisture", 900, 31.0),
        ] {
            s.insert(Reading {
                epoch,
                source_id: src.into(),
                key: key.into(),
                value: val,
            })
            .await
            .unwrap();
        }
        let rows = s.soil_channels().await.unwrap();
        // soilmoisture1, soilmoisture2, back_yard_soil_moisture (3 channels).
        assert_eq!(rows.len(), 3, "only soil channels, deduped per key");
        let ch1 = rows
            .iter()
            .find(|r| r.key == "soilmoisture1")
            .expect("ch1 present");
        assert_eq!(ch1.value, 42.0, "newest reading per channel");
        assert!(
            !rows.iter().any(|r| r.key == "tempf"),
            "non-soil keys excluded"
        );
    }

    // Probe REMOVAL contract: deleting a channel's rows makes it vanish from
    // soil_channels (so the Devices list / pickers stop re-deriving it) while
    // other channels' history is untouched.
    #[tokio::test]
    async fn delete_channel_removes_only_that_channel() {
        let s = fresh_store().await;
        for (key, epoch, val) in [
            ("soilmoisture1", 1000i64, 40.0),
            ("soilmoisture1", 1100, 42.0),
            ("soilbatt1", 1100, 90.0),
            ("soilmoisture2", 1050, 55.0),
        ] {
            s.insert(Reading {
                epoch,
                source_id: "ecowitt".into(),
                key: key.into(),
                value: val,
            })
            .await
            .unwrap();
        }
        let dropped = s
            .delete_channel("ecowitt".into(), "soilmoisture1".into())
            .await
            .unwrap();
        assert_eq!(dropped, 2, "both retained rows for the channel deleted");
        let rows = s.soil_channels().await.unwrap();
        assert!(
            !rows.iter().any(|r| r.key == "soilmoisture1"),
            "removed channel no longer derivable"
        );
        assert!(
            rows.iter().any(|r| r.key == "soilmoisture2"),
            "other channels untouched"
        );
        // The sibling is the CALLER's job to delete; the store method is
        // strictly per-(source, key).
        let batt = s
            .last_value("ecowitt".into(), "soilbatt1".into())
            .await
            .unwrap();
        assert!(batt.is_some(), "sibling untouched by a single-key delete");
    }

    #[tokio::test]
    async fn prune_older_than_deletes_only_old_rows() {
        let s = fresh_store().await;
        for epoch in [100i64, 200, 5000, 6000] {
            s.insert(Reading {
                epoch,
                source_id: "src".into(),
                key: "k".into(),
                value: 1.0,
            })
            .await
            .unwrap();
        }
        let removed = s.prune_older_than(1000).await.unwrap();
        assert_eq!(removed, 2);
        let series = s.series("k".into(), 0, i64::MAX, 100).await.unwrap();
        assert_eq!(series.len(), 2);
        assert!(series.iter().all(|r| r.epoch >= 1000));
    }

    #[tokio::test]
    async fn insert_piggybacks_retention_prune() {
        let now = chrono::Utc::now().timestamp();
        let s = fresh_store().await.with_retention_days(1);
        // Seed a row well past the 1-day window.
        s.insert(Reading {
            epoch: now - 10 * 86_400,
            source_id: "src".into(),
            key: "k".into(),
            value: 1.0,
        })
        .await
        .unwrap();
        // Arm the prune clock (new() defers the first pass by an hour).
        s.last_prune_epoch.store(0, Ordering::Relaxed);
        s.insert(Reading {
            epoch: now,
            source_id: "src".into(),
            key: "k".into(),
            value: 2.0,
        })
        .await
        .unwrap();
        let series = s.series("k".into(), 0, i64::MAX, 100).await.unwrap();
        assert_eq!(series.len(), 1, "expired row pruned on ingest");
        assert_eq!(series[0].epoch, now);
    }

    #[tokio::test]
    async fn retention_zero_disables_pruning() {
        let now = chrono::Utc::now().timestamp();
        let s = fresh_store().await.with_retention_days(0);
        s.last_prune_epoch.store(0, Ordering::Relaxed);
        s.insert(Reading {
            epoch: now - 365 * 86_400,
            source_id: "src".into(),
            key: "k".into(),
            value: 1.0,
        })
        .await
        .unwrap();
        s.insert(Reading {
            epoch: now,
            source_id: "src".into(),
            key: "k".into(),
            value: 2.0,
        })
        .await
        .unwrap();
        let series = s.series("k".into(), 0, i64::MAX, 100).await.unwrap();
        assert_eq!(series.len(), 2, "retention 0 keeps everything");
    }

    #[tokio::test]
    async fn live_retention_change_reaches_existing_store_clones() {
        use crate::config::schema::PersistenceConfig;
        let now = chrono::Utc::now().timestamp();
        let policy = Arc::new(arc_swap::ArcSwap::from_pointee(PersistenceConfig {
            retention_days: 0,
            ..Default::default()
        }));
        let s = fresh_store().await.with_retention_policy(policy.clone());
        let writer = s.clone();
        s.last_prune_epoch.store(0, Ordering::Relaxed);
        let row = |epoch| Reading {
            epoch,
            source_id: "src".into(),
            key: "k".into(),
            value: 1.0,
        };
        writer.insert(row(now - 10 * 86_400)).await.unwrap();
        assert_eq!(
            s.series("k".into(), 0, i64::MAX, 100).await.unwrap().len(),
            1
        );
        policy.store(Arc::new(PersistenceConfig {
            retention_days: 1,
            ..Default::default()
        }));
        writer.insert(row(now)).await.unwrap();
        let kept = s.series("k".into(), 0, i64::MAX, 100).await.unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].epoch, now);
        policy.store(Arc::new(PersistenceConfig {
            retention_days: 0,
            ..Default::default()
        }));
        s.last_prune_epoch.store(0, Ordering::Relaxed);
        writer.insert(row(now - 20 * 86_400)).await.unwrap();
        assert_eq!(
            s.series("k".into(), 0, i64::MAX, 100).await.unwrap().len(),
            2
        );
    }

    #[tokio::test]
    async fn last_value_above_skips_flatlined_zero_rows() {
        let s = fresh_store().await;
        // A probe that died after epoch 1000 keeps writing 0.0 rows.
        for (epoch, val) in [(1000i64, 35.0), (1060, 0.0), (1120, 0.0)] {
            s.insert(Reading {
                epoch,
                source_id: "ecowitt_gw".into(),
                key: "soilmoisture2".into(),
                value: val,
            })
            .await
            .unwrap();
        }
        let last = s
            .last_value_above("ecowitt_gw".into(), "soilmoisture2".into(), 0.0)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(last.epoch, 1000, "last ABOVE-zero reading, not last row");
        assert_eq!(last.value, 35.0);
        // A channel with no valid rows at all reports None.
        assert!(s
            .last_value_above("ecowitt_gw".into(), "soilmoisture3".into(), 0.0)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn last_value_returns_most_recent() {
        let s = fresh_store().await;
        for i in 0..3i64 {
            s.insert(Reading {
                epoch: 1000 + i * 60,
                source_id: "src".into(),
                key: "x".into(),
                value: i as f64 * 10.0,
            })
            .await
            .unwrap();
        }
        let last = s
            .last_value("src".into(), "x".into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(last.value, 20.0);
        assert_eq!(last.epoch, 1120);
    }
}
