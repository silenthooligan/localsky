// Active-run safety ledger. A commanded-valve table with persisted
// shutoff deadlines, enforced by the deadline reaper (controllers::reaper)
// independent of any controller's own shutoff. Deliberately separate from the
// `runs` history table: `runs` records what HAPPENED (via the run-edge observer);
// `active_runs` records what is currently COMMANDED ON and when it must be closed.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use rusqlite::{params, Connection};
use thiserror::Error;
use tokio::sync::Mutex;

use super::pool::Durable;

#[derive(Debug, Error)]
pub enum ActiveRunsError {
    #[error("sqlite: {0}")]
    Sqlite(#[source] Box<crate::failure::Failure>),
}

/// One commanded-ON zone and the wall-clock epoch by which it must be closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRun {
    pub zone_slug: String,
    pub controller_id: String,
    /// When the valve was commanded on. The boot pass reads it to write
    /// an honest aborted row for a run a restart cut short.
    pub started_epoch: i64,
    pub off_deadline_epoch: i64,
}

/// A controller that has not confirmed the stop startup asked of it. Any of
/// its valves may be open, armed row or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedStop {
    pub controller_id: String,
    pub since_epoch: i64,
    /// No attempt before this time: a cloud's own poll interval, or the end
    /// of a run the controller has accepted since.
    pub not_before_epoch: i64,
    /// The reaper does not ask again before this time. A run may: it asks for
    /// the stop first, however long the reaper still waits.
    pub retry_epoch: i64,
    /// The wait that ends at `retry_epoch`. 0 until a first retry failed.
    pub pause_s: i64,
    /// The zones that were known to be closed at some time since. Whoever
    /// opened one of them later did not leave it open from before.
    pub closed: BTreeSet<String>,
}

#[derive(Clone)]
pub struct ActiveRunsStore {
    conn: Arc<Mutex<Connection>>,
    /// In memory on purpose: every start asks every controller to stop again.
    owed: Arc<std::sync::Mutex<Vec<OwedStop>>>,
    /// The rows, by zone and deadline, whose shutoff has failed. In memory for
    /// the same reason.
    failed: Arc<std::sync::Mutex<HashSet<(String, i64)>>>,
}

impl ActiveRunsStore {
    /// The deadline rows live in the database, so every store on it sees them.
    /// The stops a controller owes and the shutoffs that failed do not: only
    /// clones of one store share them. The store made in `src/boot/control.rs`
    /// is the one that knows them. Clone that one wherever they matter; a store
    /// made here starts with none and never hears of any.
    pub fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Self {
            conn,
            owed: Arc::default(),
            failed: Arc::default(),
        }
    }

    /// The reaper asked for this row's shutoff and the controller did not
    /// confirm it. Returns whether that is the first time.
    pub fn shutoff_failed(&self, run: &ActiveRun) -> bool {
        let row = (run.zone_slug.clone(), run.off_deadline_epoch);
        self.failed.lock().unwrap().insert(row)
    }

    pub fn has_failed(&self, run: &ActiveRun) -> bool {
        let row = (run.zone_slug.clone(), run.off_deadline_epoch);
        self.failed.lock().unwrap().contains(&row)
    }

    /// Forget the failures of rows that are not due anymore, however those were
    /// settled, so the zone's next run is reported again.
    pub fn forget_settled(&self, due: &[ActiveRun]) {
        let is_due = |row: &(String, i64)| {
            due.iter()
                .any(|run| run.zone_slug == row.0 && run.off_deadline_epoch == row.1)
        };
        self.failed.lock().unwrap().retain(is_due);
    }

    pub fn owe_stop(&self, controller_id: &str, now_epoch: i64) {
        self.stop_confirmed(controller_id);
        self.owed.lock().unwrap().push(OwedStop {
            controller_id: controller_id.into(),
            since_epoch: now_epoch,
            not_before_epoch: now_epoch,
            retry_epoch: now_epoch,
            pause_s: 0,
            closed: BTreeSet::new(),
        });
    }

    pub fn owed_stops(&self) -> Vec<OwedStop> {
        self.owed.lock().unwrap().clone()
    }

    /// Whether the controller owes a stop that may be asked for now.
    pub fn owed_stop_due(&self, controller_id: &str, now_epoch: i64) -> bool {
        self.owed
            .lock()
            .unwrap()
            .iter()
            .any(|o| o.controller_id == controller_id && o.not_before_epoch <= now_epoch)
    }

    /// The stop this controller owes, if it is time to ask for it unprompted.
    pub fn owed_stop_to_retry(&self, controller_id: &str, now_epoch: i64) -> Option<OwedStop> {
        self.owed_stops().into_iter().find(|o| {
            o.controller_id == controller_id && o.not_before_epoch.max(o.retry_epoch) <= now_epoch
        })
    }

    /// An attempt failed. `next` turns the pause so far into the next one.
    /// Returns whether this was the first failure since the stop is owed.
    pub fn back_off_owed_stop(
        &self,
        controller_id: &str,
        now_epoch: i64,
        next: impl Fn(i64) -> i64,
    ) -> bool {
        let mut owed = self.owed.lock().unwrap();
        let Some(owed) = owed.iter_mut().find(|o| o.controller_id == controller_id) else {
            return false;
        };
        let first = owed.pause_s == 0;
        owed.pause_s = next(owed.pause_s);
        owed.retry_epoch = now_epoch + owed.pause_s;
        first
    }

    pub fn postpone_owed_stop(&self, controller_id: &str, until_epoch: i64) {
        for owed in self.owed.lock().unwrap().iter_mut() {
            if owed.controller_id == controller_id {
                owed.not_before_epoch = owed.not_before_epoch.max(until_epoch);
            }
        }
    }

    /// Keep which zones are known to have been closed since the stop is owed.
    pub fn note_closed(&self, controller_id: &str, closed: BTreeSet<String>) {
        for owed in self.owed.lock().unwrap().iter_mut() {
            if owed.controller_id == controller_id {
                owed.closed = closed.clone();
            }
        }
    }

    /// The controller confirmed that every one of its valves is closed.
    pub fn stop_confirmed(&self, controller_id: &str) {
        self.owed
            .lock()
            .unwrap()
            .retain(|o| o.controller_id != controller_id);
    }

    /// Arm (or re-arm) a zone's shutoff deadline on a successful run_zone.
    /// DEADLINE-MONOTONIC on conflict: keep MAX(existing, new) off-deadline (and
    /// the earliest start). The dispatch zone lock only serializes the
    /// commanding INSTANT, not the run DURATION, so a zone can legitimately have
    /// two overlapping commanded-on windows (a smart-morning cycle plus a manual
    /// run of the same zone). A plain INSERT OR REPLACE let the shorter, later
    /// arm SHRINK the deadline, so the reaper would fire mid-cycle and cut a
    /// still-running smart-morning segment short (and drop the backstop for the
    /// rest of the cycle). Keeping the MAX means an overlapping run can only
    /// EXTEND the shutoff window, never retract it: the ledger always reflects
    /// the latest instant any commanded-on window must be closed by, which is
    /// the fail-safe direction. Completion still clears the row via `disarm`.
    pub async fn arm(
        &self,
        zone_slug: String,
        controller_id: String,
        started_epoch: i64,
        off_deadline_epoch: i64,
    ) -> Result<(), ActiveRunsError> {
        let c = self.conn.clone();
        tokio::task::spawn_blocking(move || -> rusqlite::Result<()> {
            let conn = c.blocking_lock();
            let _durable = Durable::on(&conn);
            conn.execute(
                "INSERT INTO active_runs
                    (zone_slug, controller_id, started_epoch, off_deadline_epoch)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(zone_slug) DO UPDATE SET
                    off_deadline_epoch = MAX(off_deadline_epoch, excluded.off_deadline_epoch),
                    started_epoch = MIN(started_epoch, excluded.started_epoch),
                    controller_id = excluded.controller_id",
                params![zone_slug, controller_id, started_epoch, off_deadline_epoch],
            )?;
            Ok(())
        })
        .await
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.arm",
            )))
        })?
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.arm",
            )))
        })
    }

    /// The zone's armed row, if it has one.
    pub async fn armed_for(&self, zone_slug: &str) -> Result<Option<ActiveRun>, ActiveRunsError> {
        let rows = self.armed().await?;
        Ok(rows.into_iter().find(|r| r.zone_slug == zone_slug))
    }

    /// Set a zone's row to exactly this one, or to none. Unlike `arm` it can
    /// move a deadline earlier, so only the dispatcher calls it, for the row
    /// it wrote itself a moment ago under the zone's lock.
    pub async fn put(
        &self,
        zone_slug: &str,
        row: Option<ActiveRun>,
    ) -> Result<(), ActiveRunsError> {
        let Some(row) = row else {
            return self.disarm(zone_slug).await;
        };
        let c = self.conn.clone();
        tokio::task::spawn_blocking(move || -> rusqlite::Result<()> {
            let conn = c.blocking_lock();
            let _durable = Durable::on(&conn);
            conn.execute(
                "INSERT OR REPLACE INTO active_runs
                    (zone_slug, controller_id, started_epoch, off_deadline_epoch)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    row.zone_slug,
                    row.controller_id,
                    row.started_epoch,
                    row.off_deadline_epoch
                ],
            )?;
            Ok(())
        })
        .await
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.put",
            )))
        })?
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.put",
            )))
        })
    }

    /// Disarm a zone: explicit Stop, or a successful reap.
    pub async fn disarm(&self, zone_slug: &str) -> Result<(), ActiveRunsError> {
        let c = self.conn.clone();
        let zone = zone_slug.to_string();
        tokio::task::spawn_blocking(move || -> rusqlite::Result<()> {
            let conn = c.blocking_lock();
            let _durable = Durable::on(&conn);
            conn.execute(
                "DELETE FROM active_runs WHERE zone_slug = ?1",
                params![zone],
            )?;
            Ok(())
        })
        .await
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.disarm",
            )))
        })?
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.disarm",
            )))
        })
    }

    /// Every armed run whose deadline has passed; the reaper enforces these.
    /// Every armed row, due or not: the zones LocalSky has commanded on
    /// and not yet commanded off. The snapshot reads this for zones whose
    /// controller cannot report state, so a run on a fire-and-forget
    /// controller is visible and stoppable rather than invisible.
    pub async fn armed(&self) -> Result<Vec<ActiveRun>, ActiveRunsError> {
        let c = self.conn.clone();
        tokio::task::spawn_blocking(move || -> rusqlite::Result<Vec<ActiveRun>> {
            let conn = c.blocking_lock();
            let mut stmt = conn.prepare(
                "SELECT zone_slug, controller_id, started_epoch, off_deadline_epoch \
                 FROM active_runs ORDER BY off_deadline_epoch",
            )?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(ActiveRun {
                        zone_slug: r.get(0)?,
                        controller_id: r.get(1)?,
                        started_epoch: r.get(2)?,
                        off_deadline_epoch: r.get(3)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        })
        .await
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.armed",
            )))
        })?
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.armed",
            )))
        })
    }

    pub async fn due(&self, now_epoch: i64) -> Result<Vec<ActiveRun>, ActiveRunsError> {
        let c = self.conn.clone();
        tokio::task::spawn_blocking(move || -> rusqlite::Result<Vec<ActiveRun>> {
            let conn = c.blocking_lock();
            let mut stmt = conn.prepare(
                "SELECT zone_slug, controller_id, started_epoch, off_deadline_epoch
                 FROM active_runs WHERE off_deadline_epoch <= ?1
                 ORDER BY off_deadline_epoch ASC",
            )?;
            let rows = stmt
                .query_map(params![now_epoch], |r| {
                    Ok(ActiveRun {
                        zone_slug: r.get(0)?,
                        controller_id: r.get(1)?,
                        started_epoch: r.get(2)?,
                        off_deadline_epoch: r.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.due",
            )))
        })?
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.due",
            )))
        })
    }

    /// Clear every armed row belonging to any of the given controller ids.
    /// Used after a DEVICE-WIDE stop (a per_zone_stop=false controller's
    /// stop_zone, or its reaper enforcement): that one call physically
    /// closed every valve on the device, so its sibling rows are satisfied
    /// and must not later re-fire another device-wide stop against whatever
    /// the operator restarts. Takes a LIST because a row can be armed under
    /// a stale controller id while enforcement resolved through the current
    /// one (the rename-fallback path). Rows of OTHER controllers are
    /// untouched: their valves are still open and their backstop must hold.
    pub async fn clear_for_controllers(
        &self,
        controller_ids: &[&str],
    ) -> Result<usize, ActiveRunsError> {
        let ids: Vec<String> = controller_ids.iter().map(|s| s.to_string()).collect();
        let c = self.conn.clone();
        tokio::task::spawn_blocking(move || -> rusqlite::Result<usize> {
            let conn = c.blocking_lock();
            let _durable = Durable::on(&conn);
            let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
            let sql = format!("DELETE FROM active_runs WHERE controller_id IN ({placeholders})");
            let n = conn.execute(&sql, rusqlite::params_from_iter(ids.iter()))?;
            Ok(n)
        })
        .await
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.clear_for_controllers",
            )))
        })?
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.clear_for_controllers",
            )))
        })
    }

    /// Clear the whole ledger. Called at boot AFTER reconcile_stop_all has
    /// physically closed every valve, so persisted deadlines do not re-fire
    /// against valves already known off. Returns rows cleared.
    pub async fn clear_all(&self) -> Result<usize, ActiveRunsError> {
        let c = self.conn.clone();
        tokio::task::spawn_blocking(move || -> rusqlite::Result<usize> {
            let conn = c.blocking_lock();
            let _durable = Durable::on(&conn);
            let n = conn.execute("DELETE FROM active_runs", [])?;
            Ok(n)
        })
        .await
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.clear_all",
            )))
        })?
        .map_err(|e| {
            ActiveRunsError::Sqlite(Box::new(crate::diagnostics::from_error(
                &e,
                "active_runs.clear_all",
            )))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> ActiveRunsStore {
        let mut c = Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut c).unwrap();
        ActiveRunsStore::new(Arc::new(Mutex::new(c)))
    }

    #[tokio::test]
    async fn failed_arm_retains_database_code_and_operation() {
        let connection = Connection::open_in_memory().unwrap();
        let store = ActiveRunsStore::new(Arc::new(Mutex::new(connection)));
        let error = store
            .arm("test_zone".into(), "test_controller".into(), 100, 130)
            .await
            .unwrap_err();
        let failure = crate::diagnostics::from_error(&error, "dispatch");
        assert_eq!(failure.code, crate::failure::FailureCode::Sqlite);
        assert_eq!(failure.sqlite_code, Some(1));
        assert_eq!(failure.operation, "active_runs.arm");
    }

    #[tokio::test]
    async fn arm_due_disarm_lifecycle() {
        let s = mem();
        // Arm two zones: one already past deadline, one in the future.
        s.arm("a".into(), "ctrl".into(), 100, 130).await.unwrap();
        s.arm("b".into(), "ctrl".into(), 100, 900).await.unwrap();

        // At now=200, only "a" (deadline 130) is due.
        let due = s.due(200).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].zone_slug, "a");
        assert_eq!(due[0].controller_id, "ctrl");

        // Disarm "a"; now nothing is due at 200.
        s.disarm("a").await.unwrap();
        assert!(s.due(200).await.unwrap().is_empty());

        // "b" becomes due once now passes its deadline.
        assert_eq!(s.due(1000).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn arm_extends_to_a_later_deadline() {
        let s = mem();
        s.arm("z".into(), "ctrl".into(), 100, 130).await.unwrap();
        // Re-arm the same zone with a LATER deadline: the window extends.
        s.arm("z".into(), "ctrl".into(), 500, 800).await.unwrap();
        assert!(
            s.due(200).await.unwrap().is_empty(),
            "old deadline extended"
        );
        assert_eq!(s.due(900).await.unwrap()[0].off_deadline_epoch, 800);
    }

    #[tokio::test]
    async fn arm_is_deadline_monotonic_overlap_cannot_shrink_backstop() {
        let s = mem();
        // A smart-morning cycle arms a long whole-cycle shutoff deadline.
        s.arm("z".into(), "cycle".into(), 100, 900).await.unwrap();
        // An overlapping manual run of the SAME zone arms a SHORTER deadline.
        // It must NOT shrink the backstop, or the reaper would fire at 560 and
        // cut the still-running cycle short, dropping shutoff coverage for the
        // rest of the cycle (the exact stuck-valve case this ledger prevents).
        s.arm("z".into(), "manual".into(), 500, 560).await.unwrap();
        assert!(
            s.due(600).await.unwrap().is_empty(),
            "an overlapping shorter run must not shrink the shutoff deadline"
        );
        // The original MAX deadline is still enforced later.
        let due = s.due(1000).await.unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].off_deadline_epoch, 900);
        // controller_id follows the latest commander.
        assert_eq!(due[0].controller_id, "manual");
    }

    #[tokio::test]
    async fn clear_all_empties_the_ledger() {
        let s = mem();
        s.arm("a".into(), "ctrl".into(), 100, 130).await.unwrap();
        s.arm("b".into(), "ctrl".into(), 100, 140).await.unwrap();
        assert_eq!(s.clear_all().await.unwrap(), 2);
        assert!(s.due(1000).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn clear_for_controllers_scopes_to_the_stopped_device() {
        let s = mem();
        // Two zones on the cloud device (one under a stale id), one on a
        // different controller whose valve is still open.
        s.arm("front".into(), "rachio_old".into(), 100, 130)
            .await
            .unwrap();
        s.arm("back".into(), "rachio_main".into(), 100, 900)
            .await
            .unwrap();
        s.arm("garden".into(), "os_main".into(), 100, 140)
            .await
            .unwrap();
        let n = s
            .clear_for_controllers(&["rachio_old", "rachio_main"])
            .await
            .unwrap();
        assert_eq!(n, 2, "both device rows cleared, stale id included");
        let left = s.due(10_000).await.unwrap();
        assert_eq!(left.len(), 1, "the other controller's backstop holds");
        assert_eq!(left[0].zone_slug, "garden");
    }
}
