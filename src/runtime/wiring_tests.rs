//! A setting added to a source, a controller, a zone or a rule script has to
//! reach the hash of that part, or stand in the list of what is read live. The
//! schema names every setting, so a new one is judged here by itself.

use serde::de::DeserializeOwned;
use serde_json::{json, Map};

use super::*;
use crate::config::schema::{LlmConfig, MqttConfig};

/// The settings of a zone that no controller is built from.
const ZONE_LIVE: [&str; 23] = [
    "display_name",
    "area_sqft",
    "species",
    "soil_texture",
    "slope_pct",
    "sun_exposure",
    "sprinkler_type",
    "precip_rate_mm_hr",
    "precip_rate_source",
    "root_depth_mm",
    "mad_pct_override",
    "controller_zone_name",
    "soil_sensor_id",
    "soil_probes",
    "soil_aggregation",
    "target_min_pct_soil",
    "saturation_pct_soil",
    "photo_url",
    "weekly_budget_in",
    "sessions_per_week",
    "rain_credit_cap_in",
    "max_run_minutes",
    "scheduling_model",
];

/// Values of a schema. Each differs from the first one in the setting it names.
type Variants = Vec<(String, Value)>;

fn variants(schema: &Value, defs: &Value) -> Variants {
    if let Some(name) = schema["$ref"].as_str() {
        return variants(&defs[name.rsplit('/').next().unwrap()], defs);
    }
    if let Some(only) = schema.get("const") {
        return vec![(String::new(), only.clone())];
    }
    if let Some(options) = schema["enum"].as_array() {
        return plain(options);
    }
    if let Some(options) = schema["oneOf"].as_array().or(schema["anyOf"].as_array()) {
        return options.iter().flat_map(|o| variants(o, defs)).collect();
    }
    let kinds: Vec<&str> = match &schema["type"] {
        Value::String(kind) => vec![kind],
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect(),
        _ => vec!["string"],
    };
    let of_kind = |kind| match kind {
        "boolean" => plain(&[json!(false), json!(true)]),
        "integer" => plain(&[json!(1), json!(2)]),
        "number" => plain(&[json!(1.5), json!(2.5)]),
        "null" => plain(&[Value::Null]),
        "object" => object(schema, defs),
        "array" => {
            let items = variants(&schema["items"], defs).into_iter();
            let mut lists: Variants = items.map(|(at, item)| (at, json!([item]))).collect();
            lists.push((String::new(), json!([])));
            lists
        }
        _ => plain(&[json!("a"), json!("b")]),
    };
    kinds.into_iter().flat_map(of_kind).collect()
}

fn plain(values: &[Value]) -> Variants {
    values.iter().map(|v| (String::new(), v.clone())).collect()
}

fn object(schema: &Value, defs: &Value) -> Variants {
    let Some(fields) = schema["properties"].as_object() else {
        let values = variants(&schema["additionalProperties"], defs).into_iter();
        let empty = std::iter::once((String::new(), json!({})));
        return empty
            .chain(values.map(|(at, v)| (at, json!({ "1": v }))))
            .collect();
    };
    let fields: Vec<(&String, Variants)> = fields
        .iter()
        .map(|(name, schema)| (name, variants(schema, defs)))
        .collect();
    let first = |(name, values): &(&String, Variants)| ((*name).clone(), values[0].1.clone());
    let base: Map<String, Value> = fields.iter().map(first).collect();
    let mut out = vec![(String::new(), Value::Object(base.clone()))];
    for (name, values) in &fields {
        for (inner, value) in &values[1..] {
            let mut changed = base.clone();
            changed.insert((*name).clone(), value.clone());
            let dot = if inner.is_empty() { "" } else { "." };
            out.push((format!("{name}{dot}{inner}"), Value::Object(changed)));
        }
    }
    out
}

/// What is wrong with the hash of `T`: a setting that does not reach it and is
/// not live, one that is live and does, one that could not be judged.
fn trouble<T: DeserializeOwned>(
    of: &str,
    variants: Variants,
    print: impl Fn(T) -> Fingerprint,
    live: impl Fn(&str) -> bool,
) -> Vec<String> {
    let judge = |value: Value| serde_json::from_value::<T>(value).map(&print);
    let base = match judge(variants[0].1.clone()) {
        Ok(base) => base,
        Err(e) => return vec![format!("{of}: the sample is refused: {e}")],
    };
    let mut judged: BTreeMap<String, bool> = BTreeMap::new();
    let mut out = Vec::new();
    for (at, value) in variants.into_iter().skip(1) {
        let seen = judged.entry(at.clone()).or_default();
        let Ok(changed) = judge(value) else {
            continue;
        };
        *seen = true;
        if (changed == base) != live(&at) {
            out.push(format!("{of}: {at}, same hash: {}", changed == base));
        }
    }
    let unseen = judged.into_iter().filter(|(_, seen)| !seen);
    out.extend(unseen.map(|(at, _)| format!("{of}: {at} was not judged")));
    out
}

/// Every setting of an entry that is `{ id, ..., kind, config }`, for each kind.
fn trouble_of_entries<T: DeserializeOwned>(
    entry: Value,
    kinds: Value,
    print: impl Fn(T) -> Fingerprint + Copy,
    live: impl Fn(&str) -> bool + Copy,
) -> Vec<String> {
    let mut own = entry["properties"].clone();
    let own = own.as_object_mut().unwrap();
    own.remove("kind");
    own.remove("config");
    let own = object(&json!({ "properties": own }), &entry["$defs"]);
    let with = |a: &Value, b: &Value| {
        let mut both = a.as_object().unwrap().clone();
        both.extend(b.as_object().unwrap().clone());
        Value::Object(both)
    };
    let options = kinds["oneOf"].as_array().unwrap();
    assert!(options.len() > 5, "{} kinds", options.len());
    let mut out = Vec::new();
    for (n, option) in options.iter().enumerate() {
        let name = option["properties"]["kind"]["const"].as_str().unwrap();
        let of_kind = variants(option, &kinds["$defs"]);
        if n == 0 {
            let first = &of_kind[0].1;
            let entries = own.iter().map(|(at, v)| (at.clone(), with(v, first)));
            out.extend(trouble(name, entries.collect(), print, live));
        }
        let entries = of_kind
            .iter()
            .map(|(at, v)| (at.clone(), with(&own[0].1, v)));
        out.extend(trouble(name, entries.collect(), print, live));
    }
    out
}

fn schema<T: schemars::JsonSchema>() -> Value {
    schemars::schema_for!(T).to_value()
}

#[test]
fn every_setting_of_a_source_reaches_its_hash() {
    let trouble = trouble_of_entries(
        schema::<SourceEntry>(),
        schema::<SourceKind>(),
        |entry: SourceEntry| source(&Config::default(), &entry),
        |at| SOURCE_LIVE.contains(&at) || at.ends_with("resets_at"),
    );
    assert!(trouble.is_empty(), "{trouble:#?}");
}

#[test]
fn every_setting_of_a_controller_reaches_its_hash() {
    let trouble = trouble_of_entries(
        schema::<ControllerEntry>(),
        schema::<crate::config::schema::ControllerKind>(),
        |entry: ControllerEntry| controller(&entry),
        |_| false,
    );
    assert!(trouble.is_empty(), "{trouble:#?}");
}

/// A zone setting in neither list: decide whether a controller is built from it.
#[test]
fn every_setting_of_a_zone_binds_a_valve_or_is_read_live() {
    let schema = schema::<ZoneConfig>();
    let mut named: Vec<&String> = schema["properties"].as_object().unwrap().keys().collect();
    named.sort_unstable();
    let mut listed: Vec<&str> = ZONE_LIVE.into_iter().chain(ZONE_BINDING).collect();
    listed.sort_unstable();
    assert_eq!(named, listed);
    let live = |at: &str| !ZONE_BINDING.contains(&at.split('.').next().unwrap());
    let values = variants(&schema, &schema["$defs"]);
    let trouble = trouble("zone", values, |z: ZoneConfig| zone(&z), live);
    assert!(trouble.is_empty(), "{trouble:#?}");
}

#[test]
fn every_setting_of_the_publisher_and_the_advisor_reaches_its_hash() {
    let all = |schema: Value| variants(&schema, &schema["$defs"]);
    let broker = |mqtt: MqttConfig| {
        let mut cfg = Config::default();
        cfg.notifications.mqtt = Some(mqtt);
        publisher(&cfg)
    };
    let advisor = |advisor: LlmConfig| {
        super::advisor(&Config {
            llm: Some(advisor),
            ..Config::default()
        })
    };
    let live = |_: &str| false;
    let mut out = trouble("mqtt", all(schema::<MqttConfig>()), broker, live);
    out.extend(trouble("llm", all(schema::<LlmConfig>()), advisor, live));
    assert!(out.is_empty(), "{out:#?}");
}

#[test]
fn only_a_source_that_asks_for_a_place_changes_with_the_place() {
    let entry = |kind: &str, config: Value| -> SourceEntry {
        serde_json::from_value(json!({ "id": kind, "kind": kind, "config": config })).unwrap()
    };
    let nws = entry("nws", json!({ "user_agent": "" }));
    let lan = entry(
        "rest_poll",
        json!({ "url": "http://192.0.2.1/", "fields": [] }),
    );
    let mut here = Config::default();
    here.deployment.location.lat = 40.0;
    here.deployment.location.lon = -75.0;
    let mut there = here.clone();
    there.deployment.location.lat = 41.0;
    assert_ne!(source(&here, &nws), source(&there, &nws));
    assert_eq!(source(&here, &lan), source(&there, &lan));
    here.sources = vec![nws, lan];
    assert_eq!(sources(&here).len(), 2);
    here.deployment.location.lat = 0.0;
    here.deployment.location.lon = 0.0;
    here.sources[1].enabled = false;
    assert!(sources(&here).is_empty(), "nothing of these runs");
}
