// Hand-rolled SQLite migration runner. Migrations are baked into the
// binary via include_str! so the deploy image needs no extra files.
// Each migration runs in a transaction; partial application is impossible
// because rusqlite rolls back any error before applied_at is recorded.
//
// Why not refinery: refinery pulls a sizable proc-macro tree and forces
// migrations into a specific module layout. This file is 80 lines and
// reviewable by anyone reading SQL.

use rusqlite::{params, Connection, Transaction};
use thiserror::Error;

#[derive(Debug, Clone, Copy)]
pub struct Migration {
    pub version: &'static str,
    pub name: &'static str,
    pub sql: &'static str,
}

/// All known migrations, in the order they must apply. Append-only.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: "M0001",
        name: "init",
        sql: include_str!("migrations/M0001_init.sql"),
    },
    Migration {
        version: "M0002",
        name: "config_snapshots",
        sql: include_str!("migrations/M0002_config_snapshots.sql"),
    },
    Migration {
        version: "M0003",
        name: "runs_v2",
        sql: include_str!("migrations/M0003_runs.sql"),
    },
    Migration {
        version: "M0004",
        name: "sensor_history",
        sql: include_str!("migrations/M0004_sensor_history.sql"),
    },
    Migration {
        version: "M0005",
        name: "verdict_history",
        sql: include_str!("migrations/M0005_verdict_history.sql"),
    },
    Migration {
        version: "M0006",
        name: "forecast_observations",
        sql: include_str!("migrations/M0006_forecast_observations.sql"),
    },
    Migration {
        version: "M0007",
        name: "decision_trace",
        sql: include_str!("migrations/M0007_decision_trace.sql"),
    },
    Migration {
        version: "M0008",
        name: "irrigation_control",
        sql: include_str!("migrations/M0008_irrigation_control.sql"),
    },
    Migration {
        version: "M0009",
        name: "auth",
        sql: include_str!("migrations/M0009_auth.sql"),
    },
    Migration {
        version: "M0010",
        name: "push_subscriptions",
        sql: include_str!("migrations/M0010_push_subscriptions.sql"),
    },
    Migration {
        version: "M0011",
        name: "overrides",
        sql: include_str!("migrations/M0011_overrides.sql"),
    },
    Migration {
        version: "M0012",
        name: "active_runs",
        sql: include_str!("migrations/M0012_active_runs.sql"),
    },
    Migration {
        version: "M0013",
        name: "sensor_history_latest_index",
        sql: include_str!("migrations/M0013_sensor_history_latest_index.sql"),
    },
    Migration {
        version: "M0014",
        name: "tuning_report_state",
        sql: include_str!("migrations/M0014_tuning_report_state.sql"),
    },
    Migration {
        version: "M0015",
        name: "observed_source",
        sql: include_str!("migrations/M0015_observed_source.sql"),
    },
    Migration {
        version: "M0016",
        name: "tuning_dismissals",
        sql: include_str!("migrations/M0016_tuning_dismissals.sql"),
    },
    Migration {
        version: "M0017",
        name: "control_toggles",
        sql: include_str!("migrations/M0017_control_toggles.sql"),
    },
    Migration {
        version: "M0018",
        name: "et0_ledger",
        sql: include_str!("migrations/M0018_et0_ledger.sql"),
    },
    Migration {
        version: "M0019",
        name: "run_audit",
        sql: include_str!("migrations/M0019_run_audit.sql"),
    },
    Migration {
        version: "M0020",
        name: "soil_morning_decisions",
        sql: include_str!("migrations/M0020_soil_morning_decisions.sql"),
    },
    Migration {
        version: "M0021",
        name: "watering_sessions",
        sql: include_str!("migrations/M0021_watering_sessions.sql"),
    },
    Migration {
        version: "M0022",
        name: "daily_irrigation",
        sql: include_str!("migrations/M0022_daily_irrigation.sql"),
    },
    Migration {
        version: "M0023",
        name: "forecast_hourly_archive",
        sql: include_str!("migrations/M0023_forecast_hourly_archive.sql"),
    },
    Migration {
        version: "M0024",
        name: "quick_runs",
        sql: include_str!("migrations/M0024_quick_runs.sql"),
    },
    Migration {
        version: "M0025",
        name: "notification_delivery",
        sql: include_str!("migrations/M0025_notification_delivery.sql"),
    },
    Migration {
        version: "M0026",
        name: "push_preferences",
        sql: include_str!("migrations/M0026_push_preferences.sql"),
    },
    Migration {
        version: "M0027",
        name: "upstream_cache",
        sql: include_str!("migrations/M0027_upstream_cache.sql"),
    },
    Migration {
        version: "M0028",
        name: "sensor_readings",
        sql: include_str!("migrations/M0028_sensor_readings.sql"),
    },
    Migration {
        version: "M0029",
        name: "controller_watch",
        sql: include_str!("migrations/M0029_controller_watch.sql"),
    },
    Migration {
        version: "M0030",
        name: "morning_plan",
        sql: include_str!("migrations/M0030_morning_plan.sql"),
    },
];

/// Rows in `schema_migrations` that are not migrations: marks of tables older
/// than this runner. `backfill_legacy` writes the second; the first comes from
/// a build before the first release that had this runner.
const LEGACY_MARKERS: [&str; 2] = ["M0003_legacy", "M0007_legacy"];

#[derive(Debug, Error)]
pub enum MigrationError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("migration {version} failed: {detail}")]
    Failed {
        version: String,
        #[source]
        detail: Box<crate::failure::Failure>,
    },
    #[error(
        "the database was written by a newer LocalSky: this version does not know its \
         migration {version}. {next_step}",
        next_step = NEWER_NEXT_STEP
    )]
    Newer {
        version: String,
        #[source]
        detail: Box<crate::failure::Failure>,
    },
}

const NEWER_NEXT_STEP: &str =
    "Run the newer LocalSky version, or restore the backup taken before the update.";

/// Refuse a database that holds a migration this program does not know: its
/// tables may have changed in ways this program was not written for.
fn refuse_newer(applied: &[String]) -> Result<(), MigrationError> {
    let unknown = applied
        .iter()
        .filter(|v| !LEGACY_MARKERS.contains(&v.as_str()))
        .filter(|v| !MIGRATIONS.iter().any(|m| m.version == v.as_str()))
        .max();
    let Some(version) = unknown else {
        return Ok(());
    };
    // The log prints this part, so it carries the message as well.
    let mut detail = crate::failure::Failure::new(
        crate::failure::FailureCode::SqliteShape,
        "database version check",
    )
    .with_resource(version);
    detail.message = "the database was written by a newer LocalSky";
    detail.next_step = NEWER_NEXT_STEP;
    Err(MigrationError::Newer {
        version: version.clone(),
        detail: Box::new(detail),
    })
}

/// Compile-time-ish guarantee that MIGRATIONS is monotonically ordered
/// by version. Called once at the top of `run()` so a misordered
/// migration entry trips immediately with a clear panic rather than
/// silently applying out of sequence.
fn assert_monotonic() {
    for w in MIGRATIONS.windows(2) {
        assert!(
            w[0].version < w[1].version,
            "MIGRATIONS slice must be monotonically ordered by version; \
             got {} >= {} (insertion order error in src/persistence/runner.rs)",
            w[0].version,
            w[1].version,
        );
    }
}

fn applied_versions(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.prepare("SELECT version FROM schema_migrations")?
        .query_map([], |r| r.get(0))?
        .collect()
}

/// The last migration of a database that `run` is about to change. None where it
/// changes nothing: a new file, one that is up to date, and one that is refused.
/// `M0000` stands for a file from before the migrations were counted.
pub(super) fn updates_from(conn: &Connection) -> Result<Option<String>, MigrationError> {
    const UNCOUNTED: &str = "M0000";
    let (tables, counted): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COUNT(CASE WHEN name = 'schema_migrations' THEN 1 END)
           FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if tables == 0 {
        return Ok(None);
    }
    if counted == 0 {
        return Ok(Some(UNCOUNTED.to_string()));
    }
    let applied = applied_versions(conn)?;
    let has = |m: &&Migration| applied.iter().any(|v| v == m.version);
    if refuse_newer(&applied).is_err() || MIGRATIONS.iter().all(|m| has(&m)) {
        return Ok(None);
    }
    let last = MIGRATIONS
        .iter()
        .rfind(has)
        .map_or(UNCOUNTED, |m| m.version);
    Ok(Some(last.to_string()))
}

/// Run all pending migrations. Returns the list of versions newly applied
/// in this call (already-applied ones are skipped). Idempotent.
pub fn run(conn: &mut Connection) -> Result<Vec<String>, MigrationError> {
    assert_monotonic();
    // Bootstrap: M0001 creates schema_migrations. We must check whether
    // the table exists before SELECTing from it.
    let has_table: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='schema_migrations'",
        [],
        |r| r.get(0),
    )?;

    let mut newly_applied = Vec::new();

    if has_table == 0 {
        // Always apply M0001 first when bootstrapping.
        let tx = conn.transaction()?;
        apply(&tx, &MIGRATIONS[0])?;
        tx.commit()?;
        newly_applied.push(MIGRATIONS[0].version.to_string());
        // For legacy v0.1 DBs that pre-date the runner, mark the implicit
        // schema state so we don't try to re-create runs/push_subscriptions.
        backfill_legacy(conn)?;
    }

    let applied = applied_versions(conn)?;
    refuse_newer(&applied)?;

    for m in MIGRATIONS {
        if applied.iter().any(|v| v == m.version) {
            continue;
        }
        let tx = conn.transaction()?;
        apply(&tx, m)?;
        tx.commit()?;
        newly_applied.push(m.version.to_string());
    }
    Ok(newly_applied)
}

fn apply(tx: &Transaction, m: &Migration) -> Result<(), MigrationError> {
    tx.execute_batch(m.sql)
        .map_err(|e| MigrationError::Failed {
            version: m.version.to_string(),
            detail: Box::new(
                crate::diagnostics::from_sqlite(&e, "database apply migration")
                    .with_resource(m.version),
            ),
        })?;
    tx.execute(
        "INSERT OR REPLACE INTO schema_migrations(version, name, applied_at) VALUES (?, ?, ?)",
        params![m.version, m.name, now_epoch()],
    )?;
    Ok(())
}

/// Pre-runner v0.1 databases have `runs` and `push_subscriptions` tables
/// created by ad-hoc CREATE-IF-NOT-EXISTS statements in
/// run_history/ingest.rs and push/store.rs. Mark those as if the eventual
/// migrations (M0003 runs, M0007 push_subscriptions) had already run,
/// so the runner doesn't try to re-create them with different schemas.
/// Phase 4B+ will add explicit migrations for new columns.
fn backfill_legacy(conn: &Connection) -> Result<(), MigrationError> {
    let legacy_runs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='runs'",
        [],
        |r| r.get(0),
    )?;
    let legacy_push: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='push_subscriptions'",
        [],
        |r| r.get(0),
    )?;
    let now = now_epoch();
    // Note: legacy `runs` is NOT marked here -- M0003 evolves the legacy
    // schema to v2 via a table-rebuild that handles both fresh and
    // legacy databases. Only mark the tables whose migration is not yet
    // written (push_subscriptions schema lives in Phase 4C; until that
    // migration ships the legacy table stands.)
    let _ = legacy_runs;
    if legacy_push > 0 {
        conn.execute(
            "INSERT OR IGNORE INTO schema_migrations(version, name, applied_at) VALUES ('M0007_legacy', 'push_subscriptions (legacy store)', ?)",
            params![now],
        )?;
    }
    Ok(())
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_conn() -> Connection {
        Connection::open_in_memory().unwrap()
    }

    #[test]
    fn migrations_slice_is_monotonic() {
        // Tripping this means a future contributor inserted an
        // out-of-order MIGRATIONS entry; assert_monotonic() in run()
        // would panic at boot. This test catches it at PR time instead.
        for w in MIGRATIONS.windows(2) {
            assert!(
                w[0].version < w[1].version,
                "MIGRATIONS out of order: {} >= {}",
                w[0].version,
                w[1].version
            );
        }
    }

    #[test]
    fn fresh_db_applies_all_migrations() {
        let mut c = fresh_conn();
        let applied = run(&mut c).unwrap();
        assert_eq!(
            applied,
            vec![
                "M0001".to_string(),
                "M0002".to_string(),
                "M0003".to_string(),
                "M0004".to_string(),
                "M0005".to_string(),
                "M0006".to_string(),
                "M0007".to_string(),
                "M0008".to_string(),
                "M0009".to_string(),
                "M0010".to_string(),
                "M0011".to_string(),
                "M0012".to_string(),
                "M0013".to_string(),
                "M0014".to_string(),
                "M0015".to_string(),
                "M0016".to_string(),
                "M0017".to_string(),
                "M0018".to_string(),
                "M0019".to_string(),
                "M0020".to_string(),
                "M0021".to_string(),
                "M0022".to_string(),
                "M0023".to_string(),
                "M0024".to_string(),
                "M0025".to_string(),
                "M0026".to_string(),
                "M0027".to_string(),
                "M0028".to_string(),
                "M0029".to_string(),
                "M0030".to_string(),
            ]
        );
    }

    #[test]
    fn second_run_applies_nothing() {
        let mut c = fresh_conn();
        run(&mut c).unwrap();
        let again = run(&mut c).unwrap();
        assert!(
            again.is_empty(),
            "second run should be no-op, got {:?}",
            again
        );
    }

    #[test]
    fn a_database_from_a_newer_version_is_refused() {
        let mut c = fresh_conn();
        run(&mut c).unwrap();
        // One migration is still to come, to see that nothing is applied.
        c.execute_batch(
            "DELETE FROM schema_migrations WHERE version = 'M0028';
             INSERT INTO schema_migrations(version, name, applied_at)
                 VALUES ('M9999', 'future', 1);",
        )
        .unwrap();

        let error = anyhow::Error::from(run(&mut c).unwrap_err());
        // What a caller sees, and what the start writes to the log.
        let logged = crate::diagnostics::from_anyhow(&error, "startup history database");
        for text in [error.to_string(), logged.to_string()] {
            for part in [
                "the database was written by a newer LocalSky",
                "M9999",
                "Run the newer LocalSky version, or restore the backup taken before the update.",
            ] {
                assert!(text.contains(part), "{part:?} is missing in {text:?}");
            }
        }
        let applied: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = 'M0028'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(applied, 0, "a refused database must stay as it was");
    }

    #[test]
    fn a_current_database_with_legacy_markers_opens() {
        let mut c = fresh_conn();
        run(&mut c).unwrap();
        for marker in LEGACY_MARKERS {
            c.execute(
                "INSERT INTO schema_migrations(version, name, applied_at) VALUES (?, 'legacy', 1)",
                params![marker],
            )
            .unwrap();
        }
        assert!(run(&mut c).unwrap().is_empty());
    }

    #[test]
    fn schema_migrations_records_versions() {
        let mut c = fresh_conn();
        run(&mut c).unwrap();
        let versions: Vec<String> = c
            .prepare("SELECT version FROM schema_migrations ORDER BY version")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(versions.contains(&"M0001".to_string()));
        assert!(versions.contains(&"M0002".to_string()));
    }

    #[test]
    fn legacy_push_subscriptions_table_backfilled() {
        let mut c = fresh_conn();
        c.execute_batch("CREATE TABLE push_subscriptions (endpoint TEXT, auth TEXT, p256dh TEXT);")
            .unwrap();
        run(&mut c).unwrap();
        let versions: Vec<String> = c
            .prepare("SELECT version FROM schema_migrations")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(versions.contains(&"M0007_legacy".to_string()));
    }

    #[test]
    fn legacy_runs_evolves_to_v2_schema() {
        let mut c = fresh_conn();
        // Simulate a v0.1 DB: runs table exists with legacy schema and
        // a row. Migration should preserve the row + evolve the schema.
        c.execute_batch(
            "CREATE TABLE runs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                zone TEXT NOT NULL,
                start_epoch INTEGER NOT NULL,
                duration_s INTEGER NOT NULL,
                skip_reason TEXT,
                UNIQUE(zone, start_epoch)
            );
            INSERT INTO runs(zone, start_epoch, duration_s, skip_reason)
                VALUES ('back_yard', 1700000000, 600, NULL);",
        )
        .unwrap();

        run(&mut c).unwrap();

        // v2 columns are present.
        let cols: Vec<String> = c
            .prepare("SELECT name FROM pragma_table_info('runs')")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for col in [
            "zone_slug",
            "end_epoch",
            "source",
            "controller_id",
            "status",
            "et0_mm",
            "etc_mm",
            "applied_mm",
            "cycle_index",
            "cycle_count",
        ] {
            assert!(cols.contains(&col.to_string()), "missing v2 column: {col}");
        }

        // Legacy row carried forward into zone_slug.
        let (slug, dur, status): (String, i64, String) = c
            .query_row(
                "SELECT zone_slug, duration_s, status FROM runs WHERE start_epoch = 1700000000",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(slug, "back_yard");
        assert_eq!(dur, 600);
        assert_eq!(status, "completed");
    }

    #[test]
    fn config_snapshots_retention_trigger_caps_at_20() {
        let mut c = fresh_conn();
        run(&mut c).unwrap();
        // Insert 25 snapshots.
        for i in 0..25 {
            c.execute(
                "INSERT INTO config_snapshots(applied_at, schema_version, note, blob) VALUES (?, 1, ?, ?)",
                params![1_700_000_000 + i, format!("note {i}"), "{}"],
            )
            .unwrap();
        }
        let count: i64 = c
            .query_row("SELECT COUNT(*) FROM config_snapshots", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 20, "trigger should cap retention at 20");
    }
}
