//! What this process runs on, and what the stored settings still wait for.
//!
//! Every save is compared with this, not with the settings before it: two saves
//! that take each other back leave nothing to wait for, and a third save does
//! not hide what the first one changed.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;

use super::wiring::{self, Fingerprint};
use super::{ControllerRunner, SourceRunner};
use crate::config::schema::{Config, DeploymentMode};
use crate::controllers::restart::Waiting;
use crate::engine::scripting::CompiledScripts;

/// The settings each part was built from.
struct Built {
    /// This start found no settings, so no controller and no zone of the later
    /// ones runs.
    nothing: bool,
    /// Latitude, longitude and the time zone they give, or the one that is set.
    place: (f64, f64, Option<String>),
    zone_states: DeploymentMode,
    ha_prefix: String,
    controllers: BTreeMap<String, Fingerprint>,
    zones: BTreeMap<String, Fingerprint>,
    /// `None` while it is switched off.
    publisher: Option<Fingerprint>,
    advisor: Fingerprint,
}

impl Built {
    fn from(cfg: &Config) -> Self {
        let site = &cfg.deployment;
        let zone = crate::timeutil::resolve_tz(cfg).map(|tz| tz.name().to_string());
        let broker = cfg.notifications.mqtt.as_ref();
        let publishes =
            cfg.features.enable_mqtt_publish && broker.is_some_and(|b| b.publish_enabled);
        Self {
            nothing: false,
            place: (site.location.lat, site.location.lon, zone),
            zone_states: site.mode,
            ha_prefix: site.ha_sprinkler_prefix.clone(),
            controllers: wiring::controllers(cfg),
            zones: wiring::zones(cfg),
            publisher: publishes.then(|| wiring::publisher(cfg)),
            advisor: wiring::advisor(cfg),
        }
    }
}

#[derive(Clone)]
pub struct Running {
    built: Arc<Mutex<Built>>,
    /// `None` in a test that has no sources.
    sources: Option<SourceRunner>,
    /// `None` where nothing waters: in the demo, without a history database, and
    /// after a start that found no settings.
    controllers: Option<ControllerRunner>,
    scripts: Arc<ArcSwap<CompiledScripts>>,
}

fn holds(text: &str) -> Waiting {
    Waiting {
        text: text.to_string(),
        holds_watering: true,
        needs_restart: true,
    }
}

/// Watering goes on with the settings that run.
fn waits(text: &str) -> Waiting {
    Waiting {
        holds_watering: false,
        ..holds(text)
    }
}

impl Running {
    /// What this start was built from: `None` when it found no settings.
    pub fn of(cfg: Option<&Config>) -> Self {
        let mut built = Built::from(cfg.unwrap_or(&Config::default()));
        built.nothing = cfg.is_none();
        Self {
            built: Arc::new(Mutex::new(built)),
            sources: None,
            controllers: None,
            scripts: Arc::default(),
        }
    }

    pub fn with_sources(self, sources: SourceRunner) -> Self {
        Self {
            sources: Some(sources),
            ..self
        }
    }

    pub fn with_controllers(self, controllers: Option<ControllerRunner>) -> Self {
        Self {
            controllers,
            ..self
        }
    }

    /// The handle the watering decision reads the skip rules from.
    pub fn with_scripts(self, scripts: Arc<ArcSwap<CompiledScripts>>) -> Self {
        Self { scripts, ..self }
    }

    /// Compile the skip rules again. The caller holds the command barrier.
    pub(super) fn load_scripts(&self, cfg: &Config) {
        let compiled = CompiledScripts::compile(&cfg.scripting.skip_rules);
        self.scripts.store(Arc::new(compiled));
    }

    /// Take note of what was stored. The caller holds the command barrier alone.
    pub(super) fn saved(&self, cfg: &Config) {
        if let Some(controllers) = &self.controllers {
            controllers.saved(cfg);
        }
    }

    /// Start, stop and replace the sources and the controllers a save changed.
    pub(super) async fn follow(&self, cfg: &Config) {
        if let Some(sources) = &self.sources {
            sources.apply(cfg).await;
        }
        if let Some(controllers) = &self.controllers {
            controllers.settled().await;
        }
    }

    /// The first settings of a start that found none.
    pub(super) fn first_save(&self, cfg: &Config) {
        *self.built.lock().unwrap() = Built {
            nothing: true,
            ..Built::from(cfg)
        };
    }

    /// What `cfg` asks for that does not run.
    pub(super) fn waiting(&self, cfg: &Config) -> Vec<Waiting> {
        let built = self.built.lock().unwrap();
        let new = Built::from(cfg);
        let mut out = Vec::new();
        if built.place != new.place {
            out.push(holds("Your location or timezone changed."));
        }
        if built.nothing {
            out.extend(never_built(cfg));
        } else if self.controllers.is_none() {
            if built.controllers != new.controllers {
                out.push(holds(
                    "A sprinkler controller was added, removed or changed.",
                ));
            }
            if !built.zones.keys().eq(new.zones.keys()) {
                out.push(holds("Zones were added, removed or renamed."));
            }
            let moved = |(slug, valve): (&String, &Fingerprint)| {
                new.zones.get(slug).is_some_and(|now| now != valve)
            };
            if built.zones.iter().any(moved) {
                out.push(holds("A zone now uses another controller or valve."));
            }
        }
        if built.zone_states != new.zone_states {
            out.push(holds("LocalSky now reads zone states from somewhere else (Home Assistant or the controller itself)."));
        }
        // The API of the zones and the reading of their states use one prefix.
        if built.ha_prefix != new.ha_prefix {
            out.push(holds(
                "The Home Assistant controller entity prefix changed.",
            ));
        }
        if built.publisher != new.publisher {
            out.push(waits(
                "The MQTT discovery settings for Home Assistant changed.",
            ));
        }
        if built.advisor != new.advisor {
            out.push(waits("The settings for AI explanations changed."));
        }
        out
    }
}

/// What a start with `cfg` builds and a start without any settings did not.
/// What is switched off is never built, so nothing waits for it.
pub(crate) fn never_built(cfg: &Config) -> Vec<Waiting> {
    let mut out = Vec::new();
    if cfg.controllers.iter().any(|c| c.enabled) {
        out.push(holds("Your controllers are not connected yet."));
    }
    if !cfg.zones.is_empty() {
        out.push(holds("Your zones are not on the watering schedule yet."));
    }
    out
}
