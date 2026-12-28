//! What the running parts are built from, as hashes of their settings.
//!
//! A part is rebuilt, or waits for a restart, when the hash of what it was
//! built from differs from the hash of what is stored. The hash takes the whole
//! serialized entry and leaves out only what is named here. So a new setting
//! counts as a change until somebody writes down that it is read live.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::config::schema::{Config, ControllerEntry, SourceEntry, SourceKind, ZoneConfig};

/// The settings of a source that no adapter keeps: the live store ranks by the
/// first and ages by the second, and both reach it with the save.
pub(super) const SOURCE_LIVE: [&str; 2] = ["priority", "max_age_s"];

/// All of a zone that a controller is built from.
pub(super) const ZONE_BINDING: [&str; 2] = ["controller_id", "controller_station"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Fingerprint([u8; 32]);

/// The keys of an object come sorted, so the same settings give the same hash
/// whatever file or request they came from.
fn hash(value: &Value) -> Fingerprint {
    Fingerprint(Sha256::digest(value.to_string().as_bytes()).into())
}

/// Settings that were stored have been written as JSON before.
fn json(part: &impl Serialize) -> Value {
    serde_json::to_value(part).unwrap_or_default()
}

/// One source. A source that asks for the weather of a place is built from the
/// place too.
pub(super) fn source(cfg: &Config, entry: &SourceEntry) -> Fingerprint {
    let mut value = json(&SourceEntry {
        source: without_reset_times(&entry.source),
        ..entry.clone()
    });
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|name, _| !SOURCE_LIVE.contains(&name.as_str()));
        if entry.source.needs_location() || matches!(entry.source, SourceKind::Blitzortung(_)) {
            fields.insert("location".into(), json(&cfg.deployment.location));
            fields.insert("timezone".into(), json(&cfg.deployment.timezone));
        }
    }
    hash(&value)
}

/// The time at which a gauge starts its day again is read by `rain_reset_map`
/// and by no adapter.
fn without_reset_times(source: &SourceKind) -> SourceKind {
    let mut source = source.clone();
    match &mut source {
        SourceKind::Mqtt(c) => c.subscriptions.iter_mut().for_each(|s| s.resets_at = None),
        SourceKind::HttpWebhook(c) => c.fields.iter_mut().for_each(|f| f.resets_at = None),
        SourceKind::RestPoll(c) => c.fields.iter_mut().for_each(|f| f.resets_at = None),
        SourceKind::HaPassthrough(c) => c.rain_resets_at = None,
        _ => {}
    }
    source
}

/// The sources that run, by id. One that is switched off has nothing running,
/// and neither has one that asks for the weather of a place while there is none.
/// Open-Meteo has a task of its own kind.
pub(super) fn sources(cfg: &Config) -> BTreeMap<String, Fingerprint> {
    let located = cfg.deployment.location.is_set();
    cfg.sources
        .iter()
        .filter(|e| e.enabled && (located || !e.source.needs_location()))
        .filter(|e| !matches!(e.source, SourceKind::OpenMeteo(_)))
        .map(|e| (e.id.clone(), source(cfg, e)))
        .collect()
}

/// Open-Meteo runs without an entry too, and `None` when one switches it off.
pub(super) fn open_meteo(cfg: &Config) -> Option<(String, Fingerprint)> {
    let is_it = |e: &&SourceEntry| matches!(e.source, SourceKind::OpenMeteo(_));
    match cfg.sources.iter().find(is_it) {
        Some(entry) if !entry.enabled => None,
        Some(entry) => Some((entry.id.clone(), source(cfg, entry))),
        None => Some((
            "open_meteo".to_string(),
            hash(&json(&cfg.deployment.location)),
        )),
    }
}

pub(super) fn controller(entry: &ControllerEntry) -> Fingerprint {
    hash(&json(entry))
}

/// The controllers that run, by id.
pub(super) fn controllers(cfg: &Config) -> BTreeMap<String, Fingerprint> {
    let enabled = cfg.controllers.iter().filter(|e| e.enabled);
    enabled.map(|e| (e.id.clone(), controller(e))).collect()
}

/// The same with the valves of its zones, which a controller is built from too.
/// A zone counts for the controller its runs go to, the way
/// `ControllerRegistry::for_zone` picks it. So a zone that moves changes both.
pub(super) fn wired_controllers(cfg: &Config) -> BTreeMap<String, Fingerprint> {
    let enabled = || cfg.controllers.iter().filter(|e| e.enabled);
    let default = crate::controllers::default_entry(cfg).map(|e| e.id.as_str());
    let runs_on = |zone: &ZoneConfig| {
        let named = enabled().find(|e| e.id == zone.controller_id.trim());
        named.map(|e| e.id.as_str()).or(default)
    };
    let wired = enabled().map(|e| {
        let its = |(_, z): &(&String, &ZoneConfig)| runs_on(z) == Some(e.id.as_str());
        let zones = cfg.zones.iter().filter(its);
        let zones: BTreeMap<&String, Value> = zones.map(|(slug, z)| (slug, binding(z))).collect();
        (e.id.clone(), hash(&json(&(e, zones))))
    });
    wired.collect()
}

/// Which valve a zone opens. Everything else in a zone is read live.
fn binding(zone: &ZoneConfig) -> Value {
    let mut value = json(zone);
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|name, _| ZONE_BINDING.contains(&name.as_str()));
    }
    value
}

pub(super) fn zone(zone: &ZoneConfig) -> Fingerprint {
    hash(&binding(zone))
}

pub(super) fn zones(cfg: &Config) -> BTreeMap<String, Fingerprint> {
    let zones = cfg.zones.iter();
    zones.map(|(slug, z)| (slug.clone(), zone(z))).collect()
}

/// The publisher of the Home Assistant sensors: its broker as a whole, and the
/// name it gives this home.
pub(super) fn publisher(cfg: &Config) -> Fingerprint {
    let name = &cfg.deployment.display_name;
    hash(&json(&(name, &cfg.notifications.mqtt)))
}

pub(super) fn advisor(cfg: &Config) -> Fingerprint {
    hash(&json(&cfg.llm))
}

#[cfg(test)]
#[path = "wiring_tests.rs"]
mod tests;
