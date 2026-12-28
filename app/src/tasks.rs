// The background tasks: who starts them again, and whether they are alive.
//
// A task that ends by a panic used to be gone until the next restart, and
// nothing said so. Every task that has to run for as long as LocalSky runs
// starts through `Tasks::supervise`, which starts it again when it ends, and
// marks a heartbeat that /api/health and /metrics read. `boot::stores` makes
// the one `Tasks` of a start; it travels in `Stores`.

use std::collections::BTreeMap;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::FutureExt;
use serde::Serialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::config::kind_labels::friendly_source_name;
use crate::ports::weather_source::ShutdownSignal;

/// The valve reaper's name, for the watchdog that looks after it.
pub const VALVE_REAPER: &str = "valve_reaper";

/// The tasks that go on asking for the stop a controller did not confirm at
/// startup: this name and a number, one task for each controller.
pub const STARTUP_STOP: &str = "startup_stop";

/// The connection of an MQTT controller to its broker: this name and a number,
/// one task for each controller.
pub const MQTT_CONTROLLER: &str = "mqtt_controller";

/// The connection of an ESPHome controller to its device, named the same way.
pub const ESPHOME_CONTROLLER: &str = "esphome_controller";

/// Weather sources are supervised under this prefix and their own id. What
/// they report decides their health, so they do not count here.
pub const SOURCE_PREFIX: &str = "source:";

/// Every task by its name, with what a person calls it: the Settings overview
/// shows that when the task has trouble. A test reads the code for a task that
/// is missing here.
const LABELS: &[(&str, &str)] = &[
    (VALVE_REAPER, "Valve safety check"),
    (STARTUP_STOP, "Closing valves at startup"),
    (MQTT_CONTROLLER, "MQTT controller link"),
    ("smart_morning", "Morning watering"),
    (ESPHOME_CONTROLLER, "ESPHome device link"),
    ("controller_changes", "Changed controllers"),
    ("schedules", "Schedules"),
    ("refresher", "Watering decisions"),
    ("watchdog", "Self check"),
    ("notifications", "Notifications"),
    ("shared_notifications", "ntfy and Slack messages"),
    ("snapshot_observers", "Run history"),
    ("sensor_recorder", "Sensor history"),
    ("snapshot_bridge", "Current weather"),
    ("forecast_bridge", "Forecast"),
    ("open_meteo", "Open-Meteo forecast"),
    ("forecast_archive", "Forecast history"),
    ("track_fetcher", "Extra forecast downloads"),
    ("track_bridge", "Extra forecast models"),
    ("mqtt_publisher", "Home Assistant link"),
    ("ha_device_import", "Home Assistant devices"),
    ("mdns", "Network discovery"),
    ("backup", "Backups"),
    ("update_check", "Update check"),
    ("tuning_report", "Tuning report"),
    ("retention", "History cleanup"),
    ("radar_tidy", "Radar picture cleanup"),
    ("auth_policy", "Sign-in settings"),
    ("demo_feeder", "Demo readings"),
    ("demo_history", "Demo history"),
    ("demo_sensors", "Demo sensors"),
];

/// What a person calls this task. A weather source goes by its written name.
fn label(name: &str) -> String {
    if let Some(source) = name.strip_prefix(SOURCE_PREFIX) {
        return format!("Weather source: {}", friendly_source_name(source));
    }
    // One of several of a kind has a number after its name.
    let kind = name.split(':').next().unwrap_or(name);
    let known = LABELS.iter().find(|(name, _)| *name == kind);
    known
        .map_or("Background job", |&(_, label)| label)
        .to_string()
}

/// The bound for a task with a round every minute or more often. Nothing keeps
/// such a round below it: one that reads the database waits for the one
/// connection everybody shares, and a backup holds that connection for as long
/// as it copies the database. How long that takes for a large history has not
/// been measured, and a copy longer than this bound makes the valve check look
/// stopped. The copy gets a connection of its own with the database change of
/// this release, and then no round waits for it.
pub const STALE_AFTER: Duration = Duration::from_secs(300);

/// The wait before the first start again, doubled with each one that follows.
const SHORTEST_WAIT: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_secs(300);
/// For a task that passes on what others send it: one bad message must not
/// keep the good ones behind it for minutes.
const LONGEST_WAIT_EVENTS: Duration = Duration::from_secs(10);
/// A task that ran this long has recovered.
const RECOVERED_AFTER: Duration = Duration::from_secs(120);
/// How often a task that waits for something says that it is alive.
const MARK_EVERY: Duration = Duration::from_secs(30);

/// How a task ended.
pub enum Ended<T> {
    Panicked,
    Returned(T),
}

/// What follows the end of a task.
pub enum Next {
    /// Start it again. The text says why it ended, for the log.
    Restart(String),
    /// It ended because its work is over.
    Done,
}

/// One task as health reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct TaskHealth {
    pub name: String,
    /// What a person calls it.
    pub label: String,
    /// `ok`; `stale` when the heartbeat is older than `stale_after_s`;
    /// `restarting` when the task ended and has not run for two minutes since.
    pub status: &'static str,
    /// False while it waits for its next start.
    pub running: bool,
    /// Since its last heartbeat, or since its start when there was none yet.
    pub heartbeat_age_s: u64,
    pub stale_after_s: u64,
    /// How often it was started again since LocalSky started.
    pub restarts: u64,
}

impl TaskHealth {
    /// One of LocalSky's own tasks that does not do its work.
    pub fn is_trouble(&self) -> bool {
        self.status != "ok" && !self.name.starts_with(SOURCE_PREFIX)
    }
}

struct State {
    beat: Instant,
    restarts: u64,
    /// It ended before; over once the current run has lasted.
    failed: bool,
    /// None while it waits for its next start.
    running_since: Option<Instant>,
}

impl State {
    fn has_recovered(&self) -> bool {
        self.running_since
            .is_some_and(|at| at.elapsed() >= RECOVERED_AFTER)
    }
}

struct Entry {
    stale_after: Duration,
    state: Mutex<State>,
    /// What runs it. A heartbeat alone has none.
    run: Mutex<Option<JoinHandle<()>>>,
}

impl Entry {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A task's own handle to say that it is alive.
#[derive(Clone)]
pub struct Heartbeat(Arc<Entry>);

impl Heartbeat {
    /// Called in each round of the task's loop.
    pub fn mark(&self) {
        self.0.state().beat = Instant::now();
    }

    /// Wait for something that may take any length of time, a message above
    /// all. To wait is to be alive; to be stuck in the work after it is not.
    pub async fn while_waiting<F: Future>(&self, wait: F) -> F::Output {
        tokio::pin!(wait);
        loop {
            self.mark();
            tokio::select! {
                biased;
                out = &mut wait => {
                    self.mark();
                    return out;
                }
                () = tokio::time::sleep(MARK_EVERY) => {}
            }
        }
    }
}

/// Every background task of this start.
#[derive(Clone)]
pub struct Tasks {
    down: watch::Sender<bool>,
    entries: Arc<Mutex<BTreeMap<String, Arc<Entry>>>>,
}

impl Default for Tasks {
    fn default() -> Self {
        Self::new()
    }
}

impl Tasks {
    pub fn new() -> Self {
        Self {
            down: watch::channel(false).0,
            entries: Arc::default(),
        }
    }

    /// End every supervised task where it waits. None starts again.
    pub fn shut_down(&self) {
        self.down.send_replace(true);
    }

    pub fn shutdown_signal(&self) -> ShutdownSignal {
        self.down.subscribe()
    }

    /// End one task where it waits. Once this returns nothing of it runs any
    /// more: its connections are closed, it does not start again, and its name
    /// is free for the task that takes its place.
    pub async fn stop(&self, name: &str) {
        let Some(entry) = self.entries().remove(name) else {
            return;
        };
        let run = entry.run.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(run) = run {
            run.abort();
            let _ = run.await;
        }
    }

    /// Run `task` for as long as LocalSky runs. It gets its heartbeat and a
    /// copy of `with`, a new copy for each start; what has to outlast a
    /// restart is shared in there. Health calls it stale when its heartbeat is
    /// older than `stale_after`.
    pub fn supervise<S, F, Fut>(&self, name: &str, stale_after: Duration, with: S, task: F)
    where
        S: Clone + Send + 'static,
        F: Fn(Heartbeat, S) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.start(name, stale_after, LONGEST_WAIT, with, task, start_again);
    }

    /// `supervise` for a task that passes on what others send it. It waits
    /// for them with `Heartbeat::while_waiting`.
    pub fn supervise_events<S, F, Fut>(&self, name: &str, with: S, task: F)
    where
        S: Clone + Send + 'static,
        F: Fn(Heartbeat, S) -> Fut + Send + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.start(
            name,
            STALE_AFTER,
            LONGEST_WAIT_EVENTS,
            with,
            task,
            start_again,
        );
    }

    /// `supervise` for a task that may finish: `after` looks at how it ended.
    pub fn supervise_until<S, F, Fut, E>(&self, name: &str, with: S, task: F, after: E)
    where
        S: Clone + Send + 'static,
        F: Fn(Heartbeat, S) -> Fut + Send + 'static,
        Fut: Future + Send + 'static,
        Fut::Output: Send + 'static,
        E: Fn(Ended<Fut::Output>) -> Next + Send + 'static,
    {
        self.start(name, STALE_AFTER, LONGEST_WAIT, with, task, after);
    }

    /// The heartbeat alone, for a task that something else starts again.
    pub fn watch(&self, name: &str, stale_after: Duration) -> Heartbeat {
        let now = Instant::now();
        let entry = Arc::new(Entry {
            stale_after,
            state: Mutex::new(State {
                beat: now,
                restarts: 0,
                failed: false,
                running_since: Some(now),
            }),
            run: Mutex::default(),
        });
        self.entries().insert(name.to_string(), entry.clone());
        Heartbeat(entry)
    }

    /// Every task, by name.
    pub fn report(&self) -> Vec<TaskHealth> {
        self.entries()
            .iter()
            .map(|(name, entry)| {
                let state = entry.state();
                let age = state.beat.elapsed();
                TaskHealth {
                    name: name.clone(),
                    label: label(name),
                    status: if age > entry.stale_after {
                        "stale"
                    } else if state.failed && !state.has_recovered() {
                        "restarting"
                    } else {
                        "ok"
                    },
                    running: state.running_since.is_some(),
                    heartbeat_age_s: age.as_secs(),
                    stale_after_s: entry.stale_after.as_secs(),
                    restarts: state.restarts,
                }
            })
            .collect()
    }

    /// How long a task has given no sign, once that is longer than its bound.
    pub fn stale_for(&self, name: &str) -> Option<Duration> {
        let entry = self.entries().get(name).cloned()?;
        let age = entry.state().beat.elapsed();
        (age > entry.stale_after).then_some(age)
    }

    fn entries(&self) -> MutexGuard<'_, BTreeMap<String, Arc<Entry>>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start<S, F, Fut, E>(
        &self,
        name: &str,
        stale_after: Duration,
        longest_wait: Duration,
        with: S,
        task: F,
        after: E,
    ) where
        S: Clone + Send + 'static,
        F: Fn(Heartbeat, S) -> Fut + Send + 'static,
        Fut: Future + Send + 'static,
        Fut::Output: Send + 'static,
        E: Fn(Ended<Fut::Output>) -> Next + Send + 'static,
    {
        let beat = self.watch(name, stale_after);
        let entry = beat.0.clone();
        let name = name.to_string();
        // Held here, so the signal outlives whoever started the task.
        let tasks = self.clone();
        let run = tokio::spawn(async move {
            let mut down = tasks.shutdown_signal();
            let mut wait = SHORTEST_WAIT;
            loop {
                let run = AssertUnwindSafe(task(beat.clone(), with.clone())).catch_unwind();
                let ended = tokio::select! {
                    biased;
                    () = asked_to_stop(&mut down) => return,
                    out = run => match out {
                        Ok(value) => Ended::Returned(value),
                        Err(_) => Ended::Panicked,
                    },
                };
                let panicked = matches!(ended, Ended::Panicked);
                let why = match after(ended) {
                    Next::Restart(why) => why,
                    Next::Done => {
                        tasks.entries().remove(&name);
                        return;
                    }
                };
                {
                    let mut state = beat.0.state();
                    if state.has_recovered() {
                        wait = SHORTEST_WAIT;
                    }
                    state.failed = true;
                    state.running_since = None;
                }
                let wait_s = wait.as_secs();
                if panicked {
                    tracing::error!(task = %name, wait_s, "background task {why}; starting it again");
                } else {
                    tracing::warn!(task = %name, wait_s, "background task {why}; starting it again");
                }
                tokio::select! {
                    biased;
                    () = asked_to_stop(&mut down) => return,
                    () = tokio::time::sleep(wait) => {}
                }
                wait = (wait * 2).min(longest_wait);
                let mut state = beat.0.state();
                state.restarts += 1;
                state.running_since = Some(Instant::now());
            }
        });
        *entry.run.lock().unwrap_or_else(|e| e.into_inner()) = Some(run);
    }
}

/// A task that runs for as long as LocalSky runs has no good way to end.
fn start_again(ended: Ended<()>) -> Next {
    Next::Restart(
        match ended {
            Ended::Panicked => "panicked",
            Ended::Returned(()) => "ended",
        }
        .into(),
    )
}

async fn asked_to_stop(down: &mut ShutdownSignal) {
    let _ = down.wait_for(|down| *down).await;
}

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tests;
