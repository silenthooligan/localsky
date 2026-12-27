// Runs a controller made while LocalSky was not watching it, read back from
// the controller's own record: started in the vendor's app while LocalSky was
// stopped, or cut off from the controller. The observer beside this file writes
// down what it sees; this fills what it could not see.
//
// One question per gap, to controllers that keep a record (`history_query`), and
// never more than `MOST_A_DAY`: a vendor allows so many requests a day, and the
// request that stops a zone is one of them.
// It only reads: nothing here opens or closes a valve, and no recorded row is
// changed. `controller_watch` in the database holds until when each controller
// was watched, because a gap that begins with a crash has nobody left to note
// its beginning.

use crate::controllers::registry::ControllerRegistry;
use crate::model::IrrigationSnapshot;
use crate::persistence::runs::{NewRun, RunsStore};
use crate::ports::irrigation_controller::RunRecord;
use std::collections::HashMap;

/// Never ask for more than this.
const LOOK_BACK_S: i64 = 7 * 86_400;
/// Ask this much earlier than the gap begins, for the start of a run that
/// ended inside it. No controller here runs a zone longer in one go.
const LEAD_S: i64 = 3 * 3_600;
/// Silence shorter than this, or than three readings, is no gap: a request that
/// failed once, a restart.
const SHORTEST_GAP_S: i64 = 300;
/// Ask this long after the controller answers again: a vendor's record is
/// written a little later than the valve moves, and LocalSky closes every
/// valve when it starts.
const SETTLE_S: i64 = 60;
/// Ask again after a refused question, and after twice as long each time it is
/// refused again, up to `LONGEST_RETRY_S`.
const RETRY_S: i64 = 1_800;
const LONGEST_RETRY_S: i64 = 6 * 3_600;
/// The most questions to one controller in any 24 hours, over all restarts and
/// for whatever reason. A question left over is asked when there is room again.
const MOST_A_DAY: usize = 12;
/// How often the moment goes to the database.
const SAVE_EVERY_S: i64 = 60;

/// The origin of a row this file writes, in `runs.source`.
pub const SOURCE: &str = "controller_history";
const NOT_RUNNING: &str = "while LocalSky was not running";
const NOT_REACHED: &str = "while LocalSky could not reach it";

struct Gap {
    from: i64,
    until: i64,
    ask_at: i64,
    /// How long to wait if the next question is refused.
    retry_s: i64,
    /// Why nobody watched, in the words History shows.
    why: &'static str,
}

impl Gap {
    fn new(from: i64, now: i64, why: &'static str) -> Self {
        Self {
            from,
            until: now,
            ask_at: now + SETTLE_S,
            retry_s: RETRY_S,
            why,
        }
    }
}

struct Watch {
    /// The newest reading of the controller that said whether its zones run.
    seen: i64,
    saved: i64,
    gap: Option<Gap>,
}

/// What is known about each controller since this start.
#[derive(Default)]
pub struct ReadBack {
    watches: HashMap<String, Watch>,
}

impl ReadBack {
    /// One look at a stored snapshot. `running_since` holds the zones the
    /// observer sees running and since when. Returns how many runs were added.
    pub async fn observe(
        &mut self,
        store: &RunsStore,
        snapshot: &IrrigationSnapshot,
        controllers: &ControllerRegistry,
        running_since: &HashMap<String, i64>,
    ) -> usize {
        let now = snapshot.last_refresh_epoch;
        let mut added = 0;
        for (id, controller) in controllers.all() {
            if !controller.supports().history_query || controller.simulated() {
                continue;
            }
            let Some(seen) = last_seen(snapshot, &id) else {
                continue;
            };
            let poll_s = i64::from(controller.status_poll_interval_s().unwrap_or(0));
            let shortest_gap_s = SHORTEST_GAP_S.max(3 * poll_s);
            let watch = match self.watches.get_mut(&id) {
                Some(watch) => {
                    if seen - watch.seen >= shortest_gap_s {
                        match watch.gap.as_mut() {
                            // One question for both, and no earlier for the
                            // second gap: the wait after a refusal holds.
                            Some(gap) => {
                                gap.until = now;
                                gap.ask_at = gap.ask_at.max(now + SETTLE_S);
                            }
                            None => watch.gap = Some(Gap::new(watch.seen, now, NOT_REACHED)),
                        }
                    }
                    watch.seen = watch.seen.max(seen);
                    watch
                }
                None => {
                    let before = match store.watched_until(&id).await {
                        Ok(before) => before,
                        Err(e) => {
                            tracing::warn!(controller = %id, error = %e, "the last watched moment could not be read");
                            continue;
                        }
                    };
                    // Never seen before: there is no gap, watching begins.
                    let gap = before
                        .filter(|from| seen - from >= shortest_gap_s)
                        .map(|from| Gap::new(from, now, NOT_RUNNING));
                    self.watches.entry(id.clone()).or_insert(Watch {
                        seen,
                        saved: 0,
                        gap,
                    })
                }
            };

            if let Some(gap) = watch.gap.as_mut().filter(|g| now >= g.ask_at) {
                let since = (gap.from - LEAD_S).max(now - LOOK_BACK_S);
                // Counted before it is asked, or a stop in between forgets it.
                // What cannot be counted is not asked.
                let answer = match store.count_question(&id, gap.from, now, MOST_A_DAY).await {
                    Ok(None) => controller
                        .run_history(since)
                        .await
                        .map_err(|e| e.to_string()),
                    Ok(Some(free_at)) => {
                        tracing::info!(
                            controller = %id,
                            next_in_s = free_at - now,
                            "asked for the controller's own record as often as a day allows; asking again later"
                        );
                        gap.ask_at = free_at;
                        continue;
                    }
                    Err(e) => Err(e.to_string()),
                };
                let result = match answer {
                    Ok(records) => {
                        let note = records
                            .first()
                            .map(|r| format!("recorded by {} {}", r.source, gap.why))
                            .unwrap_or_default();
                        let runs = missed(&id, records, gap, snapshot, running_since);
                        store
                            .insert_read_back(runs, note)
                            .await
                            .map_err(|e| e.to_string())
                    }
                    Err(e) => Err(e),
                };
                match result {
                    Ok(n) => {
                        tracing::info!(
                            controller = %id,
                            from = gap.from,
                            until = gap.until,
                            added = n,
                            "read the controller's own record for the time LocalSky did not watch it"
                        );
                        added += n;
                        watch.gap = None;
                    }
                    Err(error) => {
                        tracing::warn!(
                            controller = %id,
                            %error,
                            retry_in_s = gap.retry_s,
                            "the controller's own record could not be read; asking again later"
                        );
                        gap.ask_at = now + gap.retry_s;
                        gap.retry_s = (2 * gap.retry_s).min(LONGEST_RETRY_S);
                    }
                }
            }

            // The moment stands still while a gap is open: a restart before the
            // answer has to find where it began.
            if watch.gap.is_none() && watch.seen - watch.saved >= SAVE_EVERY_S {
                match store.set_watched_until(&id, watch.seen).await {
                    Ok(()) => watch.saved = watch.seen,
                    Err(e) => {
                        tracing::warn!(controller = %id, error = %e, "the last watched moment could not be saved")
                    }
                }
            }
        }
        added
    }
}

/// When this controller last said whether one of its zones runs. A controller
/// that does not answer leaves its zones unknown.
fn last_seen(snapshot: &IrrigationSnapshot, controller_id: &str) -> Option<i64> {
    let now = snapshot.last_refresh_epoch;
    snapshot
        .zones
        .iter()
        .filter(|z| z.running_known && z.controller_id.as_deref() == Some(controller_id))
        .map(|z| z.running_observed_epoch.unwrap_or(now).min(now))
        .max()
}

/// The records that are runs of the gap, as rows for the run history. Whether a
/// run is recorded already is for the store to say, in the same transaction.
fn missed(
    controller_id: &str,
    records: Vec<RunRecord>,
    gap: &Gap,
    snapshot: &IrrigationSnapshot,
    running_since: &HashMap<String, i64>,
) -> Vec<(NewRun, Option<f64>)> {
    let same = |a: &str, b: &str| a.replace('-', "_") == b.replace('-', "_");
    records
        .into_iter()
        .filter_map(|r| {
            let zone = snapshot
                .zones
                .iter()
                .find(|z| same(&z.slug, &r.zone_slug))?;
            let (end, seconds) = (r.end_epoch?, r.duration_s.filter(|s| *s > 0)?);
            if end <= gap.from || r.start_epoch >= gap.until {
                return None;
            }
            // The observer has this run open and writes it when it ends.
            if running_since
                .get(&zone.slug)
                .is_some_and(|since| end >= *since)
            {
                return None;
            }
            let applied_mm = zone
                .throughput_mm_hr
                .map(|rate| rate * f64::from(seconds) / 3600.0);
            Some((
                NewRun {
                    session_id: None,
                    zone_slug: zone.slug.clone(),
                    start_epoch: r.start_epoch,
                    source: SOURCE.to_string(),
                    controller_id: controller_id.to_string(),
                    planned_duration_s: seconds,
                    skip_reason: None,
                    et0_mm: None,
                    etc_mm: None,
                    cycle_index: None,
                    cycle_count: None,
                },
                applied_mm,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::RachioConfig;
    use crate::controllers::rachio::Rachio;
    use crate::model::ZoneState;
    use crate::persistence::RunRow;
    use crate::run_history::IngestState;
    use rusqlite::Connection;
    use serde_json::{json, Value};
    use std::ops::Range;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::sync::Mutex;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    const HOUR: i64 = 3_600;

    /// LocalSky with its database, its zones "front" and "back" and a pretend
    /// Rachio. `start` is a new process on the same database.
    struct Yard {
        _rachio: MockServer,
        /// What the event list answers, and how often it was asked.
        answer: Arc<std::sync::Mutex<ResponseTemplate>>,
        asked: Arc<AtomicUsize>,
        db: Arc<Mutex<Connection>>,
        controllers: ControllerRegistry,
        ingest: IngestState,
    }

    impl Yard {
        async fn new() -> Self {
            let rachio = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/device/device-0001"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "zones": [
                        { "id": "uuid-front", "zoneNumber": 1, "name": "Front" },
                        { "id": "uuid-back", "zoneNumber": 2, "name": "Back" },
                    ]
                })))
                .mount(&rachio)
                .await;
            let answer = Arc::new(std::sync::Mutex::new(ResponseTemplate::new(200)));
            let asked = Arc::new(AtomicUsize::new(0));
            let (reply, count) = (answer.clone(), asked.clone());
            Mock::given(method("GET"))
                .and(path("/device/device-0001/event"))
                .respond_with(move |_: &Request| {
                    count.fetch_add(1, Ordering::SeqCst);
                    reply.lock().unwrap().clone()
                })
                .mount(&rachio)
                .await;
            let mut db = Connection::open_in_memory().unwrap();
            crate::persistence::run_migrations(&mut db).unwrap();
            let controllers = ControllerRegistry::new();
            let config = RachioConfig {
                api_token: "example-api-token".into(),
                device_id: "device-0001".into(),
                zone_uuid_map: [("front", "uuid-front"), ("back", "uuid-back")]
                    .map(|(slug, uuid)| (slug.to_string(), uuid.to_string()))
                    .into(),
                // As often as LocalSky allows, so that a gap is as short as
                // it can be.
                poll_interval_s: Some(60),
                base_url: Some(rachio.uri()),
            };
            controllers.set(vec![(
                Arc::new(Rachio::new("rachio", config).unwrap()),
                true,
            )]);
            Self {
                _rachio: rachio,
                answer,
                asked,
                db: Arc::new(Mutex::new(db)),
                controllers,
                ingest: IngestState::new(),
            }
        }

        fn start(&mut self) {
            self.ingest = IngestState::new();
        }

        fn store(&self) -> RunsStore {
            RunsStore::new(self.db.clone())
        }

        /// What the event list answers from now on.
        fn answers(&self, answer: ResponseTemplate) {
            *self.answer.lock().unwrap() = answer;
        }

        /// How often the event list was asked, refused or not.
        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }

        /// One pass of the refresher at `at`, after a reading taken at `seen`.
        async fn pass(&mut self, at: i64, seen: i64, front_runs: bool) -> usize {
            let zone = |slug: &str, running| ZoneState {
                slug: slug.into(),
                running,
                running_known: true,
                running_observed_epoch: Some(seen),
                controller_id: Some("rachio".into()),
                throughput_mm_hr: Some(30.0),
                ..Default::default()
            };
            let snapshot = IrrigationSnapshot {
                last_refresh_epoch: at,
                zones: vec![zone("front", front_runs), zone("back", false)],
                ..Default::default()
            };
            self.ingest
                .observe(&self.db, &snapshot, &Default::default())
                .await;
            self.ingest
                .read_back(&self.db, &snapshot, &self.controllers)
                .await
        }

        /// The refresher over `seconds` after `epoch`, a pass every ten. At
        /// each second `reading` says from which second the newest reading is,
        /// None while LocalSky is not running. Gives the seconds at which the
        /// event list was asked.
        async fn play(
            &mut self,
            epoch: i64,
            seconds: Range<i64>,
            reading: impl Fn(i64) -> Option<i64>,
        ) -> Vec<i64> {
            let before = self.asked();
            let mut asked = Vec::new();
            let mut running = true;
            for second in seconds.step_by(10) {
                let Some(seen) = reading(second) else {
                    running = false;
                    continue;
                };
                if !running {
                    self.start();
                    running = true;
                }
                self.pass(epoch + second, epoch + seen, false).await;
                asked.resize(self.asked() - before, second);
            }
            asked
        }

        async fn rows(&self) -> Vec<RunRow> {
            self.store().window(0, i64::MAX).await.unwrap()
        }
    }

    /// A reading every minute.
    fn steady(second: i64) -> Option<i64> {
        Some(second - second % 60)
    }

    /// Events as Rachio's list gives them (see the samples in
    /// `controllers::rachio`): a start, and an end after `seconds`.
    fn run(zone: &str, start: i64, seconds: i64, end: &str) -> [Value; 2] {
        let event = |at: i64, sub_type: &str, said: &str| {
            json!({
                "type": "ZONE_STATUS",
                "subType": sub_type,
                "eventDate": at * 1000,
                "summary": format!("{zone} {said} watering at 05:00 AM (EDT)."),
            })
        };
        [
            event(start, "ZONE_STARTED", "began"),
            event(
                start + seconds,
                &format!("ZONE_{}", end.to_uppercase()),
                end,
            ),
        ]
    }

    fn recorded(start_epoch: i64, seconds: u32) -> NewRun {
        NewRun {
            session_id: None,
            zone_slug: "front".into(),
            start_epoch,
            source: "ha_refresher".into(),
            controller_id: "rachio".into(),
            planned_duration_s: seconds,
            skip_reason: None,
            et0_mm: None,
            etc_mm: None,
            cycle_index: None,
            cycle_count: None,
        }
    }

    #[tokio::test]
    async fn runs_made_while_localsky_was_stopped_are_added_once() {
        let mut yard = Yard::new().await;
        let now = chrono::Utc::now().timestamp();
        let stopped = now - 6 * HOUR;
        yard.store()
            .set_watched_until("rachio", stopped)
            .await
            .unwrap();
        // LocalSky saw the first minutes of this one, and wrote them down.
        yard.store()
            .insert_completed(recorded(stopped - 300, 290), stopped - 10, 290, None)
            .await
            .unwrap();
        let mut events: Vec<Value> = [
            // Over before LocalSky stopped: not this gap's business.
            run("Back", stopped - 2 * HOUR, 600, "completed"),
            run("Front", stopped - 305, 900, "completed"),
            // Stopped after 4 minutes.
            run("Front", now - 5 * HOUR, 240, "stopped"),
            run("Back", now - 4 * HOUR, 1_200, "completed"),
        ]
        .concat();
        events.push(json!({ "type": "ZONE_STATUS", "summary": 7 }));
        yard.answers(ResponseTemplate::new(200).set_body_json(events));

        // Not at the first answer, then once.
        assert_eq!(yard.pass(now, now, false).await, 0);
        assert_eq!(yard.asked(), 0);
        assert_eq!(yard.pass(now + SETTLE_S, now, false).await, 2);
        assert_eq!(yard.pass(now + 2 * SETTLE_S, now, false).await, 0);
        assert_eq!(yard.asked(), 1);

        let rows = yard.rows().await;
        let read: Vec<_> = rows
            .iter()
            .filter(|r| r.source == SOURCE)
            .map(|r| (r.zone_slug.as_str(), r.start_epoch, r.duration_s))
            .collect();
        assert_eq!(
            read,
            [
                ("front", now - 5 * HOUR, Some(240)),
                ("back", now - 4 * HOUR, Some(1_200)),
            ]
        );
        assert_eq!(rows.len(), 3, "{rows:?}");
        let last = rows.last().unwrap();
        assert_eq!(
            last.note.as_deref(),
            Some("recorded by Rachio while LocalSky was not running")
        );
        assert_eq!(last.controller_id, "rachio");
        assert_eq!(last.applied_mm, Some(10.0));

        // It is water for everything that asks when and how much.
        let evidence =
            crate::refresher::evidence::build_zone_run_evidence(&rows, now - 7 * 24 * HOUR, now);
        assert_eq!(evidence["back"].last_run_epoch, now - 4 * HOUR + 1_200);
        assert_eq!(evidence["back"].applied_open_s, 1_200);

        // The next start begins at the new moment and asks for nothing older.
        assert_eq!(
            yard.store().watched_until("rachio").await.unwrap(),
            Some(now)
        );
    }

    #[tokio::test]
    async fn runs_made_while_the_controller_was_out_of_reach_are_added() {
        let mut yard = Yard::new().await;
        let now = chrono::Utc::now().timestamp();
        let lost = now - HOUR;
        // The first time LocalSky sees this controller: nothing to ask for.
        assert_eq!(
            yard.pass(lost - 2 * SETTLE_S, lost - 2 * SETTLE_S, false)
                .await,
            0
        );
        assert_eq!(yard.pass(lost, lost, false).await, 0);
        // The adapter repeats its last reading for an hour.
        assert_eq!(yard.pass(lost + 600, lost, false).await, 0);
        let events: Vec<Value> = [
            run("Back", lost + 700, 600, "completed"),
            // Runs since shortly before the answer: the observer has it.
            run("Front", now - 100, 130, "completed"),
        ]
        .concat();
        yard.answers(ResponseTemplate::new(200).set_body_json(events));
        assert_eq!(yard.pass(now, now, true).await, 0);
        assert_eq!(yard.pass(now + SETTLE_S, now + SETTLE_S, true).await, 1);

        let rows = yard.rows().await;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            rows[0].note.as_deref(),
            Some("recorded by Rachio while LocalSky could not reach it")
        );
        // The run that was going is the observer's, once.
        yard.pass(now + SETTLE_S + 10, now + SETTLE_S + 10, false)
            .await;
        let rows = yard.rows().await;
        let front: Vec<_> = rows.iter().filter(|r| r.zone_slug == "front").collect();
        assert_eq!(front.len(), 1, "{rows:?}");
        assert_eq!(front[0].source, "ha_refresher");
        assert_eq!(yard.asked(), 1);
    }

    #[tokio::test]
    async fn a_refused_question_is_asked_again_and_survives_a_restart() {
        let mut yard = Yard::new().await;
        let now = chrono::Utc::now().timestamp();
        let stopped = now - 6 * HOUR;
        yard.store()
            .set_watched_until("rachio", stopped)
            .await
            .unwrap();
        yard.answers(ResponseTemplate::new(429));
        // Half an hour later, once, and not with every pass.
        let asked = yard.play(now, 0..RETRY_S + 600, steady).await;
        assert_eq!(asked, [SETTLE_S, SETTLE_S + RETRY_S]);
        assert_eq!(
            yard.store().watched_until("rachio").await.unwrap(),
            Some(stopped),
            "the gap is still open"
        );

        yard.start();
        let events = run("Back", now - 4 * HOUR, 600, "completed");
        yard.answers(ResponseTemplate::new(200).set_body_json(events));
        let back = now + RETRY_S + 900;
        yard.pass(back, back, false).await;
        assert_eq!(yard.pass(back + SETTLE_S, back, false).await, 1);
        assert_eq!(yard.asked(), 3);
    }

    #[tokio::test]
    async fn a_start_after_a_short_absence_asks_nothing() {
        for (away, questions) in [(SHORTEST_GAP_S - 1, 0), (SHORTEST_GAP_S, 1)] {
            let mut yard = Yard::new().await;
            let now = chrono::Utc::now().timestamp();
            yard.store()
                .set_watched_until("rachio", now - away)
                .await
                .unwrap();
            let asked = yard.play(now, 0..600, steady).await;
            assert_eq!(asked.len(), questions, "away for {away} seconds");
        }
    }

    #[tokio::test]
    async fn the_wait_after_a_refusal_grows_and_a_new_gap_does_not_shorten_it() {
        /// No reading for ten minutes from `lost` on.
        fn dropping_at(lost: i64) -> impl Fn(i64) -> Option<i64> {
            move |t| {
                if (lost..lost + 600).contains(&t) {
                    Some(lost)
                } else {
                    steady(t)
                }
            }
        }
        let mut yard = Yard::new().await;
        let now = chrono::Utc::now().timestamp();
        yard.store()
            .set_watched_until("rachio", now - 6 * HOUR)
            .await
            .unwrap();
        // After 30 minutes, an hour and two hours, also with a gap in between.
        yard.answers(ResponseTemplate::new(429));
        let asked = yard.play(now, 0..12_000, dropping_at(6_000)).await;
        assert_eq!(asked, [60, 1_860, 5_460]);
        yard.answers(ResponseTemplate::new(200));
        let asked = yard.play(now, 12_000..13_200, steady).await;
        assert_eq!(asked, [12_660]);
        // After an answer the next gap begins with 30 minutes again.
        yard.answers(ResponseTemplate::new(429));
        let asked = yard.play(now, 13_200..16_000, dropping_at(13_200)).await;
        assert_eq!(asked, [13_860, 15_660]);
    }

    #[tokio::test]
    async fn a_restart_does_not_forget_how_often_it_asked_that_day() {
        let mut yard = Yard::new().await;
        let now = chrono::Utc::now().timestamp();
        yard.store()
            .set_watched_until("rachio", now - 6 * HOUR)
            .await
            .unwrap();
        // A start every ten minutes that lives for less than two: each one was
        // away long enough to ask.
        let asked = yard
            .play(now, 0..87_100, |t| steady(t).filter(|_| t % 600 < 100))
            .await;
        let mut expected: Vec<i64> = (0..12).map(|start| start * 600 + 60).collect();
        // The next when the first is a day old, then when the second is.
        expected.extend([86_460, 87_060]);
        assert_eq!(asked, expected);
    }

    /// The days on which LocalSky would ask most often. With a question for
    /// every gap, and one every half hour after a refusal, they would hold 1,
    /// 251, 251, 48 and 576.
    #[tokio::test]
    async fn no_day_holds_more_than_twelve_questions() {
        /// Each reading comes 5 to 6.5 minutes after the one before it.
        fn dropping(t: i64) -> Option<i64> {
            let into = t % 1_380;
            let last = [990, 630, 300, 0].into_iter().find(|at| *at <= into)?;
            Some(t - into + last)
        }
        /// A start every 150 seconds that lives for a minute and a half.
        fn restarting(t: i64) -> Option<i64> {
            steady(t).filter(|_| t % 150 < 90)
        }
        async fn day(status: u16, away: i64, reading: fn(i64) -> Option<i64>) -> usize {
            let mut yard = Yard::new().await;
            let now = chrono::Utc::now().timestamp();
            yard.store()
                .set_watched_until("rachio", now - away)
                .await
                .unwrap();
            yard.answers(ResponseTemplate::new(status));
            yard.play(now, 0..86_400, reading).await.len()
        }
        let questions = [
            ("steady", day(200, 60, steady).await),
            ("status dropping", day(200, 60, dropping).await),
            ("status dropping, refused", day(429, 60, dropping).await),
            ("steady, refused", day(429, 6 * HOUR, steady).await),
            ("restarting", day(200, 60, restarting).await),
        ];
        assert_eq!(
            questions,
            [
                ("steady", 0),
                ("status dropping", 12),
                ("status dropping, refused", 7),
                ("steady, refused", 7),
                ("restarting", 0),
            ]
        );
    }
}
