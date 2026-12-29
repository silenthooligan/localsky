use super::*;
use crate::api::health::{health_report, HealthState, Started};
use crate::push::{PushDispatcher, PushEvent};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::time::sleep;

const HOUR: Duration = Duration::from_secs(3600);

fn named(tasks: &Tasks, name: &str) -> TaskHealth {
    let report = tasks.report();
    report.into_iter().find(|t| t.name == name).unwrap()
}

/// A configured install at a placeholder location, so nothing but a task can
/// make it degraded.
fn install(name: &str, tasks: &Tasks) -> (HealthState, std::path::PathBuf) {
    let folder = std::env::temp_dir().join(format!("localsky-tasks-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let config = folder.join("localsky.toml");
    let text = "schema_version = 2\n[deployment.location]\nlat = 10.0\nlon = 10.0\n";
    std::fs::write(&config, text).unwrap();
    let state = HealthState {
        started: Started::now(),
        config_store: Some(Arc::new(crate::config_files::FileConfigStore::new(config))),
        sensor_history: None,
        tempest_store: None,
        forecast_store: None,
        irrigation_store: None,
        source_last_seen: None,
        source_reachable: None,
        active_runs: None,
        tasks: Some(tasks.clone()),
    };
    (state, folder)
}

#[tokio::test(start_paused = true)]
async fn a_task_that_panics_once_runs_again_and_is_counted() {
    let tasks = Tasks::new();
    let starts = Arc::new(AtomicUsize::new(0));
    tasks.supervise(
        "once",
        STALE_AFTER,
        starts.clone(),
        |beat, starts| async move {
            if starts.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("the first run");
            }
            loop {
                beat.mark();
                sleep(Duration::from_secs(10)).await;
            }
        },
    );
    sleep(Duration::from_secs(1)).await;
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert_eq!(named(&tasks, "once").status, "restarting");

    sleep(Duration::from_secs(5)).await;
    assert_eq!(starts.load(Ordering::SeqCst), 2);
    assert_eq!(named(&tasks, "once").restarts, 1);

    sleep(HOUR).await;
    assert_eq!(starts.load(Ordering::SeqCst), 2, "it kept running");
    let healthy = named(&tasks, "once");
    assert_eq!((healthy.status, healthy.restarts), ("ok", 1));
}

/// A task that returns is as gone as one that panics.
#[tokio::test(start_paused = true)]
async fn a_task_that_returns_runs_again() {
    let tasks = Tasks::new();
    let starts = Arc::new(AtomicUsize::new(0));
    tasks.supervise(
        "returns",
        STALE_AFTER,
        starts.clone(),
        |_, starts| async move {
            starts.fetch_add(1, Ordering::SeqCst);
        },
    );
    sleep(Duration::from_secs(3)).await;
    assert_eq!(starts.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn a_task_that_always_panics_waits_longer_each_time_and_health_names_it() {
    let tasks = Tasks::new();
    let starts: Arc<Mutex<Vec<Instant>>> = Arc::default();
    tasks.supervise("broken", HOUR, starts.clone(), |_, starts| async move {
        starts.lock().unwrap().push(Instant::now());
        panic!("every run");
    });
    sleep(Duration::from_secs(1200)).await;
    let waits: Vec<u64> = starts
        .lock()
        .unwrap()
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).as_secs())
        .collect();
    assert_eq!(waits, [2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);

    let (state, folder) = install("broken", &tasks);
    let report = health_report(state.clone(), true).await;
    assert_eq!(report.status, "degraded");
    let told: Vec<_> = report
        .tasks
        .iter()
        .map(|t| (t.name.as_str(), t.status))
        .collect();
    assert_eq!(told, [("broken", "restarting")]);
    // Without a sign-in the status is there and the detail is not.
    let anonymous = health_report(state, false).await;
    assert_eq!((anonymous.status, anonymous.tasks.len()), ("degraded", 0));
    let _ = std::fs::remove_dir_all(folder);
}

/// A run of two minutes counts as recovered, and the waits begin again with
/// the shortest. One second less does not.
#[tokio::test(start_paused = true)]
async fn two_minutes_without_a_failure_start_the_waits_over() {
    // How long each run lasts before it fails, in seconds. The last one stays.
    const RUNS: [u64; 7] = [0, 0, 0, 0, 119, 120, 0];
    let tasks = Tasks::new();
    let starts: Arc<Mutex<Vec<Instant>>> = Arc::default();
    tasks.supervise("flaky", HOUR, starts.clone(), |_, starts| async move {
        let run = {
            let mut starts = starts.lock().unwrap();
            starts.push(Instant::now());
            starts.len() - 1
        };
        match RUNS.get(run) {
            Some(lasts) => sleep(Duration::from_secs(*lasts)).await,
            None => std::future::pending().await,
        }
        panic!("run {run}");
    });
    sleep(HOUR).await;
    let starts = starts.lock().unwrap();
    let waits: Vec<u64> = starts
        .windows(2)
        .zip(RUNS)
        .map(|(pair, lasted)| (pair[1] - pair[0]).as_secs() - lasted)
        .collect();
    assert_eq!(waits, [2, 4, 8, 16, 32, 2, 4]);
}

#[tokio::test(start_paused = true)]
async fn a_heartbeat_past_its_bound_shows_in_health_and_metrics() {
    let tasks = Tasks::new();
    let _quick = tasks.watch("quick", Duration::from_secs(120));
    let _hourly = tasks.watch("hourly", HOUR * 2);
    let (state, folder) = install("stale", &tasks);
    sleep(Duration::from_secs(100)).await;
    assert_eq!(health_report(state.clone(), true).await.status, "ok");
    assert_eq!(tasks.stale_for("quick"), None);

    sleep(Duration::from_secs(100)).await;
    let report = health_report(state, true).await;
    assert_eq!(report.status, "degraded");
    let told: Vec<_> = report
        .tasks
        .iter()
        .map(|t| {
            (
                t.name.as_str(),
                t.status,
                t.heartbeat_age_s,
                t.stale_after_s,
            )
        })
        .collect();
    assert_eq!(
        told,
        [("hourly", "ok", 200, 7200), ("quick", "stale", 200, 120)]
    );
    assert_eq!(tasks.stale_for("quick"), Some(Duration::from_secs(200)));

    let metrics = crate::metrics::render_tasks(&tasks.report());
    for line in [
        "# TYPE localsky_task_heartbeat_age_seconds gauge",
        "localsky_task_heartbeat_age_seconds{task=\"quick\"} 200",
        "# TYPE localsky_task_restarts_total counter",
        "localsky_task_restarts_total{task=\"quick\"} 0",
    ] {
        assert!(metrics.lines().any(|l| l == line), "{line} in {metrics}");
    }
    let _ = std::fs::remove_dir_all(folder);
}

/// Says when it is dropped.
struct Alive(Arc<AtomicUsize>);

impl Alive {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count.clone())
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Nothing of a stopped task is left when `stop` returns, and it does not come
/// back, whether it ran, had ended by itself or was waiting to start again.
#[tokio::test(start_paused = true)]
async fn a_stopped_task_is_over_and_its_name_is_free() {
    let (tasks, alive) = (Tasks::new(), Arc::new(AtomicUsize::new(0)));
    let run = |panics: bool| {
        tasks.supervise(
            "part",
            STALE_AFTER,
            alive.clone(),
            move |_, alive| async move {
                let _here = Alive::new(&alive);
                sleep(Duration::from_secs(5)).await;
                assert!(!panics, "on purpose");
                std::future::pending::<()>().await;
            },
        );
    };
    run(false);
    sleep(Duration::from_secs(1)).await;
    assert_eq!(alive.load(Ordering::SeqCst), 1);
    tasks.stop("part").await;
    assert_eq!(alive.load(Ordering::SeqCst), 0);
    assert!(tasks.report().is_empty());

    run(true);
    sleep(Duration::from_secs(6)).await;
    assert_eq!(named(&tasks, "part").status, "restarting");
    tasks.stop("part").await;
    run(false);
    sleep(HOUR).await;
    assert_eq!(alive.load(Ordering::SeqCst), 1, "only the new one");
    assert_eq!(named(&tasks, "part").restarts, 0);
    tasks.stop("nobody").await;
}

/// A weather source answers for itself under `sources`.
#[tokio::test(start_paused = true)]
async fn a_source_that_starts_again_does_not_degrade_as_a_task() {
    let tasks = Tasks::new();
    let _beat = tasks.watch(&format!("{SOURCE_PREFIX}station"), STALE_AFTER);
    sleep(HOUR).await;
    let source = &tasks.report()[0];
    assert_eq!((source.status, source.is_trouble()), ("stale", false));
}

#[tokio::test(start_paused = true)]
async fn waiting_is_alive_and_being_stuck_is_not() {
    let tasks = Tasks::new();
    let beat = tasks.watch("listener", STALE_AFTER);
    let waiter = tokio::spawn(async move {
        beat.while_waiting(sleep(HOUR)).await;
        std::future::pending::<()>().await;
    });
    sleep(HOUR - Duration::from_secs(1)).await;
    assert_eq!(named(&tasks, "listener").status, "ok");
    sleep(STALE_AFTER * 2).await;
    assert_eq!(named(&tasks, "listener").status, "stale");
    waiter.abort();
}

/// Runs until it is dropped, and says so.
struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[tokio::test(start_paused = true)]
async fn shutdown_ends_the_running_and_the_waiting_task() {
    let tasks = Tasks::new();
    let running = Arc::new(AtomicUsize::new(0));
    tasks.supervise(
        "runs",
        STALE_AFTER,
        running.clone(),
        |_, running| async move {
            running.fetch_add(1, Ordering::SeqCst);
            let _running = Running(running);
            std::future::pending::<()>().await;
        },
    );
    let starts = Arc::new(AtomicUsize::new(0));
    tasks.supervise(
        "waits",
        STALE_AFTER,
        starts.clone(),
        |_, starts| async move {
            starts.fetch_add(1, Ordering::SeqCst);
            panic!("every run");
        },
    );
    sleep(Duration::from_secs(1)).await;
    assert_eq!(running.load(Ordering::SeqCst), 1);

    tasks.shut_down();
    sleep(HOUR).await;
    assert_eq!(running.load(Ordering::SeqCst), 0);
    assert_eq!(starts.load(Ordering::SeqCst), 1);
}

/// What arrives while a task waits to start again is still delivered, and the
/// message that broke it is not taken a second time.
#[tokio::test(start_paused = true)]
async fn a_bad_message_costs_itself_alone() {
    let tasks = Tasks::new();
    let (send, receive) = tokio::sync::broadcast::channel(16);
    let seen: Arc<Mutex<Vec<u32>>> = Arc::default();
    let shared = (Arc::new(tokio::sync::Mutex::new(receive)), seen.clone());
    tasks.supervise_events("passes_on", shared, |beat, (receive, seen)| async move {
        let mut receive = receive.lock().await;
        while let Ok(n) = beat.while_waiting(receive.recv()).await {
            assert_ne!(n, 2, "the bad one");
            seen.lock().unwrap().push(n);
        }
    });
    for n in [1, 2, 3] {
        send.send(n).unwrap();
    }
    sleep(Duration::from_secs(1)).await;
    send.send(4).unwrap();
    sleep(Duration::from_secs(5)).await;
    assert_eq!(*seen.lock().unwrap(), [1, 3, 4]);
}

/// An urgent alert must not wait minutes for the real one to start again,
/// however often it has failed.
#[tokio::test(start_paused = true)]
async fn the_notifications_start_again_within_seconds_every_time() {
    let tasks = Tasks::new();
    // With nobody left who could send, it ends as soon as it starts.
    drop(crate::push::spawn_dispatcher(&tasks, None));
    sleep(Duration::from_secs(300)).await;
    // After 2, 4 and 8 seconds every wait is 10. Waits that go on doubling
    // come to 7 starts in this time.
    let restarts = named(&tasks, "notifications").restarts;
    assert!(restarts >= 28, "{restarts}");
}

#[tokio::test(start_paused = true)]
async fn a_task_whose_work_is_over_is_not_started_again() {
    let tasks = Tasks::new();
    let starts = Arc::new(AtomicUsize::new(0));
    let run = |_, starts: Arc<AtomicUsize>| async move { starts.fetch_add(1, Ordering::SeqCst) };
    tasks.supervise_until("done", starts.clone(), run, |_| Next::Done);
    sleep(HOUR).await;
    assert_eq!(starts.load(Ordering::SeqCst), 1);
    assert!(tasks.report().is_empty());
}

/// Every task the code starts has its words for the Settings overview, no words
/// are left from one that is gone, and none of them is a word of ours.
#[test]
fn every_task_has_a_name_a_person_would_use() {
    use crate::engine::clock::{program_sources, without_tests};
    use std::collections::BTreeSet;
    let mut started = BTreeSet::from(
        [
            VALVE_REAPER,
            STARTUP_STOP,
            MQTT_CONTROLLER,
            ESPHOME_CONTROLLER,
        ]
        .map(String::from),
    );
    let mut without_a_literal = Vec::new();
    for file in program_sources("") {
        let of = file.file_name().unwrap().to_string_lossy();
        if of == "tasks.rs" || of.ends_with("_tests.rs") {
            continue;
        }
        let code = without_tests(&std::fs::read_to_string(&file).unwrap());
        for call in ["supervise", "supervise_events", "supervise_until", "watch"] {
            for start in code.split(&format!(".{call}(")).skip(1) {
                let name = start.split(',').next().unwrap().trim();
                match name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) {
                    Some(name) => {
                        started.insert(name.to_string());
                    }
                    None => without_a_literal.push(name.to_string()),
                }
            }
        }
    }
    // The valve check, the startup stops, the MQTT and ESPHome controllers and
    // the weather sources.
    without_a_literal.sort();
    assert_eq!(
        without_a_literal,
        ["&name", "&name", "&name", "&name", "VALVE_REAPER"]
    );
    let named: BTreeSet<String> = LABELS.iter().map(|(name, _)| name.to_string()).collect();
    assert_eq!(started, named, "the tasks of the code, and those in LABELS");

    let labels: BTreeSet<&str> = LABELS.iter().map(|&(_, label)| label).collect();
    assert_eq!(labels.len(), LABELS.len(), "two tasks go by the same words");
    for label in labels {
        for ours in ["task", "supervis", "heartbeat", "reaper", "_"] {
            assert!(!label.to_lowercase().contains(ours), "{label}");
        }
    }
    assert_eq!(label("startup_stop:2"), "Closing valves at startup");
    assert_eq!(
        label("source:ecowitt_gw"),
        "Weather source: Ecowitt gateway"
    );
}

/// A reaper that stopped reaches the owner the way an unclosed valve does,
/// once for each time it stops.
#[tokio::test(start_paused = true)]
async fn a_stale_valve_reaper_is_told_once_per_episode() {
    use crate::notifications::from_push_event;
    use crate::ports::NotificationEvent;
    use crate::refresher::shell::tell_of_stale_reaper;
    let tasks = Tasks::new();
    let (push, mut sent) = PushDispatcher::capturing();
    let told = AtomicBool::new(false);
    tell_of_stale_reaper(&tasks, &push, &told);
    let beat = tasks.watch(VALVE_REAPER, STALE_AFTER);
    tell_of_stale_reaper(&tasks, &push, &told);
    assert!(sent.try_recv().is_err(), "nothing is wrong yet");

    for _ in 0..2 {
        sleep(STALE_AFTER + Duration::from_secs(60)).await;
        tell_of_stale_reaper(&tasks, &push, &told);
        tell_of_stale_reaper(&tasks, &push, &told);
        let event = sent.try_recv().unwrap();
        assert!(matches!(
            event,
            PushEvent::ValveCheckStopped { silent_s: 360 }
        ));
        assert!(sent.try_recv().is_err(), "once");
        let Some(NotificationEvent::AnomalyDetected { severity, .. }) = from_push_event(&event, 0)
        else {
            panic!("ntfy and Slack hear of it too");
        };
        assert_eq!(severity, "critical");
        beat.mark();
        tell_of_stale_reaper(&tasks, &push, &told);
    }
}

/// A full queue drops the alert. That is not told, so it is sent again.
#[tokio::test(start_paused = true)]
async fn a_dropped_alert_about_the_valve_reaper_is_sent_again() {
    use crate::refresher::shell::tell_of_stale_reaper;
    let tasks = Tasks::new();
    let (push, mut sent) = PushDispatcher::capturing();
    let told = AtomicBool::new(false);
    let _beat = tasks.watch(VALVE_REAPER, STALE_AFTER);
    while push.try_emit(PushEvent::FlowWithoutCommand {
        gpm: 1.0,
        units: Default::default(),
    }) {}
    sleep(STALE_AFTER + Duration::from_secs(60)).await;
    tell_of_stale_reaper(&tasks, &push, &told);
    while let Ok(event) = sent.try_recv() {
        assert!(matches!(event, PushEvent::FlowWithoutCommand { .. }));
    }

    tell_of_stale_reaper(&tasks, &push, &told);
    let event = sent.try_recv().unwrap();
    assert!(matches!(event, PushEvent::ValveCheckStopped { .. }));
    tell_of_stale_reaper(&tasks, &push, &told);
    assert!(sent.try_recv().is_err(), "once");
}
