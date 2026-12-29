//! A morning LocalSky stops in, from its first command to what the next start
//! makes of it. Every start runs the loop of the scheduler itself, on the
//! paused clock; the valves are a recorder.

use super::*;
use crate::controllers::reaper::{boot_reconcile_audited, RESTART_UNKNOWN_DURATION_REASON};
use crate::controllers::restart::{RestartHold, Waiting};
use crate::engine::clock::CivilDay;
use crate::engine::dispatch_window::{PlannedWindow, WindowKind};
use crate::failure::{Failure, FailureCode};
use crate::model::{IrrigationSnapshot, ZoneMath, ZoneState};
use crate::persistence::morning_plan::tests::plan as stored_plan;
use std::ops::Range;
use std::sync::atomic::AtomicI64;

/// The start of the morning: noon where the tests run. At one fixed moment it is
/// late in the evening somewhere, and the hours of the morning are on two days.
fn began() -> i64 {
    let day = NaiveDate::from_ymd_opt(2026, 6, 25).unwrap();
    let (midnight, _) = crate::timeutil::local_day_bounds_utc(day).unwrap();
    midnight.timestamp() + 12 * 3600
}

/// Front takes two runs of 900 s with 1800 s of soak between them, or three;
/// back takes one run. One zone after the other.
struct Morning {
    rec: Arc<TimedRecorder>,
    registry: ControllerRegistry,
    db: Arc<tokio::sync::Mutex<rusqlite::Connection>>,
    runs: RunsStore,
    policy: Arc<arc_swap::ArcSwap<WateringPolicy>>,
    snapshots: Arc<IrrigationStore>,
    zones: Vec<ZoneState>,
    day: NaiveDate,
    /// When its window opens.
    window: i64,
    /// What the clock of LocalSky is wrong by.
    clock_off_s: Arc<AtomicI64>,
    /// The deadlines and owed stops of the start that runs.
    ledger: arc_swap::ArcSwapOption<ActiveRunsStore>,
}

fn unchanged(_: &mut IrrigationSnapshot) {}

impl Morning {
    fn with(mut rec: Arc<TimedRecorder>, zones: Vec<ZoneState>) -> Self {
        Arc::get_mut(&mut rec).unwrap().epoch0 = began();
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        run_migrations(&mut connection).unwrap();
        let db = Arc::new(tokio::sync::Mutex::new(connection));
        let policy = WateringPolicy::from_config(&cycle_soak_cfg(&["front", "back"], 5, false));
        Self {
            registry: registry_with(&rec),
            rec,
            runs: RunsStore::new(db.clone()),
            db,
            policy: Arc::new(arc_swap::ArcSwap::from_pointee(policy)),
            snapshots: Arc::new(IrrigationStore::new()),
            zones,
            day: crate::timeutil::local_date(began()).unwrap(),
            window: began(),
            clock_off_s: Arc::default(),
            ledger: arc_swap::ArcSwapOption::empty(),
        }
    }

    fn of(zones: Vec<ZoneState>) -> Self {
        Self::with(TimedRecorder::ok("os_main"), zones)
    }

    /// Another controller, on the same clock.
    fn another(&self, mut rec: Arc<TimedRecorder>) -> Arc<TimedRecorder> {
        let up_s = self.rec.created.elapsed().as_secs() as i64;
        Arc::get_mut(&mut rec).unwrap().epoch0 = began() + up_s;
        rec
    }

    /// Another controller takes the place of the first one.
    fn replace(&mut self, rec: Arc<TimedRecorder>) -> Arc<TimedRecorder> {
        let rec = self.another(rec);
        self.registry = registry_with(&rec);
        rec
    }

    /// What the runner does about a save that changes the controller. Nothing
    /// starts until the change is in use: the old one owes no stop and confirms
    /// one more, and `new` owes the stop of a start. Here nobody settles the
    /// deadlines, so this does not wait for them.
    async fn change_over(&self, new: Option<&Arc<TimedRecorder>>) {
        let ledger = self.ledger.load_full().unwrap();
        self.settings_wait(true);
        while owes_stop(Some(&ledger), "os_main") {
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
        let (id, now) = ("os_main".to_string(), self.clock().epoch());
        let books = Dispatcher::new(self.registry.zone_locks(), Some(&self.runs), Some(&ledger));
        let old = self.registry.get(&id).unwrap();
        books.stop_controller(id.clone(), old, now).await.1.unwrap();
        let mut put_in: Vec<(String, Arc<dyn IrrigationController>)> = Vec::new();
        if let Some(new) = new {
            let new: Arc<dyn IrrigationController> = new.clone();
            ledger.owe_stop(&id, now);
            put_in.push((id.clone(), new));
        }
        self.registry.replace(&[id], put_in, None);
        self.settings_wait(false);
    }

    /// Saved settings begin or end to hold the yard.
    fn settings_wait(&self, wait: bool) {
        let change = || Waiting {
            text: "A sprinkler controller was changed.".into(),
            holds_watering: true,
            needs_restart: false,
        };
        let hold = self.registry.restart_hold();
        hold.set_controllers(wait.then(change), self.clock().epoch());
    }

    /// Wait until `s` seconds after the first command.
    async fn until(&self, s: u64) {
        tokio::time::sleep_until(self.rec.created + Duration::from_secs(s)).await;
    }

    fn clock(&self) -> Clock {
        let (created, off) = (self.rec.created, self.clock_off_s.clone());
        Clock(Arc::new(move || {
            at(began() + created.elapsed().as_secs() as i64 + off.load(Ordering::SeqCst))
        }))
    }

    /// What the refresher reads now.
    fn refresh(&self, change: &impl Fn(&mut IrrigationSnapshot)) {
        let mut snap = snap_with(self.zones.clone());
        snap.last_refresh_epoch = self.clock().epoch();
        snap.today_window = Some(PlannedWindow {
            day: CivilDay::from_naive(self.day),
            start: self.window,
            finish: self.latest() - CATCH_UP_GRACE_S,
            kind: WindowKind::PostSunrise,
            min_temp_f: None,
        });
        change(&mut snap);
        self.snapshots.store(snap);
    }

    /// One start of LocalSky, cut off when `meanwhile` is over. It closes every
    /// valve first. Then the scheduler runs its loop, and beside it the readings
    /// come in and the valve check asks for a stop that is still owed.
    async fn start<T>(
        &self,
        change: impl Fn(&mut IrrigationSnapshot),
        meanwhile: impl std::future::Future<Output = T>,
    ) -> T {
        let clock = self.clock();
        let ledger = ActiveRunsStore::new(self.db.clone());
        self.ledger.store(Some(Arc::new(ledger.clone())));
        let (registry, runs) = (&self.registry, Some(&self.runs));
        boot_reconcile_audited(registry, Some(&ledger), runs, clock.epoch()).await;
        self.refresh(&change);
        let beside = async {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                self.refresh(&change);
                let now = clock.epoch();
                let dispatcher = Dispatcher::new(registry.zone_locks(), runs, Some(&ledger));
                for controller in registry.ids().iter().filter_map(|id| registry.get(id)) {
                    if ledger.owed_stop_to_retry(controller.id(), now).is_some() {
                        dispatcher.retry_owed_stop(&controller, now).await;
                    }
                }
            }
        };
        dispatch_gate::isolated(async {
            let scheduler = Scheduler {
                irrigation_store: self.snapshots.clone(),
                watering_policy: self.policy.clone(),
                controllers: registry.clone(),
                runs: runs.cloned(),
                active_runs: Some(ledger.clone()),
                location: (30.0, 0.0),
                push: None,
                dry_run: false,
                clock: clock.clone(),
                began: tokio::time::Instant::now(),
                seen: Seen::from_now(),
            };
            let beat = Tasks::new().watch("smart_morning", STALE_AFTER);
            tokio::select! {
                biased;
                out = meanwhile => out,
                () = beside => panic!("the readings ended"),
                () = scheduler.rounds(beat) => panic!("the scheduler ended"),
            }
        })
        .await
    }

    /// LocalSky runs for this span of the morning.
    async fn up(&self, span: Range<u64>, change: impl Fn(&mut IrrigationSnapshot)) {
        self.until(span.start).await;
        self.start(change, self.until(span.end)).await;
    }

    /// A person's stop, as the API carries it out.
    async fn stop(&self) {
        dispatch_gate::request_stop();
        assert_eq!(call_off(Some(&self.runs)).await, None, "it was saved");
    }

    /// The end of the hours of this morning.
    fn latest(&self) -> i64 {
        let agronomy = &self.policy.load().zone_agronomy;
        let whole_s = sequence_wall_seconds(agronomy, &self.zones, 5, false, 1);
        self.window + whole_s as i64 + CATCH_UP_GRACE_S
    }

    /// Every command so far: zone, seconds, and when it went out.
    fn commands(&self) -> Vec<(String, u32, u64)> {
        self.rec.timeline(self.rec.created)
    }

    async fn plan(&self) -> MorningPlan {
        let store = self.runs.morning_plans();
        let mut plans = store.up_to(&self.day.to_string()).await.unwrap();
        assert_eq!(plans.len(), 1, "one plan for one morning");
        plans.remove(0)
    }

    /// The zones History says were left out, by name, and why.
    async fn left_out(&self) -> Vec<(String, String)> {
        let rows = self.runs.window(WIDE.0, WIDE.1).await.unwrap();
        let mut left: Vec<_> = rows
            .into_iter()
            .filter(|r| r.source == "smart_morning" && r.status == "skipped")
            .map(|r| (r.zone_slug, r.skip_reason.unwrap()))
            .collect();
        left.sort();
        left
    }

    /// The sentence the Irrigation page shows for this morning.
    async fn told(&self) -> Option<String> {
        let days = self.runs.daily().window(WIDE.0, WIDE.1).await.unwrap();
        days[0].note.clone()
    }

    async fn sql(&self, statement: &str) {
        self.db.lock().await.execute_batch(statement).unwrap();
    }
}

fn command(zone: &str, seconds: u32, at_s: u64) -> (String, u32, u64) {
    (zone.to_string(), seconds, at_s)
}

fn states(plan: &MorningPlan) -> Vec<(SegmentState, u32)> {
    let segments = plan.segments.iter();
    segments.map(|s| (s.state, s.delivered_s)).collect()
}

fn front_and_back() -> Vec<ZoneState> {
    vec![zone_secs("front", 1800, None), zone_secs("back", 600, None)]
}

const DONE: SegmentState = SegmentState::Done;
const LEFT: SegmentState = SegmentState::GivenUp;

/// Stopped in the soak after the first run: the second one runs when the soak
/// is over, and the first does not run again.
#[tokio::test(start_paused = true)]
async fn a_restart_between_two_runs_waters_the_second_one() {
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    morning.up(0..1000, unchanged).await;
    assert_eq!(morning.plan().await.state, PlanState::Open);
    morning.up(1200..4000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("front", 900, 2700)]
    );
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Finished);
    assert_eq!(states(&plan), [(DONE, 900), (DONE, 900)]);
    let told = morning.told().await.unwrap();
    assert!(told.contains("went on with what was still owed"), "{told}");
    assert!(morning.left_out().await.is_empty());
}

/// The same between two zones: what the first one had is not asked again.
#[tokio::test(start_paused = true)]
async fn a_restart_between_two_zones_waters_the_second_one() {
    let zones = vec![zone_secs("front", 600, None), zone_secs("back", 600, None)];
    let morning = Morning::of(zones);
    morning.up(0..601, unchanged).await;
    morning.up(700..2000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [command("front", 600, 0), command("back", 600, 700)]
    );
    assert_eq!(morning.plan().await.state, PlanState::Finished);
}

/// Stopped in the middle of a run that nobody recorded: it counts as watered in
/// full, and the zone gets the runs after it. Never more than its plan.
#[tokio::test(start_paused = true)]
async fn an_unrecorded_run_counts_in_full_and_the_next_one_still_runs() {
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    morning.up(0..400, unchanged).await;
    morning.up(500..4000, unchanged).await;
    assert_eq!(
        morning.commands(),
        // The soak counts from the moment the start closed the valve.
        [command("front", 900, 0), command("front", 900, 2300)]
    );
    let plan = morning.plan().await;
    assert_eq!(states(&plan), [(DONE, 900), (DONE, 900)]);
    let why = plan.segments[0].reason.as_deref().unwrap();
    assert!(why.contains("counts as watered in full"), "{why}");
    // The mark of the startup stop no longer says that the zone cannot be
    // watered today.
    let rows = morning.runs.window(WIDE.0, WIDE.1).await.unwrap();
    let mark = rows.iter().find(|r| r.source == "restart").unwrap();
    assert!(!restart_duration_hold(mark), "{:?}", mark.skip_reason);
}

/// Stopped in the middle of a run with a record of its own: the zone gets the
/// rest of it, then its other run, and in all what the plan gave it.
#[tokio::test(start_paused = true)]
async fn a_recorded_run_is_finished_with_its_rest_only() {
    let morning = Morning::of(vec![zone_secs_no_readback("front", 1800)]);
    morning.up(0..400, unchanged).await;
    // The start closes the valve 500 s after it opened.
    morning.up(500..4000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [
            command("front", 900, 0),
            command("front", 400, 500),
            command("front", 900, 2700),
        ]
    );
    let plan = morning.plan().await;
    assert_eq!(states(&plan), [(DONE, 900), (DONE, 900)]);
    let watered = watered_since(&morning.runs, "front", began(), morning.latest()).await;
    assert_eq!(watered, 1800, "what the run records say the zone had");
}

/// A controller that takes whole minutes gets the rest rounded down.
#[tokio::test(start_paused = true)]
async fn the_rest_of_a_run_is_never_rounded_up() {
    let rec = TimedRecorder::quantized("os_main", 60);
    let morning = Morning::with(rec, vec![zone_secs_no_readback("front", 900)]);
    morning.up(0..400, unchanged).await;
    morning.up(430..2000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("front", 420, 430)]
    );
    // 50 s more would not be worth the valve.
    let morning = Morning::of(vec![zone_secs_no_readback("front", 900)]);
    morning.up(0..800, unchanged).await;
    morning.up(850..2000, unchanged).await;
    assert_eq!(morning.commands(), [command("front", 900, 0)]);
    assert_eq!(states(&morning.plan().await), [(DONE, 850)]);
}

/// The hours of the morning are over: nothing runs, and the plan ends with a
/// reason a person can read in History.
#[tokio::test(start_paused = true)]
async fn a_start_after_the_hours_closes_the_plan_and_says_why() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    let after = (morning.latest() - began()) as u64 + 1;
    morning.up(after..after + 600, unchanged).await;
    assert_eq!(morning.commands(), [command("front", 900, 0)]);
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Closed);
    assert_eq!(states(&plan), [(DONE, 900), (LEFT, 0), (LEFT, 0)]);
    let told = morning.told().await.unwrap();
    assert!(told.contains("restarted"), "{told}");
    assert!(told.contains("hours were over"), "{told}");
    assert_eq!(
        morning.left_out().await,
        [("back".to_string(), told.clone()), ("front".into(), told)]
    );
    // The afternoon and the next start leave it at that.
    morning.up(after + 3600..after + 4200, unchanged).await;
    assert_eq!(morning.commands().len(), 1);
    assert_eq!(morning.left_out().await.len(), 2);
}

/// A rain delay set while LocalSky was down holds what was left, and lifting it
/// later does not bring the morning back.
#[tokio::test(start_paused = true)]
async fn a_rain_delay_set_meanwhile_holds_what_was_left() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    let delay = "Paused until Wed Dec 30, 09:00";
    morning
        .up(1200..1400, |snap| {
            let check = &mut snap.skip_check;
            check.decide("skip", delay.into(), "pause_until".into());
        })
        .await;
    assert_eq!(morning.commands(), [command("front", 900, 0)]);
    assert_eq!(morning.plan().await.state, PlanState::Closed);
    let told = morning.told().await.unwrap();
    assert!(told.contains(delay), "{told}");
    let zones: Vec<_> = morning.left_out().await;
    assert_eq!(zones.len(), 2, "{zones:?}");
    morning.up(1500..4000, unchanged).await;
    assert_eq!(morning.commands().len(), 1);
}

/// Two starts in a row on one morning: one plan, and no zone is watered twice,
/// whether the second one finds the morning finished or in the middle of a run.
#[tokio::test(start_paused = true)]
async fn two_starts_on_one_morning_share_one_plan() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    // The first start is stopped again in the middle of front's second run.
    morning.up(1200..3000, unchanged).await;
    morning.up(3100..4000, unchanged).await;
    let all = [
        command("front", 900, 0),
        command("front", 900, 2700),
        command("back", 600, 3100),
    ];
    assert_eq!(morning.commands(), all);
    let plan = morning.plan().await;
    assert_eq!(plan.created_epoch, began());
    assert_eq!(plan.state, PlanState::Finished);
    // One more start finds nothing to do.
    morning.up(4100..5000, unchanged).await;
    assert_eq!(morning.commands(), all);
    assert_eq!(morning.plan().await, plan);
}

/// A dispatch that meets a plan of today makes no second one and does not drop
/// the first: what it still owes is watered.
#[tokio::test(start_paused = true)]
async fn a_plan_the_dispatch_meets_is_taken_up() {
    let mut morning = Morning::of(front_and_back());
    morning.window += 300;
    let meets = async {
        morning.until(100).await;
        let plan = MorningPlan {
            created_epoch: began() + 100,
            finish_epoch: began() + 1000,
            ..stored_plan(&morning.day.to_string(), &["back"])
        };
        assert!(morning.runs.morning_plans().create(plan).await.unwrap());
        morning.until(4000).await;
    };
    morning.start(unchanged, meets).await;
    // The dispatch at 240 s meets it, the round after that waters from it.
    assert_eq!(morning.commands(), [command("back", 600, 300)]);
    assert_eq!(morning.plan().await.state, PlanState::Finished);
}

/// A host without a battery clock starts in 1970, or hours behind. The morning
/// waits until the clock is right, and then goes on with what is owed.
#[tokio::test(start_paused = true)]
async fn a_clock_set_right_after_the_start_finds_the_plan() {
    for reads in [1200, began() - 7200] {
        let morning = Morning::of(front_and_back());
        morning.up(0..1000, unchanged).await;
        morning.until(1200).await;
        let off = &morning.clock_off_s;
        off.store(reads - (began() + 1200), Ordering::SeqCst);
        let set_right = async {
            // The first round is over.
            morning.until(1230).await;
            assert_eq!(morning.commands().len(), 1);
            off.store(0, Ordering::SeqCst);
            morning.until(5000).await;
        };
        morning.start(unchanged, set_right).await;
        assert_eq!(
            morning.commands(),
            [
                command("front", 900, 0),
                command("front", 900, 2700),
                command("back", 600, 3602),
            ],
            "a start at {reads}"
        );
        assert_eq!(morning.plan().await.state, PlanState::Finished);
    }
}

/// The rest of a morning does not run past its hours either.
#[tokio::test(start_paused = true)]
async fn the_rest_ends_with_the_hours() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    // Time for the second run of front, not for back.
    let late = (morning.latest() - began()) as u64 - 1000;
    morning.up(late..late + 2000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("front", 900, late)]
    );
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Closed);
    assert_eq!(states(&plan), [(DONE, 900), (DONE, 900), (LEFT, 0)]);
    let left = morning.left_out().await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, "back");
    assert!(left[0].1.contains("hours were over"), "{left:?}");
}

/// Water the zone had beside the plan counts: a run by hand before the restart.
#[tokio::test(start_paused = true)]
async fn a_run_by_hand_is_taken_off_what_is_owed() {
    let zones = vec![zone_secs("front", 600, None), zone_secs("back", 600, None)];
    let morning = Morning::of(zones);
    morning.up(0..601, unchanged).await;
    let by_hand = row("back", "manual", began() + 100);
    let saved = morning
        .runs
        .insert_completed(by_hand, began() + 500, 400, None);
    saved.await.unwrap();
    // What the observer saw of the plan's own run is not more water.
    let seen = row("front", "ha_refresher", began() + 10);
    let saved = morning
        .runs
        .insert_completed(seen, began() + 620, 610, None);
    saved.await.unwrap();
    morning.up(700..2000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [command("front", 600, 0), command("back", 200, 700)]
    );
}

/// The longest run was lowered, or a restriction limits the minutes now: a zone
/// gets no more in all than a new morning would give it.
#[tokio::test(start_paused = true)]
async fn the_longest_run_of_now_limits_the_rest() {
    let longest = |seconds: u32| {
        move |snap: &mut IrrigationSnapshot| {
            snap.zones[0].math = Some(ZoneMath {
                max_duration_seconds: seconds,
                ..Default::default()
            });
        }
    };
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    morning.up(0..1000, unchanged).await;
    morning.up(1200..4000, longest(1200)).await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("front", 300, 2700)]
    );
    // It had as much already.
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    morning.up(0..1000, unchanged).await;
    morning.up(1200..4000, longest(600)).await;
    assert_eq!(morning.commands(), [command("front", 900, 0)]);
    let left = morning.left_out().await;
    assert_eq!(left.len(), 1);
    assert!(left[0].1.contains("longest run"), "{left:?}");
}

/// A zone that changed to a controller with longer steps gets a whole run
/// rounded down as well.
#[tokio::test(start_paused = true)]
async fn a_whole_run_is_rounded_down_for_another_controller() {
    let zones = vec![zone_secs("front", 600, None), zone_secs("back", 600, None)];
    let mut morning = Morning::of(zones);
    morning.up(0..601, unchanged).await;
    let coarse = morning.replace(TimedRecorder::quantized("os_main", 240));
    morning.up(700..2000, unchanged).await;
    assert_eq!(coarse.dispatches(), [("back".to_string(), 480)]);
}

/// A Quick Run in the soak writes no run row. The plan cannot say what the zone
/// had then, so the mark of the startup stop stays and holds it.
#[tokio::test(start_paused = true)]
async fn a_quick_run_in_the_soak_keeps_the_mark_of_the_restart() {
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    let quick_run = async {
        morning.until(1000).await;
        let controller = morning.registry.default().unwrap();
        let ledger = ActiveRunsStore::new(morning.db.clone());
        let locks = morning.registry.zone_locks();
        let ran = Dispatcher::new(locks, Some(&morning.runs), Some(&ledger))
            .run(RunRequest {
                session_id: crate::persistence::watering_commands::new_session_id(),
                zone: "front",
                zone_name: "front",
                controller: &controller,
                seconds: 600,
                source: Source::Manual,
                ceiling_s: None,
                arm: Arm::ThisRun,
                record_row: false,
                cycle: None,
                push: None,
                now_epoch: morning.clock().epoch(),
            })
            .await;
        assert!(matches!(ran, RunOutcome::Dispatched { .. }), "{ran:?}");
        morning.until(1200).await;
    };
    morning.start(unchanged, quick_run).await;
    morning.up(1300..5000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("front", 600, 1000)]
    );
    let held = RESTART_UNKNOWN_DURATION_REASON.to_string();
    assert_eq!(morning.left_out().await, [("front".to_string(), held)]);

    // So does the mark when the journal of the commands cannot be read.
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    morning.up(0..1000, unchanged).await;
    morning.sql("DROP TABLE watering_commands").await;
    morning.up(1200..5000, unchanged).await;
    let held = RESTART_UNKNOWN_DURATION_REASON.to_string();
    assert_eq!(morning.left_out().await, [("front".to_string(), held)]);
}

/// A controller that keeps its own record is waited for before a run counts in
/// full, and its record says what is left.
#[tokio::test(start_paused = true)]
async fn the_record_of_the_controller_says_how_long_a_run_took() {
    let mut rec = TimedRecorder::ok("os_main");
    Arc::get_mut(&mut rec).unwrap().keeps_history = true;
    let morning = Morning::with(rec, vec![zone_secs("front", 900, None)]);
    morning.up(0..400, unchanged).await;
    morning.until(700).await;
    let record_comes = async {
        morning.until(750).await;
        assert_eq!(morning.commands().len(), 1, "its record may still come");
        let read_back = row("front", crate::run_history::read_back::SOURCE, began() + 2);
        let saved = morning
            .runs
            .insert_completed(read_back, began() + 500, 498, None);
        saved.await.unwrap();
        morning.until(2000).await;
    };
    morning.start(unchanged, record_comes).await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("front", 400, 760)]
    );
}

/// Without a record from it the wait ends, and the run counts in full.
#[tokio::test(start_paused = true)]
async fn the_wait_for_a_record_ends() {
    let mut rec = TimedRecorder::ok("os_main");
    Arc::get_mut(&mut rec).unwrap().keeps_history = true;
    let morning = Morning::with(rec, vec![zone_secs("front", 900, None)]);
    morning.up(0..400, unchanged).await;
    morning.until(500).await;
    let wait = async {
        morning.until(790).await;
        assert_eq!(morning.plan().await.state, PlanState::Open);
        morning.until(1000).await;
    };
    morning.start(unchanged, wait).await;
    assert_eq!(morning.commands().len(), 1);
    assert_eq!(states(&morning.plan().await), [(DONE, 900)]);
}

/// The yard is held by a restriction the zone is exempt from: this zone goes on
/// and the other is left out with its own reason.
#[tokio::test(start_paused = true)]
async fn an_exempt_zone_goes_on_while_the_yard_holds() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    morning
        .up(1200..4000, |snap| {
            let reason = "No watering on Tuesday".to_string();
            snap.skip_check
                .decide("skip", reason.into(), "restrictions".into());
            snap.zones[1].verdict = Some(verdict("back", "run", "exempt"));
        })
        .await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("back", 600, 1200)]
    );
    assert_eq!(
        morning.left_out().await,
        [("front".to_string(), "No watering on Tuesday".to_string())]
    );
    assert_eq!(morning.plan().await.state, PlanState::Finished);
}

/// The yard is held for a reason with this code.
fn hold(code: &'static str) -> impl Fn(&mut IrrigationSnapshot) {
    move |snap| snap.skip_check.decide("skip", "".into(), code.into())
}

/// What the refresher reads beside a save that changes a controller.
fn saved(hold_of: RestartHold) -> impl Fn(&mut IrrigationSnapshot) {
    move |snap| {
        if hold_of.is_pending() {
            hold("restart_required")(snap);
            snap.restart_required = true;
            for zone in &mut snap.zones {
                zone.planned_run_seconds = 0;
            }
        }
    }
}

/// Settings saved in the middle of the morning: the run under way ends, the
/// next one waits, and once the settings are in use the rest runs, once.
#[tokio::test(start_paused = true)]
async fn a_change_saved_during_the_morning_delays_what_is_left_of_it() {
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    let save = async {
        morning.until(1000).await;
        morning.settings_wait(true);
        morning.until(3000).await;
        assert_eq!(morning.commands(), [command("front", 900, 0)]);
        let plan = morning.plan().await;
        assert_eq!(plan.state, PlanState::Open);
        assert_eq!(states(&plan), [(DONE, 900), (SegmentState::Waiting, 0)]);
        assert!(morning.left_out().await.is_empty(), "nothing was refused");
        // Nobody waits for the end of cycles that do not run.
        let ledger = morning.ledger.load_full().unwrap();
        let until = ledger.armed().await.unwrap()[0].off_deadline_epoch - began();
        assert!((2700..2760).contains(&until), "{until}");
        morning.settings_wait(false);
        morning.until(8000).await;
    };
    let readings = saved(morning.registry.restart_hold());
    morning.start(readings, save).await;
    let commands = morning.commands();
    assert_eq!(commands.len(), 2, "{commands:?}");
    assert!((3000..3120).contains(&commands[1].2), "{commands:?}");
    assert_eq!(morning.plan().await.state, PlanState::Finished);
    let told = morning.told().await.unwrap();
    assert!(told.contains("waited for saved settings"), "{told}");
}

/// A save puts another controller in the place of the one this morning began
/// with. The stop that closes the old one is not a person's: the morning goes on
/// where it was, on the new one.
#[tokio::test(start_paused = true)]
async fn a_morning_goes_on_with_the_controller_that_took_over() {
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    let save = async {
        morning.until(1000).await;
        let new = morning.another(TimedRecorder::ok("os_main"));
        morning.change_over(Some(&new)).await;
        assert_eq!(morning.plan().await.state, PlanState::Open);
        morning.until(6000).await;
        new
    };
    let readings = saved(morning.registry.restart_hold());
    let new = morning.start(readings, save).await;
    assert_eq!(morning.commands(), [command("front", 900, 0)]);
    let commands = new.timeline(morning.rec.created);
    assert_eq!(commands.len(), 1, "{commands:?}");
    assert!((2700..2820).contains(&commands[0].2), "{commands:?}");
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Finished);
    assert_eq!(states(&plan), [(DONE, 900), (DONE, 900)]);
    assert!(morning.left_out().await.is_empty(), "nothing was refused");
}

/// A save brings a controller that does not answer its first stop, so the zone
/// waits for it. The next save ends that wait: another controller waters the
/// zone, and when none is left History says so.
#[tokio::test(start_paused = true)]
async fn a_zone_that_waits_for_a_stop_goes_with_the_next_change() {
    for one_is_left in [true, false] {
        let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
        let saves = async {
            morning.until(1000).await;
            let silent = morning.another(TimedRecorder::ok("os_main"));
            *silent.stop_error.lock().unwrap() = Some(no_answer);
            morning.change_over(Some(&silent)).await;
            morning.until(3000).await;
            let plan = morning.plan().await;
            assert_eq!(plan.state, PlanState::Open);
            assert_eq!(states(&plan), [(DONE, 900), (SegmentState::Waiting, 0)]);

            *silent.stop_error.lock().unwrap() = None;
            let last = one_is_left.then(|| morning.another(TimedRecorder::ok("os_main")));
            morning.change_over(last.as_ref()).await;
            morning.until(8000).await;
            assert!(silent.dispatches().is_empty());
            last
        };
        let readings = saved(morning.registry.restart_hold());
        let last = morning.start(readings, saves).await;
        assert_eq!(morning.commands(), [command("front", 900, 0)]);
        let plan = morning.plan().await;
        assert_eq!(plan.state, PlanState::Finished);
        if let Some(last) = last {
            assert_eq!(last.dispatches(), [("front".to_string(), 900)]);
            assert_eq!(states(&plan), [(DONE, 900), (DONE, 900)]);
        } else {
            assert_eq!(states(&plan), [(DONE, 900), (LEFT, 0)]);
            let left = morning.left_out().await;
            let why = &left.last().unwrap().1;
            assert!(why.contains("No controller is running"), "{left:?}");
        }
    }
}

/// The hours end before the settings are in use: what is left does not run, and
/// History says why, whether the morning had begun or not.
#[tokio::test(start_paused = true)]
async fn a_change_that_waits_too_long_ends_the_morning() {
    for saved_at in [1000, 0] {
        let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
        let after = (morning.latest() - began()) as u64;
        let save = async {
            morning.until(saved_at).await;
            morning.settings_wait(true);
            morning.until(after + 300).await;
            morning.settings_wait(false);
            morning.until(after + 1500).await;
        };
        let readings = saved(morning.registry.restart_hold());
        if saved_at == 0 {
            morning.settings_wait(true);
        }
        morning.start(readings, save).await;
        assert_eq!(morning.commands().len(), usize::from(saved_at > 0));
        let left = [("front".to_string(), HELD_MORNING_REASON.to_string())];
        assert_eq!(morning.left_out().await, left);
    }
}

/// A hold at the start of the morning is no answer for the day: nothing is
/// written down, and when it is over the morning runs, once.
#[tokio::test(start_paused = true)]
async fn a_morning_that_meets_a_hold_runs_when_the_hold_is_over() {
    let morning = Morning::of(vec![zone_secs("front", 600, None)]);
    morning.settings_wait(true);
    let save = async {
        morning.until(600).await;
        assert!(morning.commands().is_empty());
        let rows = morning.runs.window(WIDE.0, WIDE.1).await.unwrap();
        assert!(rows.is_empty(), "{rows:?}");
        morning.settings_wait(false);
        morning.until(6000).await;
    };
    let readings = saved(morning.registry.restart_hold());
    morning.start(readings, save).await;
    let commands = morning.commands();
    assert_eq!(commands.len(), 1, "{commands:?}");
    assert!((600..720).contains(&commands[0].2), "{commands:?}");
    assert_eq!(morning.plan().await.state, PlanState::Finished);
}

/// Saved settings that wait for a restart, and readings that are not there yet,
/// decide nothing: the plan waits.
#[tokio::test(start_paused = true)]
async fn a_hold_that_ends_by_itself_does_not_close_the_plan() {
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    morning.up(0..1000, unchanged).await;
    morning.up(1200..1290, hold("restart_required")).await;
    morning.up(1300..1390, hold("live_data")).await;
    let no_readings = |snap: &mut IrrigationSnapshot| snap.last_refresh_epoch = 0;
    morning.up(1400..1490, no_readings).await;
    assert_eq!(morning.commands().len(), 1);
    assert_eq!(morning.plan().await.state, PlanState::Open);
    morning.up(1500..4000, unchanged).await;
    assert_eq!(morning.commands().len(), 2);
    // Readings that stay away hold the morning like any other day.
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    morning.up(0..1000, unchanged).await;
    morning.up(1200..2200, hold("live_data")).await;
    assert_eq!(morning.plan().await.state, PlanState::Closed);
}

/// A Stop ends the morning for good: a restart does not take it up again.
#[tokio::test(start_paused = true)]
async fn a_stop_closes_the_plan() {
    let rec = TimedRecorder::stop_stamping("os_main", 1);
    let morning = Morning::with(rec, front_and_back());
    morning.up(0..200, unchanged).await;
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Closed);
    assert_eq!(plan.note.as_deref(), Some(STOPPED_REASON));
    morning.up(1200..4000, unchanged).await;
    assert_eq!(morning.commands(), [command("front", 900, 0)]);
}

/// Nothing is under way when the Stop comes: after a restart the plan still
/// waits for readings, or its walk is over and left a zone the controller had
/// refused. LocalSky restarts before the next round and once more after that.
#[tokio::test(start_paused = true)]
async fn a_stop_is_remembered_by_two_restarts() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    morning.until(1200).await;
    let stop = async {
        morning.until(1250).await;
        morning.stop().await;
        morning.until(1255).await;
    };
    morning.start(hold("live_data"), stop).await;
    for span in [1300..1400, 1500..5000] {
        morning.up(span, unchanged).await;
        assert_eq!(morning.commands(), [command("front", 900, 0)]);
    }
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Closed);
    assert_eq!(plan.note.as_deref(), Some(STOPPED_REASON));

    let rec = TimedRecorder::failing("os_main", "front", 0);
    let mut morning = Morning::with(rec, front_and_back());
    let stop = async {
        morning.until(1000).await;
        assert_eq!(morning.plan().await.state, PlanState::Open);
        morning.stop().await;
        morning.until(1010).await;
    };
    morning.start(unchanged, stop).await;
    let answers = morning.replace(TimedRecorder::ok("os_main"));
    morning.up(1100..5000, unchanged).await;
    assert!(answers.dispatches().is_empty());
}

/// LocalSky goes on running after such a Stop: History names the zones that got
/// no more water.
#[tokio::test(start_paused = true)]
async fn a_stop_before_the_plan_goes_on_is_in_the_history() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    morning.until(1200).await;
    let stop = async {
        morning.until(1250).await;
        morning.stop().await;
        morning.until(4000).await;
    };
    morning.start(hold("live_data"), stop).await;
    assert_eq!(morning.commands().len(), 1);
    let why = STOPPED_REASON.to_string();
    assert_eq!(
        morning.left_out().await,
        [("back".to_string(), why.clone()), ("front".into(), why)]
    );
}

/// A command the controller refused opened nothing. The zone still has its
/// water to come when LocalSky starts again within the hours.
#[tokio::test(start_paused = true)]
async fn a_refused_zone_is_still_owed_after_a_restart() {
    let zones = vec![zone_secs("front", 600, None), zone_secs("back", 600, None)];
    let mut morning = Morning::with(TimedRecorder::failing("os_main", "front", 0), zones);
    morning.up(0..1500, unchanged).await;
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Open);
    let waiting = &plan.segments[0];
    assert_eq!(waiting.state, SegmentState::Waiting);
    assert_eq!(waiting.started_epoch, None, "nothing opened");
    assert!(waiting.reason.is_some());
    let tries = morning.commands().iter().filter(|c| c.0 == "front").count();
    assert_eq!(tries, 1, "only a later start asks again");

    // When its hours end like this, nobody speaks of a restart.
    assert_eq!(resume::hours_over(&plan), resume::HOURS_OVER);

    let answers = morning.replace(TimedRecorder::ok("os_main"));
    morning.up(1600..3000, unchanged).await;
    assert_eq!(answers.dispatches(), [("front".to_string(), 600)]);
    assert_eq!(morning.plan().await.state, PlanState::Finished);
}

fn no_answer() -> ControllerError {
    ControllerError::transport(Failure::new(FailureCode::Timeout, "test"))
}

fn refuses() -> ControllerError {
    ControllerError::remote(Failure::new(FailureCode::HttpRejected, "test"))
}

/// The controller did not answer the startup stop, and not when the walk asked
/// for it again. No run command went out, so nothing counts as watered: the
/// zone waits, and gets its water when the controller answers in time.
#[tokio::test(start_paused = true)]
async fn a_zone_waits_for_a_controller_that_owes_the_startup_stop() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    *morning.rec.stop_error.lock().unwrap() = Some(no_answer);
    morning.until(1200).await;
    let answers_late = async {
        morning.until(1800).await;
        assert_eq!(morning.commands().len(), 1);
        let plan = morning.plan().await;
        assert_eq!(plan.state, PlanState::Open);
        let back = plan.segments.last().unwrap();
        assert_eq!((back.state, back.delivered_s), (SegmentState::Waiting, 0));
        *morning.rec.stop_error.lock().unwrap() = None;
        morning.until(4000).await;
    };
    morning.start(unchanged, answers_late).await;
    // Front may have been open since before the restart, for nobody knows how
    // long: its mark holds it for the day.
    let commands = morning.commands();
    assert_eq!(commands.len(), 2, "{commands:?}");
    assert_eq!((commands[1].0.as_str(), commands[1].1), ("back", 600));
    assert!((1800..2400).contains(&commands[1].2), "{commands:?}");
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Finished);
    assert_eq!(states(&plan), [(DONE, 900), (LEFT, 0), (DONE, 600)]);

    // The same start with no plan yet: the morning waits as a whole.
    let morning = Morning::of(front_and_back());
    *morning.rec.stop_error.lock().unwrap() = Some(no_answer);
    let answers_late = async {
        morning.until(600).await;
        assert!(morning.commands().is_empty());
        *morning.rec.stop_error.lock().unwrap() = None;
        morning.until(6000).await;
    };
    morning.start(unchanged, answers_late).await;
    let all: Vec<_> = morning.rec.dispatches();
    let run = |zone: &str, seconds| (zone.to_string(), seconds);
    assert_eq!(
        all,
        [run("front", 900), run("front", 900), run("back", 600)]
    );
    assert_eq!(morning.plan().await.state, PlanState::Finished);
}

/// The controller answers the startup stop and refuses it, so the valve of
/// front may still be open. Front is held; back opens at once, like on any
/// morning: only silence keeps the next valve shut.
#[tokio::test(start_paused = true)]
async fn a_startup_stop_that_is_refused_holds_only_its_zone() {
    let morning = Morning::of(front_and_back());
    morning.up(0..1000, unchanged).await;
    *morning.rec.stop_error.lock().unwrap() = Some(refuses);
    morning.up(1200..4000, unchanged).await;
    assert_eq!(
        morning.commands(),
        [command("front", 900, 0), command("back", 600, 1200)]
    );
    let left = morning.left_out().await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, "front");
    assert!(left[0].1.contains("may still be open"), "{left:?}");
}

/// What an earlier day left is closed, never watered, whether LocalSky starts on
/// the next day or runs into it with a zone the controller had refused.
#[tokio::test(start_paused = true)]
async fn the_plan_of_an_earlier_day_is_only_closed() {
    let morning = Morning::of(vec![zone_secs("front", 1800, None)]);
    let (_, midnight) = crate::timeutil::local_day_bounds_utc(morning.day).unwrap();
    let next = (midnight.timestamp() - began()) as u64;
    morning.up(0..1000, unchanged).await;
    morning.up(next + 60..next + 180, unchanged).await;
    assert_eq!(morning.commands().len(), 1);
    let left = morning.left_out().await;
    assert_eq!(left.len(), 1);
    assert!(left[0].1.contains("hours were over"), "{left:?}");
    assert_eq!(morning.plan().await.state, PlanState::Closed);

    let morning = Morning::with(
        TimedRecorder::failing("os_main", "front", 0),
        vec![zone_secs("front", 600, None)],
    );
    let ends = async {
        morning.until(next - 60).await;
        assert_eq!(morning.plan().await.state, PlanState::Open);
        morning.until(next + 120).await;
    };
    morning.start(unchanged, ends).await;
    assert_eq!(morning.commands().len(), 1);
    let plan = morning.plan().await;
    assert_eq!(plan.state, PlanState::Closed);
    assert_eq!(plan.note.as_deref(), Some(resume::HOURS_OVER));
}

/// A plan that cannot be written down opens nothing, and says so. Nothing was
/// watered, so a start that can write it waters the morning.
#[tokio::test(start_paused = true)]
async fn without_a_saved_plan_no_valve_opens() {
    let morning = Morning::of(vec![zone_secs("front", 600, None)]);
    let full = "CREATE TRIGGER full BEFORE INSERT ON morning_segments
                BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END";
    morning.sql(full).await;
    morning.up(0..200, unchanged).await;
    assert!(morning.commands().is_empty());
    assert_eq!(
        morning.left_out().await,
        [("front".to_string(), PLAN_NOT_SAVED_REASON.to_string())]
    );
    morning.sql("DROP TRIGGER full").await;
    morning.up(300..2000, unchanged).await;
    assert_eq!(morning.commands(), [command("front", 600, 300)]);
}
