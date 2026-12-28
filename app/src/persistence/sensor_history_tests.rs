// Readings in two tables: every read and write of the store gives the same
// answer before, during and after the move from `sensor_history` to
// `sensor_readings`. The measure is `Plain`, a map that knows nothing of tables.

use super::*;
use crate::persistence::{runner, HistoryDb, MIGRATIONS};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

const SOURCES: [&str; 3] = ["gw_a", "gw_b", "station"];
const KEYS: [&str; 5] = [
    "air_temp_f",
    "bed_soil_moisture",
    "rain_in_last_min",
    "soilmoisture1",
    "soilmoisture2",
];
const START: i64 = 1_700_000_000;
const SPAN: i64 = 400;

/// Every reading once; the first copy stays.
#[derive(Clone, Default)]
struct Plain(BTreeMap<(i64, String, String), f64>);

impl Plain {
    fn of(readings: &[Reading]) -> Self {
        let mut plain = Self::default();
        plain.insert(readings);
        plain
    }

    fn insert(&mut self, readings: &[Reading]) -> usize {
        let before = self.0.len();
        for r in readings {
            self.0
                .entry((r.epoch, r.source_id.clone(), r.key.clone()))
                .or_insert(r.value);
        }
        self.0.len() - before
    }

    fn remove(&mut self, gone: impl Fn(&Reading) -> bool) -> usize {
        let before = self.0.len();
        let keep = self.rows(|r| !gone(r));
        *self = Self::of(&keep);
        before - self.0.len()
    }

    /// Oldest first, then by source and key.
    fn rows(&self, wanted: impl Fn(&Reading) -> bool) -> Vec<Reading> {
        self.0
            .iter()
            .map(|((epoch, source_id, key), value)| Reading {
                epoch: *epoch,
                source_id: source_id.clone(),
                key: key.clone(),
                value: *value,
            })
            .filter(wanted)
            .collect()
    }

    /// The newest reading of each channel, by source and key.
    fn newest(&self, wanted: impl Fn(&Reading) -> bool) -> Vec<Reading> {
        let mut newest = BTreeMap::new();
        for r in self.rows(wanted) {
            newest.insert((r.source_id.clone(), r.key.clone()), r);
        }
        newest.into_values().collect()
    }
}

/// The same numbers every run (xorshift), so that a failure repeats.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % sides as u64) as usize
    }

    /// Readings with gaps, repeats, shared seconds and shared keys. Quarters,
    /// so that a sum is exact in any order.
    fn readings(&mut self, count: usize, from: i64, span: i64) -> Vec<Reading> {
        (0..count)
            .map(|_| Reading {
                epoch: from + self.roll(span as usize) as i64,
                source_id: SOURCES[self.roll(SOURCES.len())].into(),
                key: KEYS[self.roll(KEYS.len())].into(),
                value: self.roll(41) as f64 / 4.0 - 2.0,
            })
            .collect()
    }
}

/// A database as release 1.2.3 left it: its schema, and every reading in
/// `sensor_history`.
fn release_1_2_3(conn: &mut Connection, readings: &[Reading]) {
    for m in MIGRATIONS.iter().take_while(|m| m.version < "M0028") {
        conn.execute_batch(m.sql).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations(version, name, applied_at) VALUES (?1, ?2, 1)",
            [m.version, m.name],
        )
        .unwrap();
    }
    let tx = conn.transaction().unwrap();
    for r in readings {
        tx.execute(
            "INSERT OR IGNORE INTO sensor_history(epoch, source_id, key, value)
             VALUES (?1, ?2, ?3, ?4)",
            params![r.epoch, r.source_id, r.key, r.value],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

fn upgraded(readings: &[Reading]) -> SensorHistoryStore {
    let mut conn = Connection::open_in_memory().unwrap();
    release_1_2_3(&mut conn, readings);
    assert_eq!(runner::run(&mut conn).unwrap(), ["M0028", "M0029", "M0030"]);
    SensorHistoryStore::new(Arc::new(Mutex::new(conn)))
}

/// An empty folder for a database file.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("localsky-readings-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn open(path: &std::path::Path) -> SensorHistoryStore {
    SensorHistoryStore::new(HistoryDb::open(path.to_path_buf()).unwrap().handle())
}

async fn move_some(store: &SensorHistoryStore, rows: usize) -> usize {
    store
        .run("test", move |conn| move_batch(conn, rows))
        .await
        .unwrap()
        .0
}

/// Readings in the old table and in the new one. Checks the rule at the top of
/// `sensor_history.rs` on the way.
async fn split(store: &SensorHistoryStore) -> (i64, i64) {
    let (old, new, inside) = store
        .run("test", |conn| {
            conn.query_row(
                "SELECT (SELECT COUNT(*) FROM sensor_history),
                        (SELECT COUNT(*) FROM sensor_readings),
                        (SELECT COUNT(*) FROM sensor_readings
                          WHERE epoch BETWEEN (SELECT MIN(epoch) FROM sensor_history)
                                          AND (SELECT MAX(epoch) FROM sensor_history))",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?)),
            )
        })
        .await
        .unwrap();
    assert_eq!(
        inside, 0,
        "the new table has readings of the old one's time"
    );
    (old, new)
}

/// Every read of the store against the plain answer.
async fn same_answers(store: &SensorHistoryStore, plain: &Plain, state: &str) {
    let windows = [
        (0, i64::MAX),
        (START + SPAN / 4, START + SPAN / 2),
        (START + SPAN - 40, START + SPAN + 40),
    ];
    for key in KEYS {
        for (from, to) in windows {
            let inside = |r: &Reading| r.key == key && r.epoch >= from && r.epoch < to;
            let mut want = plain.rows(inside);
            want.sort_by(|a, b| (b.epoch, &a.source_id).cmp(&(a.epoch, &b.source_id)));
            for limit in [5, 10_000] {
                let got = store.series(key.into(), from, to, limit).await.unwrap();
                assert_eq!(got, want[..want.len().min(limit)], "series, {state}");
            }
            let mut want: BTreeMap<String, SourceTotal> = BTreeMap::new();
            for r in plain.rows(|r| inside(r) && r.value >= 0.0) {
                let total = want.entry(r.source_id.clone()).or_insert(SourceTotal {
                    source_id: r.source_id,
                    sum: 0.0,
                    newest_epoch: 0,
                });
                total.sum += r.value;
                total.newest_epoch = r.epoch;
            }
            let got = store.totals_per_source(key.into(), from, to).await.unwrap();
            assert_eq!(got, Vec::from_iter(want.into_values()), "totals, {state}");
        }
        for source in SOURCES {
            let channel = |r: &Reading| r.source_id == source && r.key == key;
            for (from, to) in windows {
                let want = plain.rows(|r| channel(r) && r.epoch >= from && r.epoch < to);
                for limit in [5, 10_000] {
                    let got = store
                        .series_for_channel(source.into(), key.into(), from, to, limit)
                        .await
                        .unwrap();
                    assert_eq!(got, want[..want.len().min(limit)], "channel, {state}");
                }
            }
            let got = store.last_value(source.into(), key.into()).await.unwrap();
            assert_eq!(got, plain.rows(channel).pop(), "last value, {state}");
            let got = store
                .last_value_above(source.into(), key.into(), 7.0)
                .await
                .unwrap();
            let want = plain.rows(|r| channel(r) && r.value > 7.0).pop();
            assert_eq!(got, want, "last value above, {state}");
        }
    }
    for source in SOURCES {
        let got = store.latest_for_source(source.into()).await.unwrap();
        assert_eq!(got, plain.newest(|r| r.source_id == source), "{state}");
    }
    let got = store.soil_channels().await.unwrap();
    assert_eq!(got, plain.newest(|r| r.key.contains("soil")), "{state}");
    let ids = SOURCES.iter().map(|s| s.to_string());
    let got = store
        .last_seen_per_source(ids.chain(["never".into()]).collect())
        .await
        .unwrap();
    let want: HashMap<String, i64> = plain
        .rows(|_| true)
        .into_iter()
        .map(|r| (r.source_id, r.epoch))
        .collect();
    assert_eq!(got, want, "last seen, {state}");
}

/// Random readings, moved in random batches, with writes, repeats, a removed
/// channel and a prune between them.
#[tokio::test]
async fn every_answer_is_the_same_before_during_and_after_the_move() {
    for seed in 1..=6u64 {
        let mut dice = Dice(seed * 7919);
        let stored = dice.readings(500, START, SPAN);
        let mut plain = Plain::of(&stored);
        let store = upgraded(&stored);
        assert_eq!(split(&store).await, (plain.0.len() as i64, 0));
        same_answers(&store, &plain, &format!("seed {seed}, not started")).await;

        let mut batches = 0;
        loop {
            let state = format!("seed {seed}, after {batches} batches");
            // Late readings, repeats with another value, and new ones.
            let arrived = dice.readings(12, START + SPAN / 2, SPAN);
            assert_eq!(
                store.insert_many(arrived.clone()).await.unwrap(),
                plain.insert(&arrived),
                "stored, {state}"
            );
            if batches % 4 == 2 {
                let (source, key) = (SOURCES[dice.roll(3)], KEYS[dice.roll(5)]);
                assert_eq!(
                    store
                        .delete_channel(source.into(), key.into())
                        .await
                        .unwrap(),
                    plain.remove(|r| r.source_id == source && r.key == key),
                    "removed, {state}"
                );
            }
            if batches % 5 == 3 {
                let cutoff = START + batches * 10;
                assert_eq!(
                    store.prune_older_than(cutoff).await.unwrap(),
                    plain.remove(|r| r.epoch < cutoff),
                    "pruned, {state}"
                );
            }
            let (old, new) = split(&store).await;
            assert_eq!((old + new) as usize, plain.0.len(), "{state}");
            same_answers(&store, &plain, &state).await;
            let rows = 1 + dice.roll(90);
            if move_some(&store, rows).await == 0 {
                assert_eq!(old, 0, "the move ended with readings left, {state}");
                break;
            }
            batches += 1;
        }
        assert!(batches > 3, "seed {seed} never was half done");
    }
}

/// A stop between two batches, and one in the middle of a batch.
#[tokio::test]
async fn a_stop_anywhere_loses_nothing_and_doubles_nothing() {
    let dir = folder("stop");
    let path = dir.join("irrigation.db");
    let stored = Dice(11).readings(600, START, SPAN);
    let plain = Plain::of(&stored);
    release_1_2_3(&mut Connection::open(&path).unwrap(), &stored);

    let store = open(&path);
    assert!(move_some(&store, 100).await >= 100);
    let before = split(&store).await;
    // The delete is the last step of a batch: fail there, the copy is made.
    store
        .run("test", |conn| {
            conn.execute_batch(
                "CREATE TRIGGER stop BEFORE DELETE ON sensor_history
                 BEGIN SELECT RAISE(ABORT, 'stopped here'); END;",
            )
        })
        .await
        .unwrap();
    store
        .run("test", |conn| move_batch(conn, 100))
        .await
        .expect_err("the batch must have stopped");
    assert_eq!(split(&store).await, before, "half a batch stayed");
    same_answers(&store, &plain, "stopped in a batch").await;
    drop(store);

    let store = open(&path);
    assert_eq!(split(&store).await, before);
    same_answers(&store, &plain, "started again").await;
    store
        .run("test", |conn| conn.execute_batch("DROP TRIGGER stop"))
        .await
        .unwrap();
    store.move_old_readings().await.unwrap();
    assert_eq!(split(&store).await, (0, plain.0.len() as i64));
    same_answers(&store, &plain, "done").await;
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The move has a connection of its own in the app, and the recorder another:
/// readings that arrive during the move are all kept, and no read sees a
/// reading twice or misses one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn readings_arrive_and_are_read_while_another_connection_moves() {
    let dir = folder("together");
    let path = dir.join("irrigation.db");
    let stored = Dice(5).readings(4000, START, 20 * SPAN);
    let mut plain = Plain::of(&stored);
    release_1_2_3(&mut Connection::open(&path).unwrap(), &stored);
    let (recorder, page, mover) = (open(&path), open(&path), open(&path));

    let moving = tokio::spawn(async move { mover.move_old_readings().await });
    let mut dice = Dice(6);
    let still = plain.rows(|r| r.key == "air_temp_f");
    let mut rounds = 0;
    while !moving.is_finished() || rounds < 20 {
        // Late, repeated and new, of every key but the one that is read.
        let mut arrived = dice.readings(8, START + 10 * SPAN, 20 * SPAN);
        arrived.retain(|r| r.key != "air_temp_f");
        assert_eq!(
            recorder.insert_many(arrived.clone()).await.unwrap(),
            plain.insert(&arrived)
        );
        let mut seen = page
            .series("air_temp_f".into(), 0, i64::MAX, 100_000)
            .await
            .unwrap();
        seen.sort_by(|a, b| (a.epoch, &a.source_id).cmp(&(b.epoch, &b.source_id)));
        assert_eq!(seen, still, "a page saw the move, round {rounds}");
        rounds += 1;
    }
    moving.await.unwrap().unwrap();
    assert_eq!(split(&page).await, (0, plain.0.len() as i64));
    same_answers(&page, &plain, "moved while readings arrived").await;
    drop((recorder, page));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A backup is a VACUUM INTO copy. One made at any point of the move passes the
/// check of a restore, opens, and gives the same answers; so does one that
/// release 1.2.3 made.
#[tokio::test]
async fn a_backup_from_any_point_of_the_move_restores() {
    let dir = folder("backup");
    let path = dir.join("irrigation.db");
    let stored = Dice(21).readings(600, START, SPAN);
    let plain = Plain::of(&stored);
    let mut conn = Connection::open(&path).unwrap();
    release_1_2_3(&mut conn, &stored);
    let copy = |state: &str| dir.join(format!("{state}.db"));
    let to = copy("release 1.2.3").to_string_lossy().into_owned();
    conn.execute("VACUUM INTO ?1", [to]).unwrap();
    drop(conn);

    let store = open(&path);
    for state in ["not started", "half done", "done"] {
        match state {
            "half done" => assert!(move_some(&store, 200).await > 0),
            "done" => store.move_old_readings().await.unwrap(),
            _ => {}
        }
        let to = copy(state).to_string_lossy().into_owned();
        store
            .run("test", move |conn| conn.execute("VACUUM INTO ?1", [to]))
            .await
            .unwrap();
    }
    for state in ["release 1.2.3", "not started", "half done", "done"] {
        crate::persistence::restore_probe::probe_localsky_db(&copy(state).to_string_lossy())
            .unwrap_or_else(|e| panic!("{state}: {e}"));
        let restored = open(&copy(state));
        same_answers(&restored, &plain, state).await;
        restored.move_old_readings().await.unwrap();
        assert_eq!(split(&restored).await, (0, plain.0.len() as i64), "{state}");
        same_answers(&restored, &plain, state).await;
    }
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Pruning reaches both tables at every point of the move, and 0 days keeps
/// all.
#[tokio::test]
async fn retention_prunes_both_tables() {
    let now = chrono::Utc::now().timestamp();
    let day = 86_400;
    let at = |days: i64| Reading {
        epoch: now - days * day + 3600,
        source_id: "gw_a".into(),
        key: "soilmoisture1".into(),
        value: days as f64,
    };
    let stored: Vec<Reading> = (80..100).map(at).collect();
    for batches in [0, 1, 5] {
        for (days, kept) in [(90, 12), (0, 21)] {
            let store = upgraded(&stored).with_retention_days(days);
            for _ in 0..batches {
                move_some(&store, 4).await;
            }
            store.last_prune_epoch.store(0, Ordering::Relaxed);
            store.insert(at(0)).await.unwrap();
            let (old, new) = split(&store).await;
            assert_eq!(old + new, kept, "{days} days, after {batches} batches");
            let left = store
                .series("soilmoisture1".into(), 0, i64::MAX, 100)
                .await
                .unwrap();
            assert_eq!(left.len() as i64, kept);
        }
    }
}

/// The first value of a second stays, wherever the reading is by then. A value
/// that is no number is not stored.
#[tokio::test]
async fn a_repeat_keeps_the_first_value_across_the_move() {
    let reading = |epoch, value| Reading {
        epoch,
        source_id: "gw_a".into(),
        key: "rain_in_last_min".into(),
        value,
    };
    let store = upgraded(&[reading(100, 1.0), reading(200, 2.0), reading(300, 3.0)]);
    for (state, rows) in [("not started", 0), ("half done", 1), ("done", 2)] {
        if rows > 0 {
            assert_eq!(move_some(&store, rows).await, rows);
        }
        for epoch in [100, 200, 300] {
            let again = store.insert_many(vec![reading(epoch, 9.0)]).await.unwrap();
            assert_eq!(again, 0, "{epoch}, {state}");
        }
        let no_number = vec![reading(250, f64::NAN), reading(400, f64::NAN)];
        assert_eq!(store.insert_many(no_number).await.unwrap(), 0);
        let totals = store
            .totals_per_source("rain_in_last_min".into(), 0, 1000)
            .await
            .unwrap();
        assert_eq!(
            (totals[0].sum, totals[0].newest_epoch),
            (6.0, 300),
            "{state}"
        );
    }
}

/// A new installation has nothing to move: the move ends without a write.
#[tokio::test]
async fn a_new_installation_moves_nothing() {
    let mut conn = Connection::open_in_memory().unwrap();
    runner::run(&mut conn).unwrap();
    let store = SensorHistoryStore::new(Arc::new(Mutex::new(conn)));
    let changes = |store: SensorHistoryStore| async move {
        store
            .run("test", |conn| {
                conn.query_row("SELECT total_changes()", [], |r| r.get::<_, i64>(0))
            })
            .await
            .unwrap()
    };
    let before = changes(store.clone()).await;
    store.move_old_readings().await.unwrap();
    assert_eq!(changes(store.clone()).await, before);
    // And its first reading goes straight to the new table.
    store
        .insert_many(Dice(3).readings(1, START, SPAN))
        .await
        .unwrap();
    assert_eq!(split(&store).await, (0, 1));
}

/// The batch follows the time it held the lock, inside its bounds.
#[test]
fn a_batch_grows_on_a_fast_disk_and_shrinks_on_a_slow_one() {
    let ms = Duration::from_millis;
    assert_eq!(next_batch(1000, BATCH_HOLD / 10), 2000);
    assert_eq!(next_batch(1000, BATCH_HOLD), 1000);
    assert_eq!(next_batch(1000, BATCH_HOLD * 2), 500);
    assert_eq!(next_batch(BATCH_ROWS.0, ms(900)), BATCH_ROWS.0);
    assert_eq!(next_batch(BATCH_ROWS.1, ms(1)), BATCH_ROWS.1);
}

/// No statement walks a table of readings, and each reaches the new one through
/// its primary key. Reads run with the shared connection held.
#[tokio::test]
async fn every_statement_finds_its_readings_by_key() {
    let stored = Dice(2).readings(2000, START, SPAN);
    let store = upgraded(&stored);
    move_some(&store, 1000).await;
    let statements = [
        ("series", both(BY_KEY)),
        ("one channel", both(BY_CHANNEL)),
        ("newest", both(NEWEST)),
        ("newest above", both(NEWEST_ABOVE)),
        ("totals", totals()),
        ("prune the old", PRUNE_OLD.into()),
        ("prune the new", PRUNE_NEW.into()),
        ("what is left", LEFT_TO_MOVE.into()),
        ("end of a batch", BATCH_END.into()),
        ("names of a batch", BATCH_NAMES.into()),
        ("copy a batch", BATCH_COPY.into()),
        ("delete a batch", BATCH_DELETE.into()),
    ];
    for (name, sql) in statements {
        let reads_new = sql.contains("JOIN sensor_readings") || name == "prune the new";
        let plan = store
            .run("test", move |conn| {
                let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                let mut rows = stmt.raw_query();
                let mut plan = Vec::new();
                while let Some(row) = rows.next()? {
                    plan.push(row.get::<_, String>(3)?);
                }
                Ok(plan)
            })
            .await
            .unwrap();
        // The end of a batch steps over one batch of keys, in order.
        let walks = plan.iter().any(|step| {
            step.starts_with("SCAN sensor_readings")
                || step.starts_with("SCAN h")
                || (step.starts_with("SCAN sensor_history") && name != "end of a batch")
        });
        assert!(!walks, "{name} walks a whole table: {plan:#?}");
        let by_key = plan
            .iter()
            .any(|step| step.starts_with("SEARCH sensor_readings USING PRIMARY KEY (series_id=?"));
        assert!(!reads_new || by_key, "{name}: {plan:#?}");
        // One channel is read in the order of its key, up to the limit.
        if ["one channel", "newest", "newest above"].contains(&name) {
            assert!(
                !plan.iter().any(|step| step.contains("TEMP B-TREE")),
                "{name} sorts: {plan:#?}"
            );
        }
    }
}

/// The owner-sized case: five million readings of 49 channels over 90 days.
/// Prints how long a start takes, how long a batch holds the write lock, how
/// long a valve record waits meanwhile, the whole time and the sizes. Run it
/// with `cargo test ... five_million -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "writes 1.4 GB and takes minutes"]
async fn five_million_readings_move_in_short_batches() {
    let dir = folder("five-million");
    let path = dir.join("irrigation.db");
    let mut conn = Connection::open(&path).unwrap();
    release_1_2_3(&mut conn, &[]);
    // 49 channels, a reading each every 70 seconds.
    conn.execute_batch(
        "BEGIN;
         WITH RECURSIVE
           channel(n) AS (SELECT 0 UNION ALL SELECT n + 1 FROM channel WHERE n < 48),
           tick(t) AS (SELECT 0 UNION ALL SELECT t + 1 FROM tick WHERE t < 110999)
         INSERT INTO sensor_history(epoch, source_id, key, value)
         SELECT 1700000000 + t * 70 + n % 4,
                CASE n % 3 WHEN 0 THEN 'tempest_lan' WHEN 1 THEN 'ecowitt_gateway'
                           ELSE 'open_meteo' END,
                CASE WHEN n < 8 THEN 'soilmoisture' ELSE 'reading_of_kind_' END || n,
                (t * 7 + n * 13) % 400 / 4.0
         FROM tick CROSS JOIN channel;
         COMMIT;",
    )
    .unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM sensor_history", [], |r| r.get(0))
        .unwrap();
    println!("readings: {count}");
    drop(conn);

    let started = Instant::now();
    let app = open(&path);
    println!("open and migrate: {:?}", started.elapsed());
    let sizes = app.run("test", megabytes).await.unwrap();
    println!("before: {} MB in use, file {} MB", sizes.0, sizes.1);
    let answers = |store: SensorHistoryStore| async move {
        let started = Instant::now();
        let soil = store.soil_channels().await.unwrap();
        let day = store
            .series(
                "reading_of_kind_9".into(),
                1_707_000_000,
                1_707_600_000,
                5000,
            )
            .await
            .unwrap();
        let rain = store
            .totals_per_source("reading_of_kind_9".into(), 1_707_000_000, 1_707_086_400)
            .await
            .unwrap();
        (soil, day, rain, started.elapsed())
    };
    let first = answers(app.clone()).await;
    println!("three reads before: {:?}", first.3);

    // The move as the app runs it, beside records of a valve on the primary
    // connection. The select ends it between two steps, like a stop.
    let mover = open(&path);
    let mut waits = Vec::new();
    tokio::select! {
        done = mover.move_old_readings() => done.unwrap(),
        _ = async {
            let until = Instant::now() + Duration::from_secs(40);
            while Instant::now() < until {
                let started = Instant::now();
                app.run("test", |conn| {
                    conn.execute(
                        "INSERT INTO runs(zone_slug, start_epoch)
                         SELECT 'yard', COALESCE(MAX(start_epoch), 0) + 1 FROM runs",
                        [],
                    )
                })
                .await
                .unwrap();
                waits.push(started.elapsed());
                tokio::time::sleep(Duration::from_millis(7)).await;
            }
        } => {}
    }
    let at = |sorted: &[Duration], part: f64| sorted[((sorted.len() - 1) as f64 * part) as usize];
    waits.sort();
    println!(
        "{} valve records during the move waited: median {:?}, 99 % {:?}, longest {:?}",
        waits.len(),
        at(&waits, 0.5),
        at(&waits, 0.99),
        at(&waits, 1.0)
    );
    let left = split(&app).await.0;
    println!("moved in 40 s with rests: {}", count - left);
    let half = answers(app.clone()).await;
    assert_eq!((&half.0, &half.1, &half.2), (&first.0, &first.1, &first.2));

    // The rest without its rests.
    let (mut rows, mut held, mut flushes) = (BATCH_ROWS.0, Vec::new(), Vec::new());
    let started = Instant::now();
    loop {
        let (moved, lock) = mover
            .run("test", move |conn| move_batch(conn, rows))
            .await
            .unwrap();
        if moved == 0 {
            break;
        }
        held.push(lock);
        rows = next_batch(rows, lock);
        let flush = Instant::now();
        mover.run("test", flush_log).await.unwrap();
        flushes.push(flush.elapsed());
    }
    let worked = started.elapsed();
    held.sort();
    flushes.sort();
    println!(
        "{} batches held the write lock: median {:?}, 99 % {:?}, longest {:?}",
        held.len(),
        at(&held, 0.5),
        at(&held, 0.99),
        at(&held, 1.0)
    );
    println!(
        "writing the log back, which blocks nobody: median {:?}, longest {:?}",
        at(&flushes, 0.5),
        at(&flushes, 1.0)
    );
    println!(
        "{left} readings took {worked:?} of work, {:?} with the rests",
        worked * (BATCH_REST + 1)
    );
    let sizes = app.run("test", megabytes).await.unwrap();
    println!("after: {} MB in use, file {} MB", sizes.0, sizes.1);
    let last = answers(app.clone()).await;
    println!("three reads after: {:?}", last.3);
    assert_eq!((&last.0, &last.1, &last.2), (&first.0, &first.1, &first.2));
    assert_eq!(split(&app).await, (0, count));

    let copy = dir.join("backup.db").to_string_lossy().into_owned();
    let to = copy.clone();
    let started = Instant::now();
    app.run("test", move |conn| conn.execute("VACUUM INTO ?1", [to]))
        .await
        .unwrap();
    println!(
        "backup copy: {} MB in {:?}",
        std::fs::metadata(&copy).unwrap().len() / 1_000_000,
        started.elapsed()
    );
    drop((app, mover));

    // The next start gives the free part of the file back.
    let mut db = HistoryDb::open(path.clone()).unwrap();
    let started = Instant::now();
    db.shrink();
    let took = started.elapsed();
    let file = std::fs::metadata(&path).unwrap().len() / 1_000_000;
    println!("shrunk at the next start: file {file} MB in {took:?}");
    assert!((file as i64) < sizes.1 / 2);
    let last = answers(SensorHistoryStore::new(db.handle())).await;
    assert_eq!((&last.0, &last.1, &last.2), (&first.0, &first.1, &first.2));
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
