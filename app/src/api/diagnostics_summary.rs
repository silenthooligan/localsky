// GET /api/v1/diagnostics/summary: the settings summary a person may add to
// a public issue from the feedback sheet.
//
// An allowlist, not a redaction. Every value is a version, a yes or no, a
// count, or one of LocalSky's own identifiers (a source kind, a controller
// kind, a model or radar provider from a catalog, a status name). Nothing
// the owner typed goes in: no names, hosts, addresses, ports, URLs, topics,
// credentials, coordinates, timezone name, entity ids or log text. A typed
// value that should name something from a catalog is looked up there and
// the catalog's own string is written, never the typed one.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::api::diagnostics::{DiagnosticsState, LOG_LINES};
use crate::api::health::HealthResponse;
use crate::config::kind_labels::{controller_kind_label, source_kind_label};
use crate::config::schema::SourceKind;
use crate::config::Config;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Line {
    pub label: &'static str,
    pub value: String,
}

/// The answer: the lines, and the same lines as the text the issue gets.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Summary {
    pub lines: Vec<Line>,
    /// All lines as one text, ready to paste.
    pub text: String,
}

/// What the summary reads besides the configuration.
pub struct Facts<'a> {
    pub revision: &'a str,
    pub api_version: &'a str,
    pub demo: bool,
    pub dry_run: bool,
    pub sign_in_required: bool,
    pub utc_offset_min: i32,
    pub extra_ca: bool,
    pub health: &'a HealthResponse,
    pub log_lines: &'a [String],
}

fn yes_no(on: bool) -> &'static str {
    if on {
        "yes"
    } else {
        "no"
    }
}

fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

fn list<'a>(items: impl IntoIterator<Item = &'a str>) -> String {
    let joined = items.into_iter().collect::<Vec<_>>().join(", ");
    if joined.is_empty() {
        "none".into()
    } else {
        joined
    }
}

/// "open_meteo 1, tempest_ws 1 (off)": how many of each kind, on and off.
fn kinds(entries: impl Iterator<Item = (&'static str, bool)>) -> String {
    let mut counts: BTreeMap<(&str, bool), usize> = BTreeMap::new();
    for (kind, on) in entries {
        *counts.entry((kind, !on)).or_default() += 1;
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|((kind, off), n)| format!("{kind} {n}{}", if *off { " (off)" } else { "" }))
        .collect();
    list(parts.iter().map(String::as_str))
}

/// Typed ids resolved to the catalog's own; what the catalog does not know
/// is counted, not quoted.
fn known(ids: &[String], find: impl Fn(&str) -> Option<&'static str>) -> String {
    let found: Vec<&str> = ids.iter().filter_map(|id| find(id)).collect();
    let unknown = ids.len() - found.len();
    let mut out = list(found);
    if unknown > 0 {
        out.push_str(&format!(" ({unknown} not recognized)"));
    }
    out
}

fn utc_offset(minutes: i32) -> String {
    let sign = if minutes < 0 { '-' } else { '+' };
    let (h, m) = (minutes.abs() / 60, minutes.abs() % 60);
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

fn health_line(h: &HealthResponse) -> String {
    use crate::tempest::status::ListenerStatus;
    let mut parts = vec![
        h.status.to_string(),
        format!("config_store {}", h.subsystems.config_store),
        format!("persistence {}", h.subsystems.persistence),
    ];
    if let Some(ha) = &h.ha {
        if ha.env_configured {
            parts.push(format!(
                "home_assistant {}",
                if ha.reachable { "ok" } else { "unreachable" }
            ));
        }
        let listener = match ha.tempest_listener {
            ListenerStatus::NotConfigured => None,
            ListenerStatus::Listening { .. } => Some("listening"),
            ListenerStatus::AddressInUse { .. } => Some("address_in_use"),
            ListenerStatus::Error { .. } => Some("error"),
        };
        parts.extend(listener.map(|state| format!("tempest_listener {state}")));
    }
    let failing = h
        .forecast_tracks
        .iter()
        .filter(|t| t.last_error.is_some())
        .count();
    for (n, what) in [
        (h.soil_probe_faults.len(), "soil probes silent"),
        (h.valves_unclosed.len(), "valves not confirmed closed"),
        (failing, "extra models failing"),
    ] {
        if n > 0 {
            parts.push(format!("{what} {n}"));
        }
    }
    // A source goes by an id the owner can choose, so it is not named here.
    let trouble = h.tasks.iter().filter(|t| t.is_trouble());
    parts.extend(trouble.map(|t| format!("task {} {}", t.name, t.status)));
    parts.join(", ")
}

/// "active: nws, open_meteo; offline: tempest_udp", for sources that are on.
fn source_health(h: &HealthResponse) -> String {
    let mut by_state: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for s in h.sources.iter().filter(|s| s.enabled) {
        // The only note there is: not polled while no location is set.
        let state = if s.note.is_some() {
            "not_polled"
        } else {
            s.status
        };
        by_state.entry(state).or_default().insert(s.kind);
    }
    if by_state.is_empty() {
        return "none".into();
    }
    by_state
        .into_iter()
        .map(|(state, of)| format!("{state}: {}", list(of)))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Log lines carry their level as the second word (see `crate::logring`).
fn count_level(lines: &[String], level: &str) -> usize {
    lines
        .iter()
        .filter(|l| l.split_whitespace().nth(1) == Some(level))
        .count()
}

/// The summary, line by line. Without a configuration (none written yet, or
/// one that does not load) only the lines that need none are there; the
/// health line then says why.
pub fn build_lines(cfg: Option<&Config>, facts: &Facts) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut add = |label: &'static str, value: String| out.push(Line { label, value });

    add("Build", facts.revision.chars().take(7).collect());
    add("API", facts.api_version.into());
    add("Demo", yes_no(facts.demo).into());
    add("Dry run", yes_no(facts.dry_run).into());
    add("Sign-in required", yes_no(facts.sign_in_required).into());
    add("UTC offset", utc_offset(facts.utc_offset_min));
    add(
        "Extra certificate authority",
        if facts.extra_ca { "loaded" } else { "none" }.into(),
    );

    if let Some(cfg) = cfg {
        let is_on = crate::api::health::source_effectively_enabled;
        let location = &cfg.deployment.location;
        add("Location set", yes_no(location.is_set()).into());
        add("Irrigation in use", yes_no(cfg.has_irrigation()).into());
        add("Zones", cfg.zones.len().to_string());
        add(
            "Controllers",
            kinds(
                cfg.controllers
                    .iter()
                    .map(|c| (controller_kind_label(&c.controller), c.enabled)),
            ),
        );
        add(
            "Weather sources",
            kinds(
                cfg.sources
                    .iter()
                    .map(|s| (source_kind_label(&s.source), is_on(s))),
            ),
        );
        let on = facts.health.sources.iter().filter(|s| s.enabled);
        let reporting = on
            .clone()
            .filter(|s| s.status != "offline" && s.note.is_none())
            .count();
        add(
            "Sources reporting",
            format!("{reporting} of {} switched on", on.count()),
        );
        let cloud: BTreeSet<&str> = cfg
            .sources
            .iter()
            .filter(|s| is_on(s))
            .filter_map(|s| crate::sources::cloud_catalog::cloud_meta(&s.source))
            .map(|meta| meta.kind)
            .collect();
        add("Cloud services", list(cloud));
        // The choice is stored as a source id the owner can name; its kind
        // is what goes out.
        add(
            "Forecast provider",
            match &cfg.forecast_provider {
                None => "automatic",
                Some(id) => cfg
                    .sources
                    .iter()
                    .find(|s| s.id == *id)
                    .map_or("not found", |s| source_kind_label(&s.source)),
            }
            .into(),
        );
        let models: Vec<String> = cfg
            .forecast_tracks
            .iter()
            .map(|t| t.model.clone())
            .collect();
        add(
            "Extra forecast models",
            known(&models, |id| {
                crate::forecast::model_catalog::model_by_id(id).map(|m| m.id)
            }),
        );
        let radar = &cfg.ui.radar;
        add(
            "Radar sources",
            if radar.providers.is_empty() {
                let kept = radar.keep_tiles && !facts.demo;
                let offered = crate::radar_catalog::recommended(location.lat, location.lon, kept);
                format!("recommended: {}", list(offered.iter().map(|p| p.id)))
            } else {
                let offered = known(&radar.providers, |id| {
                    crate::radar_catalog::provider_by_id(id).map(|p| p.id)
                });
                format!("custom: {offered}")
            },
        );
        add(
            "Radar layers at start",
            known(
                &radar.default_layers,
                crate::radar_catalog::canonical_layer_id,
            ),
        );
        let n = &cfg.notifications;
        let discovery =
            cfg.features.enable_mqtt_publish && n.mqtt.as_ref().is_some_and(|m| m.publish_enabled);
        add(
            "Notifications",
            format!(
                "Web Push {}, ntfy {}, Slack {}, daily outlook {}",
                on_off(n.web_push_enabled),
                on_off(n.ntfy.is_some()),
                on_off(n.slack.is_some()),
                on_off(n.daily_outlook.enabled),
            ),
        );
        let passthrough = cfg
            .sources
            .iter()
            .any(|s| matches!(s.source, SourceKind::HaPassthrough(_)));
        add(
            "Home Assistant",
            format!(
                "passthrough source {}, MQTT discovery {}",
                yes_no(passthrough),
                on_off(discovery)
            ),
        );
    }

    add("Health", health_line(facts.health));
    if cfg.is_some() {
        add("Source health", source_health(facts.health));
    }
    add(
        "Recent log",
        format!(
            "warnings {}, errors {} (last {} lines)",
            count_level(facts.log_lines, "WARN"),
            count_level(facts.log_lines, "ERROR"),
            facts.log_lines.len(),
        ),
    );
    out
}

pub fn as_text(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|l| format!("- {}: {}", l.label, l.value))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The summary of this running install.
pub async fn build_summary(state: &DiagnosticsState, auth_required: bool) -> Summary {
    use crate::ports::config_store::ConfigStore;
    let cfg = state.cfg_store.load().await.ok();
    let health = crate::api::health::health_report(state.health.clone(), true).await;
    let info = crate::api::info::build_info(auth_required, state.health.started).await;
    let log_lines = state.logs.recent(LOG_LINES);
    let lines = build_lines(
        cfg.as_ref(),
        &Facts {
            revision: info.build_revision,
            api_version: info.api_version,
            demo: info.demo,
            dry_run: info.dry_run,
            sign_in_required: auth_required,
            utc_offset_min: crate::timeutil::now_local().offset().local_minus_utc() / 60,
            extra_ca: crate::net::extra_ca::current().loaded().is_some(),
            health: &health,
            log_lines: &log_lines,
        },
    );
    let text = as_text(&lines);
    Summary { lines, text }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::health::{HaIntegration, SourceFreshness, SubsystemReport, UnclosedValve};
    use serde_json::{json, Value};

    /// A configuration in which every text field an owner can fill holds a
    /// marked string, with one of every source and controller kind.
    fn marked_config() -> Config {
        // Every key any kind has, in one object: serde keeps the ones the
        // kind knows.
        let map = r#"[{"field":"LEAK-field","zone_slug":"LEAK-zone","json_path":"LEAK-path",
            "resets_at":"LEAK-reset","query":"LEAK-query","device_id":"LEAK-device",
            "device_type":"LEAK-type","state_path":"LEAK-state","status_code":"LEAK-code",
            "topic":"LEAK-topic"}]"#;
        let all: Value = serde_json::from_str(
            &r#"{
            "host": "LEAK-host.example", "port": 45678, "username": "LEAK-user", "password": "LEAK-pass",
            "bind_addr": "LEAK-bind:45678", "hub_serial": "LEAK-serial", "access_token": "LEAK-token",
            "station_id": "LEAK-station", "model": "LEAK-model", "endpoint": "http://LEAK-endpoint:45678",
            "path": "LEAK-path", "shared_secret": "LEAK-secret", "user_agent": "LEAK-agent",
            "api_key": "LEAK-key", "app_key": "LEAK-app", "token": "LEAK-token", "product": "LEAK-product",
            "rate_product": "LEAK-rate", "mac_address": "LEAK-mac", "client_id": "LEAK-client",
            "client_secret": "LEAK-secret", "refresh_token": "LEAK-refresh", "device_id": "LEAK-device",
            "email": "LEAK@example.com", "bearer_token": "LEAK-bearer", "base_url": "http://LEAK-base:45678",
            "url": "http://LEAK-url:45678", "database": "LEAK-db", "org": "LEAK-org", "method": "LEAK-method",
            "body": "LEAK-body", "headers": { "LEAK-header": "LEAK-value" }, "key_id": "LEAK-kid",
            "team_id": "LEAK-team", "service_id": "LEAK-service", "private_key_pem": "LEAK-pem",
            "language": "LEAK-lang", "broker_host": "LEAK-broker", "broker_port": 45678,
            "field_map": { "LEAK-field": "LEAK-entity" }, "soil_zone_map": { "LEAK-zone": "LEAK-entity" },
            "rain_resets_at": "LEAK-reset", "subscriptions": MAP, "fields": MAP, "queries": MAP,
            "device_field_map": MAP, "hosts": ["LEAK-ws.example"], "enabled": true, "radius_mi": 25.0,
            "rate": 1.0, "replay_path": "LEAK-replay",
            "soil_calibration": { "LEAK-channel": { "ad_dry": 100.0, "ad_wet": 300.0 } },
            "mqtt": { "host": "LEAK-mqtt", "port": 45678, "topic": "LEAK-topic", "username": "LEAK-user",
                "password": "LEAK-pass" },
            "password_md5": "LEAK-md5", "start_service": "LEAK-start", "stop_service": "LEAK-stop",
            "zone_entity_map": { "LEAK-zone": "LEAK-entity" }, "api_token": "LEAK-token",
            "zone_uuid_map": { "LEAK-zone": "LEAK-uuid" }, "zone_relay_map": { "LEAK-zone": 45678 },
            "zone_station_map": { "LEAK-zone": 7 }, "controller_id": "LEAK-controller",
            "availability_topic": "LEAK-topic", "payload_available": "LEAK-on",
            "payload_not_available": "LEAK-off", "flow_topic": "LEAK-flow",
            "zone_command_map": { "LEAK-zone": { "topic": "LEAK-topic", "on_payload": "LEAK-on",
                "off_payload": "LEAK-off", "state_topic": "LEAK-topic", "state_on_payload": "LEAK-on",
                "state_json_path": "LEAK-path" } }
        }"#
            .replace("MAP", map),
        )
        .unwrap();
        // The keys whose type differs from one kind to the next.
        let entry = |kind: &str| {
            let mut config = all.clone();
            match kind {
                "tempest_ws" => config["station_id"] = 45678.into(),
                "davis_wll" => config["soil_zone_map"] = json!({ "45678": "LEAK-entity" }),
                "hydrawise" => config["controller_id"] = 45678.into(),
                _ => {}
            }
            json!({ "id": format!("LEAK-{kind}"), "kind": kind, "config": config })
        };
        let mut doc: Value = serde_json::from_str(
            r#"{
            "schema_version": 2,
            "deployment": {
                "location": { "lat": 47.123456, "lon": -122.654321, "elevation_m": 321.75 },
                "timezone": "LEAK/Zone", "display_name": "LEAK house", "units": "imperial",
                "ha_sprinkler_prefix": "LEAK-prefix" },
            "zones": { "LEAK-zone": {
                "display_name": "LEAK lawn", "area_sqft": 1.0, "species": "bermuda", "soil_texture": "loam",
                "slope_pct": 0.0, "sun_exposure": "full", "sprinkler_type": "rotor",
                "precip_rate_source": "catalog", "controller_id": "LEAK-dry_run",
                "controller_station": "LEAK-1", "controller_zone_name": "LEAK-name",
                "soil_sensor_id": "LEAK-probe", "soil_probes": [{ "sensor_id": "LEAK-probe" }],
                "photo_url": "http://LEAK-photo", "target_min_pct_soil": 30.0, "saturation_pct_soil": 70.0 } },
            "field_source_overrides": { "LEAK-field": "LEAK-source" },
            "field_source_chains": { "LEAK-field": ["LEAK-source"] },
            "forecast_provider": "LEAK-nws",
            "forecast_tracks": [
                { "id": "LEAK-track", "model": "ncep_nbm_conus" }, { "id": "LEAK-two", "model": "LEAK-model" }],
            "llm": { "provider": "openai_compat",
                "config": { "base_url": "http://LEAK-llm", "model": "LEAK-model", "api_key": "LEAK-key" } },
            "notifications": {
                "daily_outlook": { "enabled": true, "time": "LEAK-time" },
                "web_push": { "vapid_public": "LEAK-pub", "vapid_private_path": "LEAK-path",
                    "vapid_subject": "LEAK-mail" },
                "mqtt": { "host": "LEAK-host", "port": 45678, "username": "LEAK-user", "password": "LEAK-pass",
                    "discovery_prefix": "LEAK-prefix" },
                "ntfy": { "base_url": "http://LEAK-ntfy", "topic": "LEAK-topic", "auth_token": "LEAK-token" },
                "slack": { "webhook_url": "http://LEAK-slack" } },
            "manual_schedules": [{ "id": "LEAK-id", "name": "LEAK-name", "zone_slug": "LEAK-zone",
                "enabled": true, "weekdays": [1], "start_hour": 5, "start_minute": 0,
                "duration_minutes": 10, "mode": "override" }],
            "scripting": { "skip_rules": [
                { "id": "LEAK-id", "name": "LEAK-name", "enabled": true, "script": "LEAK-script" }] },
            "conditions": { "rules": [{ "id": "LEAK-id", "name": "LEAK-name",
                "scope": { "zones": ["LEAK-zone"] }, "condition": { "all": [] },
                "action": { "adjust_multiplier": { "factor": 1.0 } } }] },
            "engine": {
                "skip_rules": { "disabled_rules": ["LEAK-rule"] },
                "watering_restrictions": [{ "id": "LEAK-id", "name": "LEAK-name",
                    "effective": { "kind": "all_year" }, "zones": ["LEAK-zone"] }] },
            "auth": { "trusted_networks": ["LEAK-net"], "trusted_proxies": ["LEAK-net"],
                "trusted_origins": ["http://LEAK-origin"], "proxy_auth_header": "LEAK-header",
                "proxy_auth_allow": ["LEAK-user"] },
            "ui": {
                "radar": { "providers": ["nexrad_iem", "LEAK-radar"], "default_layers": ["wind", "LEAK-layer"] },
                "hidden_soil_probes": ["LEAK-probe"] }
        }"#,
        )
        .unwrap();
        doc["sources"] = [
            "tempest_udp",
            "tempest_ws",
            "open_meteo",
            "ecowitt_local",
            "ecowitt_gw_poll",
            "davis_wll",
            "nws",
            "openweather",
            "pirate_weather",
            "met_norway",
            "synoptic",
            "noaa_mrms",
            "ambient_weather",
            "netatmo",
            "yolink",
            "lacrosse",
            "tuya_cloud",
            "ha_passthrough",
            "mqtt",
            "http_webhook",
            "rest_poll",
            "prometheus",
            "influxdb",
            "weatherkit",
            "blitzortung",
            "demo_replay",
        ]
        .map(entry)
        .to_vec()
        .into();
        doc["controllers"] = [
            "opensprinkler_direct",
            "ha_service_call",
            "esphome_native",
            "rachio",
            "hydrawise",
            "bhyve",
            "rainbird",
            "mqtt_command",
            "http_generic",
            "dry_run",
        ]
        .map(entry)
        .to_vec()
        .into();
        serde_json::from_value(doc).expect("the marked configuration deserializes")
    }

    /// The marked configuration once per kind of language model.
    fn marked_configs() -> Vec<Config> {
        ["auto", "ollama", "llamacpp", "openai_compat"]
            .map(|provider| {
                let mut cfg = marked_config();
                let llm = json!({ "provider": provider, "config": {
                    "probe_order": ["http://LEAK-probe:45678"], "base_url": "http://LEAK-llm:45678",
                    "model": "LEAK-model", "api_key": "LEAK-key" } });
                cfg.llm = serde_json::from_value(llm).expect("the language model deserializes");
                cfg
            })
            .into()
    }

    /// Documents that between them fill every field of a type and take every
    /// way it can be written, with a marked string in each text. They come
    /// from the type itself, so a field or a whole block that is new in it is
    /// covered without a word here.
    fn every<'a>(schema: &'a Value, root: &'a Value, name: &str, inside: &[&'a str]) -> Vec<Value> {
        if let Some(to) = schema["$ref"].as_str() {
            if inside.contains(&to) {
                return vec![]; // a type that holds itself
            }
            let inside = [inside, &[to][..]].concat();
            return every(root.pointer(&to[1..]).unwrap(), root, name, &inside);
        }
        if let Some(word) = schema.get("const").or_else(|| schema["enum"].get(0)) {
            return vec![word.clone()];
        }
        assert!(schema["allOf"].is_null(), "{name}: teach `every` about it");
        let is = |kind: &str| {
            schema["type"] == kind
                || schema["type"]
                    .as_array()
                    .is_some_and(|all| all.iter().any(|t| t == kind))
        };
        let mut all = Vec::new();
        if is("object") {
            let mut fields = serde_json::Map::new();
            let mut others = Vec::new();
            for (key, field) in schema["properties"].as_object().into_iter().flatten() {
                let mut ways = every(field, root, key, inside).into_iter();
                let required = schema["required"].as_array();
                match ways.next() {
                    Some(way) => drop(fields.insert(key.clone(), way)),
                    None if required.is_some_and(|all| all.contains(&json!(key))) => return vec![],
                    None => {}
                }
                others.extend(ways.map(|way| (key.clone(), way)));
            }
            if schema["additionalProperties"].is_object() {
                let ways = every(&schema["additionalProperties"], root, name, inside);
                let named = ways.into_iter().enumerate();
                fields.extend(named.map(|(i, way)| (format!("LEAK-{name}-{i}"), way)));
            }
            // A map with numbers for keys says so in a pattern.
            let numbered = schema["patternProperties"].as_object();
            for of in numbered.into_iter().flat_map(|map| map.values()) {
                let ways = every(of, root, name, inside).into_iter().enumerate();
                fields.extend(ways.map(|(i, way)| ((45678 + i).to_string(), way)));
            }
            all.push(Value::Object(fields.clone()));
            for (key, way) in others {
                let mut other = fields.clone();
                other.insert(key, way);
                all.push(Value::Object(other));
            }
        } else if is("array") {
            all.push(Value::Array(every(&schema["items"], root, name, inside)));
        } else if is("string") {
            all.push(json!(format!("LEAK-{name}")));
        } else if is("number") {
            all.push(json!(47.123456));
        } else if is("integer") {
            let small = schema["maximum"].as_u64().is_some_and(|max| max < 45678);
            all.push(json!(if small { 1 } else { 45678 }));
        } else if is("boolean") {
            all.push(json!(true));
        }
        let mut ways: Vec<Value> = ["oneOf", "anyOf"]
            .iter()
            .filter_map(|one_of| schema[*one_of].as_array())
            .flatten()
            .flat_map(|way| every(way, root, name, inside))
            .collect();
        // One word of a fixed set stands for all of them.
        ways.dedup_by(|b, a| a.is_string() && b.is_string());
        if all.is_empty() {
            return ways;
        }
        // An entry: its own fields, and those of its kind beside them.
        let beside = |own: &Value, kind: &Value| {
            let mut both = own.as_object().unwrap().clone();
            both.extend(kind.as_object().unwrap().clone());
            Value::Object(both)
        };
        if let Some((first, more)) = ways.split_first() {
            let more: Vec<Value> = more.iter().map(|kind| beside(&all[0], kind)).collect();
            all = all.iter().map(|own| beside(own, first)).collect();
            all.extend(more);
        }
        all
    }

    fn every_value_of(schema: schemars::Schema) -> Vec<Value> {
        let schema = schema.to_value();
        every(&schema, &schema, "", &[])
    }

    fn every_config() -> Vec<Config> {
        every_value_of(schemars::schema_for!(Config))
            .into_iter()
            .map(|doc| serde_json::from_value(doc).expect("the type reads what it describes"))
            .collect()
    }

    /// What `every` is there for: a type with a block nobody told it about.
    #[test]
    fn a_text_field_that_is_new_in_a_type_is_marked_by_itself() {
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Settings {
            block: Option<Block>,
            by_name: BTreeMap<String, Vec<Way>>,
        }
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        struct Block {
            typed: Option<String>,
            more: Vec<Block>,
        }
        #[derive(schemars::JsonSchema)]
        #[allow(dead_code)]
        enum Way {
            Plain,
            Other,
            Typed { note: String },
        }
        assert_eq!(
            every_value_of(schemars::schema_for!(Settings)),
            [json!({
                "block": { "typed": "LEAK-typed", "more": [] },
                "by_name": { "LEAK-by_name-0": ["Plain", { "Typed": { "note": "LEAK-note" } }] },
            })]
        );
    }

    fn health(cfg: &Config) -> HealthResponse {
        let bind_addr = "LEAK-bind:45678".to_string();
        HealthResponse {
            forecast_tracks: vec![crate::forecast::window::TrackStatus {
                id: "LEAK-track".into(),
                model: "LEAK-model".into(),
                provider_label: "LEAK-label".into(),
                fetched_at: None,
                age_s: None,
                tier: "LEAK-tier".into(),
                degraded: true,
                last_error: Some("LEAK-error http://LEAK-host".into()),
                diagnostic: None,
            }],
            status: "degraded",
            config_present: true,
            location_configured: true,
            version: "0.0.0",
            schema_version: Some(2),
            valves_unclosed: vec![UnclosedValve {
                zone_slug: "LEAK-zone".into(),
                controller_id: "LEAK-controller".into(),
                deadline_epoch: 0,
                overdue_s: 1,
            }],
            uptime_s: 1,
            subsystems: SubsystemReport {
                config_store: "ok",
                persistence: "ok",
            },
            sources: cfg
                .sources
                .iter()
                .enumerate()
                .map(|(i, s)| SourceFreshness {
                    error: None,
                    id: s.id.clone(),
                    kind: source_kind_label(&s.source),
                    enabled: true,
                    last_seen_epoch: None,
                    stale_for_s: None,
                    status: ["active", "standby", "offline"][i % 3],
                    note: None,
                })
                .collect(),
            controllers: vec![],
            soil_probe_faults: vec![crate::model::SoilProbeFault {
                zone_slug: "LEAK-zone".into(),
                zone_name: "LEAK-zone".into(),
                sensor_id: "LEAK-probe".into(),
                since_epoch: None,
            }],
            ha: Some(HaIntegration {
                env_configured: true,
                reachable: false,
                snapshot_source: "standalone",
                passthrough_sources: vec![("LEAK-ha".into(), 1)],
                tempest_listener: crate::tempest::status::ListenerStatus::AddressInUse {
                    bind_addr,
                    detail: "LEAK-detail".into(),
                },
                service_call_controllers: vec!["LEAK-controller".into()],
                mqtt_discovery: true,
                hacs_last_seen_epoch: 0,
                hacs_streaming: false,
            }),
            conditions: vec![],
            tasks: vec![
                task("source:LEAK-source", "restarting"),
                task(crate::tasks::VALVE_REAPER, "stale"),
                task("notifications", "ok"),
            ],
        }
    }

    fn task(name: &str, status: &'static str) -> crate::tasks::TaskHealth {
        crate::tasks::TaskHealth {
            name: name.into(),
            label: name.into(),
            status,
            running: true,
            heartbeat_age_s: 400,
            stale_after_s: 300,
            restarts: 1,
        }
    }

    fn marked_lines(with_config: bool) -> Vec<Line> {
        lines_of(&marked_config(), with_config)
    }

    fn lines_of(cfg: &Config, with_config: bool) -> Vec<Line> {
        let health = health(cfg);
        let log_lines = [
            "2026-12-24T09:00:00.000Z  WARN localsky::LEAK: LEAK http://LEAK-host lat=47.123456",
            "2026-12-24T09:00:01.000Z ERROR localsky: LEAK ERROR",
            "2026-12-24T09:00:02.000Z  INFO localsky: WARN LEAK",
        ]
        .map(String::from);
        build_lines(
            with_config.then_some(cfg),
            &Facts {
                revision: "0123456789abcdef",
                api_version: "2.7.0",
                demo: false,
                dry_run: false,
                sign_in_required: true,
                utc_offset_min: -210,
                extra_ca: true,
                health: &health,
                log_lines: &log_lines,
            },
        )
    }

    /// The fixture above is only as good as its coverage: every text the
    /// configuration holds is marked, or belongs to a field with a fixed
    /// set of values.
    #[test]
    fn the_marked_configuration_marks_every_text_field() {
        fn walk(v: &Value, path: &str, key: &str, unmarked: &mut Vec<String>) {
            const FIXED: &[&str] = &[
                "kind",
                "provider",
                "units",
                "address_parity",
                "mode",
                "species",
                "soil_texture",
                "sun_exposure",
                "sprinkler_type",
                "precip_rate_source",
                "soil_aggregation",
                "transport",
                "et0_method",
                "date_parity",
            ];
            match v {
                Value::String(s) if !s.contains("LEAK") && !FIXED.contains(&key) => {
                    unmarked.push(format!("{path}: {s}"))
                }
                Value::Array(a) => a.iter().for_each(|x| walk(x, path, key, unmarked)),
                Value::Object(o) => o
                    .iter()
                    .for_each(|(k, x)| walk(x, &format!("{path}.{k}"), k, unmarked)),
                _ => {}
            }
        }
        for cfg in marked_configs() {
            let mut unmarked = Vec::new();
            let v = serde_json::to_value(cfg).unwrap();
            walk(&v, "", "", &mut unmarked);
            unmarked.sort();
            assert_eq!(
                unmarked,
                [
                    ".forecast_tracks.model: ncep_nbm_conus",
                    ".ui.radar.default_layers: wind",
                    ".ui.radar.providers: nexrad_iem",
                ],
                "the three catalog ids are there to be shown"
            );
        }
    }

    #[test]
    fn nothing_the_owner_typed_and_no_location_is_in_the_summary() {
        let mut texts: Vec<String> = marked_configs()
            .iter()
            .chain(&every_config())
            .map(|cfg| as_text(&lines_of(cfg, true)))
            .collect();
        texts.push(as_text(&marked_lines(false)));
        for text in texts {
            for typed in ["LEAK", "leak", "://", "@", "45678", "47.", "122.", "321"] {
                assert!(!text.contains(typed), "{typed:?} is in:\n{text}");
            }
            // A decimal with two places or more could be a coordinate.
            let chars: Vec<char> = text.chars().collect();
            assert!(
                !chars.windows(4).any(|w| w[0].is_ascii_digit()
                    && w[1] == '.'
                    && w[2].is_ascii_digit()
                    && w[3].is_ascii_digit()),
                "a decimal number is in:\n{text}"
            );
            assert!(text.len() < 2_500, "{} characters:\n{text}", text.len());
        }
    }

    /// A new line in a public issue is a deliberate change: add it here.
    #[test]
    fn the_lines_are_the_ones_agreed() {
        let labels = |with| {
            marked_lines(with)
                .iter()
                .map(|l| l.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels(true),
            [
                "Build",
                "API",
                "Demo",
                "Dry run",
                "Sign-in required",
                "UTC offset",
                "Extra certificate authority",
                "Location set",
                "Irrigation in use",
                "Zones",
                "Controllers",
                "Weather sources",
                "Sources reporting",
                "Cloud services",
                "Forecast provider",
                "Extra forecast models",
                "Radar sources",
                "Radar layers at start",
                "Notifications",
                "Home Assistant",
                "Health",
                "Source health",
                "Recent log",
            ]
        );
        assert_eq!(
            labels(false),
            [
                "Build",
                "API",
                "Demo",
                "Dry run",
                "Sign-in required",
                "UTC offset",
                "Extra certificate authority",
                "Health",
                "Recent log",
            ]
        );
    }

    #[test]
    fn the_values_say_what_is_set() {
        let lines = marked_lines(true);
        let value = |label| {
            let line = lines.iter().find(|l| l.label == label).unwrap();
            line.value.as_str()
        };
        assert_eq!(value("Build"), "0123456");
        assert_eq!(value("UTC offset"), "UTC-3:30");
        assert_eq!(value("Zones"), "1");
        assert_eq!(value("Forecast provider"), "nws");
        assert_eq!(
            value("Extra forecast models"),
            "ncep_nbm_conus (1 not recognized)"
        );
        assert_eq!(
            value("Radar sources"),
            "custom: nexrad_iem (1 not recognized)"
        );
        assert_eq!(value("Radar layers at start"), "wind (1 not recognized)");
        assert_eq!(value("Sources reporting"), "18 of 26 switched on");
        assert_eq!(
            value("Notifications"),
            "Web Push on, ntfy on, Slack on, daily outlook on"
        );
        assert_eq!(
            value("Home Assistant"),
            "passthrough source yes, MQTT discovery on"
        );
        assert_eq!(
            value("Health"),
            "degraded, config_store ok, persistence ok, home_assistant unreachable, \
             tempest_listener address_in_use, soil probes silent 1, \
             valves not confirmed closed 1, extra models failing 1, task valve_reaper stale"
        );
        assert_eq!(value("Recent log"), "warnings 1, errors 1 (last 3 lines)");
        assert_eq!(utc_offset(0), "UTC+0");
        assert_eq!(utc_offset(600), "UTC+10");
        assert_eq!(
            kinds([("nws", true), ("mqtt", false), ("mqtt", true)].into_iter()),
            "mqtt 1, mqtt 1 (off), nws 1"
        );
    }
}
