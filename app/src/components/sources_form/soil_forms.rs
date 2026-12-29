// The two forms with soil probes in them: the topics of an MQTT broker, and the
// calibration of an Ecowitt gateway's soil channels.
//
// The names stored are the ones the engine reads: ha:<entity>, the soil
// "rh_pct" with a zone for MQTT, and SoilAdCalibration by channel. The helpers
// that filter Home Assistant's soil entities (filter_ha_soil, SoilEntity,
// has_ha_passthrough) are here too.

use leptos::prelude::*;

pub use super::mapping::SOIL_CHOICE;
use super::mapping::{
    reading_key, reading_name, readings, soil_name, ProbeZoneField, ReadingField, RowText, Rows,
    Scale, UnitFields,
};
use super::rain_reset::{RainReset, RainResetField};
use crate::components::ui::{Button, FormField, FormRow};
use crate::weather::rain_reset::is_rain_today;

// ===================================================================
// Pure logic: MQTT soil subscription round-trip
// ===================================================================

/// The `field` value a soil-moisture-percent MQTT subscription publishes when
/// it is NOT bound to a zone. There is no dedicated `soil_moisture`
/// WeatherField variant; an unbound soil reading routes through `rh_pct` (the
/// existing default the MQTT template uses), so the form defaults to it to stay
/// byte-identical. NOTE: when a subscription IS bound to a zone, the adapter
/// ignores this field and instead records a per-zone soil channel
/// (`soilmoisture_<zone_slug>`, see bus_recorder::zone_soil_key), so a
/// zone-bound soil probe never clobbers the global humidity field.
pub const DEFAULT_SOIL_FIELD: &str = "rh_pct";

/// What the "Reading" list shows for a row. Soil and humidity are both stored
/// as `rh_pct`; the zone makes the difference.
pub fn subscription_choice(row: &MqttSubRow) -> String {
    if row.soil {
        SOIL_CHOICE.to_string()
    } else {
        reading_key(&row.field)
    }
}

/// Apply a "Reading" choice to a row. A zone binding always records a soil
/// channel whatever the stored field says, so any other reading drops the
/// zone rather than turn, say, a temperature topic into a soil probe.
pub fn choose_subscription_field(row: &mut MqttSubRow, choice: &str) {
    row.scale = row.scale.moved(&subscription_choice(row), choice);
    if choice == SOIL_CHOICE {
        row.soil = true;
        row.field = DEFAULT_SOIL_FIELD.to_string();
    } else {
        row.soil = false;
        row.field = choice.to_string();
        row.zone_slug.clear();
    }
}

/// One MqttSubscription row, mirrored as plain Strings for two-way binding in
/// text inputs. Empty `json_path`/`zone_slug` serialize back to JSON null
/// (i.e. the `#[serde(default)]` Option<String> absent shape).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MqttSubRow {
    pub topic: String,
    pub field: String,
    pub json_path: String,
    pub zone_slug: String,
    pub scale: Scale,
    /// The row is a soil probe. Form state only, never serialized: a stored
    /// row is soil when it is `rh_pct` bound to a zone.
    pub soil: bool,
    /// When the gauge starts its daily total over. Only for rain today.
    pub reset: RainReset,
}

impl MqttSubRow {
    /// A blank soil-moisture subscription seed: soil field preselected,
    /// identity scale/offset, everything else for the user to fill.
    pub fn new_soil() -> Self {
        Self {
            field: DEFAULT_SOIL_FIELD.to_string(),
            soil: true,
            ..Self::default()
        }
    }
}

/// Parse an MqttSourceConfig JSON object's `subscriptions` array into rows.
/// Missing/empty array -> empty Vec. Unknown shapes are skipped, not errors,
/// so a partially hand-edited config never wedges the form.
pub fn parse_mqtt_subscriptions(config: &serde_json::Value) -> Vec<MqttSubRow> {
    config
        .get("subscriptions")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    let topic = s.get("topic")?.as_str()?.to_string();
                    let zone_slug = s
                        .get("zone_slug")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    Some(MqttSubRow {
                        topic,
                        field: s
                            .get("field")
                            .and_then(|v| v.as_str())
                            .unwrap_or(DEFAULT_SOIL_FIELD)
                            .to_string(),
                        json_path: s
                            .get("json_path")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        // A zone binding makes the row a soil probe whatever
                        // its stored field, the same rule the adapter applies.
                        soil: !zone_slug.trim().is_empty(),
                        zone_slug,
                        scale: Scale::read(s),
                        reset: RainReset::from_json(s, "resets_at"),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Serialize one row to the exact MqttSubscription JSON shape serde expects.
/// Blank `json_path`/`zone_slug` become JSON null (Option<String> = None);
/// `scale`/`offset` always present (they have serde defaults but emitting them
/// is harmless and keeps the round-trip stable).
fn mqtt_sub_to_json(row: &MqttSubRow) -> serde_json::Value {
    let opt = |s: &str| {
        let t = s.trim();
        if t.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(t.to_string())
        }
    };
    let mut json = serde_json::json!({
        "topic": row.topic.trim(),
        "field": row.field.trim(),
        "json_path": opt(&row.json_path),
        "zone_slug": opt(&row.zone_slug),
        "scale": row.scale.factor,
        "offset": row.scale.add,
    });
    row.reset.write(
        &mut json,
        "resets_at",
        !row.soil && is_rain_today(&row.field),
    );
    json
}

/// Write rows back into an MqttSourceConfig JSON object's `subscriptions` key,
/// preserving every other key (broker_host, port, auth, client_id). Rows with
/// a blank topic are dropped (the engine requires a topic, and validation
/// would reject them anyway).
pub fn apply_mqtt_subscriptions(config: &mut serde_json::Value, rows: &[MqttSubRow]) {
    if !config.is_object() {
        *config = serde_json::json!({});
    }
    let subs: Vec<serde_json::Value> = rows
        .iter()
        .filter(|r| !r.topic.trim().is_empty())
        .map(mqtt_sub_to_json)
        .collect();
    if let Some(obj) = config.as_object_mut() {
        obj.insert("subscriptions".into(), serde_json::Value::Array(subs));
    }
}

// ===================================================================
// Pure logic: Ecowitt per-channel soil AD calibration round-trip
// ===================================================================

/// One SoilAdCalibration row keyed by channel ("1".."N").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CalRow {
    pub channel: String,
    pub ad_dry: f64,
    pub ad_wet: f64,
}

/// Inline validation for a calibration row's AD endpoints. The poller maps
/// raw AD to 0-100% by interpolating between dry and wet, so equal endpoints
/// (including the default 0/0) are a divide-by-zero / nonsense calibration.
/// Returns the user-facing message, or None when the pair is usable.
pub fn calibration_error(ad_dry: f64, ad_wet: f64) -> Option<String> {
    if (ad_dry - ad_wet).abs() < f64::EPSILON {
        return Some("The two values must differ, or the channel is not saved.".to_string());
    }
    None
}

/// Parse EcowittGwPollConfig.soil_calibration (a map keyed by channel) into a
/// stable channel-sorted Vec. Non-numeric channels sort last but are kept so
/// nothing the user typed silently disappears.
pub fn parse_soil_calibration(config: &serde_json::Value) -> Vec<CalRow> {
    let mut rows: Vec<CalRow> = config
        .get("soil_calibration")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .map(|(ch, v)| CalRow {
                    channel: ch.clone(),
                    ad_dry: v.get("ad_dry").and_then(|x| x.as_f64()).unwrap_or(0.0),
                    ad_wet: v.get("ad_wet").and_then(|x| x.as_f64()).unwrap_or(0.0),
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(
        |a, b| match (a.channel.parse::<u32>(), b.channel.parse::<u32>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
            (Err(_), Err(_)) => a.channel.cmp(&b.channel),
        },
    );
    rows
}

/// Write calibration rows back into an EcowittGwPollConfig JSON object's
/// `soil_calibration` map, preserving host + poll_interval_s. Rows with a
/// blank channel are dropped. Rows whose AD endpoints fail `calibration_error`
/// (equal/zero endpoints = divide-by-zero) are ALSO dropped, so an invalid
/// in-progress calibration can never reach the persisted config; the inline
/// error tells the user why it isn't saved yet. The key is the channel string
/// verbatim, so a channel "1" maps to SoilAdCalibration for soil channel 1
/// exactly as the poller reads it.
pub fn apply_soil_calibration(config: &mut serde_json::Value, rows: &[CalRow]) {
    if !config.is_object() {
        *config = serde_json::json!({});
    }
    let mut map = serde_json::Map::new();
    for r in rows {
        let ch = r.channel.trim();
        if ch.is_empty() {
            continue;
        }
        // Exclude bad calibrations (equal/zero endpoints) like blank rows: a
        // divide-by-zero pair must never be serialized into config.
        if calibration_error(r.ad_dry, r.ad_wet).is_some() {
            continue;
        }
        map.insert(
            ch.to_string(),
            serde_json::json!({ "ad_dry": r.ad_dry, "ad_wet": r.ad_wet }),
        );
    }
    if let Some(obj) = config.as_object_mut() {
        obj.insert("soil_calibration".into(), serde_json::Value::Object(map));
    }
}

// ===================================================================
// Pure logic: HA soil-entity filtering
// ===================================================================

/// A pickable soil-moisture entity discovered from Home Assistant.
#[derive(Clone, Debug, PartialEq)]
pub struct SoilEntity {
    /// Canonical engine address, byte-identical to what a zone binds:
    /// `ha:<entity_id>`.
    pub id: String,
    pub label: String,
    pub current_pct: Option<f64>,
}

/// Filter the /api/v1/sensors/discovered grouped map down to HA soil-moisture
/// entities. The discovery endpoint already classifies by device_class
/// (`moisture` -> "soil") with a soil+moist name fallback, so the `soil` group
/// is the authoritative set; we additionally require an `ha:` id so native
/// `source:` channels (which the picker is NOT for) are excluded.
pub fn filter_ha_soil(discovered: &serde_json::Value) -> Vec<SoilEntity> {
    discovered
        .get("soil")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    let id = s.get("id")?.as_str()?.to_string();
                    if !id.starts_with("ha:") {
                        return None;
                    }
                    Some(SoilEntity {
                        label: s
                            .get("label")
                            .and_then(|v| v.as_str())
                            .unwrap_or(&id)
                            .to_string(),
                        current_pct: s.get("current_pct").and_then(|v| v.as_f64()),
                        id,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether the current config has at least one ha_passthrough source. The HA
/// picker needs an HA bridge to exist; when absent we show a hint instead of
/// an empty dropdown. `sources` is the config's sources array.
pub fn has_ha_passthrough(config: &serde_json::Value) -> bool {
    config
        .get("sources")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .any(|s| s.get("kind").and_then(|v| v.as_str()) == Some("ha_passthrough"))
        })
        .unwrap_or(false)
}

// ===================================================================
// Components
// ===================================================================

/// The topics of an MQTT broker, and what each one measures.
#[component]
pub fn MqttSoilSubscriptions(
    /// The source's configuration text.
    config_text: RwSignal<String>,
    /// The zones a soil probe can stand in, by id and name.
    zone_slugs: Memo<Vec<(String, String)>>,
) -> impl IntoView {
    let rows = Rows::new(
        config_text,
        parse_mqtt_subscriptions,
        apply_mqtt_subscriptions,
    );
    view! {
        <p class="form-part__intro">
            "One entry for each topic. When its message holds more than the number, name the path to it: "
            <code>"soil_moisture"</code>
            ", or "
            <code>"sensors.0.value"</code>
            " for the first of a list."
        </p>
        <For each=move || rows.numbers() key=|number| *number let:number>
            {
                let row = rows.row(number);
                let set = move |change: fn(&mut MqttSubRow, String)| {
                    Callback::new(move |v: String| rows.change(number, move |row| change(row, v)))
                };
                let reading = Signal::derive(move || row.with(subscription_choice));
                let soil = Memo::new(move |_| row.with(|r| r.soil));
                let rain = Memo::new(move |_| row.with(|r| !r.soil && is_rain_today(&r.field)));
                let name = Signal::derive(move || row.with(|r| match r.soil {
                    true => zone_slugs.with(|zones| soil_name(&r.zone_slug, zones)),
                    false => reading_name(&r.field),
                }));
                view! {
                    <FormRow name=name on_remove=Callback::new(move |_| rows.remove(number))>
                        <ReadingField
                            value=reading
                            options=readings(true)
                            on_change=set(|row, v| choose_subscription_field(row, &v))
                        />
                        <Show when=move || soil.get()>
                            <ProbeZoneField
                                value=Signal::derive(move || row.with(|r| r.zone_slug.clone()))
                                zone_slugs=zone_slugs
                                problem=Signal::derive(move || row.with(|r| {
                                    (r.zone_slug.trim().is_empty() && !r.topic.trim().is_empty()).then(|| {
                                        "Choose the zone this probe stands in. Without one it counts as the humidity of the air."
                                            .to_string()
                                    })
                                }))
                                on_change=set(|row, v| row.zone_slug = v)
                            />
                        </Show>
                        <RowText
                            label="Topic"
                            placeholder="zigbee2mqtt/garden_soil"
                            value=Signal::derive(move || row.with(|r| r.topic.clone()))
                            needed=Signal::derive(move || row.with(|r| {
                                !r.zone_slug.trim().is_empty() || !r.json_path.trim().is_empty()
                            }))
                            on_input=set(|row, v| row.topic = v)
                        />
                        <RowText
                            label="Path to the number (optional)"
                            placeholder="soil_moisture"
                            value=Signal::derive(move || row.with(|r| r.json_path.clone()))
                            on_input=set(|row, v| row.json_path = v)
                        />
                        <UnitFields
                            reading=reading
                            scale=Signal::derive(move || row.with(|r| r.scale.clone()))
                            on_change=Callback::new(move |scale| rows.change(number, move |row| row.scale = scale))
                        />
                        <Show when=move || rain.get()>
                            <RainResetField
                                value=Signal::derive(move || row.with(|r| r.reset.clone()))
                                on_change=Callback::new(move |reset| rows.change(number, move |row| row.reset = reset))
                            />
                        </Show>
                    </FormRow>
                }
            }
        </For>
        <Button variant="secondary" on_click=Callback::new(move |_| rows.add(MqttSubRow::new_soil()))>
            "+ Add a topic"
        </Button>
    }
}

/// What an Ecowitt probe reports in dry air and in water. With both, LocalSky
/// works out the percentage from the raw value instead of taking the gateway's.
#[component]
pub fn EcowittSoilCalibration(config_text: RwSignal<String>) -> impl IntoView {
    let rows = Rows::new(config_text, parse_soil_calibration, apply_soil_calibration);
    let add = move |_| {
        rows.add(CalRow {
            channel: (rows.how_many() + 1).to_string(),
            ..CalRow::default()
        });
    };
    view! {
        <p class="form-part__intro">
            "Only for a probe whose percentage looks wrong. Note its raw value on the Sensors page twice: dry in the air, then standing in water. LocalSky works out the percentage in between."
        </p>
        <For each=move || rows.numbers() key=|number| *number let:number>
            {
                let row = rows.row(number);
                let name = Signal::derive(move || row.with(|r| match r.channel.trim() {
                    "" => "Soil channel".to_string(),
                    channel => format!("Soil channel {channel}"),
                }));
                let raw = move |label: &'static str, read: fn(&CalRow) -> f64, write: fn(&mut CalRow, f64)| {
                    view! {
                        <FormField
                            label=label
                            error=Signal::derive(move || row.with(|r| calibration_error(r.ad_dry, r.ad_wet)
                                .filter(|_| r.ad_dry != 0.0 || r.ad_wet != 0.0)))
                        >
                            <input
                                type="number"
                                class="ui-input"
                                step="any"
                                prop:value=move || row.with(read).to_string()
                                on:input=move |ev| {
                                    if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                                        rows.change(number, move |row| write(row, v));
                                    }
                                }
                            />
                        </FormField>
                    }
                };
                view! {
                    <FormRow name=name on_remove=Callback::new(move |_| rows.remove(number))>
                        <RowText
                            label="Channel"
                            placeholder="1"
                            value=Signal::derive(move || row.with(|r| r.channel.clone()))
                            needed=Signal::derive(move || row.with(|r| r.ad_dry != 0.0 || r.ad_wet != 0.0))
                            on_input=Callback::new(move |v: String| rows.change(number, move |row| row.channel = v))
                        />
                        {raw("Raw value, dry", |r| r.ad_dry, |r, v| r.ad_dry = v)}
                        {raw("Raw value, in water", |r| r.ad_wet, |r, v| r.ad_wet = v)}
                    </FormRow>
                }
            }
        </For>
        <Button variant="secondary" on_click=Callback::new(add)>
            "+ Add a channel"
        </Button>
    }
}

// ===================================================================
// Tests (pure logic only)
// ===================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mqtt_subscriptions_round_trip_preserves_broker_keys() {
        let cfg: serde_json::Value = serde_json::from_str(
            r#"{
                "broker_host": "broker.local",
                "broker_port": 1883,
                "username": "u",
                "password": "p",
                "client_id": "cid",
                "subscriptions": [
                    {"topic": "z2m/soil", "field": "rh_pct", "json_path": "moisture",
                     "zone_slug": "back_yard", "scale": 1.0, "offset": 0.0}
                ]
            }"#,
        )
        .unwrap();

        let rows = parse_mqtt_subscriptions(&cfg);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].topic, "z2m/soil");
        assert_eq!(rows[0].field, "rh_pct");
        assert_eq!(rows[0].json_path, "moisture");
        assert_eq!(rows[0].zone_slug, "back_yard");

        let mut out = cfg.clone();
        apply_mqtt_subscriptions(&mut out, &rows);
        // Broker/auth keys survive the round-trip untouched.
        assert_eq!(out["broker_host"], "broker.local");
        assert_eq!(out["broker_port"], 1883);
        assert_eq!(out["username"], "u");
        assert_eq!(out["client_id"], "cid");
        // The subscription survives with identical fields.
        let s = &out["subscriptions"][0];
        assert_eq!(s["topic"], "z2m/soil");
        assert_eq!(s["field"], "rh_pct");
        assert_eq!(s["json_path"], "moisture");
        assert_eq!(s["zone_slug"], "back_yard");
        assert_eq!(s["scale"], 1.0);
        assert_eq!(s["offset"], 0.0);
    }

    #[test]
    fn mqtt_blank_optional_fields_serialize_to_null() {
        let mut cfg = serde_json::json!({ "broker_host": "b" });
        let mut row = MqttSubRow::new_soil();
        row.topic = "esp/soil".into();
        // json_path + zone_slug left blank.
        apply_mqtt_subscriptions(&mut cfg, &[row]);
        let s = &cfg["subscriptions"][0];
        assert_eq!(s["topic"], "esp/soil");
        assert_eq!(s["field"], DEFAULT_SOIL_FIELD);
        assert!(s["json_path"].is_null());
        assert!(s["zone_slug"].is_null());
    }

    #[test]
    fn mqtt_blank_topic_rows_are_dropped() {
        let mut cfg = serde_json::json!({});
        let blank = MqttSubRow::new_soil(); // empty topic
        let mut real = MqttSubRow::new_soil();
        real.topic = "ok/topic".into();
        apply_mqtt_subscriptions(&mut cfg, &[blank, real]);
        let arr = cfg["subscriptions"].as_array().unwrap();
        assert_eq!(arr.len(), 1, "blank-topic row dropped");
        assert_eq!(arr[0]["topic"], "ok/topic");
    }

    #[test]
    fn new_soil_subscription_defaults_to_soil_field_and_identity_transform() {
        let r = MqttSubRow::new_soil();
        assert_eq!(r.field, "rh_pct");
        assert_eq!(r.scale, Scale::default());
    }

    /// An MQTT weather station can map every reading the webhook and REST
    /// forms offer, and each stored value selects exactly one option.
    #[test]
    fn mqtt_offers_every_weather_reading_once() {
        let offered: Vec<String> = readings(true).into_iter().map(|o| o.value).collect();
        for (value, _) in super::super::field_map_forms::WEATHER_FIELD_OPTIONS {
            assert!(
                offered.iter().any(|v| v == value),
                "{value} is not offered for MQTT"
            );
        }
        for value in [
            "air_temp_f",
            "rh_pct",
            "pressure_in_hg",
            "dew_point_f",
            "uv_index",
        ] {
            assert_eq!(
                offered.iter().filter(|v| *v == value).count(),
                1,
                "{value} must appear exactly once"
            );
        }
    }

    /// A zone binding always records soil, so choosing any other reading
    /// must drop it; choosing soil keeps it.
    #[test]
    fn a_weather_reading_drops_the_zone_binding() {
        let mut row = MqttSubRow::new_soil();
        row.zone_slug = "back_yard".into();
        choose_subscription_field(&mut row, SOIL_CHOICE);
        assert_eq!(row.zone_slug, "back_yard");
        assert_eq!(row.field, DEFAULT_SOIL_FIELD);
        choose_subscription_field(&mut row, "air_temp_f");
        assert_eq!(row.field, "air_temp_f");
        assert!(row.zone_slug.is_empty());
        assert!(!row.soil);
    }

    /// Humidity has its own entry. Soil and humidity both store `rh_pct`, so a
    /// stored row shows as soil only when a zone binds it, and each row
    /// selects exactly one entry.
    #[test]
    fn humidity_and_soil_are_separate_entries_over_the_same_field() {
        let cfg = serde_json::json!({ "subscriptions": [
            { "topic": "g/rh", "field": "rh_pct" },
            { "topic": "soil/1", "field": "rh_pct", "zone_slug": "bed" }
        ]});
        let rows = parse_mqtt_subscriptions(&cfg);
        assert_eq!(subscription_choice(&rows[0]), "rh_pct");
        assert_eq!(subscription_choice(&rows[1]), SOIL_CHOICE);
        assert_eq!(reading_name("rh_pct"), "Humidity");
        // Choosing Humidity on a soil row drops its zone, and the stored
        // field stays the one the adapter reads as humidity.
        let mut row = rows[1].clone();
        choose_subscription_field(&mut row, "rh_pct");
        assert_eq!(row.field, "rh_pct");
        assert!(row.zone_slug.is_empty());
        assert_eq!(subscription_choice(&row), "rh_pct");
        // A new row starts as soil.
        assert_eq!(subscription_choice(&MqttSubRow::new_soil()), SOIL_CHOICE);
    }

    #[test]
    fn soil_calibration_round_trip_and_channel_sort() {
        let cfg: serde_json::Value = serde_json::from_str(
            r#"{
                "host": "192.0.2.50",
                "poll_interval_s": 30,
                "soil_calibration": {
                    "2": {"ad_dry": 80.0, "ad_wet": 30.0},
                    "1": {"ad_dry": 100.0, "ad_wet": 40.0}
                }
            }"#,
        )
        .unwrap();

        let rows = parse_soil_calibration(&cfg);
        // Sorted by numeric channel: 1 then 2.
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].channel, "1");
        assert_eq!(rows[0].ad_dry, 100.0);
        assert_eq!(rows[0].ad_wet, 40.0);
        assert_eq!(rows[1].channel, "2");

        let mut out = cfg.clone();
        apply_soil_calibration(&mut out, &rows);
        // host + poll survive.
        assert_eq!(out["host"], "192.0.2.50");
        assert_eq!(out["poll_interval_s"], 30);
        // calibration keyed by channel string, byte-identical to schema.
        assert_eq!(out["soil_calibration"]["1"]["ad_dry"], 100.0);
        assert_eq!(out["soil_calibration"]["1"]["ad_wet"], 40.0);
        assert_eq!(out["soil_calibration"]["2"]["ad_dry"], 80.0);
    }

    #[test]
    fn calibration_error_flags_equal_or_zero_endpoints() {
        // Default both-zero row is invalid (divide-by-zero).
        assert_eq!(
            calibration_error(0.0, 0.0).as_deref(),
            Some("The two values must differ, or the channel is not saved.")
        );
        // Equal nonzero endpoints are also invalid.
        assert!(calibration_error(50.0, 50.0).is_some());
        // A real dry/wet spread is valid.
        assert!(calibration_error(100.0, 40.0).is_none());
        assert!(calibration_error(40.0, 100.0).is_none());
    }

    #[test]
    fn soil_calibration_invalid_endpoints_excluded_from_output() {
        // A row whose AD endpoints are equal (divide-by-zero, incl. the 0/0
        // default) must never reach the persisted config, just like a blank
        // channel. The inline calibration_error still tells the user why.
        let mut cfg = serde_json::json!({ "host": "h" });
        let rows = vec![
            // Invalid: equal endpoints.
            CalRow {
                channel: "1".into(),
                ad_dry: 50.0,
                ad_wet: 50.0,
            },
            // Invalid: the 0/0 default (e.g. a freshly added blank channel).
            CalRow {
                channel: "2".into(),
                ad_dry: 0.0,
                ad_wet: 0.0,
            },
            // Valid: a real dry/wet spread.
            CalRow {
                channel: "3".into(),
                ad_dry: 100.0,
                ad_wet: 40.0,
            },
        ];
        apply_soil_calibration(&mut cfg, &rows);
        let map = cfg["soil_calibration"].as_object().unwrap();
        // Only the valid channel survives; bad calibrations are dropped.
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("3"));
        assert!(!map.contains_key("1"));
        assert!(!map.contains_key("2"));
        assert_eq!(cfg["soil_calibration"]["3"]["ad_dry"], 100.0);
    }

    #[test]
    fn soil_calibration_blank_channel_dropped() {
        let mut cfg = serde_json::json!({ "host": "h" });
        let rows = vec![
            CalRow {
                channel: "".into(),
                ad_dry: 1.0,
                ad_wet: 2.0,
            },
            CalRow {
                channel: "1".into(),
                ad_dry: 100.0,
                ad_wet: 40.0,
            },
        ];
        apply_soil_calibration(&mut cfg, &rows);
        let map = cfg["soil_calibration"].as_object().unwrap();
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("1"));
        assert_eq!(cfg["host"], "h");
    }

    #[test]
    fn filter_ha_soil_keeps_only_ha_soil_entities() {
        let discovered: serde_json::Value = serde_json::from_str(
            r#"{
                "soil": [
                    {"id": "ha:sensor.back_soil_moisture", "label": "Back soil (HA)", "current_pct": 42.0},
                    {"id": "source:ecowitt_gw:soilmoisture1", "label": "ecowitt · Soil ch1", "current_pct": 55.0}
                ],
                "temperature": [
                    {"id": "ha:sensor.outdoor_temp", "label": "Outdoor (HA)", "current_pct": 70.0}
                ]
            }"#,
        )
        .unwrap();

        let soil = filter_ha_soil(&discovered);
        // Only the ha: soil entity, not the native source: channel, not the temp.
        assert_eq!(soil.len(), 1);
        assert_eq!(soil[0].id, "ha:sensor.back_soil_moisture");
        assert_eq!(soil[0].current_pct, Some(42.0));
    }

    #[test]
    fn filter_ha_soil_empty_when_no_soil_group() {
        let discovered = serde_json::json!({ "temperature": [] });
        assert!(filter_ha_soil(&discovered).is_empty());
    }

    #[test]
    fn has_ha_passthrough_detects_bridge() {
        let with = serde_json::json!({
            "sources": [
                {"id": "x", "kind": "mqtt", "config": {}},
                {"id": "ha", "kind": "ha_passthrough", "config": {}}
            ]
        });
        let without = serde_json::json!({
            "sources": [ {"id": "x", "kind": "mqtt", "config": {}} ]
        });
        assert!(has_ha_passthrough(&with));
        assert!(!has_ha_passthrough(&without));
        assert!(!has_ha_passthrough(&serde_json::json!({})));
    }
}
