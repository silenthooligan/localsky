//! The plan of an automatic morning and what became of it. It is written before
//! the first valve opens and again with every change, so a LocalSky that starts
//! in the middle of a morning knows what is still owed. A plan is an intention:
//! the run history stays the evidence for water.
//!
//! Every read here decides a valve command, so all of it is on the writer.

use rusqlite::{params, Connection};

use super::pool::Durable;
use super::Database;
use crate::failure::Failure;

type Answer<T> = Result<T, Box<Failure>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanState {
    Open,
    /// Every segment is done or given up.
    Finished,
    /// Ended before that; the note says why.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentState {
    Waiting,
    Running,
    Done,
    GivenUp,
}

/// One valve opening of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Its place in the order of the plan.
    pub seq: u32,
    pub zone_slug: String,
    pub controller_id: String,
    pub cycle_index: u32,
    pub cycle_count: u32,
    pub run_s: u32,
    /// How long the ground of the zone rests after it.
    pub soak_s: u32,
    pub state: SegmentState,
    /// The last command: when it went out, and when the valve closes by it.
    pub started_epoch: Option<i64>,
    pub end_epoch: Option<i64>,
    /// What the plan counts as watered, of `run_s`.
    pub delivered_s: u32,
    pub reason: Option<String>,
}

impl Segment {
    /// What the plan still has for this segment.
    pub fn left_s(&self) -> u32 {
        self.run_s.saturating_sub(self.delivered_s)
    }

    /// Still to be watered, or being watered.
    pub fn is_open(&self) -> bool {
        matches!(self.state, SegmentState::Waiting | SegmentState::Running)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MorningPlan {
    pub date_local: String,
    pub created_epoch: i64,
    pub finish_epoch: i64,
    pub state: PlanState,
    pub note: Option<String>,
    pub segments: Vec<Segment>,
}

/// What happened to a segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The valve is commanded open for this window.
    Running {
        from: i64,
        until: i64,
    },
    /// A rest is left, or with a reason: the controller refused, and nothing
    /// opened. It may still be watered today.
    Waiting {
        delivered_s: u32,
        reason: Option<String>,
    },
    Done {
        delivered_s: u32,
        reason: Option<String>,
    },
    GivenUp {
        reason: String,
    },
}

#[derive(Clone)]
pub struct MorningPlanStore(Database);

impl MorningPlanStore {
    pub fn new(connection: impl Into<Database>) -> Self {
        Self(connection.into())
    }

    /// Save the plan of a day. False: that day has one, and it stays as it is.
    /// The scheduler asked `up_to` for this day before, and closed what an
    /// earlier day had left open.
    pub async fn create(&self, plan: MorningPlan) -> Answer<bool> {
        self.write("morning_plan.create", move |conn| {
            let tx = conn.unchecked_transaction()?;
            let made = tx.execute(
                "INSERT INTO morning_plans(date_local, created_epoch, finish_epoch)
                 VALUES (?1, ?2, ?3) ON CONFLICT(date_local) DO NOTHING",
                params![plan.date_local, plan.created_epoch, plan.finish_epoch],
            )?;
            if made == 1 {
                for s in &plan.segments {
                    tx.execute(
                        "INSERT INTO morning_segments
                            (date_local, seq, zone_slug, controller_id, cycle_index,
                             cycle_count, run_s, soak_s)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            plan.date_local,
                            s.seq,
                            s.zone_slug,
                            s.controller_id,
                            s.cycle_index,
                            s.cycle_count,
                            s.run_s,
                            s.soak_s
                        ],
                    )?;
                }
            }
            tx.commit()?;
            Ok(made == 1)
        })
        .await
    }

    /// The plan of `today` in whatever state it is, and before it the plans of
    /// earlier days that nobody closed.
    pub async fn up_to(&self, today: &str) -> Answer<Vec<MorningPlan>> {
        let today = today.to_string();
        self.on_writer("morning_plan.up_to", move |conn| read(conn, &today))
            .await
    }

    /// Write down what happened to one segment.
    pub async fn record(&self, date: &str, seq: u32, change: Change) -> Answer<()> {
        let date = date.to_string();
        self.write("morning_plan.record", move |conn| {
            let changed = match change {
                Change::Running { from, until } => conn.execute(
                    "UPDATE morning_segments
                     SET state = 'running', started_epoch = ?3, end_epoch = ?4, reason = NULL
                     WHERE date_local = ?1 AND seq = ?2",
                    params![date, seq, from, until],
                ),
                Change::Waiting {
                    delivered_s,
                    reason,
                } => conn.execute(
                    "UPDATE morning_segments
                     SET state = 'waiting', delivered_s = ?3, reason = ?4,
                         started_epoch = CASE WHEN ?4 IS NULL THEN started_epoch END,
                         end_epoch = CASE WHEN ?4 IS NULL THEN end_epoch END
                     WHERE date_local = ?1 AND seq = ?2",
                    params![date, seq, delivered_s, reason],
                ),
                Change::Done {
                    delivered_s,
                    reason,
                } => conn.execute(
                    "UPDATE morning_segments
                     SET state = 'done', delivered_s = ?3, reason = ?4
                     WHERE date_local = ?1 AND seq = ?2",
                    params![date, seq, delivered_s, reason],
                ),
                Change::GivenUp { reason } => conn.execute(
                    "UPDATE morning_segments SET state = 'given_up', reason = ?3
                     WHERE date_local = ?1 AND seq = ?2",
                    params![date, seq, reason],
                ),
            };
            changed.map(|_| ())
        })
        .await
    }

    /// The day is settled once no segment waits or runs. A plan with one that
    /// still does stays open.
    pub async fn finish(&self, date: &str) -> Answer<()> {
        let date = date.to_string();
        self.write("morning_plan.finish", move |conn| {
            conn.execute(
                "UPDATE morning_plans SET state = 'finished'
                 WHERE date_local = ?1 AND state = 'open' AND NOT EXISTS (
                     SELECT 1 FROM morning_segments
                     WHERE date_local = ?1 AND state IN ('waiting', 'running')
                 )",
                [date],
            )?;
            Ok(())
        })
        .await
    }

    /// End the plan with segments left: they are given up for `reason`.
    pub async fn close(&self, date: &str, reason: &str) -> Answer<()> {
        self.close_of(Some(date.to_string()), reason).await
    }

    /// `close` for whatever plan is open. Of which date is not asked: the clock
    /// may be wrong.
    pub async fn close_open(&self, reason: &str) -> Answer<()> {
        self.close_of(None, reason).await
    }

    async fn close_of(&self, date: Option<String>, reason: &str) -> Answer<()> {
        let reason = reason.to_string();
        self.write("morning_plan.close", move |conn| {
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "UPDATE morning_segments SET state = 'given_up', reason = ?2
                 WHERE state IN ('waiting', 'running') AND date_local IN (
                     SELECT date_local FROM morning_plans
                     WHERE state = 'open' AND (?1 IS NULL OR date_local = ?1)
                 )",
                params![date, reason],
            )?;
            tx.execute(
                "UPDATE morning_plans SET state = 'closed', note = ?2
                 WHERE state = 'open' AND (?1 IS NULL OR date_local = ?1)",
                params![date, reason],
            )?;
            tx.commit()
        })
        .await
    }

    /// Put the sentence about this morning into its place.
    pub async fn note(&self, date: &str, note: &'static str) -> Answer<()> {
        let date = date.to_string();
        self.write("morning_plan.note", move |conn| {
            conn.execute(
                "UPDATE morning_plans SET note = ?2 WHERE date_local = ?1",
                params![date, note],
            )?;
            Ok(())
        })
        .await
    }

    /// The startup stop marks a zone it found armed as one that cannot be
    /// watered today, because it cannot tell what the zone had. The plan can, so
    /// the marks of its zones say that instead. A mark that also warns of a valve
    /// that may be open keeps its words.
    ///
    /// So does the mark of a zone that had any other command since the plan was
    /// made: a Quick Run writes no run row, and the plan knows nothing of it.
    /// `own` and the zone name the commands of the plan itself.
    pub async fn explain_restart_marks(
        &self,
        plan: &MorningPlan,
        own: &str,
        mark: &'static str,
        instead: &'static str,
    ) -> Answer<()> {
        let (date, since_epoch) = (plan.date_local.clone(), plan.created_epoch);
        let own = own.to_string();
        self.write("morning_plan.explain_restart_marks", move |conn| {
            conn.execute(
                "UPDATE runs SET skip_reason = ?4
                 WHERE source = 'restart' AND status = 'skipped' AND skip_reason = ?3
                   AND start_epoch >= ?2 AND zone_slug IN (
                       SELECT zone_slug FROM morning_segments
                       WHERE date_local = ?1 AND started_epoch IS NOT NULL
                   ) AND NOT EXISTS (
                       SELECT 1 FROM watering_commands AS c
                       WHERE c.zone_slug = runs.zone_slug AND c.end_epoch >= ?2
                         AND c.session_id <> ?5 || runs.zone_slug
                   )",
                params![date, since_epoch, mark, instead, own],
            )?;
            Ok(())
        })
        .await
    }

    /// A write a valve depends on: it is on the disk when it returns.
    async fn write<T: Send + 'static>(
        &self,
        operation: &'static str,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Answer<T> {
        self.on_writer(operation, move |conn| {
            let _durable = Durable::on(conn);
            work(conn)
        })
        .await
    }

    async fn on_writer<T: Send + 'static>(
        &self,
        operation: &'static str,
        work: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Answer<T> {
        let writer = self.0.writer();
        tokio::task::spawn_blocking(move || {
            let conn = writer.blocking_lock();
            work(&conn)
        })
        .await
        .map_err(|e| Box::new(crate::diagnostics::from_error(&e, operation)))?
        .map_err(|e| Box::new(crate::diagnostics::from_error(&e, operation)))
    }
}

fn read(conn: &Connection, today: &str) -> rusqlite::Result<Vec<MorningPlan>> {
    let mut plans = conn
        .prepare(
            "SELECT date_local, created_epoch, finish_epoch, state, note FROM morning_plans
             WHERE date_local = ?1 OR (state = 'open' AND date_local < ?1)
             ORDER BY date_local",
        )?
        .query_map([today], |r| {
            Ok(MorningPlan {
                date_local: r.get(0)?,
                created_epoch: r.get(1)?,
                finish_epoch: r.get(2)?,
                state: match r.get::<_, String>(3)?.as_str() {
                    "open" => PlanState::Open,
                    "finished" => PlanState::Finished,
                    _ => PlanState::Closed,
                },
                note: r.get(4)?,
                segments: Vec::new(),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut segments = conn.prepare(
        "SELECT seq, zone_slug, controller_id, cycle_index, cycle_count, run_s, soak_s,
                state, started_epoch, end_epoch, delivered_s, reason
         FROM morning_segments WHERE date_local = ?1 ORDER BY seq",
    )?;
    for plan in &mut plans {
        plan.segments = segments
            .query_map([&plan.date_local], |r| {
                Ok(Segment {
                    seq: r.get(0)?,
                    zone_slug: r.get(1)?,
                    controller_id: r.get(2)?,
                    cycle_index: r.get(3)?,
                    cycle_count: r.get(4)?,
                    run_s: r.get(5)?,
                    soak_s: r.get(6)?,
                    state: match r.get::<_, String>(7)?.as_str() {
                        "waiting" => SegmentState::Waiting,
                        "running" => SegmentState::Running,
                        "done" => SegmentState::Done,
                        _ => SegmentState::GivenUp,
                    },
                    started_epoch: r.get(8)?,
                    end_epoch: r.get(9)?,
                    delivered_s: r.get(10)?,
                    reason: r.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    Ok(plans)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    fn segment(seq: u32, zone: &str) -> Segment {
        Segment {
            seq,
            zone_slug: zone.into(),
            controller_id: "os".into(),
            cycle_index: 0,
            cycle_count: 1,
            run_s: 600,
            soak_s: 0,
            state: SegmentState::Waiting,
            started_epoch: None,
            end_epoch: None,
            delivered_s: 0,
            reason: None,
        }
    }

    pub(crate) fn plan(date: &str, zones: &[&str]) -> MorningPlan {
        MorningPlan {
            date_local: date.into(),
            created_epoch: 1_000,
            finish_epoch: 5_000,
            state: PlanState::Open,
            note: None,
            segments: (0..).zip(zones).map(|(n, z)| segment(n, z)).collect(),
        }
    }

    /// A plan outlives the process: it is read back from the file with what
    /// happened to each segment.
    #[tokio::test]
    async fn a_plan_is_read_back_from_the_file_with_every_change() {
        let name = crate::persistence::watering_commands::new_session_id();
        let path = std::env::temp_dir().join(format!("localsky-morning-{name}.db"));
        let open = || {
            let mut conn = Connection::open(&path).unwrap();
            crate::persistence::run_migrations(&mut conn).unwrap();
            MorningPlanStore::new(Arc::new(Mutex::new(conn)))
        };
        let day = "2026-06-25";
        {
            let store = open();
            assert!(store.create(plan(day, &["a", "b", "c"])).await.unwrap());
            let running = Change::Running {
                from: 1_010,
                until: 1_610,
            };
            store.record(day, 0, running.clone()).await.unwrap();
            let done = Change::Done {
                delivered_s: 600,
                reason: None,
            };
            store.record(day, 0, done).await.unwrap();
            store.record(day, 1, running).await.unwrap();
        }
        let store = open();
        let read = store.up_to(day).await.unwrap().remove(0);
        assert_eq!(read.state, PlanState::Open);
        let states: Vec<_> = read.segments.iter().map(|s| s.state).collect();
        assert_eq!(
            states,
            [
                SegmentState::Done,
                SegmentState::Running,
                SegmentState::Waiting
            ]
        );
        assert_eq!(read.segments[0].left_s(), 0);
        assert_eq!(read.segments[1].started_epoch, Some(1_010));
        assert_eq!(read.segments[1].end_epoch, Some(1_610));

        // Not over while a segment is open.
        store.finish(day).await.unwrap();
        assert_eq!(store.up_to(day).await.unwrap()[0].state, PlanState::Open);
        store.close(day, "Rain delay").await.unwrap();
        let read = store.up_to(day).await.unwrap().remove(0);
        assert_eq!(read.state, PlanState::Closed);
        assert_eq!(read.note.as_deref(), Some("Rain delay"));
        assert_eq!(read.segments[0].state, SegmentState::Done);
        assert_eq!(read.segments[2].reason.as_deref(), Some("Rain delay"));
        drop(store);
        std::fs::remove_file(path).unwrap();
    }

    /// One plan for each day. The day after still finds what is open of it, and
    /// a stop closes that whatever the date is.
    #[tokio::test]
    async fn a_day_has_one_plan_and_a_stop_closes_every_open_one() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut conn).unwrap();
        let store = MorningPlanStore::new(Arc::new(Mutex::new(conn)));
        assert!(store.create(plan("2026-06-23", &["a"])).await.unwrap());
        store.close("2026-06-23", "Rain delay").await.unwrap();
        assert!(store.create(plan("2026-06-24", &["a"])).await.unwrap());
        assert!(store.create(plan("2026-06-25", &["a"])).await.unwrap());
        assert!(
            !store.create(plan("2026-06-25", &["b"])).await.unwrap(),
            "the second plan of a day is not taken"
        );
        let plans = store.up_to("2026-06-25").await.unwrap();
        assert_eq!(plans.len(), 2, "both are still open: {plans:?}");
        assert_eq!(plans[1].segments[0].zone_slug, "a");

        store.close_open("Stopped").await.unwrap();
        for (day, note) in [
            ("2026-06-23", "Rain delay"),
            ("2026-06-24", "Stopped"),
            ("2026-06-25", "Stopped"),
        ] {
            let plan = store.up_to(day).await.unwrap().remove(0);
            assert_eq!(plan.state, PlanState::Closed, "{day}");
            assert_eq!(plan.note.as_deref(), Some(note), "{day}");
            assert_eq!(plan.segments[0].reason.as_deref(), Some(note), "{day}");
        }
    }
}
