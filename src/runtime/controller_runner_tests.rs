use super::*;
use crate::controllers::dispatch::{Arm, RunOutcome, RunRequest, Source};
use crate::controllers::mqtt_command::fake_broker::FakeBroker;
use crate::controllers::reaper::{boot_reconcile_audited, reap_once};
use crate::controllers::replaced::REPLACED_REASON;
use crate::persistence::morning_plan::{tests::plan, PlanState};
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, RunHandle, RunRecord,
    ZoneRuntimeStatus,
};
use crate::scheduler::dispatch_gate;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Notify;

/// A controller without hardware. `simulate` is a setting to change.
fn dry(id: &str, simulate: bool) -> Value {
    json!({ "id": id, "kind": "dry_run", "config": { "simulate_runs": simulate } })
}

fn mqtt(port: u16, off: &str) -> Value {
    let front = json!({ "topic": "valves/front", "on_payload": "OPEN", "off_payload": off });
    let config = json!({
        "broker_host": "127.0.0.1", "broker_port": port, "zone_command_map": { "front": front }
    });
    json!({ "id": "main", "kind": "mqtt_command", "config": config })
}

/// Zones as (slug, controller).
fn yard(controllers: Vec<Value>, zones: &[(&str, &str)]) -> Config {
    let zone = |(slug, controller): &(&str, &str)| {
        let zone = json!({
            "display_name": format!("The {slug}"), "area_sqft": 1000.0, "species": "bermuda",
            "soil_texture": "sandy_loam", "sprinkler_type": "rotor",
            "controller_id": controller, "controller_station": "1"
        });
        (slug.to_string(), serde_json::from_value(zone).unwrap())
    };
    Config {
        controllers: serde_json::from_value(json!(controllers)).unwrap(),
        zones: zones.iter().map(zone).collect(),
        ..Config::default()
    }
}

fn one(simulate: bool) -> Config {
    yard(vec![dry("main", simulate)], &[("front", "main")])
}

/// A controller in the cloud, which answers when the test lets it.
struct Cloud {
    /// It cannot be reached: it gives its last known state, and takes no stop.
    gone: bool,
    asked: Notify,
    answer: Notify,
    stops: AtomicUsize,
}

impl Cloud {
    fn new(gone: bool) -> Arc<Self> {
        Arc::new(Self {
            gone,
            asked: Notify::new(),
            answer: Notify::new(),
            stops: AtomicUsize::new(0),
        })
    }
}

#[async_trait::async_trait]
impl IrrigationController for Cloud {
    fn id(&self) -> &str {
        "main"
    }
    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            flow_meter: false,
            rain_sensor: false,
            master_valve: false,
            multi_zone_parallel: false,
            history_query: false,
            remote_program_upload: false,
            water_level: false,
            per_zone_stop: true,
            duration_quantum_s: 1,
        }
    }
    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        Ok(RunHandle {
            controller_id: "main".into(),
            zone_slug: slug.into(),
            started_epoch: now_epoch(),
            planned_duration_s: duration_s,
            provider_ref: None,
        })
    }
    async fn stop_zone(&self, _slug: &str) -> ControllerResult<()> {
        self.stop_all().await
    }
    async fn stop_all(&self) -> ControllerResult<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        if self.gone {
            return Err(ControllerError::Offline);
        }
        Ok(())
    }
    async fn status(&self) -> ControllerResult<ControllerStatus> {
        self.asked.notify_one();
        self.answer.notified().await;
        Ok(ControllerStatus {
            observed_epoch: None,
            reachable: !self.gone,
            master_enabled: None,
            water_level_pct: None,
            rain_sensor_tripped: None,
            current_program: None,
            zone_states: vec![ZoneRuntimeStatus {
                slug: "front".into(),
                running: self.gone,
                remaining_s: None,
                last_run_epoch: None,
                running_known: true,
            }],
            flow_gpm: None,
            flow_connected: false,
            firmware: None,
        })
    }
    async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        Ok(Vec::new())
    }
}

type Db = Arc<tokio::sync::Mutex<rusqlite::Connection>>;

struct Install {
    db: Db,
    runner: ControllerRunner,
    registry: ControllerRegistry,
    runs: RunsStore,
    active: ActiveRunsStore,
}

type Controller = Arc<dyn IrrigationController>;

impl Install {
    fn start(cfg: &Config) -> Self {
        let home = Self::by_hand(cfg);
        home.runner.follow_saves();
        home
    }

    /// Without the task that follows the saves.
    fn by_hand(cfg: &Config) -> Self {
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut c).unwrap();
        Self::on(Arc::new(tokio::sync::Mutex::new(c)), cfg)
    }

    /// The same install after a restart: only the database is left.
    async fn restarted(self, cfg: &Config) -> Self {
        let home = Self::on(self.db.clone(), cfg);
        let (active, runs) = (Some(&home.active), Some(&home.runs));
        let silent = boot_reconcile_audited(&home.registry, active, runs, now_epoch());
        assert!(silent.await.is_empty());
        home
    }

    fn on(db: Db, cfg: &Config) -> Self {
        let runs = RunsStore::new(db.clone());
        let active = ActiveRunsStore::new(db.clone());
        let registry = ControllerRegistry::new();
        let parts = ControllerParts {
            tasks: Tasks::new(),
            registry: registry.clone(),
            zones: LiveZones::default(),
            runs: runs.clone(),
            active_runs: active.clone(),
        };
        Self {
            db,
            runner: ControllerRunner::start(parts, cfg),
            registry,
            runs,
            active,
        }
    }

    /// What a save does while it holds the barrier.
    async fn note(&self, cfg: &Config) {
        let order = self.registry.zone_locks().command_order();
        let _alone = order.write().await;
        self.runner.saved(cfg);
    }

    async fn save(&self, cfg: &Config) {
        self.note(cfg).await;
        self.runner.settled().await;
    }

    /// Have this one in use under the id "main".
    fn put(&self, controller: &Arc<Cloud>) {
        let new = vec![("main".to_string(), controller.clone() as Controller)];
        self.registry.replace(&["main".into()], new, Some("main"));
    }

    /// A run of the front zone whose deadline was so many seconds ago.
    async fn overdue(&self, seconds: i64) {
        let now = now_epoch();
        let (zone, id) = ("front".to_string(), "main".to_string());
        let arm = self.active.arm(zone, id, now - 900, now - seconds);
        arm.await.unwrap();
    }

    fn get(&self, id: &str) -> Controller {
        self.registry.get(id).unwrap()
    }

    fn uses(&self, id: &str, controller: &Controller) -> bool {
        Arc::ptr_eq(&self.get(id), controller)
    }

    fn books(&self) -> Dispatcher<'_> {
        let locks = self.registry.zone_locks();
        Dispatcher::new(locks, Some(&self.runs), Some(&self.active))
    }

    async fn run(&self, controller: &Controller) -> Result<(), String> {
        let request = RunRequest {
            session_id: "test".into(),
            zone: "front",
            zone_name: "The front",
            controller,
            seconds: 600,
            source: Source::Manual,
            ceiling_s: None,
            arm: Arm::ThisRun,
            record_row: true,
            cycle: None,
            push: None,
            now_epoch: now_epoch(),
        };
        match self.books().run(request).await {
            RunOutcome::Dispatched { .. } => Ok(()),
            RunOutcome::Failed {
                error: ControllerError::Held(reason),
                sent: false,
                deadline_armed: false,
            } => Err(reason.to_string()),
            other => panic!("{other:?}"),
        }
    }

    async fn stop(&self, controller: &Controller) {
        let books = self.books();
        let stop = books.stop(controller, "front", now_epoch());
        stop.await.unwrap();
    }

    fn links(&self) -> Vec<String> {
        self.runner.0.links().into_iter().collect()
    }

    fn zones(&self) -> Vec<String> {
        let zones = self.runner.0.parts.zones.load();
        zones.iter().map(|z| z.display_name.clone()).collect()
    }
}

async fn some_seconds() {
    tokio::time::sleep(Duration::from_secs(15)).await;
}

/// While a zone waters its controller stays: the person reads what the change
/// waits for, a stop goes through, and the change comes by itself.
#[tokio::test(start_paused = true)]
async fn a_changed_controller_is_replaced_when_its_watering_is_over() {
    let home = Install::start(&one(false));
    let hold = home.registry.restart_hold();
    let old = home.get("main");
    home.run(&old).await.unwrap();
    home.save(&one(true)).await;
    some_seconds().await;
    assert!(home.uses("main", &old));
    assert!(hold.is_pending());
    assert!(hold.reasons().is_empty(), "nobody has to restart");
    let told = hold.by_itself();
    assert!(told[0].contains("watering is over: The front."), "{told:?}");
    let held = home.run(&old).await.unwrap_err();
    assert_eq!(held, crate::controllers::restart::WATERING_HOLD_REASON);

    home.stop(&old).await;
    assert!(home.uses("main", &old));
    some_seconds().await;
    assert!(!home.uses("main", &old));
    assert!(!hold.is_pending());
    assert!(hold.by_itself().is_empty());
    assert!(home.active.owed_stops().is_empty(), "the new one is closed");

    // Whoever picked the old one before the save cannot open anything with it.
    assert_eq!(home.run(&old).await.unwrap_err(), REPLACED_REASON);
    assert!(home.active.armed().await.unwrap().is_empty());
    home.run(&home.get("main")).await.unwrap();
}

/// The stop that closes the old one is not a person's: the morning is not over,
/// neither in the walk under way nor in the saved plan.
#[tokio::test]
async fn a_change_does_not_end_the_morning() {
    let home = Install::by_hand(&one(false));
    let day = "2026-06-10";
    let plans = home.runs.morning_plans();
    assert!(plans.create(plan(day, &["front"])).await.unwrap());
    let old = home.get("main");
    home.note(&one(true)).await;
    dispatch_gate::isolated(async {
        let began = dispatch_gate::generation();
        assert_eq!(home.runner.0.round(0).await, None);
        assert!(!dispatch_gate::stop_requested_since(began));
    })
    .await;
    assert!(!home.uses("main", &old));
    assert_eq!(plans.up_to(day).await.unwrap()[0].state, PlanState::Open);
}

/// Two saves that take each other back while a zone waters.
#[tokio::test(start_paused = true)]
async fn a_change_that_is_taken_back_leaves_the_controller_alone() {
    let home = Install::start(&one(false));
    let old = home.get("main");
    home.run(&old).await.unwrap();
    home.save(&one(true)).await;
    home.save(&one(false)).await;
    assert!(!home.registry.restart_hold().is_pending());
    home.stop(&old).await;
    some_seconds().await;
    assert!(home.uses("main", &old));
    home.run(&old).await.unwrap();
}

/// It may have a valve open from before, so nothing takes its place. Only here
/// a person is told that a restart is the other way.
#[tokio::test(start_paused = true)]
async fn a_controller_that_owes_a_stop_stays_until_it_confirms() {
    let home = Install::start(&one(false));
    let hold = home.registry.restart_hold();
    let old = home.get("main");
    home.active.owe_stop("main", now_epoch());
    home.save(&one(true)).await;
    some_seconds().await;
    assert!(home.uses("main", &old));
    assert!(hold.is_pending());
    let told = hold.reasons();
    assert!(told[0].contains("\"main\" has not confirmed"), "{told:?}");
    home.active.stop_confirmed("main");
    some_seconds().await;
    assert!(!home.uses("main", &old));
    assert!(!hold.is_pending());
}

/// The broker says nothing. The stop is not confirmed, so the old one stays.
#[tokio::test]
async fn a_controller_that_cannot_be_reached_is_not_replaced() {
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = nobody.local_addr().unwrap().port();
    let with = |off| yard(vec![mqtt(port, off)], &[("front", "main")]);
    let home = Install::start(&with("SHUT"));
    let hold = home.registry.restart_hold();
    let old = home.get("main");
    home.save(&with("CLOSED")).await;
    assert!(home.uses("main", &old));
    assert!(hold.is_pending());
    assert!(hold.reasons()[0].contains("has not confirmed"));
    home.save(&with("SHUT")).await;
    assert!(home.uses("main", &old));
    assert!(!hold.is_pending());
}

/// A run is over at its deadline, and its valve closes a moment later. When it
/// does not, the change may wait for good.
#[tokio::test]
async fn only_a_run_that_was_not_closed_in_time_offers_a_restart() {
    for (seconds, restart) in [(5, false), (300, true)] {
        let home = Install::by_hand(&one(false));
        let hold = home.registry.restart_hold();
        home.overdue(seconds).await;
        home.note(&one(true)).await;
        assert!(home.runner.0.round(0).await.is_some());
        assert_eq!(hold.reasons().len(), usize::from(restart));
        assert_eq!(hold.by_itself().len(), usize::from(!restart));
        assert!(hold.is_pending());
    }
}

/// The controller has another address now, and a valve is open there. Nobody
/// can be asked at the old one, so nothing says anymore that the change comes
/// by itself. After a restart the stop goes to the new address.
#[tokio::test]
async fn a_restart_closes_the_valve_at_the_corrected_address() {
    let nobody = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let old_port = nobody.local_addr().unwrap().port();
    let broker = FakeBroker::start(Duration::ZERO).await;
    let at = |port| yard(vec![mqtt(port, "SHUT")], &[("front", "main")]);
    let home = Install::by_hand(&at(old_port));
    let hold = home.registry.restart_hold();
    home.overdue(5).await;
    assert_eq!(
        reap_once(&home.active, &home.registry, now_epoch()).await,
        0
    );
    home.note(&at(broker.port)).await;
    assert!(home.runner.0.round(0).await.is_some());
    assert!(hold.by_itself().is_empty(), "{:?}", hold.by_itself());
    let told = hold.reasons();
    assert!(told[0].contains("\"main\" has not confirmed"), "{told:?}");
    assert_eq!(home.active.armed().await.unwrap().len(), 1);
    assert!(broker.commands().is_empty());

    let home = home.restarted(&at(broker.port)).await;
    assert_eq!(broker.commands(), ["valves/front SHUT"]);
    assert!(home.active.armed().await.unwrap().is_empty());
    assert!(!home.registry.restart_hold().is_pending());
}

/// Its last known state has a zone running. Nobody waits for that zone.
#[tokio::test]
async fn the_last_known_state_of_a_controller_that_is_gone_is_no_answer() {
    let home = Install::by_hand(&one(false));
    let hold = home.registry.restart_hold();
    let cloud = Cloud::new(true);
    home.put(&cloud);
    cloud.answer.notify_one();
    home.note(&one(true)).await;
    assert!(home.runner.0.round(0).await.is_some());
    let told = hold.reasons();
    assert!(told[0].contains("has not confirmed"), "{told:?}");
    assert!(hold.by_itself().is_empty());
    assert_eq!(cloud.stops.load(Ordering::SeqCst), 1);
}

/// The settings are taken back while the controller is asked what is open, and
/// a run starts. The stop that was to close the old one does not end it.
#[tokio::test]
async fn a_run_after_an_undo_is_not_ended_by_the_change() {
    let home = Install::by_hand(&one(false));
    let cloud = Cloud::new(false);
    home.put(&cloud);
    home.note(&one(true)).await;
    let undo = async {
        cloud.asked.notified().await;
        home.note(&one(false)).await;
        home.run(&home.get("main")).await.unwrap();
        cloud.answer.notify_one();
    };
    let (again, ()) = tokio::join!(home.runner.0.round(0), undo);
    assert_eq!(again, None);
    assert_eq!(cloud.stops.load(Ordering::SeqCst), 0);
    assert_eq!(home.active.armed().await.unwrap().len(), 1, "it waters");
    assert!(!home.registry.restart_hold().is_pending());
}

/// The broker serves one client at a time, so the new one is heard only after
/// the old one has hung up.
#[tokio::test]
async fn the_link_of_a_replaced_controller_ends_and_there_is_never_a_second_one() {
    let broker = FakeBroker::start(Duration::ZERO).await;
    let with = |off| yard(vec![mqtt(broker.port, off)], &[("front", "main")]);
    let none = yard(Vec::new(), &[("front", "main")]);
    let link = ["mqtt_controller:1"];
    let home = Install::start(&with("SHUT"));
    assert!(home.registry.reconcile_stop_all().await.is_empty());
    assert_eq!(home.links(), link);

    home.save(&with("CLOSED")).await;
    assert!(!home.registry.restart_hold().is_pending());
    assert_eq!(home.links(), link);
    home.save(&none).await;
    assert!(home.links().is_empty());
    assert!(home.registry.ids().is_empty());
    // Undo.
    home.save(&with("CLOSED")).await;
    assert_eq!(home.links(), link);
    assert_eq!(
        broker.commands(),
        // At the start, before it goes, the new one, before that goes, and back.
        ["SHUT", "SHUT", "CLOSED", "CLOSED", "CLOSED"].map(|off| format!("valves/front {off}"))
    );
    assert!(home.active.owed_stops().is_empty());
}

/// Zones come and go with the controllers that water them, and a controller
/// whose zones stay the same is not touched.
#[tokio::test(start_paused = true)]
async fn zones_follow_the_save_and_other_controllers_go_on() {
    let both = || vec![dry("a", false), dry("b", false)];
    let home = Install::start(&yard(both(), &[("back", "b"), ("front", "a")]));
    let hold = home.registry.restart_hold();
    let (a, b) = (home.get("a"), home.get("b"));

    let added = [("back", "b"), ("front", "a"), ("side", "b")];
    home.save(&yard(both(), &added)).await;
    assert!(!hold.is_pending());
    assert_eq!(home.zones(), ["The back", "The front", "The side"]);
    assert!(home.uses("a", &a) && !home.uses("b", &b));

    // A new name concerns no valve: it is in use with the save.
    let b = home.get("b");
    let mut renamed = yard(both(), &added);
    renamed.zones.get_mut("side").unwrap().display_name = "Side".into();
    home.note(&renamed).await;
    assert!(!hold.is_pending());
    assert_eq!(home.zones()[2], "Side");
    home.runner.settled().await;
    assert!(home.uses("a", &a) && home.uses("b", &b));

    // A zone that moves concerns both.
    let moved = [("back", "b"), ("front", "a"), ("side", "a")];
    home.save(&yard(both(), &moved)).await;
    assert!(!home.uses("a", &a) && !home.uses("b", &b));
}

/// A first controller, in an install that ran without one.
#[tokio::test(start_paused = true)]
async fn a_controller_waters_after_the_save_that_adds_it() {
    let home = Install::start(&Config::default());
    assert!(home.registry.default().is_none());
    home.save(&one(false)).await;
    assert!(!home.registry.restart_hold().is_pending());
    home.run(&home.registry.default().unwrap()).await.unwrap();
}
