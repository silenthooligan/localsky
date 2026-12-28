//! The weather sources that run, and what a save changes about them.
//!
//! Each source has one task. A save ends the task of a source that is gone,
//! switched off or set up differently, waits until nothing of it runs, and only
//! then starts the one that takes its place. A source nobody changed keeps its
//! task, its connection and its login. What a source has reported stays: a
//! station that is back finds its history, and its last reading counts for as
//! long as it would have if the station had fallen silent.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;
use tokio::sync::Mutex;

use super::wiring::{self, Fingerprint};
use super::{build_receiver_sources, build_sources, tell_source_natures};
use crate::config::schema::{Config, SourceKind};
use crate::config_files::FileConfigStore;
use crate::live_weather::TempestStore;
use crate::persistence::UpstreamCacheStore;
use crate::ports::weather_source::{ShutdownSignal, SourceBus, SourceEvent, WeatherSource};
use crate::sources::{poll::report_diagnostic, EcowittLocal, HttpWebhook, SourceReachability};
use crate::tasks::{Ended, Heartbeat, Next, Tasks, SOURCE_PREFIX};

/// The sources a device sends its readings to. They have no task.
#[derive(Default, Clone)]
pub struct Receivers {
    pub ecowitt: Vec<Arc<EcowittLocal>>,
    pub webhooks: Vec<Arc<HttpWebhook>>,
}

/// Whether what a source reports are the readings of a station here.
pub type LiveCurrent = Arc<ArcSwap<HashMap<String, bool>>>;

pub struct SourceParts {
    pub tasks: Tasks,
    pub bus: SourceBus,
    pub weather: Arc<TempestStore>,
    pub reachable: SourceReachability,
    pub config: Arc<FileConfigStore>,
    /// Where NWS keeps its address lookups.
    pub kept: Option<UpstreamCacheStore>,
    /// The demo asks nobody: only its receivers are set up.
    pub demo: bool,
}

#[derive(Clone)]
pub struct SourceRunner(Arc<Inner>);

struct Inner {
    parts: SourceParts,
    receivers: Arc<ArcSwap<Receivers>>,
    live_current: LiveCurrent,
    /// Held for as long as a change takes: the next save waits for it.
    running: Mutex<Running>,
}

#[derive(Default)]
struct Running {
    sources: BTreeMap<String, Source>,
    open_meteo: Option<(String, Fingerprint)>,
}

struct Source {
    built_from: Fingerprint,
    /// It holds the port of the Tempest hub.
    hub: bool,
}

impl SourceRunner {
    /// Nothing runs before the first `apply`.
    pub fn new(parts: SourceParts) -> Self {
        Self(Arc::new(Inner {
            parts,
            receivers: Arc::default(),
            live_current: LiveCurrent::default(),
            running: Mutex::default(),
        }))
    }

    pub fn receivers(&self) -> Arc<ArcSwap<Receivers>> {
        self.0.receivers.clone()
    }

    pub fn live_current(&self) -> LiveCurrent {
        self.0.live_current.clone()
    }

    /// Run the sources of `cfg`, and no others. The change goes on to its end
    /// when the caller goes away: a page may be closed right after its save.
    pub async fn apply(&self, cfg: &Config) {
        let (inner, cfg) = (self.0.clone(), cfg.clone());
        let change = tokio::spawn(async move { inner.change(&cfg).await });
        if let Err(error) = change.await {
            tracing::error!(%error, "the weather sources could not all be set up");
        }
    }
}

impl Inner {
    async fn change(&self, cfg: &Config) {
        let mut running = self.running.lock().await;
        let wanted = wiring::sources(cfg);
        let kept = |id: &String, was: &Source| wanted.get(id) == Some(&was.built_from);
        let ended = running.sources.extract_if(.., |id, was| !kept(id, was));
        let ended: Vec<(String, Source)> = ended.collect();
        self.end(&ended).await;
        tell_source_natures(&self.parts.weather, cfg);
        self.start_new(cfg, wanted, &mut running);
        if !self.parts.demo {
            self.open_meteo(cfg, &mut running).await;
        }
    }

    async fn end(&self, ended: &[(String, Source)]) {
        if ended.is_empty() {
            return;
        }
        let over = |id: &str| ended.iter().any(|(ended, _)| ended == id);
        self.receivers.rcu(|now| {
            let mut left = Receivers::clone(now);
            left.ecowitt.retain(|s| !over(WeatherSource::id(&**s)));
            left.webhooks.retain(|s| !over(WeatherSource::id(&**s)));
            left
        });
        for (id, _) in ended {
            self.parts.tasks.stop(&format!("{SOURCE_PREFIX}{id}")).await;
            tracing::info!(source = %id, "weather source stopped");
        }
        self.last_words().await;
        self.live_current.rcu(|now| {
            let mut left = HashMap::clone(now);
            left.retain(|id, _| !over(id));
            left
        });
        for (id, was) in ended {
            if was.hub {
                use crate::tempest::listener::{set_status, ListenerStatus};
                set_status(ListenerStatus::NotConfigured);
            }
            self.forget(id);
        }
    }

    /// Let the bus hand out what the old ones said last, so that none of it is
    /// taken for the word of the one that comes next. Nobody waits for a
    /// listener that is stuck.
    async fn last_words(&self) {
        for _ in 0..20 {
            if self.parts.bus.is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Whether it answered, and why not, says nothing about what comes after
    /// it. Its water meter reads nothing from now on.
    fn forget(&self, id: &str) {
        self.parts.reachable.forget(id);
        self.parts.weather.invalidate_flow_source(id);
    }

    fn start_new(
        &self,
        cfg: &Config,
        wanted: BTreeMap<String, Fingerprint>,
        running: &mut Running,
    ) {
        let parts = &self.parts;
        let mut new = cfg.clone();
        new.sources.retain(|e| !running.sources.contains_key(&e.id));
        let (ecowitt, webhooks) = build_receiver_sources(&new, parts.bus.clone());
        let polling = if parts.demo {
            Vec::new()
        } else {
            build_sources(&new, Some(parts.config.clone()), parts.kept.clone())
        };
        let mut live = HashMap::clone(&self.live_current.load());
        let mut runs_now = |s: &dyn WeatherSource| {
            live.insert(s.id().to_string(), s.capabilities().live_current);
            // Only what was built is running. The next save tries the rest again.
            let entry = new.sources.iter().find(|e| e.id == s.id());
            if let (Some(entry), Some(of)) = (entry, wanted.get(s.id())) {
                let hub = matches!(entry.source, SourceKind::TempestUdp(_));
                let source = Source {
                    built_from: *of,
                    hub,
                };
                running.sources.insert(entry.id.clone(), source);
            }
        };
        polling.iter().for_each(|s| runs_now(&**s));
        ecowitt.iter().for_each(|s| runs_now(&**s));
        webhooks.iter().for_each(|s| runs_now(&**s));
        self.live_current.store(Arc::new(live));
        self.receivers.rcu(|now| {
            let mut all = Receivers::clone(now);
            all.ecowitt.extend(ecowitt.iter().cloned());
            all.webhooks.extend(webhooks.iter().cloned());
            all
        });
        if !polling.is_empty() {
            tracing::info!(count = polling.len(), "spawning configured weather sources");
        }
        for source in polling {
            supervise(&parts.tasks, source, parts.bus.clone());
        }
    }

    /// Open-Meteo is the default that needs no key and the last to fall back
    /// on. It runs unless an entry switches it off, even before there are
    /// settings, and then waits for a place.
    async fn open_meteo(&self, cfg: &Config, running: &mut Running) {
        let wanted = wiring::open_meteo(cfg);
        if wanted == running.open_meteo {
            return;
        }
        let parts = &self.parts;
        if let Some((id, _)) = running.open_meteo.take() {
            parts.tasks.stop("open_meteo").await;
            self.last_words().await;
            self.forget(&id);
        }
        let Some((id, _)) = &wanted else {
            tracing::info!(
                "Open-Meteo forecast disabled by config; relying on other forecast sources"
            );
            return;
        };
        let at = &cfg.deployment.location;
        crate::forecast_feed::spawn_forecast_refresher(
            &parts.tasks,
            parts.bus.clone(),
            id.clone(),
            Some((at.lat, at.lon)),
            Some(parts.config.clone()),
        );
        running.open_meteo = wanted;
    }
}

/// A source's run() returning Err or PANICKING (a parser bug on a
/// malformed provider payload) must not silently drop that source until
/// a restart, reading "offline" in /api/health for days. One that returns
/// Ok stopped itself: it has nothing to do in this configuration.
fn supervise(tasks: &Tasks, source: Arc<dyn WeatherSource>, bus: SourceBus) {
    let id = source.id().to_string();
    let name = format!("{SOURCE_PREFIX}{id}");
    let own = (source, bus.clone(), tasks.shutdown_signal());
    let run = |beat: Heartbeat, own| async move {
        let (source, bus, shutdown): (Arc<dyn WeatherSource>, SourceBus, ShutdownSignal) = own;
        // The adapters own their loops. How long a source has been quiet is in
        // its own health.
        beat.while_waiting(source.run(bus, shutdown)).await
    };
    tasks.supervise_until(&name, own, run, move |ended| {
        // A stopped or failed adapter cannot keep its last successful
        // reachability verdict while the supervisor waits to restart it.
        let _ = bus.send(SourceEvent::Reachability {
            source_id: id.clone(),
            reachable: false,
        });
        let failure = match ended {
            Ended::Returned(Ok(())) => return Next::Done,
            Ended::Returned(Err(e)) => crate::diagnostics::from_anyhow(&e, "weather source worker"),
            Ended::Panicked => crate::failure::Failure::new(
                crate::failure::FailureCode::TaskPanic,
                "weather source worker",
            ),
        };
        report_diagnostic(&bus, &id, Some(failure.clone()));
        Next::Restart(format!("failed: {failure}"))
    });
}

#[cfg(test)]
#[path = "source_runner_tests.rs"]
mod tests;
