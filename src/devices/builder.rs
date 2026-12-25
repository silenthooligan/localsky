// Derive the Device set from the configured sources + controllers + zones.
//
// Phase D is topology-only: one device per enabled weather source (its
// children are the WeatherFields it advertises in SourceCaps) and one per
// enabled irrigation controller (its children are the zones bound to it).
// Online/last_seen + concrete per-channel sensors arrive in Phase E (native
// discovery), and HA-imported devices in Phase F. All devices here are
// origin = Native.

use crate::config::schema::{Config, ControllerKind, SourceKind};
use crate::ports::weather_source::WeatherField;

#[cfg(test)]
use super::DeviceChildKind;
use super::{Device, DeviceChild, DeviceKind, DeviceOrigin};

/// Build the device topology from config. A device's sensor children are the
/// fields its source kind typically provides (`kind_fields`); concrete
/// per-channel sensors (e.g. an Ecowitt gateway's four soil probes) replace
/// these once native discovery lands in Phase E. Deriving from config (not a
/// live SourceRegistry) is deliberate: the merge runtime isn't the live path
/// yet, and several source kinds the operator cares about (TempestUdp,
/// EcowittLocal, OpenMeteo) aren't expressed as constructed sources today.
pub fn build_devices(config: &Config) -> Vec<Device> {
    let mut devices = Vec::new();

    // --- Weather / sensor sources ---
    // Include DISABLED sources too: the device list is the single weather-source
    // list and its on/off toggle is how the operator re-enables a source, so a
    // disabled source must still appear (else toggling it off strands it).
    for entry in config.sources.iter() {
        let (kind, model, name) = classify_source(&entry.source, &entry.id);
        let children: Vec<DeviceChild> = kind_fields(&entry.source)
            .iter()
            .map(|f| {
                DeviceChild::sensor(
                    format!("source:{}:{}", entry.id, super::field_key(f)),
                    super::field_label(f),
                    super::field_role(f),
                )
            })
            .collect();
        // SourceKind is #[serde(tag = "kind")], so its serialized "kind" field
        // is the tag slug the frontend keys the discovery/enable UI on.
        let source_kind = serde_json::to_value(&entry.source)
            .ok()
            .and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(str::to_string));
        devices.push(Device {
            id: format!("source:{}", entry.id),
            kind,
            name,
            model,
            identity: source_identity(&entry.source),
            origin: DeviceOrigin::Native,
            source_id: Some(entry.id.clone()),
            online: None,
            last_seen_epoch: None,
            also_in_ha: false,
            enabled: Some(entry.enabled),
            source_kind,
            children,
        });
    }

    // --- Irrigation controllers ---
    // Turned-off controllers are listed too, for the same reason as sources:
    // the card's on/off switch is how one comes back. Filtering them out left
    // a controller that the zone editor still offered but nothing could show.
    for entry in config.controllers.iter() {
        let (model, name) = classify_controller(&entry.controller, &entry.id);
        // Zones bound to this controller. A zone with an empty controller_id
        // belongs to the default controller.
        let children: Vec<DeviceChild> = config
            .zones
            .iter()
            .filter(|(_, z)| {
                z.controller_id == entry.id || (z.controller_id.is_empty() && entry.default)
            })
            .map(|(slug, z)| DeviceChild::zone(slug.replace('-', "_"), z.display_name.clone()))
            .collect();
        devices.push(Device {
            id: format!("controller:{}", entry.id),
            kind: DeviceKind::IrrigationController,
            name,
            model,
            identity: None,
            origin: DeviceOrigin::Native,
            source_id: Some(entry.id.clone()),
            online: None,
            last_seen_epoch: None,
            also_in_ha: false,
            enabled: Some(entry.enabled),
            source_kind: None,
            children,
        });
    }

    devices.sort_by(|a, b| a.id.cmp(&b.id));
    devices
}

/// Map a source kind to `(DeviceKind, model, default name)`.
fn classify_source(kind: &SourceKind, id: &str) -> (DeviceKind, Option<String>, String) {
    use SourceKind as K;
    let (dk, model, name) = match kind {
        // The Tempest is a weather STATION (wind/rain/solar/lightning), so its
        // model reads as the station brand. The Ecowitt gateway is primarily a
        // SOIL gateway in this fleet (it owns every soil probe), so its model
        // spells "Ecowitt soil gateway" to give it a distinct sub-identity: with
        // both present, the two Source cards no longer read as identical blue
        // "Source" tiles (persona E). Both still classify to WeatherGateway (the
        // local-hardware signal); only the human MODEL label distinguishes them.
        K::TempestUdp(_) | K::TempestWs(_) => (DeviceKind::WeatherGateway, "Tempest", "Tempest"),
        K::EcowittLocal(_) => (
            DeviceKind::WeatherGateway,
            "Ecowitt soil gateway",
            "Ecowitt gateway",
        ),
        K::EcowittGwPoll(_) => (
            DeviceKind::WeatherGateway,
            "Ecowitt soil gateway",
            "Ecowitt gateway",
        ),
        K::DavisWll(_) => (
            DeviceKind::WeatherGateway,
            "Davis WeatherLink Live",
            "Davis WLL",
        ),
        K::Yolink(_) => (DeviceKind::WeatherGateway, "YoLink", "YoLink hub"),
        K::Lacrosse(_) => (DeviceKind::WeatherGateway, "LaCrosse", "LaCrosse"),
        K::OpenMeteo(_) => (DeviceKind::WeatherCloud, "Open-Meteo", "Open-Meteo"),
        K::Nws(_) => (DeviceKind::WeatherCloud, "NWS", "National Weather Service"),
        K::OpenWeather(_) => (DeviceKind::WeatherCloud, "OpenWeather", "OpenWeather"),
        K::PirateWeather(_) => (DeviceKind::WeatherCloud, "Pirate Weather", "Pirate Weather"),
        K::MetNorway(_) => (DeviceKind::WeatherCloud, "MET Norway", "MET Norway"),
        K::Synoptic(_) => (
            DeviceKind::WeatherCloud,
            "Synoptic (MesoWest)",
            "Synoptic Data",
        ),
        K::NoaaMrms(_) => (DeviceKind::WeatherCloud, "NOAA MRMS", "NOAA MRMS"),
        K::WeatherKit(_) => (DeviceKind::WeatherCloud, "Apple WeatherKit", "WeatherKit"),
        K::AmbientWeather(_) => (
            DeviceKind::WeatherCloud,
            "Ambient Weather",
            "Ambient Weather",
        ),
        K::Netatmo(_) => (DeviceKind::WeatherCloud, "Netatmo", "Netatmo"),
        K::TuyaCloud(_) => (DeviceKind::WeatherCloud, "Tuya", "Tuya Cloud"),
        K::HaPassthrough(_) => (DeviceKind::HaBridge, "Home Assistant", "Home Assistant"),
        K::Blitzortung(_) => (
            DeviceKind::WeatherCloud,
            "Blitzortung.org",
            "Blitzortung lightning",
        ),
        K::Mqtt(_) => (DeviceKind::Virtual, "MQTT", "MQTT source"),
        K::HttpWebhook(_) => (DeviceKind::Virtual, "HTTP", "HTTP webhook"),
        K::RestPoll(_) => (DeviceKind::WeatherCloud, "REST API", "REST API source"),
        K::Prometheus(_) => (DeviceKind::Virtual, "Prometheus", "Prometheus source"),
        K::InfluxDb(_) => (DeviceKind::Virtual, "InfluxDB", "InfluxDB source"),
        K::DemoReplay(_) => (DeviceKind::Virtual, "Demo", "Demo feed"),
    };
    // Use the operator's source id as the display name when it carries more
    // meaning than the generic kind name (it usually does, e.g. "tempest_lan").
    let name = if id.is_empty() {
        name.to_string()
    } else {
        humanize_id(id)
    };
    (dk, Some(model.to_string()), name)
}

/// Map a controller kind to `(model, default name)`.
fn classify_controller(kind: &ControllerKind, id: &str) -> (Option<String>, String) {
    use ControllerKind as K;
    let model = match kind {
        K::OpensprinklerDirect(_) => "OpenSprinkler",
        K::HaServiceCall(_) => "Home Assistant",
        K::EsphomeNative(_) => "ESPHome",
        K::Rachio(_) => "Rachio",
        K::Hydrawise(_) => "Hydrawise",
        K::Bhyve(_) => "B-hyve",
        K::Rainbird(_) => "Rain Bird",
        K::MqttCommand(_) => "MQTT",
        K::HttpGeneric(_) => "DIY (HTTP)",
        K::DryRun(_) => "Dry run",
    };
    let name = if id.is_empty() {
        model.to_string()
    } else {
        humanize_id(id)
    };
    (Some(model.to_string()), name)
}

/// Representative fields a source kind provides, used to populate a device's
/// sensor children in Phase D. Approximate by design (the concrete sensor
/// set comes from discovery in Phase E); a bridge / generic ingest returns
/// none because its children depend entirely on what's mapped or imported.
fn kind_fields(kind: &SourceKind) -> Vec<WeatherField> {
    use SourceKind as K;
    use WeatherField as F;
    let station_full = || {
        vec![
            F::AirTempF,
            F::RhPct,
            F::WindMph,
            F::WindGustMph,
            F::WindBearingDeg,
            F::PressureInHg,
            F::RainTodayIn,
            F::RainIntensityInHr,
            F::SolarWm2,
            F::UvIndex,
        ]
    };
    match kind {
        K::TempestUdp(_) | K::TempestWs(_) => {
            let mut v = station_full();
            v.push(F::Illuminance);
            v.push(F::LightningCount);
            v.push(F::LightningDistanceMi);
            v
        }
        K::EcowittLocal(_) | K::EcowittGwPoll(_) | K::DavisWll(_) => station_full(),
        K::AmbientWeather(_) => vec![
            F::AirTempF,
            F::RhPct,
            F::WindMph,
            F::RainTodayIn,
            F::SolarWm2,
            F::UvIndex,
        ],
        K::Netatmo(_) => vec![F::AirTempF, F::RhPct, F::PressureInHg, F::RainTodayIn],
        K::Yolink(_) | K::Lacrosse(_) | K::TuyaCloud(_) => vec![F::AirTempF, F::RhPct],
        K::OpenMeteo(_) => vec![F::ForecastDaily, F::ForecastHourly, F::Pop, F::Et0Today],
        K::Nws(_) => vec![F::ForecastDaily, F::ForecastHourly, F::Pop],
        // MRMS is radar QPE only: it emits the current rain scalars, never a
        // forecast snapshot, so its device children are just the two rain fields.
        K::NoaaMrms(_) => vec![F::RainIntensityInHr, F::RainTodayIn],
        K::OpenWeather(_) | K::PirateWeather(_) | K::MetNorway(_) | K::WeatherKit(_) => {
            vec![
                F::ForecastDaily,
                F::ForecastHourly,
                F::Pop,
                F::RainIntensityInHr,
            ]
        }
        // Synoptic is a nearest-station observation only: current wind /
        // pressure / temp / humidity, no forecast and no rain gauge.
        K::Synoptic(_) => vec![
            F::AirTempF,
            F::RhPct,
            F::WindMph,
            F::WindBearingDeg,
            F::PressureInHg,
        ],
        K::DemoReplay(_) => vec![F::AirTempF, F::RhPct, F::WindMph, F::RainTodayIn],
        // Bridge + generic ingest: children come from what's mapped (F) or
        // posted, not from the kind. Empty until those land.
        // RestPoll fields are config-driven (resolved at runtime from the
        // mappings), not derivable from the kind alone -> empty here.
        // Mapping-driven sources carry exactly what the operator mapped. Soil
        // mappings (zone-bound rows) are listed separately as soil channels.
        K::HaPassthrough(_)
        | K::Mqtt(_)
        | K::HttpWebhook(_)
        | K::RestPoll(_)
        | K::Prometheus(_)
        | K::InfluxDb(_) => mapped_fields(kind),
        // Display-only map/dashboard layer: strikes feed the snapshot's
        // lightning buffer, not sensor_history, so it has no per-field
        // sensor children to enumerate.
        K::Blitzortung(_) => Vec::new(),
    }
}

/// The weather readings a mapping-driven source is configured to deliver, in
/// mapping order without repeats. Zone-bound rows are soil channels and are
/// skipped; an unparseable field name is skipped the same way the adapter
/// drops it at ingest.
fn mapped_fields(kind: &SourceKind) -> Vec<WeatherField> {
    use crate::sources::mqtt_subscribe::parse_weather_field;
    let unbound = |zone: &Option<String>| zone.as_deref().is_none_or(|z| z.trim().is_empty());
    let parsed: Vec<WeatherField> = match kind {
        SourceKind::Mqtt(c) => c
            .subscriptions
            .iter()
            .filter(|m| unbound(&m.zone_slug))
            .filter_map(|m| parse_weather_field(&m.field))
            .collect(),
        SourceKind::HttpWebhook(c) => c
            .fields
            .iter()
            .filter(|m| unbound(&m.zone_slug))
            .filter_map(|m| parse_weather_field(&m.field))
            .collect(),
        SourceKind::RestPoll(c) => c
            .fields
            .iter()
            .filter(|m| unbound(&m.zone_slug))
            .filter_map(|m| parse_weather_field(&m.field))
            .collect(),
        SourceKind::Prometheus(c) => c
            .queries
            .iter()
            .filter(|m| unbound(&m.zone_slug))
            .filter_map(|m| parse_weather_field(&m.field))
            .collect(),
        SourceKind::InfluxDb(c) => c
            .queries
            .iter()
            .filter(|m| unbound(&m.zone_slug))
            .filter_map(|m| parse_weather_field(&m.field))
            .collect(),
        SourceKind::HaPassthrough(c) => c
            .field_map
            .keys()
            .filter_map(|name| crate::sources::ha_passthrough::parse_weather_field(name))
            .collect(),
        _ => Vec::new(),
    };
    let mut out: Vec<WeatherField> = Vec::new();
    for f in parsed {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// Best-effort stable hardware identity from the source config, used for the
/// cross-source dedup in Phase F. Only the few kinds that carry one in
/// config today return Some; the rest gain identity at discovery time (E).
fn source_identity(kind: &SourceKind) -> Option<String> {
    match kind {
        SourceKind::TempestUdp(c) => c.hub_serial.clone(),
        // The gateway host is a stable-enough identity until discovery (E2)
        // resolves the MAC.
        SourceKind::EcowittGwPoll(c) => Some(crate::net::address::public(&c.host)),
        _ => None,
    }
}

/// Turn a snake/kebab id into a Title Case label ("tempest_lan" -> "Tempest
/// Lan", "back-yard" -> "Back Yard").
fn humanize_id(id: &str) -> String {
    id.split(['_', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Config;

    // A minimal config with one Open-Meteo source + one dry-run controller +
    // one zone bound to it. Open-Meteo needs no network, dry-run is inert.
    fn cfg() -> Config {
        let toml = r#"
schema_version = 1

[deployment]
mode = "standalone"

[deployment.location]
lat = 30.0
lon = -81.0

[[sources]]
id = "open_meteo"
kind = "open_meteo"
[sources.config]

[[controllers]]
id = "os1"
default = true
kind = "opensprinkler_direct"
[controllers.config]
host = "192.0.2.60"
password_md5 = "a6d82bced638de3def1e9bbb4983225c"

[zones.back_yard]
display_name = "Back Yard"
area_sqft = 1000.0
species = "st_augustine"
soil_texture = "sandy_loam"
slope_pct = 0.0
sun_exposure = "full"
sprinkler_type = "rotor"
controller_id = "os1"
controller_station = "1"
"#;
        toml::from_str(toml).expect("test config parses")
    }

    #[test]
    fn builds_a_device_per_source_and_controller() {
        let devices = build_devices(&cfg());
        assert_eq!(
            devices.len(),
            2,
            "one source device + one controller device"
        );
        // Sorted by id: controller:os1 < source:open_meteo
        assert_eq!(devices[0].id, "controller:os1");
        assert_eq!(devices[0].kind, DeviceKind::IrrigationController);
        assert_eq!(devices[0].model.as_deref(), Some("OpenSprinkler"));
        assert_eq!(devices[1].id, "source:open_meteo");
        assert_eq!(devices[1].kind, DeviceKind::WeatherCloud);
        // Open-Meteo advertises forecast + et0 capability children.
        assert!(devices[1]
            .children
            .iter()
            .any(|c| c.id == "source:open_meteo:et0_today"));
    }

    // A config whose only weather source is DISABLED, to prove disabled sources
    // still build (so the device-list toggle can re-enable them) and carry both
    // enabled=Some(false) and their SourceKind tag slug.
    fn cfg_disabled_source() -> Config {
        let toml = r#"
schema_version = 1

[deployment]
mode = "standalone"

[deployment.location]
lat = 30.0
lon = -81.0

[[sources]]
id = "ecowitt_soil"
enabled = false
kind = "ecowitt_gw_poll"
[sources.config]
host = "192.0.2.61"

[[controllers]]
id = "os1"
default = true
kind = "opensprinkler_direct"
[controllers.config]
host = "192.0.2.60"
password_md5 = "a6d82bced638de3def1e9bbb4983225c"
"#;
        toml::from_str(toml).expect("test config parses")
    }

    #[test]
    fn disabled_source_still_builds_with_enabled_flag_and_kind_slug() {
        let devices = build_devices(&cfg_disabled_source());
        let src = devices
            .iter()
            .find(|d| d.id == "source:ecowitt_soil")
            .expect("disabled source still appears in the device list");
        assert_eq!(
            src.enabled,
            Some(false),
            "the config entry's enabled flag is surfaced verbatim"
        );
        assert_eq!(
            src.source_kind.as_deref(),
            Some("ecowitt_gw_poll"),
            "source_kind carries the SourceKind serde tag slug"
        );
    }

    #[test]
    fn enabled_source_carries_kind_slug_and_flag() {
        let devices = build_devices(&cfg());
        let src = devices
            .iter()
            .find(|d| d.id == "source:open_meteo")
            .unwrap();
        assert_eq!(src.enabled, Some(true));
        assert_eq!(src.source_kind.as_deref(), Some("open_meteo"));
        // Controllers carry no source_kind.
        let ctrl = devices.iter().find(|d| d.id == "controller:os1").unwrap();
        assert_eq!(ctrl.source_kind, None);
        assert_eq!(ctrl.enabled, Some(true));
    }

    #[test]
    fn controller_groups_its_zone() {
        let devices = build_devices(&cfg());
        let ctrl = devices.iter().find(|d| d.id == "controller:os1").unwrap();
        assert_eq!(ctrl.children.len(), 1);
        assert_eq!(ctrl.children[0].id, "back_yard");
        assert_eq!(ctrl.children[0].label, "Back Yard");
    }

    /// A turned-off controller stays listed with its flag, so its card can
    /// switch it back on. It used to vanish while the zone editor kept it.
    #[test]
    fn disabled_controller_still_builds_with_enabled_flag() {
        let mut c = cfg();
        c.controllers[0].enabled = false;
        let devices = build_devices(&c);
        let ctrl = devices
            .iter()
            .find(|d| d.id == "controller:os1")
            .expect("a turned-off controller is still listed");
        assert_eq!(ctrl.enabled, Some(false));
        assert_eq!(ctrl.children.len(), 1, "its zones stay grouped under it");
    }

    /// An MQTT source lists each weather reading it maps, once, in mapping
    /// order. Zone-bound soil rows are not weather readings.
    #[test]
    fn mqtt_source_lists_its_mapped_weather_readings() {
        let mut c = cfg();
        c.sources.push(
            serde_json::from_value(serde_json::json!({
                "id": "mqtt", "kind": "mqtt", "config": {
                    "broker_host": "localhost", "subscriptions": [
                        {"topic": "g/temp", "field": "air_temp_f"},
                        {"topic": "g/rh", "field": "rh_pct"},
                        {"topic": "g/temp2", "field": "air_temp_f"},
                        {"topic": "g/press", "field": "pressure_in_hg"},
                        {"topic": "soil/1", "field": "rh_pct", "zone_slug": "bed"},
                        {"topic": "g/junk", "field": "not_a_field"}
                    ]
                }
            }))
            .unwrap(),
        );
        let devices = build_devices(&c);
        let mqtt = devices.iter().find(|d| d.id == "source:mqtt").unwrap();
        let keys: Vec<&str> = mqtt.children.iter().map(|ch| ch.id.as_str()).collect();
        assert_eq!(
            keys,
            [
                "source:mqtt:air_temp_f",
                "source:mqtt:rh_pct",
                "source:mqtt:pressure_inhg"
            ]
        );
        assert_eq!(
            mqtt.children[1].kind,
            DeviceChildKind::Sensor {
                role: "humidity".into()
            }
        );
    }

    #[test]
    fn humanize_id_titlecases() {
        assert_eq!(humanize_id("tempest_lan"), "Tempest Lan");
        assert_eq!(humanize_id("back-yard"), "Back Yard");
    }
}
