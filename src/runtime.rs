// Runtime assembly helpers: the functions the boot (`src/boot/`) calls
// to build the source, controller, device and LLM registries from a
// Config, plus the RuntimeHandles bundle the config hot-reload path
// swaps live handles through.
//
// There is one boot sequence and it lives in `src/boot/`. This module
// used to carry a second one, Runtime::boot, that its own header claimed
// main.rs called unconditionally. Nothing called it but two of its own
// tests. It reconciled in-flight runs in a way the live path never did,
// never ran the boot reconcile the live path always does, and drifted
// from the real boot with every release. A second boot sequence is a
// second truth; it is gone.

use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;
use tracing::warn;

use crate::config::schema::{Config, ControllerKind, LlmProviderKind, SourceEntry, SourceKind};
use crate::controllers::{
    Bhyve, DryRunController, HaServiceCall, HttpGeneric, Hydrawise, MqttCommand,
    OpenSprinklerDirect, Rachio, Rainbird,
};
use crate::llm::providers::{
    auto_detect::{default_probe_targets, detect, ProbeKind, ProbeTarget},
    OllamaProvider, OpenaiCompatProvider,
};
use crate::persistence::RunsStore;
use crate::ports::irrigation_controller::IrrigationController;
use crate::ports::llm_provider::LlmProvider;
use crate::ports::weather_source::{SourceEvent, WeatherSource};
use crate::sources::{
    AmbientWeather, DavisWll, DemoReplay, EcowittLocal, HaPassthrough, HttpWebhook, Lacrosse,
    MetNorway, MqttSubscribe, Netatmo, Nws, OpenWeather, PirateWeather, Synoptic, TempestWs,
    TuyaCloud, Yolink,
};

/// Construct the HTTP-receiver-style sources (Ecowitt local + HTTP
/// webhook). The boot mounts /ingest against the returned adapters
/// because their POST handlers emit observations on each request
/// rather than through a poll loop.
pub fn build_receiver_sources(
    cfg: &Config,
    bus: tokio::sync::broadcast::Sender<SourceEvent>,
) -> (Vec<Arc<EcowittLocal>>, Vec<Arc<HttpWebhook>>) {
    let mut eco = Vec::new();
    let mut webhook = Vec::new();
    for entry in &cfg.sources {
        if !entry.enabled {
            continue;
        }
        match &entry.source {
            SourceKind::EcowittLocal(c) => {
                eco.push(Arc::new(EcowittLocal::new(
                    entry.id.clone(),
                    c.clone(),
                    bus.clone(),
                )));
            }
            SourceKind::HttpWebhook(c) => {
                webhook.push(Arc::new(HttpWebhook::new(
                    entry.id.clone(),
                    c.clone(),
                    bus.clone(),
                )));
            }
            _ => {}
        }
    }
    (eco, webhook)
}

/// Construct every poll/listen-style WeatherSource adapter from config.
/// main.rs spawns each returned adapter's run() loop against the shared
/// source bus at boot (receiver-POST kinds come from
/// build_receiver_sources instead; legacy v0.1 paths are skipped below).
pub fn build_sources(
    cfg: &Config,
    // The Tempest UDP source re-reads this so removing the source in the
    // UI releases the hub's broadcast port without a restart. `None` in
    // tests, where the boot copy of the config stands.
    config_store: Option<Arc<dyn crate::ports::config_store::ConfigStore>>,
    // Where the NWS source keeps its address lookups across a restart.
    kept: Option<crate::persistence::UpstreamCacheStore>,
) -> Vec<Arc<dyn WeatherSource>> {
    let mut out: Vec<Arc<dyn WeatherSource>> = Vec::new();
    // No location, no forecast fetch. Every location-bound source is left
    // unbuilt rather than pointed at (0, 0); /api/v1/health names each one
    // with the reason, and the next boot after the wizard saves a place
    // wires them.
    let located = cfg.deployment.location.is_set();
    let mut unlocated: Vec<&str> = Vec::new();
    for entry in &cfg.sources {
        if !entry.enabled {
            continue;
        }
        if !located && entry.source.needs_location() {
            unlocated.push(&entry.id);
            continue;
        }
        let constructed: Option<Arc<dyn WeatherSource>> = match &entry.source {
            SourceKind::DemoReplay(c) => {
                Some(Arc::new(DemoReplay::new(entry.id.clone(), c.clone())))
            }
            SourceKind::Mqtt(c) => Some(Arc::new(MqttSubscribe::new(entry.id.clone(), c.clone()))),
            SourceKind::Nws(c) => Some(Arc::new(
                Nws::new(entry.id.clone(), c.clone(), cfg.deployment.location.clone())
                    .with_kept_lookups(kept.clone()),
            )),
            SourceKind::MetNorway(c) => Some(Arc::new(MetNorway::new(
                entry.id.clone(),
                c.clone(),
                cfg.deployment.location.clone(),
            ))),
            SourceKind::NoaaMrms(c) => Some(Arc::new(crate::sources::noaa_mrms::NoaaMrms::new(
                entry.id.clone(),
                c.clone(),
                cfg.deployment.location.clone(),
            ))),
            SourceKind::OpenWeather(c) => Some(Arc::new(OpenWeather::new(
                entry.id.clone(),
                c.clone(),
                cfg.deployment.location.clone(),
            ))),
            SourceKind::PirateWeather(c) => Some(Arc::new(PirateWeather::new(
                entry.id.clone(),
                c.clone(),
                cfg.deployment.location.clone(),
            ))),
            SourceKind::Synoptic(c) => Some(Arc::new(Synoptic::new(
                entry.id.clone(),
                c.clone(),
                cfg.deployment.location.clone(),
            ))),
            SourceKind::AmbientWeather(c) => {
                Some(Arc::new(AmbientWeather::new(entry.id.clone(), c.clone())))
            }
            SourceKind::Netatmo(c) => Some(Arc::new(Netatmo::new(entry.id.clone(), c.clone()))),
            SourceKind::DavisWll(c) => Some(Arc::new(DavisWll::new(entry.id.clone(), c.clone()))),
            SourceKind::TempestWs(c) => Some(Arc::new(TempestWs::new(entry.id.clone(), c.clone()))),
            SourceKind::Yolink(c) => Some(Arc::new(Yolink::new(entry.id.clone(), c.clone()))),
            SourceKind::Lacrosse(c) => Some(Arc::new(Lacrosse::new(entry.id.clone(), c.clone()))),
            SourceKind::TuyaCloud(c) => Some(Arc::new(TuyaCloud::new(entry.id.clone(), c.clone()))),
            SourceKind::HaPassthrough(c) => {
                Some(Arc::new(HaPassthrough::new(entry.id.clone(), c.clone())))
            }
            SourceKind::RestPoll(c) => Some(Arc::new(crate::sources::rest_poll::RestPoll::new(
                entry.id.clone(),
                c.clone(),
            ))),
            SourceKind::Prometheus(c) => Some(Arc::new(
                crate::sources::prometheus::Prometheus::new(entry.id.clone(), c.clone()),
            )),
            SourceKind::InfluxDb(c) => Some(Arc::new(crate::sources::influxdb::InfluxDb::new(
                entry.id.clone(),
                c.clone(),
            ))),
            SourceKind::WeatherKit(c) => {
                Some(Arc::new(crate::sources::weatherkit::WeatherKit::new(
                    entry.id.clone(),
                    c.clone(),
                    cfg.deployment.location.clone(),
                    cfg.deployment.timezone.clone(),
                )))
            }
            // EcowittLocal + HttpWebhook are constructed in
            // build_receiver_sources() because their POST handlers
            // emit observations on each incoming request rather than
            // through the run-loop pattern. main.rs mounts the Axum
            // routes against those instances.
            SourceKind::EcowittLocal(_) | SourceKind::HttpWebhook(_) => None,
            // The gateway poll carries the per-zone soil probes as keyed
            // readings and its outdoor weather as ordinary fields.
            SourceKind::EcowittGwPoll(c) => Some(Arc::new(
                crate::sources::ecowitt_gw_poll::EcowittGwPoll::new(
                    entry.id.clone(),
                    c.clone(),
                    entry.priority,
                ),
            )),
            // Community lightning: strikes only, never a merged field and
            // never an irrigation input.
            SourceKind::Blitzortung(c) => {
                Some(Arc::new(crate::sources::blitzortung::Blitzortung::new(
                    entry.id.clone(),
                    c.clone(),
                    (cfg.deployment.location.lat, cfg.deployment.location.lon),
                )))
            }
            // The hub's LAN broadcast. It re-reads the config so removing
            // the source releases the port without a restart.
            SourceKind::TempestUdp(c) => {
                Some(Arc::new(crate::sources::tempest_udp::TempestUdp::new(
                    entry.id.clone(),
                    c.clone(),
                    entry.priority,
                    config_store.clone(),
                )))
            }
            // Open-Meteo runs as its own refresher, which re-reads the
            // location from the live config; the boot spawns it whether or
            // not an entry exists, so it is not built here.
            SourceKind::OpenMeteo(_) => None,
            // All schema source kinds now have implementations.
        };
        if let Some(s) = constructed {
            out.push(s);
        }
    }
    if !unlocated.is_empty() {
        tracing::warn!(
            sources = %unlocated.join(", "),
            "no location configured; these sources are not polled until one is set"
        );
    }
    out
}

#[cfg(test)]
mod unlocated_tests {
    use super::*;
    use crate::config::schema::{MetNorwayConfig, NwsConfig, SourceEntry};

    fn entry(id: &str, source: SourceKind) -> SourceEntry {
        SourceEntry {
            id: id.into(),
            priority: 50,
            enabled: true,
            max_age_s: None,
            source,
        }
    }

    /// A config at (0, 0) builds no location-bound source; the same
    /// config with a real place builds all of them.
    #[test]
    fn nothing_polls_the_gulf_of_guinea() {
        let mut cfg = Config::default();
        cfg.sources = vec![
            entry(
                "nws",
                SourceKind::Nws(NwsConfig {
                    user_agent: String::new(),
                }),
            ),
            entry(
                "met",
                SourceKind::MetNorway(MetNorwayConfig {
                    user_agent: String::new(),
                }),
            ),
        ];
        assert!(!cfg.deployment.location.is_set());
        assert!(
            build_sources(&cfg, None, None).is_empty(),
            "unlocated: no fetcher gets built"
        );

        cfg.deployment.location.lat = 29.65;
        cfg.deployment.location.lon = -82.32;
        assert_eq!(build_sources(&cfg, None, None).len(), 2);
    }
}

/// Canonical WeatherField names a single configured source PROVIDES, for the
/// "available sources per field" picker in the Data sources settings page.
///
/// For the kinds `build_sources` constructs, this reuses the adapter's real
/// `capabilities().fields` so the candidate set is exactly what the source can
/// emit. For the receiver / standalone kinds `build_sources` skips
/// (EcowittLocal, HttpWebhook, EcowittGwPoll, TempestUdp, OpenMeteo), the field
/// set is declared here from the same sets those adapters use, so the picker
/// offers a complete, accurate list regardless of how a source is wired.
///
/// Open-Meteo IS a per-field current-conditions owner (its forecast refresher
/// also emits a live `current=` scalar block, live_current=false), so it gets
/// an explicit declared set below. The FORECAST-ONLY cloud kinds (NWS /
/// OpenWeather / Pirate / Met.no / WeatherKit) emit only forecast highs as
/// pseudo-"current" observations, so they return an EMPTY current-field list:
/// the per-field current picker must never offer them (pinning current temp to
/// NWS would be a silent no-op). They participate only in the forecast-source
/// picker keyed on `is_forecast()`.
pub fn source_field_names(cfg: &Config, entry: &SourceEntry) -> Vec<&'static str> {
    use crate::ports::weather_source::WeatherField as F;

    // Fields straight off a constructed adapter's capabilities (the source of
    // truth for the kinds build_sources handles). We rebuild a one-entry config
    // and reuse build_sources so we never drift from the real capability set.
    let from_caps = || -> Vec<F> {
        let mut single = cfg.clone();
        single.sources = vec![entry.clone()];
        build_sources(&single, None, None)
            .first()
            .map(|s| s.capabilities().fields.into_iter().collect())
            .unwrap_or_default()
    };

    // Declared sets for the kinds build_sources intentionally skips.
    let declared: Vec<F> = match &entry.source {
        SourceKind::EcowittLocal(_) => vec![
            F::AirTempF,
            F::RhPct,
            F::WindMph,
            F::WindGustMph,
            F::WindBearingDeg,
            F::SolarWm2,
            F::UvIndex,
            F::PressureInHg,
            F::RainIntensityInHr,
            F::RainTodayIn,
            F::LightningCount,
            F::LightningDistanceMi,
            F::DewPointF,
        ],
        SourceKind::EcowittGwPoll(_) => vec![
            F::AirTempF,
            F::DewPointF,
            F::RhPct,
            F::WindMph,
            F::WindGustMph,
            F::PressureInHg,
            F::RainTodayIn,
            F::RainIntensityInHr,
            F::SolarWm2,
            F::UvIndex,
            // The gateway poller parses common_list 0x15 (solarradiation_lux)
            // and publishes Illuminance; omitting it here made the manifest's
            // lux gate drop a sensor an Ecowitt-GW-only install really feeds.
            F::Illuminance,
        ],
        SourceKind::TempestUdp(_) => vec![
            F::AirTempF,
            F::DewPointF,
            F::RhPct,
            F::PressureInHg,
            F::WindMph,
            F::WindGustMph,
            F::WindBearingDeg,
            F::UvIndex,
            F::SolarWm2,
            F::Illuminance,
            F::RainTodayIn,
            F::RainIntensityInHr,
            F::LightningCount,
            F::LightningDistanceMi,
        ],
        // Open-Meteo now ALSO ingests LIVE current conditions (the `current=`
        // block in the forecast refresher) and emits them as scalar Observation
        // fields into the merge, so it IS a per-field current-conditions owner.
        // It is a cloud/model-derived current source (not a LAN station), so it
        // carries live_current=false in the picker and a sensibly LOW priority:
        // a real station outranks it by default, but the owner can pin a field
        // (e.g. a wind-shadowed Tempest -> WIND = Open-Meteo) to it. The exact set
        // is OWNED by the refresher: the const it emits is returned verbatim
        // here so the picker can never drift from what `current_fields` actually
        // emits (cross-agent contract).
        SourceKind::OpenMeteo(_) => {
            return field_set_names(crate::forecast::open_meteo::OPEN_METEO_CURRENT_FIELDS.to_vec())
        }
        // NWS/OpenWeather/Pirate/Met.no/WeatherKit are ALL selectable per-field
        // current-conditions sources now: each emits real current scalars (A4
        // makes NWS emit current temp/RH/wind/etc. and reflect them in
        // capabilities()), so they fall through to the `_` arm below and the
        // picker offers exactly each one's `capabilities().fields`. This is the
        // CLOUD-ONLY tier the owner ranks + pins fields to; the per-field merge
        // demotes through it and never reverts to an un-chosen live
        // station. They remain selectable in the FORECAST-source picker too.
        //
        // HttpWebhook + the mapping kinds (MQTT/HA/Yolink/Tuya/REST/Prom/Influx)
        // ARE constructed by build_sources, so their dynamic mapped field set
        // comes from capabilities() above. Blitzortung is display-only and emits
        // no overrideable scalar current-conditions fields.
        _ => return field_set_names(from_caps()),
    };
    field_set_names(declared)
}

/// Build the forecast-source priority map fed to `forecast_bridge`: each
/// ENABLED forecast-capable source's id -> its configured `priority`. The
/// bridge arbitrates the whole-snapshot forecast by this map (higher wins; an
/// implicit Open-Meteo with no entry defaults to 0, the failover).
///
/// FORECAST-PROVIDER PIN (additive): when `cfg.forecast_provider` names an
/// enabled forecast source already in the map, that source is bumped to a
/// strictly-winning priority (max of all entries + 1) so it OWNS the forecast
/// regardless of the configured ranking. `None`, an unknown id, or a disabled
/// source leaves the map exactly as the per-source priorities define it, so an
/// unset pin is byte-identical to the prior behavior and a stale pinned source
/// still fails over to the next-highest in the bridge.
pub fn forecast_priority_map(cfg: &Config) -> std::collections::HashMap<String, i32> {
    let mut map: std::collections::HashMap<String, i32> = std::collections::HashMap::new();
    for entry in cfg.sources.iter().filter(|e| e.enabled) {
        if entry.source.is_forecast() {
            map.insert(entry.id.clone(), entry.priority);
        }
    }
    if let Some(pinned) = cfg.forecast_provider.as_deref() {
        if map.contains_key(pinned) {
            let winning = map.values().copied().max().unwrap_or(0).saturating_add(1);
            map.insert(pinned.to_string(), winning);
        }
    }
    map
}

/// The writer LABEL a source's observations carry on the merge bus: its
/// config `id`, for every source without exception.
///
/// It was not always without exception. The Tempest UDP path wrote the
/// store directly and stamped a shared "Tempest" constant instead of its
/// id, so every merge-layer map (priorities, max-ages, field overrides,
/// the per-field chains) carried one entry keyed differently from all the
/// others, and a surface that looked a source up by id found nothing.
/// That path is an ordinary bus source now.
///
/// Kept as a named function rather than inlined because it is the place
/// the invariant is written down, and because the honest-status taxonomy
/// (api::health + api::config) matches ownership on THIS label rather
/// than on a friendly display name that never equals what the merge
/// stamped.
pub fn writer_label(entry: &SourceEntry) -> String {
    entry.id.clone()
}

/// The configured site, for the sky's sun position. `None` until a location
/// is set: (0, 0) is the unset marker, not a place.
pub fn site_location(cfg: &Config) -> Option<(f64, f64)> {
    let loc = &cfg.deployment.location;
    loc.is_set().then_some((loc.lat, loc.lon))
}

/// Whether this home has a weather station set up: an enabled source that reads
/// its own hardware and gives a reading the dashboard shows. A gateway with
/// soil probes alone is not one, and neither is a weather service.
pub fn station_configured(cfg: &Config) -> bool {
    const SHOWN: [&str; 12] = [
        "air_temp_f",
        "rh_pct",
        "wind_mph",
        "wind_gust_mph",
        "pressure_in_hg",
        "rain_today_in",
        "rain_intensity_in_hr",
        "rain_last_min_in",
        "solar_w_m2",
        "uv_index",
        "illuminance",
        "lightning_count",
    ];
    cfg.sources.iter().any(|entry| {
        entry.enabled
            && entry.source.reads_own_hardware()
            && source_field_names(cfg, entry)
                .iter()
                .any(|field| SHOWN.contains(field))
    })
}

/// The sources whose rain-today reading comes from a gauge that resets its
/// daily total at a set time, as minutes after local midnight. A source with
/// no reset time is absent and its total is taken as given. Read at boot and
/// on every config save; `validate` has refused a malformed time by then.
pub fn rain_reset_map(cfg: &Config) -> std::collections::HashMap<String, u32> {
    use crate::weather::rain_reset::is_rain_today;
    fn first<'a>(
        mut maps: impl Iterator<Item = (&'a str, Option<&'a str>, Option<&'a str>)>,
    ) -> Option<&'a str> {
        // A row bound to a zone is a soil probe, whatever its field says.
        maps.find(|(field, zone, _)| {
            is_rain_today(field) && zone.is_none_or(|z| z.trim().is_empty())
        })
        .and_then(|(_, _, resets_at)| resets_at)
    }
    let web = |fields: &[crate::config::schema::HttpWebhookField]| {
        first(fields.iter().map(|f| {
            (
                f.field.as_str(),
                f.zone_slug.as_deref(),
                f.resets_at.as_deref(),
            )
        }))
        .and_then(crate::timefmt::hhmm_minute)
    };
    cfg.sources
        .iter()
        .filter_map(|entry| {
            let minute = match &entry.source {
                SourceKind::Mqtt(c) => first(c.subscriptions.iter().map(|s| {
                    (
                        s.field.as_str(),
                        s.zone_slug.as_deref(),
                        s.resets_at.as_deref(),
                    )
                }))
                .and_then(crate::timefmt::hhmm_minute),
                SourceKind::HttpWebhook(c) => web(&c.fields),
                SourceKind::RestPoll(c) => web(&c.fields),
                SourceKind::HaPassthrough(c) if c.field_map.keys().any(|k| is_rain_today(k)) => c
                    .rain_resets_at
                    .as_deref()
                    .and_then(crate::timefmt::hhmm_minute),
                _ => None,
            }?;
            Some((entry.id.clone(), minute))
        })
        .collect()
}

/// Build the CURRENT-conditions arbitration priority map for the merge layer:
/// each ENABLED source's `priority`, keyed by the LABEL its writer uses
/// (`TEMPEST_LABEL` for the UDP path, the source id otherwise). Fed to
/// `TempestStore::set_priorities`. Mirrors the boot logic so a hot-reload of the
/// source ranking re-ranks the live merge identically to a restart.
pub fn source_priority_map(cfg: &Config) -> std::collections::HashMap<String, i32> {
    let mut prios: std::collections::HashMap<String, i32> = std::collections::HashMap::new();
    for entry in cfg.sources.iter().filter(|e| e.enabled) {
        prios.insert(writer_label(entry), entry.priority);
    }
    prios
}

/// Build the CURRENT-conditions MAX-AGE map for the merge layer: each ENABLED
/// source's `max_age_s` (seconds), keyed by the same writer LABEL as
/// `source_priority_map` (`TEMPEST_LABEL` for the UDP path, the source id
/// otherwise). Sources with no configured `max_age_s` fall back to the per-kind
/// region default (`default_max_age_for`) when one exists (the cloud authorities),
/// else are absent and the store uses `LIVE_FRESHNESS_SECS` (`max_age_for`). Fed
/// to `TempestStore::set_max_ages`. Mirrors `source_priority_map` so a hot-reload
/// of the freshness windows re-ranks the live merge identically to a restart.
///
/// This is what fixes the owner's wind-pin bug: A3 sets ~2100 on the
/// 1800s-cadence cloud sources (Open-Meteo / NWS / Met.no), so a pinned cloud
/// stays fresh through its full refresh interval instead of being judged stale at
/// the hardcoded 600s mark and demoted out from under the pin. `max_age_s` is
/// `Option<u64>` in config; values are clamped into `i32` (the store key type),
/// saturating at `i32::MAX` for any absurdly large configured age.
pub fn source_max_age_map(cfg: &Config) -> std::collections::HashMap<String, i32> {
    let mut ages: std::collections::HashMap<String, i32> = std::collections::HashMap::new();
    for entry in cfg.sources.iter().filter(|e| e.enabled) {
        let secs = match entry.max_age_s {
            Some(s) => i32::try_from(s).unwrap_or(i32::MAX),
            // No explicit max_age_s: fall back to the per-kind region default for
            // the cloud authorities (NOAA MRMS 7200, the 1800s forecast kinds
            // 2100), so a source whose config never stamped a window (an older
            // seed, or a normalize that did not set it) still gets the correct
            // freshness instead of the ~600s live default and reading stale. Kinds
            // with no region default (live stations, keyed clouds) stay absent.
            None => match crate::config::region::default_max_age_for(&entry.source) {
                Some(d) => i32::try_from(d).unwrap_or(i32::MAX),
                None => continue,
            },
        };
        ages.insert(writer_label(entry), secs);
    }
    ages
}

/// Build the PER-FIELD user-override map for the merge layer: translate
/// `cfg.field_source_overrides` (WeatherField name -> source id) into the merge
/// layer's (snapshot-field key -> writer LABEL) map. An override whose source
/// id, field name, or owner key can't be resolved is skipped (never an error);
/// an empty config map yields an empty override map (priority merge unchanged).
/// Fed to `TempestStore::set_field_overrides`. Mirrors the boot logic so a
/// hot-reload re-pins fields identically to a restart.
pub fn field_override_map(cfg: &Config) -> std::collections::HashMap<&'static str, String> {
    use crate::config::field_overrides::parse_field_name;
    // id -> writer label, for enabled sources only.
    let mut id_label: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
    for entry in cfg.sources.iter().filter(|e| e.enabled) {
        id_label.insert(entry.id.as_str(), writer_label(entry));
    }
    let mut field_overrides: std::collections::HashMap<&'static str, String> =
        std::collections::HashMap::new();
    for (field_name, source_id) in cfg.field_source_overrides.iter() {
        let Some(field) = parse_field_name(field_name) else {
            continue; // unknown field name -> ignore
        };
        let Some(key) = crate::tempest::state::override_owner_key(field) else {
            continue; // field has no scalar owner key (forecast/string)
        };
        let Some(label) = id_label.get(source_id.as_str()) else {
            continue; // override points at a disabled/unknown source
        };
        field_overrides.insert(key, label.clone());
    }
    field_overrides
}

/// Build the PER-FIELD user CHAIN map for the merge layer: translate
/// `cfg.field_source_chains` (WeatherField name -> ORDERED list of source ids)
/// into the merge layer's (snapshot-field key -> ORDERED list of writer LABELs)
/// map. The ordered-list generalization of `field_override_map`: each source id
/// in a chain is resolved to its writer LABEL (`writer_label`, the id for every
/// UDP path, the source id otherwise) preserving order; a chain entry whose
/// source id resolves to a disabled/unknown source is dropped from the chain
/// (never an error), a chain whose field name has no scalar owner key is skipped,
/// and a chain that ends up EMPTY after resolution is omitted entirely (so it can
/// never blank a field). An empty config map yields an empty chain map (priority
/// merge unchanged). Fed to `TempestStore::set_field_chains`. Mirrors the boot
/// logic so a hot-reload re-chains fields identically to a restart.
pub fn field_chain_map(cfg: &Config) -> std::collections::HashMap<&'static str, Vec<String>> {
    use crate::config::field_overrides::parse_field_name;
    // id -> writer label, for enabled sources only (same table as
    // field_override_map, so a chain and a pin resolve ids identically).
    let mut id_label: std::collections::HashMap<&str, String> = std::collections::HashMap::new();
    for entry in cfg.sources.iter().filter(|e| e.enabled) {
        id_label.insert(entry.id.as_str(), writer_label(entry));
    }
    let mut chains: std::collections::HashMap<&'static str, Vec<String>> =
        std::collections::HashMap::new();
    for (field_name, source_ids) in cfg.field_source_chains.iter() {
        let Some(field) = parse_field_name(field_name) else {
            continue; // unknown field name -> ignore
        };
        let Some(key) = crate::tempest::state::override_owner_key(field) else {
            continue; // field has no scalar owner key (forecast/string)
        };
        // Resolve each id in order; drop ids pointing at a disabled/unknown source
        // so the chain never carries a dead entry. Order is preserved.
        let labels: Vec<String> = source_ids
            .iter()
            .filter_map(|id| id_label.get(id.as_str()).cloned())
            .collect();
        if labels.is_empty() {
            continue; // an all-dead chain must not blank the field
        }
        chains.insert(key, labels);
    }
    chains
}

/// The live runtime handles the config-apply path swaps into. Created once at
/// boot in main.rs and cloned into both the background tasks (refresher,
/// forecast bridge) and the config API state, so a PUT /api/config (or wizard
/// apply) can re-apply the engine-tunable subset of config to the RUNNING
/// system with no container restart.
///
/// What each handle drives:
///   * `tempest_store`     -> live current-conditions merge (source priorities
///                            + per-field overrides; setters are `&self`).
///   * `forecast_priority` -> the forecast bridge's provider ranking + pin.
///   * `watering_policy`   -> the engine skip-rule params the refresher reads
///                            each tick (thresholds, restrictions, seasonal
///                            dial, manual schedules, soil/budget zones).
#[derive(Clone)]
pub struct RuntimeHandles {
    /// The SAME dispatch context the controller registry gives every run path.
    /// Config apply and dispatch share its command barrier and restart latch.
    pub dispatch_context: crate::controllers::ZoneLocks,
    pub tempest_store: Arc<crate::tempest::state::TempestStore>,
    pub forecast_priority: Arc<ArcSwap<std::collections::HashMap<String, i32>>>,
    pub watering_policy: Arc<ArcSwap<crate::refresher::WateringPolicy>>,
    /// The manual-schedule set the manual dispatcher loads at the top of every
    /// tick (src/scheduler/manual.rs). Swapped here on every config-write path so
    /// adding or editing a schedule takes effect on the next tick with no restart
    /// (the dispatcher is spawned unconditionally at boot; see main.rs). Mirrors
    /// the watering_policy / forecast_priority ArcSwap pattern above.
    pub manual_schedules: Arc<ArcSwap<Vec<crate::config::schema::ManualSchedule>>>,
    /// Shared by both cleanup loops; every successful config save updates it.
    pub retention: Arc<ArcSwap<crate::config::schema::PersistenceConfig>>,
    /// Live per-source last-REACHABLE map (the same handle the bus recorder
    /// records into and /api/health reads). Threaded here so
    /// /api/config/source_catalog computes the honest source-status taxonomy from
    /// the SAME reachability facts as /api/health, keeping the row UI and the
    /// health rollup congruent. Cloneable; all clones see the same state.
    pub source_reachable: crate::sources::SourceReachability,
    /// Live per-source last-OBSERVATION map (the same handle the bus recorder
    /// records into and `HealthState.source_last_seen` reads). Threaded here so
    /// /api/config/source_catalog can feed `compute_source_status` the SAME
    /// observation-liveness proof /api/health uses (`last_obs_epoch` +
    /// `obs_alive_window_s`): a source that has OBSERVED within its kind-aware
    /// window reads its calm status (active/standby/watching), NOT `offline`,
    /// even when its Reachability epoch has gone stale (the adapters publish
    /// Reachability only on state CHANGE, so a stably-reachable source can carry a
    /// stale reachability epoch while still observing every few minutes). This is
    /// the catalog-vs-health congruence fix for the MRMS-reads-offline bug.
    /// `Option` (mirroring `HealthState.source_last_seen`): `None` on a build that
    /// does not wire it, in which case the catalog keeps its prior reachability-only
    /// behavior. Cloneable; all clones see the same state.
    pub source_last_seen: Option<crate::sources::SourceLastSeen>,
    /// Push dispatcher handle, for the run-cap-raised safety notice the
    /// config-apply path emits after a successful save. `None` in unit
    /// tests and postures with no dispatcher (demo/native without push):
    /// the save proceeds identically, only the notice is skipped.
    pub push: Option<crate::push::PushDispatcher>,
    /// The history database, to rebuild a gauge's day when its reset time
    /// changes. `None` without persistence: the day then counts from the next
    /// reading.
    pub history: Option<Arc<tokio::sync::Mutex<rusqlite::Connection>>>,
}

/// Outcome of a config hot-reload: which tunables were re-applied live, and
/// whether the applied config ALSO touched something only a boot can wire, so
/// the caller can tell the UI a restart is still required for those parts.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ConfigApplyOutcome {
    /// True once a config change touches a field that ONLY
    /// the boot path wires (a new/removed/re-kinded source connection or
    /// controller, the zone set, listen address, auth mode, MQTT publisher
    /// gating, ...). The Wave-2 UI shows a "restart required" banner when true.
    /// The hot-reloadable tunables (priorities, per-field overrides, forecast
    /// provider, watering policy) are ALWAYS applied live regardless of this
    /// flag; it reports the accumulated residue until process restart.
    pub restart_required: bool,
    /// Human-readable reasons restart_required is true, for the UI banner +
    /// logs. Empty when restart_required is false.
    pub restart_reasons: Vec<String>,
}

/// Re-apply the engine-tunable subset of `new_cfg` to the LIVE running system,
/// and compute whether anything that can only be wired at boot also changed.
///
/// Call this AFTER persisting `new_cfg` (PUT /api/config + wizard apply). It is
/// the single hot-reload entry point so the PUT path and the wizard apply path
/// behave identically, and so a reloaded value can never diverge from the value
/// boot would have produced for the same config (all four mappings reuse the
/// same builders boot uses).
///
/// `prev` is the config as it was BEFORE this apply (the on-disk config the
/// caller loaded to round-trip redacted secrets). `None` on a fresh install
/// (no prior config), in which case anything startup would have wired is
/// held until restart, just as on later connection changes.
pub async fn apply_runtime_config(
    handles: &RuntimeHandles,
    prev: Option<&Config>,
    new_cfg: &Config,
) -> ConfigApplyOutcome {
    // Finish already-entered commands before changing live wiring assumptions.
    // New commands wait here, then see the latched hold before hardware I/O.
    let order = handles.dispatch_context.command_order();
    let outcome = {
        let _guard = order.write().await;
        apply_runtime_config_locked(handles, prev, new_cfg)
    };
    // A gauge's reset time applies at once: the day so far is rebuilt from the
    // readings on record.
    let gauges = handles
        .tempest_store
        .set_rain_resets(rain_reset_map(new_cfg));
    if let Some(history) = handles.history.clone().filter(|_| !gauges.is_empty()) {
        let now = chrono::Utc::now().timestamp();
        crate::weather::rain_replay::replay_gauge_days(
            history,
            &handles.tempest_store,
            &gauges,
            now,
        )
        .await;
    }
    outcome
}

fn apply_runtime_config_locked(
    handles: &RuntimeHandles,
    prev: Option<&Config>,
    new_cfg: &Config,
) -> ConfigApplyOutcome {
    let active_policy = handles.watering_policy.load_full();
    let requested_location = (
        new_cfg.deployment.location.lat,
        new_cfg.deployment.location.lon,
    );
    let requested_timezone = crate::timeutil::resolve_tz(new_cfg).map(|tz| tz.name().to_string());
    let location_changed = prev.is_some() && active_policy.location != requested_location;
    let timezone_changed = prev.is_some() && active_policy.timezone_name != requested_timezone;
    // --- Compute the boot-only residue for the restart-required contract. ---
    let mut reasons: Vec<String> = Vec::new();
    if let Some(prev) = prev {
        if location_changed || timezone_changed {
            reasons.push("Your location or timezone changed.".to_string());
        }
        // Source CONNECTIONS are spawned once at boot (one task per adapter).
        // Re-ranking an existing source hot-reloads above, but adding/removing
        // a source, toggling enabled, or changing a source's kind needs a boot
        // to (de)spawn its adapter task. Compare the (id, kind tag, enabled)
        // identity set, ignoring priority + the per-field override map (both
        // hot-reloaded).
        if source_wiring_fingerprint(prev) != source_wiring_fingerprint(new_cfg) {
            reasons.push("A weather source was added, removed or changed.".to_string());
        }
        // Controllers are built once at boot (build_controllers); the dispatch
        // registry is not hot-swapped here.
        if controller_wiring_fingerprint(prev) != controller_wiring_fingerprint(new_cfg) {
            reasons.push("A sprinkler controller was added, removed or changed.".to_string());
        }
        // The refresher's active zone list is resolved once at spawn time.
        // Adding/removing/renaming a zone slug needs a restart (the per-zone
        // soil/budget params inside an EXISTING zone DO hot-reload via the
        // watering policy above; only the zone SET is boot-bound).
        let prev_zones: std::collections::BTreeSet<&String> = prev.zones.keys().collect();
        let new_zones: std::collections::BTreeSet<&String> = new_cfg.zones.keys().collect();
        if prev_zones != new_zones {
            reasons.push("Zones were added, removed or renamed.".to_string());
        }
        // The zone->station map is baked into each controller at construction,
        // so a station remap (or moving a zone to another controller) on an
        // otherwise-unchanged zone set still needs a boot.
        if zone_station_fingerprint(prev) != zone_station_fingerprint(new_cfg) {
            reasons.push("A zone now uses another controller or valve.".to_string());
        }
        // Listen address / Leptos site config is read once at boot.
        if prev.deployment.mode != new_cfg.deployment.mode {
            reasons.push("LocalSky now reads zone states from somewhere else (Home Assistant or the controller itself).".to_string());
        }
        // HA action entity ids are captured by the API router at boot. Keep
        // readback and actuation on one prefix until both can be rebuilt.
        if prev.deployment.ha_sprinkler_prefix != new_cfg.deployment.ha_sprinkler_prefix {
            reasons.push("The Home Assistant controller entity prefix changed.".to_string());
        }
        // MQTT discovery publisher is spawned (or not) once at boot.
        if mqtt_publish_fingerprint(prev) != mqtt_publish_fingerprint(new_cfg) {
            reasons.push("The MQTT discovery settings for Home Assistant changed.".to_string());
        }
        // Web Push dispatcher resolves its VAPID keypair once at boot.
        if web_push_fingerprint(prev) != web_push_fingerprint(new_cfg) {
            reasons.push("The keys for push notifications changed.".to_string());
        }
        // The LLM advisor client is built once at boot from cfg.llm.
        if llm_fingerprint(prev) != llm_fingerprint(new_cfg) {
            reasons.push("The AI advisor's settings changed.".to_string());
        }
        // Rhai rules are compiled into the refresher at boot. A changed,
        // added, removed or disabled rule must not silently leave the old
        // rule set active while the API claims the save is already applied.
        if scripting_fingerprint(prev) != scripting_fingerprint(new_cfg) {
            reasons.push("Your watering scripts changed.".to_string());
        }
        // soak_minutes + interleave_cycles are NOT here: they ride the
        // watering policy swapped above, and both the smart-morning tick and
        // the refresher's next-run estimate read the live policy each
        // evaluation, so a change applies at the next scheduler tick.

        // Safety notice: a zone's per-run limit raised past the 60 minute
        // default is an override-style act. The UI confirmed it before the
        // save; every subscribed device is told it happened. Informational
        // only (the config snapshot trail is the audit), fire-and-forget,
        // emitted AFTER the successful save on every write path that lands
        // here (PUT /, PUT /raw, rollback, zones/apply, wizard apply).
        if let Some(push) = handles.push.as_ref() {
            for (name, slug, minutes) in run_cap_raises(prev, new_cfg) {
                push.emit(crate::push::PushEvent::RunCapRaised {
                    zone_name: name,
                    zone_slug: slug,
                    minutes,
                });
            }
        }
    }
    if prev.is_none() {
        reasons.extend(first_apply_boot_residue(new_cfg));
    }
    handles.dispatch_context.restart_hold().latch(reasons);
    let reasons = handles.dispatch_context.restart_hold().reasons();

    // --- Hot-reload the tunables that drive the LIVE engine/merge. ---
    // 1. Source priorities + per-field overrides: mutate the SHARED TempestStore
    //    so the current-conditions merge re-ranks on the next packet.
    handles
        .tempest_store
        .set_priorities(source_priority_map(new_cfg));
    // Per-source freshness windows: re-rank max-ages alongside priorities
    // so a hot-reload of a source's max_age_s takes effect on the next packet,
    // identically to a restart. Without this a pinned cloud's max_age change would
    // need a container restart and the wind-pin demote could resurface live.
    handles
        .tempest_store
        .set_max_ages(source_max_age_map(new_cfg));
    // The sky's sun position follows a moved site without a restart.
    handles.tempest_store.set_site(site_location(new_cfg));
    handles
        .tempest_store
        .set_station_configured(station_configured(new_cfg));
    handles
        .tempest_store
        .set_field_overrides(field_override_map(new_cfg));
    // Per-field PRIORITY CHAINS (the ordered-failover generalization of the
    // single pin): install alongside the overrides so a hot-reload of a chain
    // takes effect on the next packet identically to a restart. An empty chain map
    // leaves the priority merge unchanged; a chain and a legacy pin coexist (the
    // merge treats a lone pin as a 1-element chain).
    handles
        .tempest_store
        .set_field_chains(field_chain_map(new_cfg));
    // 2. Forecast provider / ranking: swap the bridge's priority handle.
    handles
        .forecast_priority
        .store(Arc::new(forecast_priority_map(new_cfg)));
    // 3. Watering policy (skip-rule thresholds, restrictions, seasonal dial,
    //    manual schedules, soil/budget zones, units): swap the handle the
    //    refresher loads each tick.
    handles.watering_policy.store(Arc::new(
        crate::refresher::WateringPolicy::from_config(new_cfg)
            .with_ledger(&active_policy.ledger_view()),
    ));
    // 4. Manual schedules: swap the handle the manual dispatcher loads at the top
    //    of each tick. Editing or adding a schedule (including the FIRST one on a
    //    previously-empty config) is picked up on the next tick with no restart;
    //    the dispatcher is spawned unconditionally at boot so a first schedule can
    //    actuate. This is why manual_schedules is NOT a restart_required field.
    handles
        .manual_schedules
        .store(Arc::new(new_cfg.manual_schedules.clone()));

    handles
        .retention
        .store(Arc::new(new_cfg.persistence.clone()));

    ConfigApplyOutcome {
        restart_required: !reasons.is_empty(),
        restart_reasons: reasons,
    }
}

/// The boot-only residue of the FIRST apply on a process that came up with
/// no config: everything boot would have wired and did not, because at boot
/// there was nothing to wire it from. One line per mechanism, in the same
/// voice as the diff-based reasons `runtime::apply_runtime_config` produces,
/// because both land in the same restart banner.
///
/// Only what boot ACTUALLY builds counts: `build_controllers` and
/// `build_sources` each skip a disabled entry, so a config carrying nothing
/// but disabled hardware owes no restart for it. An empty list means this
/// install has nothing a boot would have wired, and the wizard is free to
/// walk straight to the dashboard.
pub(crate) fn first_apply_boot_residue(cfg: &crate::config::schema::Config) -> Vec<String> {
    let mut reasons: Vec<String> = Vec::new();
    if cfg.controllers.iter().any(|c| c.enabled) {
        reasons.push("Your controllers are not connected yet.".to_string());
    }
    if !cfg.zones.is_empty() {
        reasons.push("Your zones are not on the watering schedule yet.".to_string());
    }
    if cfg.scripting.skip_rules.iter().any(|rule| rule.enabled) {
        reasons.push("Your watering scripts are not active yet.".to_string());
    }
    if cfg.sources.iter().any(|src| src.enabled) {
        reasons.push("Your weather sources are not connected yet.".to_string());
    }
    reasons
}

/// Zones whose per-run limit this write raised ABOVE the 60 minute
/// default: (display name, underscore-normalized slug, new minutes).
/// Fires only on an increase past 60 relative to the previous value
/// (unset reads as 60): a decrease, an unchanged save, and a first set
/// at or under 60 all stay silent. A zone new in this write compares
/// against the 60 minute default, so creating one already past the line
/// notifies too.
pub fn run_cap_raises(prev: &Config, new_cfg: &Config) -> Vec<(String, String, u32)> {
    let mut out = Vec::new();
    for (slug, z) in new_cfg.zones.iter() {
        let new_min = z.max_run_minutes.unwrap_or(60);
        let prev_min = prev
            .zones
            .get(slug)
            .map(|p| p.max_run_minutes.unwrap_or(60))
            .unwrap_or(60);
        if new_min > 60 && new_min > prev_min {
            out.push((z.display_name.clone(), slug.replace('-', "_"), new_min));
        }
    }
    out
}

/// Identity of the source-connection wiring: (id, kind tag, enabled, inner
/// config) per source, sorted. The serialized inner config is included so a
/// change to an adapter's host / token / poll interval / calibration flips
/// restart_required: source adapters hold their config MOVED-IN at spawn() and
/// do NOT hot-reload it (only `priority` and the per-field override/chain maps
/// hot-reload, and those live on the SourceEntry / Config, not inside
/// `e.source`, so they are excluded here). A gauge's reset time does live
/// there, but no adapter reads it (`rain_reset_map` does), so it is left out:
/// setting it must not hold watering for a restart. serde_json is
/// deterministic for a given config (struct field order + sorted BTreeMaps).
fn source_wiring_fingerprint(cfg: &Config) -> Vec<(String, &'static str, bool, String)> {
    let mut v: Vec<(String, &'static str, bool, String)> = cfg
        .sources
        .iter()
        .map(|e| {
            (
                e.id.clone(),
                crate::config::kind_labels::source_kind_label(&e.source),
                e.enabled,
                serde_json::to_string(&without_reset_times(&e.source)).unwrap_or_default(),
            )
        })
        .collect();
    v.sort();
    v
}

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

/// Identity of the controller wiring: (id, kind tag, enabled, default, inner
/// config) per controller, sorted. Like the source fingerprint, the serialized
/// inner config is included so an OpenSprinkler host / credential / any adapter
/// field edit flips restart_required (controllers are built once at boot and the
/// dispatch registry is not hot-swapped).
fn controller_wiring_fingerprint(cfg: &Config) -> Vec<(String, &'static str, bool, bool, String)> {
    let mut v: Vec<(String, &'static str, bool, bool, String)> = cfg
        .controllers
        .iter()
        .map(|e| {
            (
                e.id.clone(),
                crate::config::kind_labels::controller_kind_label(&e.controller),
                e.enabled,
                e.default,
                serde_json::to_string(&e.controller).unwrap_or_default(),
            )
        })
        .collect();
    v.sort();
    v
}

/// Per-zone controller binding: (zone slug, controller_id, controller_station),
/// sorted. The zone->station map is baked into each controller at construction
/// (e.g. OpenSprinklerDirect), so remapping a zone's station or moving a zone to
/// a different controller needs a boot to take effect even when the controller
/// ENTRY and the zone SET are both unchanged. Without this a valve rewire (say
/// front_yard station 2 -> 3) would report "applied, no restart needed" and keep
/// actuating the old physical station until an unrelated restart.
fn zone_station_fingerprint(cfg: &Config) -> Vec<(String, String, String)> {
    let mut v: Vec<(String, String, String)> = cfg
        .zones
        .iter()
        .map(|(slug, z)| {
            (
                slug.clone(),
                z.controller_id.clone(),
                z.controller_station.clone(),
            )
        })
        .collect();
    v.sort();
    v
}

/// The [llm] advisor provider config, so changing it flags a restart: the
/// advisor client (AdvisorState) is built ONCE at boot from cfg.llm. Without
/// this a user who configures an LLM provider in Settings (whose wizard Test
/// passes via a different path) gets no restart banner and the live advisor
/// keeps its boot-time (often env-only / disabled) client.
fn llm_fingerprint(cfg: &Config) -> Option<String> {
    cfg.llm
        .as_ref()
        .map(|l| serde_json::to_string(l).unwrap_or_default())
}

/// Ordered identity of the boot-compiled rule set. Order matters: the first
/// hold supplies the reason. Labels remain part of the active audit wording.
fn scripting_fingerprint(cfg: &Config) -> Vec<(&str, &str, bool, &str)> {
    cfg.scripting
        .skip_rules
        .iter()
        .map(|r| (r.id.as_str(), r.name.as_str(), r.enabled, r.script.as_str()))
        .collect()
}

/// The Web Push (VAPID) identity, so enabling or changing notifications.web_push
/// flags a restart: the push dispatcher resolves its VAPID keypair EXACTLY ONCE
/// at boot and, when it is absent, silently drops every event. Without this a
/// user who enables Web Push in the wizard/settings gets no restart banner and
/// notifications never fire until a manual restart.
fn web_push_fingerprint(cfg: &Config) -> Option<(String, String, String)> {
    cfg.notifications.web_push.as_ref().map(|w| {
        (
            w.vapid_public.clone(),
            w.vapid_private_path.clone(),
            w.vapid_subject.clone(),
        )
    })
}

/// Whether the HA MQTT discovery publisher would be started, plus its whole
/// broker entry, so a change to the gating or to anything about the connection
/// flags a restart (the publisher task is spawned once at boot). The entry is
/// compared whole: a list of chosen fields left the login out, and would have
/// kept a publisher sending in the clear after TLS was switched on.
fn mqtt_publish_fingerprint(cfg: &Config) -> (bool, Option<String>) {
    let broker = cfg
        .notifications
        .mqtt
        .as_ref()
        .map(|m| serde_json::to_string(m).unwrap_or_default());
    (cfg.features.enable_mqtt_publish, broker)
}

/// Map a WeatherField list to its canonical override names, dropping any field
/// without a name (the structured-forecast variants), de-duplicated + sorted
/// for a stable picker order.
fn field_set_names(fields: Vec<crate::ports::weather_source::WeatherField>) -> Vec<&'static str> {
    use crate::config::field_overrides::field_name;
    let mut out: Vec<&'static str> = fields.into_iter().filter_map(field_name).collect();
    out.sort_unstable();
    out.dedup();
    out
}

pub fn build_controllers(
    cfg: &Config,
    // Optional: only the DryRun controller records into it. Passing None lets
    // the caller build a stop-capable registry when the persistence DB is
    // unavailable, so a valve left open by a crash can still be reconciled
    // closed at boot (real controllers never need the runs store).
    runs: Option<RunsStore>,
) -> Vec<(Arc<dyn IrrigationController>, bool)> {
    let mut out: Vec<(Arc<dyn IrrigationController>, bool)> = Vec::new();
    for entry in &cfg.controllers {
        if !entry.enabled {
            continue;
        }
        // Each adapter's new() is fallible (typically the reqwest
        // Client builder rejecting on TLS root loading), and a single
        // bad controller must not take the whole runtime down. On Err
        // we log with the controller id and the failure reason, then
        // drop the entry from the active set so the rest of the
        // irrigation stack stays up.
        fn skip<E: std::fmt::Display>(
            id: &str,
            kind: &'static str,
            e: E,
        ) -> Option<Arc<dyn IrrigationController>> {
            warn!(controller = id, kind = kind, error = %e, "controller init failed; skipping");
            None
        }
        let constructed: Option<Arc<dyn IrrigationController>> = match &entry.controller {
            // Same binding rule as the device list: a zone with an empty
            // controller_id belongs to the default controller.
            ControllerKind::DryRun(c) => Some(Arc::new(
                DryRunController::new(entry.id.clone(), c.clone(), runs.clone()).with_zones(
                    cfg.zones
                        .iter()
                        .filter(|(_, z)| {
                            z.controller_id == entry.id
                                || (z.controller_id.is_empty() && entry.default)
                        })
                        .map(|(slug, _)| slug.replace('-', "_")),
                ),
            )),
            ControllerKind::OpensprinklerDirect(c) => {
                // Build zone -> station map from cfg.zones for this
                // controller. Station strings parsed as 1-based ints.
                let mut zone_to_station = std::collections::HashMap::new();
                for (slug, zone) in &cfg.zones {
                    if zone.controller_id != entry.id {
                        continue;
                    }
                    // `opensprinkler_station` holds BOTH rules: trim (like
                    // every other kind's station read) and reject 0, which
                    // is a mis-actuation guard rather than a tidiness one:
                    // the box's `sid` is 0-based at the wire, so a stored 0
                    // aliases onto station 1 and waters the WRONG zone.
                    // Dropping it leaves the zone unbound, which is loud and
                    // harmless. The config check calls the SAME function, so
                    // it cannot call a value bindable that this drops.
                    if station_number(&zone.controller_station) == Some(0) {
                        warn!(
                            controller = %entry.id,
                            zone = %slug,
                            "opensprinkler controller_station=\"0\" is invalid (stations are                              1-based); dropping the zone mapping. Set a station >= 1."
                        );
                    }
                    if let Some(s) = opensprinkler_station(&zone.controller_station) {
                        // Normalize to underscore slugs so the map matches
                        // zones::configured() + the snapshot + the schedulers
                        // (config keys may be hyphenated, e.g. "back-yard").
                        // Without this, status() readback AND native dispatch
                        // (run_zone) miss with a slug mismatch.
                        zone_to_station.insert(slug.replace('-', "_"), s);
                    }
                }
                match OpenSprinklerDirect::new(entry.id.clone(), c.clone(), zone_to_station) {
                    Ok(ctl) => Some(Arc::new(ctl)),
                    Err(e) => skip(&entry.id, "opensprinkler_direct", e),
                }
            }
            ControllerKind::HaServiceCall(c) => {
                // Home Assistant addresses a valve by entity_id, and the zone
                // editor has always told HA users to put one in Controller
                // station. Until now nothing read it: zone_entity_map was the
                // only binding, so a zone bound in the editor silently never
                // watered. Overlay it the way the cloud kinds do, with the
                // config map as the base and an entity-id-shaped zone entry
                // winning on conflict. A station value that is not entity-id
                // shaped (a bare station number, the legacy v0.1 seed) is
                // warn-skipped rather than sent to HA as a nonsense entity.
                let mut c = c.clone();
                overlay_zone_entries(&mut c.zone_entity_map, cfg, &entry.id, ha_entity_id);
                match HaServiceCall::new(entry.id.clone(), c) {
                    Ok(ctl) => Some(Arc::new(ctl)),
                    Err(e) => skip(&entry.id, "ha_service_call", e),
                }
            }
            // The four cloud kinds keep a zone map inside their config AND
            // accept zone entries bound by controller_id/controller_station
            // (the wizard's import writes the latter). Both must dispatch:
            // the config map is the base, zone entries overlay it and win on
            // conflict (mirrors the OpenSprinkler/HttpGeneric derivation,
            // including the hyphen-to-underscore slug normalization).
            ControllerKind::Rachio(c) => {
                let mut c = c.clone();
                overlay_zone_entries(&mut c.zone_uuid_map, cfg, &entry.id, rachio_zone_id);
                match Rachio::new(entry.id.clone(), c) {
                    Ok(ctl) => Some(Arc::new(ctl)),
                    Err(e) => skip(&entry.id, "rachio", e),
                }
            }
            ControllerKind::Hydrawise(c) => {
                let mut c = c.clone();
                overlay_zone_entries(&mut c.zone_relay_map, cfg, &entry.id, hydrawise_relay_id);
                match Hydrawise::new(entry.id.clone(), c) {
                    Ok(ctl) => Some(Arc::new(ctl)),
                    Err(e) => skip(&entry.id, "hydrawise", e),
                }
            }
            ControllerKind::Bhyve(c) => {
                let mut c = c.clone();
                overlay_zone_entries(&mut c.zone_station_map, cfg, &entry.id, station_number);
                match Bhyve::new(entry.id.clone(), c) {
                    Ok(ctl) => Some(Arc::new(ctl)),
                    Err(e) => skip(&entry.id, "bhyve", e),
                }
            }
            ControllerKind::Rainbird(c) => {
                let mut c = c.clone();
                overlay_zone_entries(&mut c.zone_station_map, cfg, &entry.id, station_number);
                match Rainbird::new(entry.id.clone(), c) {
                    Ok(ctl) => Some(Arc::new(ctl)),
                    Err(e) => skip(&entry.id, "rainbird", e),
                }
            }
            ControllerKind::MqttCommand(c) => {
                // No controller_station overlay, deliberately: an MQTT zone's
                // binding is a STRUCT (command topic plus on/off payloads plus
                // an optional state topic), which a single station string
                // cannot express. MQTT zones bind in the controller's
                // zone_command_map and nowhere else; the zone editor says so.
                Some(Arc::new(MqttCommand::new(entry.id.clone(), c.clone())))
            }
            ControllerKind::HttpGeneric(c) => {
                // Build zone -> board-station map from cfg.zones for this
                // controller. Station ids are opaque strings the board uses.
                let mut zone_to_station = std::collections::HashMap::new();
                for (slug, zone) in &cfg.zones {
                    if zone.controller_id != entry.id {
                        continue;
                    }
                    let station = zone.controller_station.trim();
                    if !station.is_empty() {
                        // Normalize to underscore slugs so the map matches
                        // zones::configured() + the snapshot + the schedulers,
                        // mirroring the OpenSprinkler path.
                        zone_to_station.insert(slug.replace('-', "_"), station.to_string());
                    }
                }
                match HttpGeneric::new(entry.id.clone(), c.clone(), zone_to_station) {
                    Ok(ctl) => Some(Arc::new(ctl)),
                    Err(e) => skip(&entry.id, "http_generic", e),
                }
            }
            ControllerKind::EsphomeNative(_) => {
                // Deferred: ESPHome native API uses a custom binary
                // protocol; needs a dedicated crate or hand-rolled
                // implementation. Tracked separately. No binding of either
                // kind dispatches for this controller because the adapter
                // never gets built; ESPHome hardware runs through
                // mqtt_command or http_generic today.
                warn!(controller = %entry.id, "ESPHome native controller not yet built; skipping");
                None
            }
        };
        if let Some(c) = constructed {
            out.push((c, entry.default));
        }
    }
    out
}

// The per-kind station parsers moved to `crate::station_id` so dispatch,
// `config::validate` and the zone editor all judge a station value with
// the SAME code. Re-exported under the names this module has always used
// so the overlay call sites and their tests read unchanged.
use crate::station_id::{
    ha_entity_id, hydrawise_relay_id, opensprinkler_station, rachio_zone_id, station_number,
};

/// Overlay `cfg.zones` entries bound to `controller_id` onto a cloud
/// controller's config-embedded zone map. The config map is the BASE; a zone
/// entry with a non-empty `controller_station` that `parse` accepts wins on
/// conflict, keyed by the zone slug with the same hyphen-to-underscore
/// normalization the OpenSprinkler/HttpGeneric arms use (dispatch and status
/// readback both resolve underscore slugs). A `controller_station` the
/// kind's parser rejects is warn-skipped: whatever the scan put in the base
/// map survives, and a zone with no base entry stays unbound (loud, no
/// mis-actuation) rather than aliasing onto a wrong station.
fn overlay_zone_entries<V: PartialEq + std::fmt::Debug>(
    map: &mut std::collections::BTreeMap<String, V>,
    cfg: &Config,
    controller_id: &str,
    parse: impl Fn(&str) -> Option<V>,
) {
    // Normalize the config-embedded BASE keys the same way dispatch and the
    // snapshot resolve slugs (hyphen to underscore): a hand-filled map keyed
    // "back-yard" must bind the zone dispatched as "back_yard", and status
    // readback must report it under the slug the snapshot uses. Without
    // this, only the overlay keys were normalized and a hand-entered map
    // key with a hyphen never dispatched.
    *map = std::mem::take(map)
        .into_iter()
        .map(|(k, v)| (k.replace('-', "_"), v))
        .collect();
    for (slug, zone) in &cfg.zones {
        if zone.controller_id != controller_id {
            continue;
        }
        let station = zone.controller_station.trim();
        if station.is_empty() {
            continue;
        }
        let key = slug.replace('-', "_");
        match parse(station) {
            Some(v) => {
                // Say so when the zone entry displaces a DIFFERENT value.
                // The load-time backfill makes the ordinary case an identity
                // copy, which stays silent, so a line here means the two
                // bindings genuinely disagree and the zone entry won. That
                // matters most on ha_service_call, where controller_station
                // was inert until 1.24.0: an entity id typed years ago,
                // found to do nothing, and then fixed in zone_entity_map now
                // takes the valve back, and this is the only place that
                // would ever say so.
                if let Some(prev) = map.get(&key) {
                    if *prev != v {
                        warn!(
                            controller = %controller_id,
                            zone = %slug,
                            from = ?prev,
                            to = ?v,
                            "zone's controller_station replaces a DIFFERENT entry in this \
                             controller's zone map; the zone entry wins. If this zone was \
                             watering correctly before, clear its Controller station to fall \
                             back to the map."
                        );
                    }
                }
                map.insert(key, v);
            }
            // Name the zone, the controller, and the offending value, and
            // say what happened to the binding: a scanned entry survives
            // untouched, and a zone with no scanned entry stays unbound.
            None if map.contains_key(&key) => {
                warn!(
                    controller = %controller_id,
                    zone = %slug,
                    station = %station,
                    "zone's controller_station is not an id this controller kind understands; \
                     ignoring it and keeping the zone map entry the controller scan produced"
                );
            }
            None => {
                warn!(
                    controller = %controller_id,
                    zone = %slug,
                    station = %station,
                    "zone's controller_station is not an id this controller kind understands \
                     and no scanned zone map entry covers this zone; the zone stays unbound \
                     (clear the station value and scan the controller's zones)"
                );
            }
        }
    }
}

/// Build a single controller adapter for the wizard's test/scan endpoints.
/// No RunsStore and an empty zone map, these endpoints only need device
/// reachability (`status()`) and zone enumeration (`discover_zones()`),
/// neither of which depends on the zone mapping. Returns Err for kinds
/// that can't be probed (fire-and-forget / HA-mediated / not-yet-built).
pub fn build_test_controller(
    entry: &crate::config::schema::ControllerEntry,
) -> Result<Arc<dyn IrrigationController>, String> {
    let c: Arc<dyn IrrigationController> = match &entry.controller {
        // DryRun is the zero-hardware sandbox: always reachable, and its
        // discover_zones returns sample stations so the wizard's whole
        // test + scan + import flow works before any real gear exists.
        ControllerKind::DryRun(c) => {
            Arc::new(DryRunController::new(entry.id.clone(), c.clone(), None))
        }
        ControllerKind::OpensprinklerDirect(c) => Arc::new(
            OpenSprinklerDirect::new(entry.id.clone(), c.clone(), Default::default())
                .map_err(|e| e.to_string())?,
        ),
        ControllerKind::Rachio(c) => {
            Arc::new(Rachio::new(entry.id.clone(), c.clone()).map_err(|e| e.to_string())?)
        }
        ControllerKind::Hydrawise(c) => {
            Arc::new(Hydrawise::new(entry.id.clone(), c.clone()).map_err(|e| e.to_string())?)
        }
        ControllerKind::Bhyve(c) => {
            Arc::new(Bhyve::new(entry.id.clone(), c.clone()).map_err(|e| e.to_string())?)
        }
        ControllerKind::Rainbird(c) => {
            Arc::new(Rainbird::new(entry.id.clone(), c.clone()).map_err(|e| e.to_string())?)
        }
        // DIY HTTP boards are pollable: GET /status proves reachability and
        // GET /zones backs the wizard's "scan zones" import.
        ControllerKind::HttpGeneric(c) => Arc::new(
            HttpGeneric::new(entry.id.clone(), c.clone(), Default::default())
                .map_err(|e| e.to_string())?,
        ),
        _ => {
            return Err(
                "this controller kind can't be probed (fire-and-forget or HA-mediated)".into(),
            )
        }
    };
    Ok(c)
}

/// Build a provider straight from an `LlmConfig`, independent of a full
/// `Config`. Used by the wizard's test_llm
/// endpoint to probe a draft provider before it is applied.
pub async fn build_llm_from(
    llm_cfg: &crate::config::schema::LlmConfig,
) -> Option<Arc<dyn LlmProvider>> {
    match &llm_cfg.provider {
        LlmProviderKind::Auto(auto_cfg) => {
            let targets = if auto_cfg.probe_order.is_empty() {
                default_probe_targets()
            } else {
                auto_cfg
                    .probe_order
                    .iter()
                    .map(|url| ProbeTarget {
                        kind: if url.contains("11434") {
                            ProbeKind::Ollama
                        } else {
                            ProbeKind::OpenaiCompat
                        },
                        base_url: url.clone(),
                    })
                    .collect()
            };
            // Time-box the probe so a slow boot doesn't block the runtime.
            tokio::time::timeout(Duration::from_secs(10), detect(targets, String::new()))
                .await
                .ok()
                .flatten()
        }
        LlmProviderKind::Ollama(c) => Some(Arc::new(OllamaProvider::new(
            "ollama",
            c.base_url.clone(),
            c.model.clone(),
        ))),
        LlmProviderKind::Llamacpp(c) => Some(Arc::new(OpenaiCompatProvider::new(
            "llamacpp",
            c.base_url.clone(),
            c.model.clone().unwrap_or_default(),
            None,
        ))),
        LlmProviderKind::OpenaiCompat(c) => Some(Arc::new(OpenaiCompatProvider::new(
            "openai_compat",
            c.base_url.clone(),
            c.model.clone(),
            c.api_key.clone(),
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::apply_runtime_config_locked as apply_runtime_config;
    use super::*;
    use crate::config::schema::DryRunConfig;

    #[test]
    fn build_test_controller_dispatches_probeable_vs_unsupported() {
        use crate::config::schema::{
            ControllerEntry, ControllerKind, HaServiceCallConfig, HttpGenericConfig,
            MqttCommandConfig,
        };
        let entry = |id: &str, k: ControllerKind| ControllerEntry {
            id: id.into(),
            default: false,
            enabled: true,
            controller: k,
        };

        // Pollable kinds build a probe controller (status()/discover_zones()).
        let http = entry(
            "diy",
            ControllerKind::HttpGeneric(HttpGenericConfig {
                base_url: "http://192.0.2.50".into(),
                bearer_token: None,
                poll_interval_s: 10,
            }),
        );
        assert!(
            build_test_controller(&http).is_ok(),
            "http_generic is probeable"
        );

        let dry = entry("dry", ControllerKind::DryRun(DryRunConfig::default()));
        assert!(build_test_controller(&dry).is_ok(), "dry_run is probeable");

        // Fire-and-forget / HA-mediated kinds can't be probed without side effects.
        let mqtt = entry(
            "mq",
            ControllerKind::MqttCommand(MqttCommandConfig {
                broker_host: "broker.local".into(),
                broker_port: 1883,
                tls: false,
                username: None,
                password: None,
                client_id: None,
                availability_topic: None,
                payload_available: "online".into(),
                payload_not_available: "offline".into(),
                flow_topic: None,
                zone_command_map: Default::default(),
            }),
        );
        assert!(
            build_test_controller(&mqtt).is_err(),
            "mqtt_command is not probeable"
        );

        let ha = entry(
            "ha",
            ControllerKind::HaServiceCall(HaServiceCallConfig {
                base_url: "http://ha.local:8123".into(),
                bearer_token: "t".into(),
                start_service: "script.os_zone_toggle".into(),
                stop_service: "opensprinkler.stop".into(),
                zone_entity_map: Default::default(),
            }),
        );
        assert!(
            build_test_controller(&ha).is_err(),
            "ha_service_call is not probeable"
        );
    }

    // --- forecast_priority_map (forecast-source pin) ---

    fn forecast_entry(id: &str, prio: i32, enabled: bool) -> SourceEntry {
        use crate::config::schema::{NwsConfig, OpenMeteoConfig, OpenWeatherConfig};
        // Pick a kind per id so the map covers multiple forecast kinds.
        let source = match id {
            "nws" => SourceKind::Nws(NwsConfig {
                user_agent: "test".into(),
            }),
            "openweather" => SourceKind::OpenWeather(OpenWeatherConfig {
                api_key: "k".into(),
            }),
            _ => SourceKind::OpenMeteo(OpenMeteoConfig {
                forecast_days: 7,
                forecast_hours: 48,
                past_days: 1,
                include_radar: false,
                model: crate::forecast::model_catalog::DEFAULT_MODEL.to_string(),
                endpoint: None,
            }),
        };
        SourceEntry {
            id: id.into(),
            priority: prio,
            max_age_s: None,
            enabled,
            source,
        }
    }

    #[test]
    fn forecast_map_unset_pin_is_per_source_priority() {
        // ADDITIVE invariant: no forecast_provider -> the map is exactly each
        // enabled forecast source's own priority, nothing bumped.
        let mut cfg = Config::default();
        cfg.sources.push(forecast_entry("open_meteo", 50, true));
        cfg.sources.push(forecast_entry("nws", 60, true));
        let map = forecast_priority_map(&cfg);
        assert_eq!(map.get("open_meteo"), Some(&50));
        assert_eq!(map.get("nws"), Some(&60));
    }

    #[test]
    fn forecast_map_pin_wins_strictly() {
        // Pinning the lower-priority Open-Meteo bumps it ABOVE the highest
        // (60) so it owns the forecast in the bridge (strict >).
        let mut cfg = Config::default();
        cfg.sources.push(forecast_entry("open_meteo", 50, true));
        cfg.sources.push(forecast_entry("nws", 60, true));
        cfg.forecast_provider = Some("open_meteo".into());
        let map = forecast_priority_map(&cfg);
        let pinned = map["open_meteo"];
        assert!(
            pinned > map["nws"],
            "pinned open_meteo({pinned}) must outrank nws({})",
            map["nws"]
        );
    }

    #[test]
    fn forecast_map_unknown_or_disabled_pin_is_ignored() {
        // A pin naming a disabled source (or an unknown id) leaves the map
        // unchanged: the pin never blanks the forecast.
        let mut cfg = Config::default();
        cfg.sources.push(forecast_entry("open_meteo", 50, true));
        cfg.sources.push(forecast_entry("nws", 60, false)); // disabled
        cfg.forecast_provider = Some("nws".into());
        let map = forecast_priority_map(&cfg);
        assert!(!map.contains_key("nws"), "disabled source absent from map");
        assert_eq!(map.get("open_meteo"), Some(&50), "untouched by ignored pin");

        cfg.forecast_provider = Some("does_not_exist".into());
        let map = forecast_priority_map(&cfg);
        assert_eq!(map.get("open_meteo"), Some(&50), "unknown pin is a no-op");
    }

    // ── station_configured, what the dashboard draws for this home ──

    #[test]
    fn a_station_is_the_homes_own_hardware_with_a_weather_reading() {
        use crate::config::schema::HaPassthroughConfig;
        let entry = |id: &str, enabled, source| SourceEntry {
            id: id.into(),
            priority: 90,
            max_age_s: None,
            enabled,
            source,
        };
        let tempest = |enabled| {
            entry(
                "tempest_lan",
                enabled,
                SourceKind::TempestUdp(TempestUdpConfig {
                    bind_addr: "0.0.0.0:50222".into(),
                    hub_serial: None,
                }),
            )
        };
        let home_assistant = |field: Option<&str>| {
            entry(
                "ha",
                true,
                SourceKind::HaPassthrough(HaPassthroughConfig {
                    base_url: "http://ha.example:8123".into(),
                    bearer_token: "t".into(),
                    field_map: field
                        .map(|f| (f.to_string(), "sensor.garden".to_string()))
                        .into_iter()
                        .collect(),
                    soil_zone_map: [("sensor.soil".to_string(), "lawn".to_string())].into(),
                    rain_resets_at: None,
                }),
            )
        };
        let with = |extra: Option<SourceEntry>| {
            let mut cfg = Config::default();
            cfg.sources.push(forecast_entry("open_meteo", 50, true));
            cfg.sources.push(forecast_entry("nws", 60, true));
            cfg.sources.extend(extra);
            station_configured(&cfg)
        };
        assert!(!with(None), "weather services are not a station");
        assert!(
            with(Some(tempest(true))),
            "set up, whether it reports or not"
        );
        assert!(!with(Some(tempest(false))), "turned off");
        assert!(!with(Some(home_assistant(None))), "soil probes alone");
        assert!(with(Some(home_assistant(Some("wind_mph")))));
    }

    // ── source_max_age_map, the freshness contract ──

    #[test]
    fn max_age_map_keys_by_writer_label_and_skips_unset() {
        // A3 sets max_age_s on the 1800s-cadence sources; A1 reads it here. The
        // map is keyed by the WRITER LABEL (TEMPEST_LABEL for the UDP path, the id
        // otherwise), matching source_priority_map, and a source with no max_age_s
        // is simply absent (the store falls back to LIVE_FRESHNESS_SECS for it).
        let mut cfg = Config::default();
        // A UDP Tempest with NO max_age_s -> absent (writer label = TEMPEST_LABEL).
        cfg.sources.push(SourceEntry {
            id: "tempest_lan".into(),
            priority: 100,
            max_age_s: None,
            enabled: true,
            source: SourceKind::TempestUdp(crate::config::schema::TempestUdpConfig {
                bind_addr: "0.0.0.0:50222".into(),
                hub_serial: None,
            }),
        });
        // A cloud with a 2100s max_age -> present under its id.
        cfg.sources.push(SourceEntry {
            id: "open_meteo".into(),
            priority: 50,
            max_age_s: Some(2100),
            enabled: true,
            source: SourceKind::OpenMeteo(crate::config::schema::OpenMeteoConfig {
                forecast_days: 7,
                forecast_hours: 48,
                past_days: 1,
                include_radar: false,
                model: crate::forecast::model_catalog::DEFAULT_MODEL.to_string(),
                endpoint: None,
            }),
        });
        // A cloud AUTHORITY (NOAA MRMS) with NO max_age_s -> present at its per-kind
        // region default (7200), NOT absent: an older seed that never stamped a
        // window must still get the wide MRMS freshness or its hourly accumulation
        // reads stale in the merge.
        cfg.sources.push(SourceEntry {
            id: "noaa_mrms".into(),
            priority: 50,
            max_age_s: None,
            enabled: true,
            source: SourceKind::NoaaMrms(crate::config::schema::NoaaMrmsConfig::default()),
        });
        // The keyed current-conditions providers (OpenWeather, Pirate, WeatherKit)
        // with NO max_age_s -> now seeded at the 3900s health-bucket window (NOT
        // absent / 600s), so a normal ~10 to 60 min poll gap does not read stale
        // and flap the rain owner (plan section 1.4). Regression for the new
        // default_max_age_for arms.
        cfg.sources.push(SourceEntry {
            id: "openweather".into(),
            priority: 55,
            max_age_s: None,
            enabled: true,
            source: SourceKind::OpenWeather(crate::config::schema::OpenWeatherConfig {
                api_key: "k".into(),
            }),
        });
        cfg.sources.push(SourceEntry {
            id: "pirate".into(),
            priority: 60,
            max_age_s: None,
            enabled: true,
            source: SourceKind::PirateWeather(crate::config::schema::PirateWeatherConfig {
                api_key: "k".into(),
            }),
        });
        cfg.sources.push(SourceEntry {
            id: "weatherkit".into(),
            priority: 55,
            max_age_s: None,
            enabled: true,
            source: SourceKind::WeatherKit(crate::config::schema::WeatherKitConfig {
                key_id: "k".into(),
                team_id: "t".into(),
                service_id: "s".into(),
                private_key_pem: "p".into(),
                language: "en".into(),
            }),
        });
        let ages = source_max_age_map(&cfg);
        assert_eq!(
            ages.get("open_meteo"),
            Some(&2100),
            "a configured cloud max_age is keyed by its id"
        );
        assert_eq!(
            ages.get("tempest"),
            None,
            "an unset max_age leaves the source absent (store falls back to 600)"
        );
        assert_eq!(
            ages.get("noaa_mrms"),
            Some(&7200),
            "a cloud authority with no max_age_s falls back to its region default"
        );
        // The keyed providers now seed at 3900s instead of falling absent (the new
        // default_max_age_for arms), so they no longer read stale between polls.
        assert_eq!(
            ages.get("openweather"),
            Some(&3900),
            "an unset-max_age OpenWeather now seeds at the 3900s health-bucket window"
        );
        assert_eq!(
            ages.get("pirate"),
            Some(&3900),
            "an unset-max_age PirateWeather now seeds at the 3900s health-bucket window"
        );
        assert_eq!(
            ages.get("weatherkit"),
            Some(&3900),
            "an unset-max_age WeatherKit now seeds at the 3900s health-bucket window"
        );
        // The UDP source's id must NOT leak as a key: only the writer label does.
        assert!(!ages.contains_key("tempest_lan"));
    }

    #[test]
    fn max_age_map_skips_disabled_and_clamps_to_i32() {
        // Disabled sources never enter the map; an absurd configured age saturates
        // at i32::MAX rather than wrapping (the store key type is i32).
        let mut cfg = Config::default();
        cfg.sources.push(SourceEntry {
            id: "nws".into(),
            priority: 40,
            max_age_s: Some(u64::MAX),
            enabled: false, // disabled -> excluded
            source: SourceKind::Nws(crate::config::schema::NwsConfig {
                user_agent: "test".into(),
            }),
        });
        assert!(
            source_max_age_map(&cfg).is_empty(),
            "disabled source excluded"
        );

        cfg.sources[0].enabled = true;
        let ages = source_max_age_map(&cfg);
        assert_eq!(
            ages.get("nws"),
            Some(&i32::MAX),
            "an absurd max_age saturates into i32 rather than wrapping"
        );
    }

    // ── Config hot-reload (apply_runtime_config) ──────────────────────────────
    //
    // These prove the genuine runtime hot-reload (review #10): calling the SAME
    // re-apply function the PUT /api/config + wizard-apply paths call updates the
    // LIVE state with no task re-spawn.

    use crate::config::schema::{EcowittLocalConfig, SourceKind, TempestUdpConfig};
    use crate::ports::weather_source::WeatherField;

    /// A config with a UDP-Tempest live source + an Ecowitt live source, plus the
    /// supplied per-field overrides. Tempest priority < Ecowitt so an UN-pinned
    /// field follows Ecowitt; a pinned field must follow Tempest.
    fn cfg_two_live_sources(
        tempest_prio: i32,
        ecowitt_prio: i32,
        overrides: &[(&str, &str)],
    ) -> Config {
        let mut cfg = Config::default();
        cfg.sources.push(SourceEntry {
            id: "tempest".into(),
            priority: tempest_prio,
            max_age_s: None,
            enabled: true,
            source: SourceKind::TempestUdp(TempestUdpConfig {
                bind_addr: "0.0.0.0:50222".into(),
                hub_serial: None,
            }),
        });
        cfg.sources.push(SourceEntry {
            id: "ecowitt".into(),
            priority: ecowitt_prio,
            max_age_s: None,
            enabled: true,
            source: SourceKind::EcowittLocal(EcowittLocalConfig {
                path: "/ingest/ecowitt".into(),
                shared_secret: None,
            }),
        });
        for (field, source_id) in overrides {
            cfg.field_source_overrides
                .insert((*field).to_string(), (*source_id).to_string());
        }
        cfg
    }

    fn handles_with(cfg: &Config) -> RuntimeHandles {
        let h = RuntimeHandles {
            retention: Arc::new(ArcSwap::from_pointee(cfg.persistence.clone())),
            dispatch_context: crate::controllers::ZoneLocks::default(),
            tempest_store: Arc::new(crate::tempest::state::TempestStore::new()),
            forecast_priority: Arc::new(ArcSwap::from_pointee(std::collections::HashMap::new())),
            watering_policy: Arc::new(ArcSwap::from_pointee(
                crate::refresher::WateringPolicy::from_config(cfg),
            )),
            manual_schedules: Arc::new(ArcSwap::from_pointee(Vec::new())),
            source_reachable: crate::sources::SourceReachability::default(),
            source_last_seen: Some(crate::sources::SourceLastSeen::default()),
            push: None,
            history: None,
        };
        // Seed the boot state, as main.rs does, so the test starts from a
        // realistic "booted" baseline before the hot-reload.
        apply_runtime_config(&h, Some(cfg), cfg);
        h
    }

    fn cfg_with_rain_gauges(resets_at: Option<&str>) -> Config {
        let mut cfg = cfg_two_live_sources(60, 90, &[]);
        let mapping = serde_json::json!({
            "field": "rain_today_in", "json_path": "rain", "resets_at": resets_at
        });
        for (id, kind, config) in [
            (
                "mqtt",
                "mqtt",
                serde_json::json!({
                    "broker_host": "192.0.2.10",
                    "subscriptions": [
                        {"topic": "a/t", "field": "AirTempF"},
                        {"topic": "a/r", "field": "rain_today_in", "resets_at": resets_at}
                    ]
                }),
            ),
            (
                "hook",
                "http_webhook",
                serde_json::json!({"path": "/ingest/gauge", "fields": [mapping]}),
            ),
            (
                "poll",
                "rest_poll",
                serde_json::json!({"url": "http://192.0.2.11/now", "fields": [mapping]}),
            ),
            (
                "ha",
                "ha_passthrough",
                serde_json::json!({
                    "base_url": "http://192.0.2.12:8123",
                    "bearer_token": "fixture",
                    "field_map": {"rain_today_in": "sensor.rain"},
                    "rain_resets_at": resets_at
                }),
            ),
        ] {
            cfg.sources.push(
                serde_json::from_value(serde_json::json!({
                    "id": id, "kind": kind, "enabled": true, "priority": 50, "config": config
                }))
                .unwrap(),
            );
        }
        cfg
    }

    #[test]
    fn reset_times_are_read_from_every_kind_that_maps_rain_today() {
        assert!(rain_reset_map(&cfg_with_rain_gauges(None)).is_empty());
        let map = rain_reset_map(&cfg_with_rain_gauges(Some("09:00")));
        let expected = ["ha", "hook", "mqtt", "poll"].map(|id| (id.to_string(), 540));
        assert_eq!(map, std::collections::HashMap::from(expected));
    }

    /// A config without a reset time is written back as it was read: no new
    /// key, so an older LocalSky reads it too.
    #[test]
    fn an_unset_reset_time_is_not_stored() {
        let text = serde_json::to_string(&cfg_with_rain_gauges(None)).unwrap();
        assert!(!text.contains("resets_at"), "{text}");
    }

    /// Setting a reset time takes effect on Save. It must not ask for a
    /// restart, because a pending restart holds watering.
    #[tokio::test]
    async fn a_reset_time_applies_on_save_without_a_restart() {
        let before = cfg_with_rain_gauges(None);
        let h = handles_with(&before);
        let outcome =
            super::apply_runtime_config(&h, Some(&before), &cfg_with_rain_gauges(Some("09:00")))
                .await;
        assert!(!outcome.restart_required, "{:?}", outcome.restart_reasons);
        let now = chrono::Utc::now().timestamp();
        for (at, value) in [(now - 120, 0.40), (now - 60, 0.45)] {
            h.tempest_store.apply_source_fields(
                &[(WeatherField::RainTodayIn, value)],
                at,
                true,
                "mqtt",
            );
        }
        // The store judges by the new time: already told, it has no change.
        assert!(h
            .tempest_store
            .set_rain_resets(rain_reset_map(&cfg_with_rain_gauges(Some("09:00"))))
            .is_empty());
    }

    #[test]
    fn retention_changes_reach_both_cleanup_policies_without_holding_watering() {
        let cfg = cfg_two_live_sources(60, 90, &[]);
        let handles = handles_with(&cfg);
        let cleanup_policy = handles.retention.clone();
        let mut next = cfg.clone();
        next.persistence.retention_days = 30;
        next.persistence.runs_retention_days = 365;
        let outcome = apply_runtime_config(&handles, Some(&cfg), &next);
        assert!(!outcome.restart_required);
        assert_eq!(cleanup_policy.load().retention_days, 30);
        assert_eq!(cleanup_policy.load().runs_retention_days, 365);
        let outcome = apply_runtime_config(&handles, Some(&next), &cfg);
        assert!(!outcome.restart_required);
        assert_eq!(cleanup_policy.load().runs_retention_days, 0);
        assert_eq!(cleanup_policy.load().retention_days, 90);
    }

    #[test]
    fn hot_reload_field_override_changes_live_merge_without_respawn() {
        // (a) A per-field override change is reflected in the LIVE merge's field
        // ownership when re-applied via apply_runtime_config (the PUT path), with
        // NO new TempestStore / no re-spawn -- the SAME shared store updates.
        use WeatherField as F;

        // Boot config: NO override. Tempest(60) < Ecowitt(90).
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&cfg0);
        let store = h.tempest_store.clone();

        // Both sources report wind. With no override, the higher-priority Ecowitt
        // owns wind. Every source writes under its config id.
        // which is how source_priority_map + field_override_map key it.
        store.apply_source_fields(&[(F::WindMph, 5.0)], 1_000, true, "tempest");
        store.apply_source_fields(&[(F::WindMph, 22.0)], 1_010, true, "ecowitt");
        assert_eq!(
            store.snapshot().wind_avg_mph,
            22.0,
            "pre-reload: priority gives wind to the higher-priority Ecowitt"
        );

        // HOT RELOAD: pin Wind to the LOWER-priority Tempest via the same
        // re-apply the PUT handler calls. No re-spawn, same shared store.
        let cfg1 = cfg_two_live_sources(60, 90, &[("wind_mph", "tempest")]);
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "a pure field-override change must NOT require a restart: {:?}",
            outcome.restart_reasons
        );

        // The override is installed on the live store: the next ticks have
        // Tempest reclaim wind and Ecowitt must no longer seize it.
        store.apply_source_fields(&[(F::WindMph, 7.0)], 1_020, true, "tempest");
        store.apply_source_fields(&[(F::WindMph, 30.0)], 1_030, true, "ecowitt");
        let s = store.snapshot();
        assert_eq!(
            s.wind_avg_mph, 7.0,
            "post-reload: the pinned lower-priority Tempest owns wind on the LIVE merge"
        );
        // Provenance (the field-ownership map the Data sources page reads) now
        // attributes wind to Tempest, proving live ownership changed in place.
        assert_eq!(
            store.field_source_map().get("wind_mph").map(String::as_str),
            Some("tempest"),
            "live field ownership reflects the hot-reloaded override"
        );

        // And removing the override again (another PUT) hands wind back to
        // priority on the SAME store -- still no restart.
        let cfg2 = cfg_two_live_sources(60, 90, &[]);
        apply_runtime_config(&h, Some(&cfg1), &cfg2);
        store.apply_source_fields(&[(F::WindMph, 8.0)], 1_040, true, "tempest");
        store.apply_source_fields(&[(F::WindMph, 40.0)], 1_050, true, "ecowitt");
        assert_eq!(
            store.snapshot().wind_avg_mph,
            40.0,
            "clearing the override returns wind to the higher-priority source live"
        );
    }

    // ── field_chain_map translation (id -> ORDERED writer labels) ─────────────

    /// A config with an MRMS + NWS + Open-Meteo source, for chain-translation
    /// tests. All three are cloud sources keyed by their config id (no Tempest
    /// relabel), so the chain labels equal the ids one-for-one.
    fn cfg_three_clouds() -> Config {
        let mut cfg = Config::default();
        cfg.deployment.location.lat = 28.5; // US -> region priorities apply
        cfg.deployment.location.lon = -81.4;
        cfg.sources.push(SourceEntry {
            id: "noaa_mrms".into(),
            priority: 75,
            max_age_s: None,
            enabled: true,
            source: SourceKind::NoaaMrms(Default::default()),
        });
        cfg.sources.push(forecast_entry("nws", 70, true));
        cfg.sources.push(forecast_entry("open_meteo", 50, true));
        cfg
    }

    #[test]
    fn field_chain_map_translates_ordered_ids_to_writer_labels() {
        // An ordered chain [noaa_mrms, nws, open_meteo] for rain translates to the
        // SAME ordered list of writer labels (these clouds are keyed by id), under
        // the snapshot-field owner key the arbiter tracks (rain_today_in).
        let mut cfg = cfg_three_clouds();
        cfg.field_source_chains.insert(
            "rain_today_in".to_string(),
            vec![
                "noaa_mrms".to_string(),
                "nws".to_string(),
                "open_meteo".to_string(),
            ],
        );
        let map = field_chain_map(&cfg);
        assert_eq!(
            map.get("rain_in_today"),
            Some(&vec![
                "noaa_mrms".to_string(),
                "nws".to_string(),
                "open_meteo".to_string(),
            ]),
            "the chain preserves ORDER and maps the field name to its owner key"
        );
    }

    #[test]
    fn field_chain_map_resolves_tempest_id_to_its_writer_label() {
        // A Tempest UDP source writes under the TEMPEST_LABEL constant, not its id,
        // so a chain entry naming a source id is the label the merge stamps
        // (mirrors field_override_map).
        let mut cfg = cfg_two_live_sources(60, 90, &[]);
        cfg.field_source_chains.insert(
            "wind_mph".to_string(),
            vec!["tempest".to_string(), "ecowitt".to_string()],
        );
        let map = field_chain_map(&cfg);
        assert_eq!(
            map.get("wind_avg_mph"),
            Some(&vec!["tempest".to_string(), "ecowitt".to_string()]),
            "every source is keyed by its id; order is preserved"
        );
    }

    #[test]
    fn field_chain_map_drops_dead_ids_and_omits_all_dead_chains() {
        // A chain entry pointing at a disabled/unknown source is dropped (never an
        // error); a chain that ends up entirely dead is omitted so it can never
        // blank the field (it must fall through to the priority merge).
        let mut cfg = cfg_three_clouds();
        cfg.sources[1].enabled = false; // disable nws
        cfg.field_source_chains.insert(
            "rain_today_in".to_string(),
            vec![
                "noaa_mrms".to_string(),
                "nws".to_string(),   // disabled -> dropped
                "ghost".to_string(), // unknown -> dropped
                "open_meteo".to_string(),
            ],
        );
        // An all-dead chain for a second field is omitted entirely.
        cfg.field_source_chains.insert(
            "wind_mph".to_string(),
            vec!["ghost".to_string(), "nws".to_string()],
        );
        let map = field_chain_map(&cfg);
        assert_eq!(
            map.get("rain_in_today"),
            Some(&vec!["noaa_mrms".to_string(), "open_meteo".to_string()]),
            "dead entries are dropped but the live order is preserved"
        );
        assert!(
            !map.contains_key("wind_avg_mph"),
            "an all-dead chain is omitted so it can never blank the field"
        );
    }

    #[test]
    fn field_chain_map_empty_config_is_empty() {
        // The additive contract: no chains configured -> an empty map -> the
        // priority merge is unchanged.
        let cfg = cfg_three_clouds();
        assert!(
            field_chain_map(&cfg).is_empty(),
            "no field_source_chains yields an empty chain map"
        );
    }

    #[test]
    fn hot_reload_field_chain_changes_live_merge_without_respawn() {
        // An ordered chain re-applied via apply_runtime_config (the PUT path)
        // installs on the LIVE shared store: pin wind to the LOWER-priority Tempest
        // as a 2-element chain [tempest, ecowitt] and the live merge follows it,
        // with NO re-spawn.
        use WeatherField as F;
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&cfg0);
        let store = h.tempest_store.clone();
        // Baseline: no chain -> higher-priority Ecowitt owns wind.
        store.apply_source_fields(&[(F::WindMph, 5.0)], 1_000, true, "tempest");
        store.apply_source_fields(&[(F::WindMph, 22.0)], 1_010, true, "ecowitt");
        assert_eq!(store.snapshot().wind_avg_mph, 22.0);

        // HOT RELOAD a chain [tempest, ecowitt] for wind.
        let mut cfg1 = cfg_two_live_sources(60, 90, &[]);
        cfg1.field_source_chains.insert(
            "wind_mph".to_string(),
            vec!["tempest".to_string(), "ecowitt".to_string()],
        );
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "a pure field-chain change must not require a restart: {:?}",
            outcome.restart_reasons
        );
        // The primary (Tempest) now owns wind on the live merge.
        store.apply_source_fields(&[(F::WindMph, 7.0)], 1_020, true, "tempest");
        store.apply_source_fields(&[(F::WindMph, 30.0)], 1_030, true, "ecowitt");
        assert_eq!(
            store.snapshot().wind_avg_mph,
            7.0,
            "post-reload: the chain primary Tempest owns wind on the LIVE merge"
        );
    }

    #[test]
    fn hot_reload_swaps_watering_policy_for_the_refresher_to_read() {
        // (b) The handle the refresher loads() each tick carries the swapped
        // WateringPolicy after a re-apply: a changed skip threshold is visible to
        // the next evaluation with no re-spawn. (The refresher loop does exactly
        // this load() per tick; see spawn_refresher.)
        let mut cfg0 = Config::default();
        cfg0.engine.skip_rules.rain_skip_in = 0.25;
        cfg0.engine.seasonal_adjust_pct = 100;
        let h = handles_with(&cfg0);

        // Boot value the refresher would read on its first tick.
        assert_eq!(
            h.watering_policy.load().skip_rules.rain_skip_in,
            0.25,
            "booted policy carries the configured skip threshold"
        );

        // HOT RELOAD: raise the rain-skip threshold (the engine skip-rule param
        // the refresher uses each tick) via the same re-apply the PUT path calls.
        let mut cfg1 = cfg0.clone();
        cfg1.engine.skip_rules.rain_skip_in = 0.80;
        cfg1.engine.seasonal_adjust_pct = 120;
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "changing skip thresholds / seasonal dial must hot-reload, not restart: {:?}",
            outcome.restart_reasons
        );

        // The NEXT load() (what the refresher does on its next tick) sees the new
        // threshold without re-spawning the task.
        let live = h.watering_policy.load();
        assert_eq!(
            live.skip_rules.rain_skip_in, 0.80,
            "the refresher's per-tick load() reads the hot-reloaded skip threshold"
        );
        assert_eq!(
            live.seasonal_adjust_pct, 120,
            "the seasonal dial hot-reloads too"
        );
    }

    #[test]
    fn hot_reload_cycle_soak_knobs_reshape_sequence_wall_time_without_restart() {
        // The scheduler tick + the refresher's next-run estimate resolve
        // soak_minutes/interleave_cycles from the live watering policy each
        // evaluation. A config apply that only flips those knobs must (a) not
        // flag restart_required and (b) change what sequence_wall_seconds
        // computes from the freshly loaded policy: the "applies on the next
        // scheduler tick" contract.
        use crate::config::schema::{GrassSpecies, SoilTexture, SprinklerType, ZoneConfig};
        let mut cfg0 = Config::default();
        cfg0.engine.soak_minutes = 30;
        cfg0.engine.interleave_cycles = false;
        // A clay spray zone so cycle_soak actually splits the run and the
        // soak length shows up in the wall time.
        cfg0.zones.insert(
            "front".to_string(),
            ZoneConfig {
                scheduling_model: None,
                display_name: "front".into(),
                area_sqft: 1000.0,
                species: GrassSpecies::StAugustine,
                soil_texture: SoilTexture::Clay,
                slope_pct: 0.0,
                sun_exposure: Default::default(),
                sprinkler_type: SprinklerType::Spray,
                precip_rate_mm_hr: Some(15.0),
                precip_rate_source: Default::default(),
                root_depth_mm: None,
                mad_pct_override: None,
                controller_id: "os_main".into(),
                controller_station: "1".into(),
                controller_zone_name: None,
                soil_sensor_id: None,
                soil_probes: Default::default(),
                soil_aggregation: Default::default(),
                target_min_pct_soil: 30.0,
                saturation_pct_soil: 70.0,
                photo_url: None,
                weekly_budget_in: None,
                sessions_per_week: None,
                rain_credit_cap_in: None,
                max_run_minutes: None,
            },
        );
        let h = handles_with(&cfg0);
        let zones = vec![crate::model::ZoneState {
            slug: "front".into(),
            planned_run_seconds: 1800,
            ..Default::default()
        }];
        let wall = |p: &crate::refresher::WateringPolicy| {
            crate::scheduler::smart_morning::sequence_wall_seconds(
                &p.zone_agronomy,
                &zones,
                p.soak_minutes,
                p.interleave_cycles,
                p.duration_quantum_s,
            )
        };
        let boot = h.watering_policy.load();
        assert_eq!(boot.soak_minutes, 30);
        assert!(!boot.interleave_cycles);
        let wall0 = wall(&boot);
        drop(boot);

        // HOT RELOAD: lengthen the soak via the same re-apply the PUT path
        // calls. Only the knobs change; the zone set is untouched.
        let mut cfg1 = cfg0.clone();
        cfg1.engine.soak_minutes = 45;
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "soak_minutes/interleave_cycles must hot-reload, not restart: {:?}",
            outcome.restart_reasons
        );
        let live = h.watering_policy.load();
        assert_eq!(live.soak_minutes, 45, "the next tick reads the new soak");
        let wall1 = wall(&live);
        assert!(
            wall1 > wall0,
            "a longer live soak must lengthen the planned wall time \
             ({wall1} vs {wall0}) with no restart"
        );
    }

    #[test]
    fn hot_reload_zone_agronomy_reshapes_plan_and_run_sizing_without_restart() {
        // The tuning-report Apply contract: soil_texture / precip_rate /
        // sprinkler_type / slope now ride the watering policy's
        // zone_runtime + zone_agronomy maps, so an applied change must (a)
        // NOT flag restart_required and (b) alter what the freshly loaded
        // policy computes for run sizing and the cycle plan.
        use crate::config::schema::{GrassSpecies, SoilTexture, SprinklerType, ZoneConfig};
        let mut cfg0 = Config::default();
        cfg0.engine.soak_minutes = 5;
        cfg0.zones.insert(
            "front".to_string(),
            ZoneConfig {
                scheduling_model: None,
                display_name: "front".into(),
                area_sqft: 1000.0,
                species: GrassSpecies::StAugustine,
                soil_texture: SoilTexture::Clay,
                slope_pct: 0.0,
                sun_exposure: Default::default(),
                sprinkler_type: SprinklerType::Spray,
                precip_rate_mm_hr: Some(15.0),
                precip_rate_source: Default::default(),
                root_depth_mm: None,
                mad_pct_override: None,
                controller_id: "os_main".into(),
                controller_station: "1".into(),
                controller_zone_name: None,
                soil_sensor_id: None,
                soil_probes: Default::default(),
                soil_aggregation: Default::default(),
                target_min_pct_soil: 30.0,
                saturation_pct_soil: 70.0,
                photo_url: None,
                weekly_budget_in: None,
                sessions_per_week: None,
                rain_credit_cap_in: None,
                max_run_minutes: None,
            },
        );
        let h = handles_with(&cfg0);
        let boot = h.watering_policy.load();
        let boot_throughput = boot.zone_runtime.get("front").unwrap().throughput_mm_hr;
        assert_eq!(boot_throughput, 15.0);
        assert_eq!(
            boot.zone_agronomy.get("front").unwrap().soil_texture,
            SoilTexture::Clay
        );
        drop(boot);

        // Apply: measured precip rate 25 mm/hr + texture to sand.
        let mut cfg1 = cfg0.clone();
        {
            let z = cfg1.zones.get_mut("front").unwrap();
            z.precip_rate_mm_hr = Some(25.0);
            z.soil_texture = SoilTexture::Sand;
        }
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "zone agronomy must hot-reload, not restart: {:?}",
            outcome.restart_reasons
        );
        let live = h.watering_policy.load();
        assert_eq!(
            live.zone_runtime.get("front").unwrap().throughput_mm_hr,
            25.0,
            "the refresher's next tick sizes runs with the applied rate"
        );
        assert_eq!(
            live.zone_agronomy.get("front").unwrap().soil_texture,
            SoilTexture::Sand,
            "the next cycle plan reads the applied texture"
        );
    }

    #[test]
    fn hot_reload_zone_run_cap_resizes_zone_runtime_without_restart() {
        // The per-zone run cap (ZoneConfig.max_run_minutes) rides the
        // watering policy's zone_runtime map: an applied change must (a)
        // NOT flag restart_required and (b) land on the next policy load
        // in seconds, so both compute sites cap with the new value.
        use crate::config::schema::{GrassSpecies, SoilTexture, SprinklerType, ZoneConfig};
        let mut cfg0 = Config::default();
        cfg0.zones.insert(
            "front".to_string(),
            ZoneConfig {
                scheduling_model: None,
                display_name: "front".into(),
                area_sqft: 1000.0,
                species: GrassSpecies::StAugustine,
                soil_texture: SoilTexture::SandyLoam,
                slope_pct: 0.0,
                sun_exposure: Default::default(),
                sprinkler_type: SprinklerType::Spray,
                precip_rate_mm_hr: Some(15.0),
                precip_rate_source: Default::default(),
                root_depth_mm: None,
                mad_pct_override: None,
                controller_id: "os_main".into(),
                controller_station: "1".into(),
                controller_zone_name: None,
                soil_sensor_id: None,
                soil_probes: Default::default(),
                soil_aggregation: Default::default(),
                target_min_pct_soil: 30.0,
                saturation_pct_soil: 70.0,
                photo_url: None,
                weekly_budget_in: None,
                sessions_per_week: None,
                rain_credit_cap_in: None,
                max_run_minutes: None,
            },
        );
        let h = handles_with(&cfg0);
        assert_eq!(
            h.watering_policy
                .load()
                .zone_runtime
                .get("front")
                .unwrap()
                .max_duration_s,
            3600,
            "unset max_run_minutes resolves to the historical 60 minute cap"
        );

        let mut cfg1 = cfg0.clone();
        cfg1.zones.get_mut("front").unwrap().max_run_minutes = Some(90);
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "a per-zone run-cap change must hot-reload, not restart: {:?}",
            outcome.restart_reasons
        );
        assert_eq!(
            h.watering_policy
                .load()
                .zone_runtime
                .get("front")
                .unwrap()
                .max_duration_s,
            5400,
            "the refresher's next tick reads the raised cap from the swapped policy"
        );
    }

    #[test]
    fn run_cap_raise_detection_matrix() {
        use crate::config::schema::{GrassSpecies, SoilTexture, SprinklerType, ZoneConfig};
        let zone = |cap: Option<u32>| ZoneConfig {
            scheduling_model: None,
            display_name: "Back Yard".into(),
            area_sqft: 1000.0,
            species: GrassSpecies::Bermuda,
            soil_texture: SoilTexture::SandyLoam,
            slope_pct: 0.0,
            sun_exposure: Default::default(),
            sprinkler_type: SprinklerType::Spray,
            precip_rate_mm_hr: None,
            precip_rate_source: Default::default(),
            root_depth_mm: None,
            mad_pct_override: None,
            controller_id: "os_main".into(),
            controller_station: "1".into(),
            controller_zone_name: None,
            soil_sensor_id: None,
            soil_probes: Default::default(),
            soil_aggregation: Default::default(),
            target_min_pct_soil: 30.0,
            saturation_pct_soil: 70.0,
            photo_url: None,
            weekly_budget_in: None,
            sessions_per_week: None,
            rain_credit_cap_in: None,
            max_run_minutes: cap,
        };
        let cfg_with = |cap: Option<u32>| {
            let mut cfg = Config::default();
            cfg.zones.insert("back-yard".into(), zone(cap));
            cfg
        };
        let raises =
            |prev: Option<u32>, new: Option<u32>| run_cap_raises(&cfg_with(prev), &cfg_with(new));

        // Increase above 60 fires, with the display name, the
        // underscore-normalized slug, and the new minutes.
        assert_eq!(
            raises(None, Some(116)),
            vec![("Back Yard".to_string(), "back_yard".to_string(), 116)]
        );
        assert_eq!(
            raises(Some(90), Some(120)).len(),
            1,
            "raising a raise fires"
        );
        // Decrease does not, even while still above 60.
        assert!(raises(Some(120), Some(90)).is_empty());
        // First set at or under 60 does not.
        assert!(raises(None, Some(45)).is_empty());
        assert!(raises(None, Some(60)).is_empty());
        // Unchanged does not.
        assert!(raises(Some(90), Some(90)).is_empty());
        assert!(raises(None, None).is_empty());
        // Clearing back to the default does not.
        assert!(raises(Some(90), None).is_empty());
        // A zone NEW in this write compares against the 60 default:
        // created past the line notifies, created inside it stays silent.
        let empty = Config::default();
        assert_eq!(run_cap_raises(&empty, &cfg_with(Some(90))).len(), 1);
        assert!(run_cap_raises(&empty, &cfg_with(Some(60))).is_empty());
    }

    #[test]
    fn hot_reload_swaps_forecast_priority_for_the_bridge() {
        // The forecast bridge reads the priority handle on every emit; a
        // re-applied forecast_provider pin must re-rank it live.
        let mut cfg0 = Config::default();
        cfg0.sources.push(forecast_entry("open_meteo", 50, true));
        cfg0.sources.push(forecast_entry("nws", 60, true));
        let h = handles_with(&cfg0);
        // No pin: nws(60) leads on its own priority.
        let m = h.forecast_priority.load();
        assert_eq!(m.get("nws"), Some(&60));
        assert_eq!(m.get("open_meteo"), Some(&50));
        drop(m);

        // HOT RELOAD: pin open_meteo. It must be bumped to a strictly-winning
        // priority on the LIVE handle the bridge reads.
        let mut cfg1 = cfg0.clone();
        cfg1.forecast_provider = Some("open_meteo".into());
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "re-pinning an existing forecast source must hot-reload: {:?}",
            outcome.restart_reasons
        );
        let m = h.forecast_priority.load();
        assert!(
            m.get("open_meteo").copied().unwrap_or(0) > m.get("nws").copied().unwrap_or(0),
            "the hot-reloaded pin makes the chosen forecast source win on the live handle"
        );
    }

    #[test]
    fn hot_reload_swaps_manual_schedules_for_the_dispatcher_to_read() {
        // The manual dispatcher load_full()s this handle at the top of every tick.
        // A re-applied config must swap the new schedule set in live (no restart),
        // including adding the FIRST schedule to a previously-EMPTY config, and it
        // must NOT flag restart_required (manual_schedules hot-reloads).
        use crate::config::schema::{ManualMode, ManualSchedule};

        let sched = |id: &str, zone: &str| ManualSchedule {
            ignore_weather_safety: false,
            id: id.into(),
            name: id.into(),
            zone_slug: zone.into(),
            enabled: true,
            weekdays: vec![3],
            start_hour: 5,
            start_minute: 0,
            duration_minutes: 30,
            mode: ManualMode::Override,
        };

        // Boot config has NO schedules: the dispatcher's load reads an empty set.
        let cfg0 = Config::default();
        let h = handles_with(&cfg0);
        assert!(
            h.manual_schedules.load().is_empty(),
            "previously-empty config: the dispatcher loads an empty schedule set"
        );

        // HOT RELOAD: add the FIRST schedule via the same re-apply the PUT /
        // wizard-apply paths call.
        let mut cfg1 = cfg0.clone();
        cfg1.manual_schedules = vec![sched("a", "back_yard")];
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "adding/editing a manual schedule must hot-reload, not restart: {:?}",
            outcome.restart_reasons
        );

        // The dispatcher's next-tick load() now reads the swapped-in first schedule.
        let live = h.manual_schedules.load();
        assert_eq!(live.len(), 1, "the first schedule is live on the next tick");
        assert_eq!(live[0].id, "a");
        assert_eq!(live[0].zone_slug, "back_yard");
        drop(live);

        // Editing the set (second apply) is likewise picked up live.
        let mut cfg2 = cfg1.clone();
        cfg2.manual_schedules = vec![sched("a", "front_yard"), sched("b", "side_yard")];
        apply_runtime_config(&h, Some(&cfg1), &cfg2);
        let live = h.manual_schedules.load();
        assert_eq!(live.len(), 2, "an edit re-swaps the live schedule set");
        assert_eq!(live[0].zone_slug, "front_yard");
    }

    #[test]
    fn script_changes_require_restart_and_keep_new_watering_held() {
        use crate::config::schema::ScriptRule;
        let mut initial = cfg_two_live_sources(60, 90, &[]);
        initial.scripting.skip_rules = vec![ScriptRule {
            id: "owner".into(),
            name: "Owner rule".into(),
            enabled: true,
            script: "false".into(),
        }];
        for change in ["add", "edit", "disable", "remove", "rename"] {
            let h = handles_with(&initial);
            let mut edited = initial.clone();
            match change {
                "add" => edited.scripting.skip_rules.push(ScriptRule {
                    id: "new_rule".into(),
                    name: "New rule".into(),
                    enabled: true,
                    script: "bad syntax (".into(),
                }),
                "edit" => edited.scripting.skip_rules[0].script = "true".into(),
                "disable" => edited.scripting.skip_rules[0].enabled = false,
                "remove" => edited.scripting.skip_rules.clear(),
                "rename" => edited.scripting.skip_rules[0].name = "Renamed owner rule".into(),
                _ => unreachable!(),
            }
            let outcome = apply_runtime_config(&h, Some(&initial), &edited);
            assert!(outcome.restart_required, "{change}");
            assert!(outcome
                .restart_reasons
                .iter()
                .any(|r| r.contains("scripts")));
            assert!(h.dispatch_context.restart_hold().is_pending());
            assert_eq!(
                h.watering_policy.load().script_rules_enabled,
                edited.scripting.skip_rules.iter().any(|r| r.enabled)
            );
            let repeated = apply_runtime_config(&h, Some(&edited), &edited);
            assert_eq!(
                repeated.restart_reasons, outcome.restart_reasons,
                "later saves cannot clear it"
            );
            assert!(
                !handles_with(&edited)
                    .dispatch_context
                    .restart_hold()
                    .is_pending(),
                "a fresh boot accepts the compiled set"
            );
        }
        assert!(first_apply_boot_residue(&initial)
            .iter()
            .any(|r| r.contains("scripts")));
    }

    #[test]
    fn restart_required_true_when_a_source_connection_is_added() {
        // Adding a brand-new source connection cannot hot-reload (its adapter
        // task is spawned at boot): the apply re-loads the tunables AND flags
        // restart_required so the Wave-2 UI shows a restart banner.
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&cfg0);

        // New config adds a third source.
        let mut cfg1 = cfg0.clone();
        cfg1.sources.push(forecast_entry("nws", 70, true));
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            outcome.restart_required,
            "adding a source connection must flag restart_required"
        );
        assert!(
            outcome.restart_reasons.iter().any(|r| r.contains("source")),
            "the reason names the source change: {:?}",
            outcome.restart_reasons
        );
    }

    #[test]
    fn restart_required_false_for_pure_tunable_change() {
        // A change that only touches hot-reloadable tunables (priority + an
        // override) must NOT flag restart_required even though the source set is
        // otherwise identical.
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&cfg0);
        // Same sources, only the priorities + an override changed.
        let cfg1 = cfg_two_live_sources(95, 90, &[("wind_mph", "tempest")]);
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            !outcome.restart_required,
            "re-ranking + pinning existing sources is a pure hot-reload: {:?}",
            outcome.restart_reasons
        );
    }

    #[tokio::test]
    async fn restart_hold_survives_unrelated_saves_and_clears_only_on_new_runtime() {
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let mut h = handles_with(&cfg0);
        let registry = crate::controllers::ControllerRegistry::new();
        h.dispatch_context = registry.zone_locks();
        let mut cfg1 = cfg0.clone();
        cfg1.sources.push(forecast_entry("nws", 70, true));
        let first = super::apply_runtime_config(&h, Some(&cfg0), &cfg1).await;
        assert!(first.restart_required);
        assert_eq!(registry.restart_hold().reasons(), first.restart_reasons);

        let mut cfg2 = cfg1.clone();
        cfg2.engine.skip_rules.rain_skip_in = 0.81;
        let later = super::apply_runtime_config(&h, Some(&cfg1), &cfg2).await;
        assert!(
            later.restart_required,
            "an unrelated save cannot clear startup residue"
        );
        assert_eq!(later.restart_reasons, first.restart_reasons);
        assert_eq!(h.watering_policy.load().skip_rules.rain_skip_in, 0.81);
        // Reverting the edited wiring still requires restart: a live adapter
        // may already have consumed part of the intermediate configuration.
        assert!(
            super::apply_runtime_config(&h, Some(&cfg2), &cfg0)
                .await
                .restart_required
        );

        let booted = handles_with(&cfg2);
        assert!(!booted.dispatch_context.restart_hold().is_pending());
        let mut threshold_only = cfg2.clone();
        threshold_only.engine.skip_rules.rain_skip_in = 0.82;
        assert!(
            !super::apply_runtime_config(&booted, Some(&cfg2), &threshold_only)
                .await
                .restart_required
        );
        assert_eq!(booted.watering_policy.load().skip_rules.rain_skip_in, 0.82);
    }

    #[tokio::test]
    async fn first_config_apply_latches_the_same_startup_hold() {
        let cfg = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&Config::default());
        let first = super::apply_runtime_config(&h, None, &cfg).await;
        assert!(first.restart_required);
        assert!(h.dispatch_context.restart_hold().is_pending());
        assert!(first
            .restart_reasons
            .iter()
            .any(|r| r.contains("weather sources")));
        assert_eq!(
            super::apply_runtime_config(&h, Some(&cfg), &cfg)
                .await
                .restart_reasons,
            first.restart_reasons,
        );
    }

    #[tokio::test]
    async fn runtime_apply_waits_for_entered_commands_before_latching_and_swapping() {
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&cfg0);
        let mut cfg1 = cfg0.clone();
        cfg1.deployment.location.lat += 1.0;
        cfg1.engine.skip_rules.rain_skip_in = 0.81;
        let order = h.dispatch_context.command_order();
        let entered_run = order.read().await;
        let apply = super::apply_runtime_config(&h, Some(&cfg0), &cfg1);
        tokio::pin!(apply);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut apply)
                .await
                .is_err()
        );
        assert!(!h.dispatch_context.restart_hold().is_pending());
        assert_eq!(
            h.watering_policy.load().location.0,
            cfg0.deployment.location.lat
        );
        drop(entered_run);
        assert!(apply.await.restart_required);
        assert!(h.dispatch_context.restart_hold().is_pending());
        assert_eq!(h.watering_policy.load().skip_rules.rain_skip_in, 0.81);
    }

    #[test]
    fn location_and_timezone_edits_require_restart() {
        let mut cfg0 = cfg_two_live_sources(60, 90, &[]);
        cfg0.deployment.location.lat = 40.7;
        cfg0.deployment.location.lon = -74.0;
        cfg0.deployment.timezone = Some("America/New_York".into());
        let h = handles_with(&cfg0);
        let mut cfg1 = cfg0.clone();
        cfg1.deployment.location.lat = -33.87;
        cfg1.deployment.location.lon = 151.2;
        cfg1.deployment.timezone = Some("Australia/Sydney".into());
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(outcome.restart_required);
        assert!(outcome
            .restart_reasons
            .iter()
            .any(|r| r.contains("location or timezone")));
        assert_eq!(h.watering_policy.load().location, (-33.87, 151.2));
        assert_eq!(
            h.watering_policy.load().timezone_name.as_deref(),
            Some("Australia/Sydney")
        );
    }

    /// The publisher connects once at boot, so switching encryption on, or
    /// changing the login, must say that the running connection is the old one.
    #[test]
    fn a_changed_discovery_broker_connection_requires_restart() {
        let mut cfg0 = cfg_two_live_sources(60, 90, &[]);
        cfg0.notifications.mqtt = Some(
            serde_json::from_value(serde_json::json!({ "host": "broker.local", "port": 8883 }))
                .unwrap(),
        );
        let changed = |edit: fn(&mut crate::config::schema::MqttConfig)| {
            let mut cfg1 = cfg0.clone();
            edit(cfg1.notifications.mqtt.as_mut().unwrap());
            apply_runtime_config(&handles_with(&cfg0), Some(&cfg0), &cfg1).restart_reasons
        };
        assert!(changed(|_| {}).is_empty());
        for (what, reasons) in [
            ("tls", changed(|m| m.tls = true)),
            ("username", changed(|m| m.username = Some("sky".into()))),
            ("password", changed(|m| m.password = Some("changed".into()))),
        ] {
            assert!(
                reasons.iter().any(|r| r.contains("MQTT discovery")),
                "{what}: {reasons:?}"
            );
        }
    }

    #[test]
    fn ha_entity_prefix_change_requires_restart_and_later_saves_cannot_clear_it() {
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&cfg0);
        assert!(!apply_runtime_config(&h, Some(&cfg0), &cfg0).restart_required);
        let mut cfg1 = cfg0.clone();
        cfg1.deployment.ha_sprinkler_prefix = "yard_controller".into();
        let changed = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(changed.restart_required);
        assert!(changed
            .restart_reasons
            .iter()
            .any(|r| r.contains("controller entity prefix")));
        let mut cfg2 = cfg1.clone();
        cfg2.engine.skip_rules.rain_skip_in = 0.81;
        let later = apply_runtime_config(&h, Some(&cfg1), &cfg2);
        assert_eq!(later.restart_reasons, changed.restart_reasons);
        let rebooted = handles_with(&cfg2);
        assert!(!apply_runtime_config(&rebooted, Some(&cfg2), &cfg2).restart_required);
    }

    #[test]
    fn timezone_only_change_requires_restart_but_elevation_applies_live() {
        let mut cfg0 = cfg_two_live_sources(60, 90, &[]);
        cfg0.deployment.location.lat = 40.7;
        cfg0.deployment.location.lon = -74.0;
        cfg0.deployment.timezone = Some("America/New_York".into());
        let h = handles_with(&cfg0);
        let mut cfg1 = cfg0.clone();
        cfg1.deployment.location.elevation_m = Some(120.0);
        assert!(!apply_runtime_config(&h, Some(&cfg0), &cfg1).restart_required);
        assert_eq!(h.watering_policy.load().elevation_m, 120.0);
        let mut cfg2 = cfg1.clone();
        cfg2.deployment.timezone = Some("Asia/Kolkata".into());
        assert!(apply_runtime_config(&h, Some(&cfg1), &cfg2).restart_required);
        assert_eq!(
            h.watering_policy.load().timezone_name.as_deref(),
            Some("Asia/Kolkata")
        );
    }

    #[test]
    fn source_fingerprint_stable_across_config_serde_round_trip() {
        // Reproduced on a live install: GET /api/config -> edit an UNRELATED
        // field (auth.trusted_proxies) -> PUT reported restart_required with
        // "a weather source was ... changed" despite untouched sources. The
        // PUT compares the TOML-loaded prev config against the JSON
        // round-tripped candidate, so the fingerprint's serialized inner
        // config must be byte-identical for two separately-deserialized
        // instances of the same source. A HashMap field breaks that (two
        // instances with equal contents can iterate in different key orders);
        // EcowittGwPollConfig.soil_calibration was exactly that. Build a
        // config carrying EVERY offered source kind (the wizard/settings
        // picker list, with each kind's default config), give the Ecowitt
        // poller a many-channel calibration map, and prove serialize ->
        // deserialize -> fingerprint-compare is a fixed point over both wire
        // formats (JSON = the API round trip, TOML = the on-disk load).
        let mut cfg = Config::default();
        for (kind, _label) in crate::components::sources_form::kind_options() {
            let mut inner: serde_json::Value =
                serde_json::from_str(&crate::components::sources_form::default_config_text(&kind))
                    .unwrap_or_else(|e| panic!("default config for {kind} must parse: {e}"));
            // default_config_text is the form's STARTING text, and a few kinds
            // deliberately omit required user-supplied fields (tempest_ws has
            // no station_id). Fill whatever the deserializer names as missing
            // with a placeholder (string first, then a number when the string
            // is the wrong type) so the test keeps covering every offered kind
            // without a hand-maintained per-kind overlay.
            let entry: SourceEntry = {
                let mut tries = 0;
                loop {
                    match serde_json::from_value(serde_json::json!({
                        "id": format!("src_{kind}"),
                        "priority": 50,
                        "enabled": true,
                        "kind": kind,
                        "config": inner.clone(),
                    })) {
                        Ok(e) => break e,
                        Err(err) => {
                            tries += 1;
                            assert!(
                                tries <= 32,
                                "source entry for {kind} still failing after placeholder \
                                 fills: {err}"
                            );
                            let msg = err.to_string();
                            if let Some(field) = msg
                                .split("missing field `")
                                .nth(1)
                                .and_then(|s| s.split('`').next())
                            {
                                inner[field] = serde_json::json!("placeholder");
                            } else if let Some(rest) = msg.split("invalid type: string").nth(1) {
                                // The string placeholder hit a numeric field:
                                // the error names no field, so swap EVERY
                                // string placeholder we planted for a number.
                                let _ = rest;
                                if let Some(obj) = inner.as_object_mut() {
                                    for v in obj.values_mut() {
                                        if v == "placeholder" {
                                            *v = serde_json::json!(1);
                                        }
                                    }
                                }
                            } else {
                                panic!("source entry for {kind} must deserialize: {err}");
                            }
                        }
                    }
                }
            };
            cfg.sources.push(entry);
        }
        // The prod repro shape: several calibrated soil channels (a 2+ entry
        // map is what exposes any key-order instability).
        for e in cfg.sources.iter_mut() {
            if let SourceKind::EcowittGwPoll(c) = &mut e.source {
                for ch in 1..=8 {
                    c.soil_calibration.insert(
                        ch.to_string(),
                        crate::config::schema::SoilAdCalibration {
                            ad_dry: 100.0 + ch as f64,
                            ad_wet: 400.0 + ch as f64,
                        },
                    );
                }
            }
        }

        let fp0 = source_wiring_fingerprint(&cfg);

        // JSON round trip: the GET /api/config -> PUT /api/config path.
        let json_round: Config =
            serde_json::from_value(serde_json::to_value(&cfg).expect("serialize"))
                .expect("json round trip");
        assert_eq!(
            fp0,
            source_wiring_fingerprint(&json_round),
            "an untouched-sources JSON round trip must not change the source fingerprint"
        );

        // TOML round trip: the on-disk shape prev_cfg is loaded from.
        let toml_round: Config = toml::from_str(&toml::to_string_pretty(&cfg).expect("toml ser"))
            .expect("toml round trip");
        assert_eq!(
            fp0,
            source_wiring_fingerprint(&toml_round),
            "a TOML-loaded prev config must fingerprint identically to the JSON candidate"
        );
    }

    #[test]
    fn restart_required_true_when_a_source_inner_config_changes() {
        // Editing an EXISTING source's inner config (host / token / interval /
        // calibration) cannot hot-reload: adapters hold their config moved-in at
        // spawn(). Same id/kind/enabled, only the Tempest hub_serial changed, so
        // the OLD (id, kind, enabled)-only fingerprint reported no restart while
        // the adapter kept the stale value.
        let cfg0 = cfg_two_live_sources(60, 90, &[]);
        let h = handles_with(&cfg0);
        let mut cfg1 = cfg0.clone();
        if let SourceKind::TempestUdp(c) = &mut cfg1.sources[0].source {
            c.hub_serial = Some("HB-00042".into());
        }
        let outcome = apply_runtime_config(&h, Some(&cfg0), &cfg1);
        assert!(
            outcome.restart_required,
            "changing a source's inner config must flag restart_required: {:?}",
            outcome.restart_reasons
        );
    }
}

#[cfg(test)]
mod cloud_zone_overlay_tests {
    use super::*;
    use crate::config::schema::{
        ControllerEntry, GrassSpecies, SoilTexture, SprinklerType, ZoneConfig,
    };
    use std::collections::BTreeMap;

    fn zone(controller_id: &str, station: &str) -> ZoneConfig {
        ZoneConfig {
            scheduling_model: None,
            display_name: "Zone".into(),
            area_sqft: 1000.0,
            species: GrassSpecies::StAugustine,
            soil_texture: SoilTexture::Loam,
            slope_pct: 0.0,
            sun_exposure: Default::default(),
            sprinkler_type: SprinklerType::Rotor,
            precip_rate_mm_hr: None,
            precip_rate_source: Default::default(),
            root_depth_mm: None,
            mad_pct_override: None,
            controller_id: controller_id.into(),
            controller_station: station.into(),
            controller_zone_name: None,
            soil_sensor_id: None,
            soil_probes: Default::default(),
            soil_aggregation: Default::default(),
            target_min_pct_soil: 30.0,
            saturation_pct_soil: 70.0,
            photo_url: None,
            weekly_budget_in: None,
            sessions_per_week: None,
            rain_credit_cap_in: None,
            max_run_minutes: None,
        }
    }

    fn cfg_with_zones(zones: &[(&str, &str, &str)]) -> Config {
        // (slug, controller_id, station)
        let mut cfg = Config::default();
        for (slug, cid, station) in zones {
            cfg.zones.insert(slug.to_string(), zone(cid, station));
        }
        cfg
    }

    // ---- overlay semantics per kind ----

    #[test]
    fn rachio_overlay_normalizes_hyphens_and_zone_entries_win() {
        let cfg = cfg_with_zones(&[
            ("front-yard", "rachio_main", UUID_ZONE_ENTRY),
            ("other", "some_other_controller", UUID_WIZARD),
        ]);
        let mut base: BTreeMap<String, String> = BTreeMap::new();
        base.insert("front_yard".into(), UUID_SCANNED.into());
        base.insert("hand_edited".into(), UUID_EDITOR.into());
        overlay_zone_entries(&mut base, &cfg, "rachio_main", rachio_zone_id);
        // Zone entry wins the conflict, hyphens normalize to underscores.
        assert_eq!(
            base.get("front_yard").map(String::as_str),
            Some(UUID_ZONE_ENTRY)
        );
        // Config-map entries with no competing zone entry survive.
        assert_eq!(
            base.get("hand_edited").map(String::as_str),
            Some(UUID_EDITOR)
        );
        // Another controller's zones never leak in.
        assert!(!base.values().any(|v| v == UUID_WIZARD));
    }

    #[test]
    fn base_map_keys_normalize_hyphens_like_every_other_binding_path() {
        // A hand-filled config map keyed "back-yard" must bind the zone
        // dispatch resolves as "back_yard", with or without zone entries.
        let cfg = Config::default();
        let mut base: BTreeMap<String, String> = BTreeMap::new();
        base.insert("back-yard".into(), UUID_SCANNED.into());
        overlay_zone_entries(&mut base, &cfg, "rachio_main", rachio_zone_id);
        assert_eq!(
            base.get("back_yard").map(String::as_str),
            Some(UUID_SCANNED)
        );
        assert!(!base.contains_key("back-yard"));
    }

    #[test]
    fn numeric_overlays_skip_unparseable_stations() {
        let cfg = cfg_with_zones(&[
            ("beds", "hydrawise_main", "5551234"),
            ("broken", "hydrawise_main", "not-a-number"),
            ("empty", "hydrawise_main", "  "),
        ]);
        let mut relays: BTreeMap<String, i64> = BTreeMap::new();
        overlay_zone_entries(&mut relays, &cfg, "hydrawise_main", hydrawise_relay_id);
        assert_eq!(relays.get("beds"), Some(&5551234));
        assert!(
            !relays.contains_key("broken") && !relays.contains_key("empty"),
            "unparseable/empty stations must stay unbound, never alias"
        );

        let cfg = cfg_with_zones(&[("front", "bhyve_main", "3"), ("bad", "bhyve_main", "-2")]);
        let mut stations: BTreeMap<String, u32> = BTreeMap::new();
        overlay_zone_entries(&mut stations, &cfg, "bhyve_main", station_number);
        assert_eq!(stations.get("front"), Some(&3));
        assert!(!stations.contains_key("bad"));
    }

    // ---- the issue #8 result contract, end to end through
    // build_controllers + real dispatch against a mock cloud ----

    fn rachio_entry(config: serde_json::Value) -> ControllerEntry {
        serde_json::from_value(serde_json::json!({
            "id": "rachio_main",
            "default": true,
            "enabled": true,
            "kind": "rachio",
            "config": config,
        }))
        .unwrap()
    }

    async fn start_zone_mock(expected_uuid: &str) -> wiremock::MockServer {
        use wiremock::matchers::{body_partial_json, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/zone/start"))
            .and(body_partial_json(
                serde_json::json!({ "id": expected_uuid }),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    async fn dispatch_front_yard(cfg: &Config) {
        let controllers = build_controllers(cfg, None);
        assert_eq!(controllers.len(), 1, "the rachio controller builds");
        let (ctl, _default) = &controllers[0];
        ctl.run_zone("front_yard", 300)
            .await
            .expect("run_zone dispatches through the derived zone map");
    }

    // Rachio zone ids are uuids. Distinct literals so a test that asserts
    // the WRONG one was sent fails loudly rather than aliasing.
    const UUID_WIZARD: &str = "1f00aa00-0000-4000-8000-00000000a001";
    const UUID_EDITOR: &str = "1f00aa00-0000-4000-8000-00000000a002";
    const UUID_ZONE_ENTRY: &str = "1f00aa00-0000-4000-8000-00000000a003";
    const UUID_SCANNED: &str = "1f00aa00-0000-4000-8000-00000000a004";

    #[tokio::test]
    async fn wizard_imported_zone_dispatches_with_empty_config_map() {
        // Wizard path: zone entry carries the uuid, zone_uuid_map is empty.
        let server = start_zone_mock(UUID_WIZARD).await;
        let mut cfg = cfg_with_zones(&[("front-yard", "rachio_main", UUID_WIZARD)]);
        cfg.controllers.push(rachio_entry(serde_json::json!({
            "api_token": "example-token",
            "device_id": "device-0001",
            "zone_uuid_map": {},
            "base_url": server.uri(),
        })));
        dispatch_front_yard(&cfg).await;
        server.verify().await;
    }

    #[tokio::test]
    async fn editor_scanned_map_dispatches_with_no_zone_entries() {
        // Editor path: zone_uuid_map filled by Scan zones, no zone entries.
        let server = start_zone_mock(UUID_EDITOR).await;
        let mut cfg = Config::default();
        cfg.controllers.push(rachio_entry(serde_json::json!({
            "api_token": "example-token",
            "device_id": "device-0001",
            "zone_uuid_map": { "front_yard": UUID_EDITOR },
            "base_url": server.uri(),
        })));
        dispatch_front_yard(&cfg).await;
        server.verify().await;
    }

    #[tokio::test]
    async fn zone_entry_wins_when_both_bindings_exist() {
        let server = start_zone_mock(UUID_ZONE_ENTRY).await;
        let mut cfg = cfg_with_zones(&[("front-yard", "rachio_main", UUID_ZONE_ENTRY)]);
        cfg.controllers.push(rachio_entry(serde_json::json!({
            "api_token": "example-token",
            "device_id": "device-0001",
            "zone_uuid_map": { "front_yard": UUID_SCANNED },
            "base_url": server.uri(),
        })));
        dispatch_front_yard(&cfg).await;
        server.verify().await;
    }

    /// The issue-#8 regression, end to end. The zone editor's station field
    /// teaches station NUMBERS, so a Rachio user can have "3" there in good
    /// faith. That value must never reach the cloud as a zone id: the
    /// scanned uuid is what dispatch sends.
    #[tokio::test]
    async fn station_number_never_clobbers_the_scanned_rachio_uuid() {
        let server = start_zone_mock(UUID_SCANNED).await;
        let mut cfg = cfg_with_zones(&[("front-yard", "rachio_main", "3")]);
        cfg.controllers.push(rachio_entry(serde_json::json!({
            "api_token": "example-token",
            "device_id": "device-0001",
            "zone_uuid_map": { "front_yard": UUID_SCANNED },
            "base_url": server.uri(),
        })));
        dispatch_front_yard(&cfg).await;
        // The mock only matches {"id": UUID_SCANNED}; a clobbered map would
        // have PUT {"id":"3"} and never satisfied the expect(1).
        server.verify().await;
    }

    /// Same clobber, but with nothing scanned to fall back on. The zone is
    /// unbound rather than mis-bound: run_zone answers ZoneUnknown (a 400
    /// naming the zone) instead of sending "3" to the cloud.
    #[tokio::test]
    async fn station_number_with_no_scanned_entry_leaves_the_zone_unbound() {
        let mut cfg = cfg_with_zones(&[("front-yard", "rachio_main", "3")]);
        cfg.controllers.push(rachio_entry(serde_json::json!({
            "api_token": "example-token",
            "device_id": "device-0001",
            "zone_uuid_map": {},
            "base_url": "https://rachio.invalid",
        })));
        let controllers = build_controllers(&cfg, None);
        assert_eq!(controllers.len(), 1, "the rachio controller builds");
        let (ctl, _default) = &controllers[0];
        let err = ctl
            .run_zone("front_yard", 300)
            .await
            .expect_err("an unbound zone must not dispatch");
        match err {
            crate::ports::irrigation_controller::ControllerError::ZoneUnknown(z) => {
                assert_eq!(z, "front_yard");
            }
            other => panic!("expected ZoneUnknown naming the zone, got {other}"),
        }
    }

    #[test]
    fn rachio_zone_id_accepts_only_uuid_shaped_values() {
        // What a scan and a wizard import actually write.
        assert_eq!(
            rachio_zone_id(UUID_SCANNED).as_deref(),
            Some(UUID_SCANNED),
            "a real Rachio zone uuid must still bind"
        );
        // Surrounding whitespace from a hand-edited config is trimmed.
        assert_eq!(
            rachio_zone_id(&format!("  {UUID_SCANNED}  ")).as_deref(),
            Some(UUID_SCANNED)
        );
        // Uppercase hex is still a uuid.
        assert!(rachio_zone_id("1F00AA00-0000-4000-8000-00000000A004").is_some());
        // What the station field's help text invites, and other near misses.
        for junk in [
            "3",
            "",
            "   ",
            "front_yard",
            "uuid-zone-entry",
            // right length and hyphen count, wrong grouping
            "1f00aa000-000-4000-8000-00000000a004",
            // non-hex character
            "1f00aa00-0000-4000-8000-00000000zzzz",
            // one group short
            "1f00aa00-0000-4000-8000",
            // one group long
            "1f00aa00-0000-4000-8000-00000000a004-0000",
        ] {
            assert!(
                rachio_zone_id(junk).is_none(),
                "{junk:?} must not be accepted as a Rachio zone id"
            );
        }
    }

    /// The overlay's warn-skip arm must be REACHABLE for every cloud kind:
    /// Rachio's parser was infallible, which is what made this a live bug.
    /// Asserted through the PRODUCTION parser fns, not through `str::parse`,
    /// so replacing any arm with a total closure fails here.
    #[test]
    fn every_cloud_kind_parser_rejects_a_station_it_cannot_use() {
        assert!(rachio_zone_id("3").is_none(), "rachio");
        assert!(hydrawise_relay_id("not-a-relay").is_none(), "hydrawise");
        assert!(station_number("not-a-station").is_none(), "bhyve/rainbird");
    }

    /// The other half, and the one the help text has to tell the truth
    /// about: on the three numeric kinds a bare station NUMBER is a valid
    /// vendor id, so it is accepted and does override the scanned map.
    /// Only Rachio rejects it. Saying "a number is ignored" for all four
    /// would promise a B-hyve user protection that does not exist.
    #[test]
    fn a_station_number_binds_on_the_numeric_kinds_and_only_rachio_rejects_it() {
        assert_eq!(hydrawise_relay_id("5551234"), Some(5551234));
        assert_eq!(station_number("3"), Some(3));
        assert_eq!(hydrawise_relay_id("  3  "), Some(3), "trimmed like rachio");
        assert!(
            rachio_zone_id("3").is_none(),
            "rachio is the only kind for which a station number is not an id"
        );
    }

    /// The mis-actuation guard the help text now describes: a number DOES
    /// replace a scanned relay id on Hydrawise, so the editor must say so
    /// rather than promising it is ignored.
    #[test]
    fn a_station_number_replaces_a_scanned_relay_on_hydrawise() {
        let cfg = cfg_with_zones(&[("beds", "hydrawise_main", "7")]);
        let mut relays: BTreeMap<String, i64> = BTreeMap::new();
        relays.insert("beds".into(), 5551234);
        overlay_zone_entries(&mut relays, &cfg, "hydrawise_main", hydrawise_relay_id);
        assert_eq!(
            relays.get("beds"),
            Some(&7),
            "a number overrides the scanned relay id on hydrawise, unlike rachio"
        );
    }

    #[test]
    fn rachio_overlay_keeps_the_scanned_entry_when_the_station_is_junk() {
        let cfg = cfg_with_zones(&[
            ("front-yard", "rachio_main", "3"),
            ("side-yard", "rachio_main", UUID_ZONE_ENTRY),
            ("no-scan", "rachio_main", "7"),
        ]);
        let mut base: BTreeMap<String, String> = BTreeMap::new();
        base.insert("front_yard".into(), UUID_SCANNED.into());
        base.insert("side_yard".into(), UUID_EDITOR.into());
        overlay_zone_entries(&mut base, &cfg, "rachio_main", rachio_zone_id);
        // Junk station: the scanned uuid survives untouched.
        assert_eq!(
            base.get("front_yard").map(String::as_str),
            Some(UUID_SCANNED)
        );
        // A genuine uuid on the zone entry still overrides the scanned map.
        assert_eq!(
            base.get("side_yard").map(String::as_str),
            Some(UUID_ZONE_ENTRY)
        );
        // Junk station with nothing scanned: unbound, never mis-bound.
        assert!(!base.contains_key("no_scan"));
    }

    #[test]
    fn rachio_overlay_still_skips_empty_stations() {
        let cfg = cfg_with_zones(&[("front-yard", "rachio_main", "   ")]);
        let mut base: BTreeMap<String, String> = BTreeMap::new();
        base.insert("front_yard".into(), UUID_SCANNED.into());
        overlay_zone_entries(&mut base, &cfg, "rachio_main", rachio_zone_id);
        assert_eq!(
            base.get("front_yard").map(String::as_str),
            Some(UUID_SCANNED)
        );
    }
    // ---- issue #8: the reporter's own config shape must keep dispatching ----

    /// THE UPGRADE-SAFETY TEST. The issue #8 reporter got his Rachio zones
    /// running by renaming them in the Rachio app until the slugified vendor
    /// names matched his LocalSky zone slugs. That leaves him with a
    /// populated `zone_uuid_map` keyed by coincidence and an EMPTY
    /// `controller_station` on every zone. He must keep watering:
    ///
    ///   1. with the config exactly as it sits on his disk today (the map is
    ///      a live fallback, not a compatibility shim), and
    ///   2. after the load-time backfill moves those uuids onto his zones.
    ///
    /// Both paths must send the SAME uuid to the same valve. The mock only
    /// matches the expected uuid and expects exactly one call, so a wrong or
    /// missing binding fails rather than passing quietly.
    #[tokio::test]
    async fn issue_8_reporter_config_dispatches_before_and_after_backfill() {
        let reporter_config = |base_url: String| {
            let mut cfg = cfg_with_zones(&[("front_yard", "rachio_main", "")]);
            cfg.controllers.push(rachio_entry(serde_json::json!({
                "api_token": "example-token",
                "device_id": "device-0001",
                // Keyed by the slugified VENDOR zone name, which coincides
                // with the LocalSky slug only because he renamed his zones.
                "zone_uuid_map": { "front_yard": UUID_SCANNED },
                "base_url": base_url,
            })));
            cfg
        };

        // 1. Untouched on-disk shape.
        let server = start_zone_mock(UUID_SCANNED).await;
        let cfg = reporter_config(server.uri());
        assert_eq!(
            cfg.zones["front_yard"].controller_station, "",
            "the reporter's zones carry no station of their own"
        );
        dispatch_front_yard(&cfg).await;
        server.verify().await;

        // 2. After the load-time backfill.
        let server = start_zone_mock(UUID_SCANNED).await;
        let mut cfg = reporter_config(server.uri());
        crate::config::loader::normalize_legacy_values(&mut cfg);
        assert_eq!(
            cfg.zones["front_yard"].controller_station, UUID_SCANNED,
            "the backfill lifts the binding onto the zone entry"
        );
        dispatch_front_yard(&cfg).await;
        server.verify().await;
    }

    /// The other half of the same guarantee: once the uuid is on his zone
    /// entry he can rename his Rachio zones back to their real names and
    /// rescan. The scan writes new vendor-name keys into the map, the zone
    /// entry keeps winning, and the valve does not move.
    #[tokio::test]
    async fn a_rescan_under_new_vendor_names_cannot_move_a_backfilled_zone() {
        let server = start_zone_mock(UUID_ZONE_ENTRY).await;
        let mut cfg = cfg_with_zones(&[("front_yard", "rachio_main", UUID_ZONE_ENTRY)]);
        cfg.controllers.push(rachio_entry(serde_json::json!({
            "api_token": "example-token",
            "device_id": "device-0001",
            // A rescan after renaming the vendor zone to "Front Lawn": the
            // old coincidence key is stale and a new one appears. Neither
            // touches the zone entry's binding.
            "zone_uuid_map": { "front_yard": UUID_SCANNED, "front_lawn": UUID_EDITOR },
            "base_url": server.uri(),
        })));
        dispatch_front_yard(&cfg).await;
        server.verify().await;
    }

    // ---- ha_service_call now reads controller_station ----

    #[test]
    fn ha_entity_id_accepts_entity_shapes_and_rejects_station_numbers() {
        assert_eq!(
            ha_entity_id("switch.back_yard_valve"),
            Some("switch.back_yard_valve".to_string())
        );
        assert_eq!(
            ha_entity_id("  valve.zone_1  "),
            Some("valve.zone_1".to_string()),
            "surrounding whitespace is trimmed like every other station parser"
        );
        // The v0.1 upgrade path seeds "1".."4" here. Those are not entity
        // ids and must never reach Home Assistant as one.
        assert_eq!(ha_entity_id("1"), None);
        assert_eq!(ha_entity_id(""), None);
        assert_eq!(ha_entity_id("switch."), None);
        assert_eq!(ha_entity_id(".back_yard"), None);
        assert_eq!(ha_entity_id("switch.back.yard"), None);
        assert_eq!(ha_entity_id("switch back_yard"), None);
    }

    #[test]
    fn ha_zone_entries_overlay_the_entity_map_and_junk_is_skipped() {
        let cfg = cfg_with_zones(&[
            // Hyphenated zone key, entity id on the zone entry: wins.
            ("front-yard", "ha_main", "switch.front_yard_valve"),
            // Legacy numeric seed with a map entry: the map entry survives.
            ("back_yard", "ha_main", "2"),
            // Legacy numeric seed with nothing mapped: stays unbound.
            ("side_yard", "ha_main", "3"),
            // Another controller's zone never leaks in.
            ("patio", "other_controller", "switch.patio_valve"),
        ]);
        let mut base: BTreeMap<String, String> = BTreeMap::new();
        base.insert("front_yard".into(), "switch.stale".into());
        base.insert("back_yard".into(), "switch.back_yard_valve".into());
        overlay_zone_entries(&mut base, &cfg, "ha_main", ha_entity_id);
        assert_eq!(
            base.get("front_yard").map(String::as_str),
            Some("switch.front_yard_valve")
        );
        assert_eq!(
            base.get("back_yard").map(String::as_str),
            Some("switch.back_yard_valve")
        );
        assert!(!base.contains_key("side_yard"));
        assert!(!base.values().any(|v| v == "switch.patio_valve"));
    }

    /// build_controllers is where the wiring actually lands. A zone bound
    /// only by the editor's station field must resolve on the built adapter,
    /// which before this change it never did.
    #[test]
    fn build_controllers_binds_an_ha_zone_from_the_station_field_alone() {
        let mut cfg = cfg_with_zones(&[("front-yard", "ha_main", "switch.front_yard_valve")]);
        cfg.controllers.push(
            serde_json::from_value::<ControllerEntry>(serde_json::json!({
                "id": "ha_main",
                "default": true,
                "enabled": true,
                "kind": "ha_service_call",
                "config": {
                    "base_url": "http://homeassistant.example:8123",
                    "bearer_token": "example-token",
                    "zone_entity_map": {}
                }
            }))
            .unwrap(),
        );
        let built = build_controllers(&cfg, None);
        assert_eq!(built.len(), 1, "the ha controller builds");
        assert_eq!(
            built[0].0.mapped_zone_slugs(),
            vec!["front_yard".to_string()],
            "the station field alone binds the zone, with the hyphen normalized"
        );
    }

    /// The overlay is the one place a binding can move without anyone
    /// asking, and until 1.24.0 `controller_station` was INERT for
    /// ha_service_call. So an entity id typed years ago, found to do
    /// nothing, and then fixed properly in zone_entity_map now takes the
    /// valve back on the next boot. The overlay cannot refuse (the zone
    /// entry winning is the whole contract), but it must not do it in
    /// silence, and the identity copies the load-time backfill produces
    /// must stay quiet or a healthy install would log a line per zone.
    ///
    /// This pins the DISCRIMINATION, which is what the warning depends on:
    /// a displaced different value versus an identity copy versus a fresh
    /// insert. The log line itself is checked by reading the code path;
    /// tracing output is not captured here.
    #[test]
    fn the_overlay_distinguishes_a_displaced_value_from_an_identity_copy() {
        let cfg = cfg_with_zones(&[
            // Disagrees with the map: the zone entry wins and the value moves.
            ("front_yard", "ha_main", "switch.front_yard_typed_long_ago"),
            // Identical to the map: what the backfill writes. Nothing moves.
            ("back_yard", "ha_main", "switch.back_yard_valve"),
            // No map entry at all: a fresh insert, nothing displaced.
            ("side_yard", "ha_main", "switch.side_yard_valve"),
        ]);
        let mut base: BTreeMap<String, String> = BTreeMap::new();
        base.insert("front_yard".into(), "switch.front_yard_valve".into());
        base.insert("back_yard".into(), "switch.back_yard_valve".into());
        let before = base.clone();
        overlay_zone_entries(&mut base, &cfg, "ha_main", ha_entity_id);

        // A displaced DIFFERENT value: this is the case worth a log line.
        assert_eq!(
            before.get("front_yard").map(String::as_str),
            Some("switch.front_yard_valve")
        );
        assert_eq!(
            base.get("front_yard").map(String::as_str),
            Some("switch.front_yard_typed_long_ago"),
            "the zone entry wins, which is the contract"
        );
        // The backfill's identity copy changes nothing, so a healthy install
        // logs nothing.
        assert_eq!(
            before.get("back_yard"),
            base.get("back_yard"),
            "an identity copy must be indistinguishable from no overlay"
        );
        // A fresh insert displaces nothing.
        assert!(!before.contains_key("side_yard"));
        assert_eq!(
            base.get("side_yard").map(String::as_str),
            Some("switch.side_yard_valve")
        );
    }

    /// The numeric kinds go through the same arm, and their leftover-number
    /// case is the pre-existing precedence this release did not change.
    #[test]
    fn a_displaced_numeric_relay_still_wins_and_an_identity_copy_still_does_not_move() {
        let cfg = cfg_with_zones(&[
            ("front_yard", "hydrawise_main", "7"),
            ("back_yard", "hydrawise_main", "9"),
        ]);
        let mut base: BTreeMap<String, i64> = BTreeMap::new();
        base.insert("front_yard".into(), 3);
        base.insert("back_yard".into(), 9);
        let before = base.clone();
        overlay_zone_entries(&mut base, &cfg, "hydrawise_main", hydrawise_relay_id);
        assert_eq!(base.get("front_yard"), Some(&7), "the zone entry wins");
        assert_ne!(before.get("front_yard"), base.get("front_yard"));
        assert_eq!(before.get("back_yard"), base.get("back_yard"));
    }
}
