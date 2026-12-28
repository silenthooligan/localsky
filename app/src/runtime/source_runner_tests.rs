use super::*;
use crate::config::schema::SourceEntry;
use axum::http::StatusCode;
use serde_json::{json, Value};
use tokio::sync::broadcast::Receiver;

/// The synthetic source of the demo: one reading at its start and one every
/// three seconds, without any network.
fn station(id: &str, rate: f64) -> SourceEntry {
    entry(id, "demo_replay", json!({ "rate": rate }))
}

fn webhook(id: &str, token: &str) -> SourceEntry {
    let field = json!({ "field": "air_temp_f", "json_path": "t" });
    let config = json!({ "path": "/ingest/x", "token": token, "fields": [field] });
    entry(id, "http_webhook", config)
}

fn entry(id: &str, kind: &str, config: Value) -> SourceEntry {
    serde_json::from_value(json!({ "id": id, "kind": kind, "config": config })).unwrap()
}

/// At no place, so nothing asks for a forecast.
fn cfg(sources: Vec<SourceEntry>) -> Config {
    Config {
        sources,
        ..Config::default()
    }
}

struct Install {
    runner: SourceRunner,
    tasks: Tasks,
    weather: Arc<TempestStore>,
    reachable: SourceReachability,
    bus: SourceBus,
    heard: Receiver<SourceEvent>,
}

impl Install {
    fn new() -> Self {
        Self::set_up(false)
    }

    fn set_up(demo: bool) -> Self {
        let (bus, heard) = tokio::sync::broadcast::channel(256);
        let (tasks, weather) = (Tasks::new(), Arc::new(TempestStore::new()));
        let reachable = SourceReachability::default();
        let missing = std::env::temp_dir().join("localsky-source-runner-has-no-file.toml");
        let runner = SourceRunner::new(SourceParts {
            tasks: tasks.clone(),
            bus: bus.clone(),
            weather: weather.clone(),
            reachable: reachable.clone(),
            config: Arc::new(FileConfigStore::new(missing)),
            kept: None,
            demo,
        });
        let rx = bus.subscribe();
        let live = runner.live_current();
        crate::sources::snapshot_bridge::spawn(&tasks, rx, weather.clone(), live);
        Self {
            runner,
            tasks,
            weather,
            reachable,
            bus,
            heard,
        }
    }

    /// Save `cfg` and count what `id` reports from then on, for so many seconds.
    async fn readings(&mut self, cfg: &Config, id: &str, seconds: u64) -> usize {
        self.heard = self.heard.resubscribe();
        self.runner.apply(cfg).await;
        tokio::time::sleep(Duration::from_secs(seconds)).await;
        let mut count = 0;
        while let Ok(event) = self.heard.try_recv() {
            let from =
                matches!(&event, SourceEvent::Observation { source_id, .. } if source_id == id);
            count += usize::from(from);
        }
        count
    }

    /// The sources that run, with how often each was started again.
    fn running(&self) -> Vec<(String, u64)> {
        let report = self.tasks.report().into_iter();
        let source = |name: String| name.strip_prefix(SOURCE_PREFIX).map(String::from);
        report
            .filter_map(|t| source(t.name).map(|id| (id, t.restarts)))
            .collect()
    }
}

/// A source with other settings takes the place of the old one: it reports at
/// once, and nobody hears the old one again.
#[tokio::test(start_paused = true)]
async fn a_changed_source_is_replaced_and_never_runs_twice() {
    let mut home = Install::new();
    for rate in [10.0, 20.0, 30.0] {
        let yard = cfg(vec![station("yard", rate)]);
        // At 0, 3, 6 and 9 seconds. A second copy would double that.
        assert_eq!(home.readings(&yard, "yard", 10).await, 4);
        assert_eq!(home.running(), [("yard".to_string(), 0)]);
    }
    let both = cfg(vec![station("yard", 30.0), station("roof", 10.0)]);
    assert_eq!(home.readings(&both, "roof", 10).await, 4);
    assert_eq!(home.running().len(), 2);
}

/// Taken away, and put back with Undo.
#[tokio::test(start_paused = true)]
async fn a_source_that_was_removed_comes_back_once() {
    let mut home = Install::new();
    let with = cfg(vec![station("yard", 10.0)]);
    home.readings(&with, "yard", 10).await;
    let last = home.weather.snapshot().air_temp_f;
    assert_ne!(last, 0.0);
    home.reachable.report("yard", true, 1);

    let none = cfg(Vec::new());
    assert_eq!(home.readings(&none, "yard", 60).await, 0);
    assert!(home.running().is_empty());
    assert!(home.runner.live_current().load().is_empty());
    assert_eq!(home.reachable.reachable("yard"), None, "nobody asks it");
    assert_eq!(
        home.weather.snapshot().air_temp_f,
        last,
        "its reading stays"
    );

    assert_eq!(home.readings(&with, "yard", 10).await, 4);
    assert_eq!(home.running(), [("yard".to_string(), 0)]);
    assert!(home.runner.live_current().load()["yard"]);
}

/// A save that changes something else leaves a source alone: no new login, no
/// new connection.
#[tokio::test(start_paused = true)]
async fn a_source_nobody_changed_goes_on() {
    let mut home = Install::new();
    let mut settings = cfg(vec![station("yard", 10.0), webhook("gate", "a")]);
    home.readings(&settings, "yard", 10).await;
    let gate = |home: &Install| home.runner.receivers().load().webhooks[0].clone();
    let first = gate(&home);
    settings.sources[0].priority = 90;
    settings.sources[1].max_age_s = Some(900);
    settings.engine.skip_rules.rain_skip_in = 0.9;
    // Its next reading comes after 12 seconds. Had it started again, one would
    // come at once.
    assert_eq!(home.readings(&settings, "yard", 1).await, 0);
    assert!(Arc::ptr_eq(&first, &gate(&home)));
    settings.sources[1] = webhook("gate", "b");
    assert_eq!(home.readings(&settings, "yard", 2).await, 1);
    assert!(!Arc::ptr_eq(&first, &gate(&home)));
    assert_eq!(home.runner.receivers().load().webhooks.len(), 1);
}

/// A device may post as soon as its source is saved, and no longer once it is
/// removed. The routes are the ones of the start.
#[tokio::test]
async fn a_saved_receiver_answers_without_a_restart() {
    let home = Install::new();
    let routes = crate::api::ingest::router(crate::api::ingest::IngestState {
        receivers: home.runner.receivers(),
        sensor_history: None,
    });
    let post = async |token: &str| {
        let ask = axum::http::Request::post("/webhook/gate").header("x-localsky-token", token);
        let ask = ask.body(axum::body::Body::from(r#"{"t": 71.5}"#)).unwrap();
        let answer = tower::ServiceExt::oneshot(routes.clone(), ask).await;
        answer.unwrap().status()
    };
    assert_eq!(post("a").await, StatusCode::NOT_FOUND);
    home.runner.apply(&cfg(vec![webhook("gate", "a")])).await;
    assert_eq!(post("a").await, StatusCode::OK);
    home.runner.apply(&cfg(vec![webhook("gate", "b")])).await;
    assert_eq!(post("a").await, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(post("b").await, StatusCode::OK);
    home.runner.apply(&cfg(Vec::new())).await;
    assert_eq!(post("b").await, StatusCode::NOT_FOUND);
    drop(home.bus);
}

/// A source that was not built is not taken for one that runs, or no later save
/// would try it again. The demo builds none that asks anybody.
#[tokio::test]
async fn only_a_source_that_was_built_counts_as_running() {
    let home = Install::set_up(true);
    let both = cfg(vec![station("yard", 10.0), webhook("gate", "a")]);
    home.runner.apply(&both).await;
    let running = home.runner.0.running.lock().await;
    let ids: Vec<&String> = running.sources.keys().collect();
    assert_eq!(ids, ["gate"]);
}

/// Without an entry Open-Meteo runs; an entry switches it off.
#[tokio::test(start_paused = true)]
async fn open_meteo_follows_its_entry() {
    let home = Install::new();
    let runs = || home.tasks.report().iter().any(|t| t.name == "open_meteo");
    home.runner.apply(&cfg(Vec::new())).await;
    assert!(runs());
    let mut off = cfg(vec![entry("open_meteo", "open_meteo", json!({}))]);
    off.sources[0].enabled = false;
    home.runner.apply(&off).await;
    assert!(!runs());
    off.sources[0].enabled = true;
    home.runner.apply(&off).await;
    assert!(runs());
}
