// The forms that say which value of a source is which reading: a path into the
// message of a webhook or a web address, a device of a YoLink or Tuya account,
// an entity of Home Assistant. MQTT topics are in soil_forms.rs, the fields the
// forms share in mapping.rs.

use leptos::prelude::*;

use super::mapping::{
    reading_key, reading_name, readings, soil_name, ProbeZoneField, ReadingField, RowText, Rows,
    Scale, UnitFields, SOIL_CHOICE,
};
use super::rain_reset::{RainReset, RainResetField};
use crate::components::ui::{Button, FormRow, Opt};
use crate::weather::rain_reset::is_rain_today;

/// (WeatherField value, name) pairs for the "Reading" list. Every value parses
/// via mqtt_subscribe::parse_weather_field, so the adapter ingests it (enforced
/// by a unit test). The unit a device reports in is a field of its own.
pub const WEATHER_FIELD_OPTIONS: &[(&str, &str)] = &[
    ("air_temp_f", "Air temperature"),
    ("rh_pct", "Humidity"),
    ("dew_point_f", "Dew point"),
    ("wind_mph", "Wind"),
    ("wind_gust_mph", "Wind gusts"),
    ("wind_bearing_deg", "Wind direction"),
    ("pressure_in_hg", "Air pressure"),
    ("solar_w_m2", "Sunlight"),
    ("illuminance", "Brightness"),
    ("uv_index", "UV index"),
    ("rain_today_in", "Rain today"),
    ("rain_intensity_in_hr", "Rain rate"),
    ("lightning_count", "Lightning strikes"),
    ("lightning_distance_mi", "Distance to lightning"),
    ("et0_today", "Evaporation, the whole day (ET₀)"),
    ("flow_gpm", "Water flow"),
    ("flow_total_gal_today", "Water used today"),
    ("leaf_wetness_pct", "Leaf wetness"),
];

/// Default reading for a freshly-added mapping row.
pub const DEFAULT_FIELD: &str = "air_temp_f";

/// One HttpWebhookField row, mirrored as Strings for two-way text-input binding.
/// Empty `json_path`/`zone_slug` serialize back to JSON null (the
/// `Option<String>` absent shape).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldMapRow {
    pub field: String,
    pub json_path: String,
    pub zone_slug: String,
    pub scale: Scale,
    /// The row is a soil probe. Never stored: a stored row is one when it has
    /// a zone.
    pub soil: bool,
    /// When the gauge starts its daily total over. Only for rain today.
    pub reset: RainReset,
}

impl FieldMapRow {
    /// A row bound to a zone is a soil probe, whatever its field says.
    fn is_rain_today(&self) -> bool {
        self.zone_slug.trim().is_empty() && is_rain_today(&self.field)
    }

    /// A blank mapping seed: air temperature preselected, identity transform.
    pub fn new_default() -> Self {
        Self {
            field: DEFAULT_FIELD.to_string(),
            ..Self::default()
        }
    }

    fn choice(&self) -> String {
        shown_reading(&self.field, self.soil)
    }

    fn choose(&mut self, reading: &str) {
        self.scale = self.scale.moved(&self.choice(), reading);
        choose_reading(
            reading,
            &mut self.field,
            &mut self.zone_slug,
            &mut self.soil,
        );
    }
}

/// What the "Reading" list shows for a row.
fn shown_reading(field: &str, soil: bool) -> String {
    if soil {
        SOIL_CHOICE.to_string()
    } else {
        reading_key(field)
    }
}

/// Take a choice of the "Reading" list into a row. A row with a zone is a soil
/// probe whatever its field says, so a weather reading drops the zone, and a
/// probe that has no zone yet is no reading at all.
fn choose_reading(reading: &str, field: &mut String, zone: &mut String, soil: &mut bool) {
    *soil = reading == SOIL_CHOICE;
    if *soil {
        field.clear();
    } else {
        *field = reading.to_string();
        zone.clear();
    }
}

const NO_ZONE: &str = "Choose the zone this probe stands in.";

/// Parse an HttpWebhookConfig / RestPollConfig JSON object's `fields` array into
/// rows. Missing/empty array -> empty Vec; unknown shapes are skipped, not
/// errors, so a partially hand-edited config never wedges the form.
pub fn parse_field_map(config: &serde_json::Value) -> Vec<FieldMapRow> {
    config
        .get("fields")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|s| FieldMapRow {
                    reset: RainReset::from_json(s, "resets_at"),
                    field: s
                        .get("field")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    json_path: s
                        .get("json_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    zone_slug: zone_of(s),
                    soil: !zone_of(s).trim().is_empty(),
                    scale: Scale::read(s),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn zone_of(mapping: &serde_json::Value) -> String {
    mapping
        .get("zone_slug")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

/// Serialize one row to the exact HttpWebhookField JSON shape. Blank
/// `json_path`/`zone_slug` become JSON null (Option<String> = None).
fn field_map_to_json(row: &FieldMapRow) -> serde_json::Value {
    let opt = |s: &str| {
        let t = s.trim();
        if t.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(t.to_string())
        }
    };
    let mut json = serde_json::json!({
        "field": row.field.trim(),
        "json_path": opt(&row.json_path),
        "zone_slug": opt(&row.zone_slug),
        "scale": row.scale.factor,
        "offset": row.scale.add,
    });
    row.reset.write(&mut json, "resets_at", row.is_rain_today());
    json
}

/// Write rows back into the config's `fields` key, preserving every other key
/// (url, method, headers, body, ...). A row is dropped when it maps NOTHING:
/// no weather field AND no zone (the adapter would ignore it anyway).
pub fn apply_field_map(config: &mut serde_json::Value, rows: &[FieldMapRow]) {
    if !config.is_object() {
        *config = serde_json::json!({});
    }
    let fields: Vec<serde_json::Value> = rows
        .iter()
        .filter(|r| !r.field.trim().is_empty() || !r.zone_slug.trim().is_empty())
        .map(field_map_to_json)
        .collect();
    if let Some(obj) = config.as_object_mut() {
        obj.insert("fields".into(), serde_json::Value::Array(fields));
    }
}

/// The readings of a webhook and of a web address: where each number stands in
/// the message, and what it is.
#[component]
pub fn WeatherFieldMapEditor(
    /// The source's configuration text.
    config_text: RwSignal<String>,
    /// The zones a soil probe can stand in, by id and name.
    zone_slugs: Memo<Vec<(String, String)>>,
) -> impl IntoView {
    let rows = Rows::new(config_text, parse_field_map, apply_field_map);
    view! {
        <p class="form-part__intro">
            "One entry for each number in the message. A path names the way to it: "
            <code>"current.temp_f"</code>
            ", or "
            <code>"stations.0.temp"</code>
            " for the first of a list."
        </p>
        <For each=move || rows.numbers() key=|number| *number let:number>
            {
                let row = rows.row(number);
                let set = move |change: fn(&mut FieldMapRow, String)| {
                    Callback::new(move |v: String| rows.change(number, move |row| change(row, v)))
                };
                let reading = Signal::derive(move || row.with(FieldMapRow::choice));
                let soil = Memo::new(move |_| row.with(|r| r.soil));
                let rain = Memo::new(move |_| row.with(FieldMapRow::is_rain_today));
                let name = Signal::derive(move || row.with(|r| match r.soil {
                    true => zone_slugs.with(|zones| soil_name(&r.zone_slug, zones)),
                    false => reading_name(&r.field),
                }));
                view! {
                    <FormRow name=name on_remove=Callback::new(move |_| rows.remove(number))>
                        <ReadingField
                            value=reading
                            options=readings(true)
                            on_change=set(|row, v| row.choose(&v))
                        />
                        <RowText
                            label="Path to the number"
                            placeholder="current.temp_f"
                            value=Signal::derive(move || row.with(|r| r.json_path.clone()))
                            on_input=set(|row, v| row.json_path = v)
                        />
                        <Show when=move || soil.get()>
                            <ProbeZoneField
                                value=Signal::derive(move || row.with(|r| r.zone_slug.clone()))
                                zone_slugs=zone_slugs
                                problem=Signal::derive(move || row.with(|r| {
                                    (r.zone_slug.trim().is_empty() && !r.json_path.trim().is_empty())
                                        .then(|| NO_ZONE.to_string())
                                }))
                                on_change=set(|row, v| row.zone_slug = v)
                            />
                        </Show>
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
        <Button variant="secondary" on_click=Callback::new(move |_| rows.add(FieldMapRow::new_default()))>
            "+ Add a reading"
        </Button>
    }
}

// ===================================================================
// Group B: device-based maps (YoLink + Tuya), array `device_field_map`
// ===================================================================
//
// YoLink and Tuya share a per-device mapping shape: (WeatherField | zone) <-
// (device_id + a path into that device's state) + scale/offset. The path column
// differs by vendor: YoLink has a device_type plus a state path, Tuya a single
// status code (DP). One row struct carries both; parse and apply branch on
// `kind`.

/// One device_field_map row for YoLink/Tuya, mirrored as Strings for binding.
/// `device_type` is YoLink-only; `path` is the YoLink state path or the Tuya
/// status code depending on kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceFieldRow {
    pub field: String,
    pub zone_slug: String,
    pub device_id: String,
    pub device_type: String,
    pub path: String,
    pub scale: Scale,
    /// The row is a soil probe. Never stored, as in `FieldMapRow`.
    pub soil: bool,
}

impl DeviceFieldRow {
    pub fn new_default() -> Self {
        Self {
            field: DEFAULT_FIELD.to_string(),
            ..Self::default()
        }
    }

    fn choice(&self) -> String {
        shown_reading(&self.field, self.soil)
    }

    fn choose(&mut self, reading: &str) {
        self.scale = self.scale.moved(&self.choice(), reading);
        choose_reading(
            reading,
            &mut self.field,
            &mut self.zone_slug,
            &mut self.soil,
        );
    }

    /// A device is named and what else it needs is not. Such a row is not
    /// stored, so the form says it.
    fn needs_path(&self) -> bool {
        !self.device_id.trim().is_empty() && self.path.trim().is_empty()
    }
}

/// Parse a YolinkConfig / TuyaCloudConfig JSON object's `device_field_map` array
/// into rows. `kind` is "yolink" or "tuya"; the path column reads from
/// `state_path` (YoLink) or `status_code` (Tuya).
pub fn parse_device_field_map(config: &serde_json::Value, kind: &str) -> Vec<DeviceFieldRow> {
    let path_key = if kind == "tuya_cloud" {
        "status_code"
    } else {
        "state_path"
    };
    config
        .get("device_field_map")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|s| DeviceFieldRow {
                    field: s
                        .get("field")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    zone_slug: zone_of(s),
                    soil: !zone_of(s).trim().is_empty(),
                    device_id: s
                        .get("device_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    device_type: s
                        .get("device_type")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    path: s
                        .get(path_key)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    scale: Scale::read(s),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Write rows back into `device_field_map`, preserving credentials/base_url. A
/// row is dropped unless it has a device_id, a path, and either a field or a
/// zone (the schema requires device_id + path, and a target-less row is inert).
pub fn apply_device_field_map(config: &mut serde_json::Value, rows: &[DeviceFieldRow], kind: &str) {
    if !config.is_object() {
        *config = serde_json::json!({});
    }
    let is_tuya = kind == "tuya_cloud";
    let opt = |s: &str| {
        let t = s.trim();
        if t.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(t.to_string())
        }
    };
    let maps: Vec<serde_json::Value> = rows
        .iter()
        .filter(|r| {
            !r.device_id.trim().is_empty()
                && !r.path.trim().is_empty()
                && (!r.field.trim().is_empty() || !r.zone_slug.trim().is_empty())
        })
        .map(|r| {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "field".into(),
                serde_json::Value::String(r.field.trim().into()),
            );
            obj.insert("zone_slug".into(), opt(&r.zone_slug));
            obj.insert(
                "device_id".into(),
                serde_json::Value::String(r.device_id.trim().into()),
            );
            if is_tuya {
                obj.insert(
                    "status_code".into(),
                    serde_json::Value::String(r.path.trim().into()),
                );
            } else {
                obj.insert(
                    "device_type".into(),
                    serde_json::Value::String(r.device_type.trim().into()),
                );
                obj.insert(
                    "state_path".into(),
                    serde_json::Value::String(r.path.trim().into()),
                );
            }
            obj.insert("scale".into(), serde_json::json!(r.scale.factor));
            obj.insert("offset".into(), serde_json::json!(r.scale.add));
            serde_json::Value::Object(obj)
        })
        .collect();
    if let Some(obj) = config.as_object_mut() {
        obj.insert("device_field_map".into(), serde_json::Value::Array(maps));
    }
}

/// The readings of a YoLink or Tuya account: which device measures what.
#[component]
pub fn DeviceFieldMapEditor(
    config_text: RwSignal<String>,
    zone_slugs: Memo<Vec<(String, String)>>,
    /// "yolink" or "tuya_cloud"
    #[prop(into)]
    kind: String,
) -> impl IntoView {
    let tuya = kind == "tuya_cloud";
    let rows = if tuya {
        Rows::new(
            config_text,
            |config| parse_device_field_map(config, "tuya_cloud"),
            |config, rows| apply_device_field_map(config, rows, "tuya_cloud"),
        )
    } else {
        Rows::new(
            config_text,
            |config| parse_device_field_map(config, "yolink"),
            |config, rows| apply_device_field_map(config, rows, "yolink"),
        )
    };
    let (intro, path_label, path_example) = if tuya {
        (
            "One entry for each value of a device. The ID and the status codes are in your Tuya project, under Devices.",
            "Status code",
            "temp_current",
        )
    } else {
        (
            "One entry for each value of a device. YoLink lists the IDs and types of your devices in its answer to Home.getDeviceList.",
            "Name of the value",
            "temperature",
        )
    };
    view! {
        <p class="form-part__intro">{intro}</p>
        <For each=move || rows.numbers() key=|number| *number let:number>
            {
                let row = rows.row(number);
                let set = move |change: fn(&mut DeviceFieldRow, String)| {
                    Callback::new(move |v: String| rows.change(number, move |row| change(row, v)))
                };
                let reading = Signal::derive(move || row.with(DeviceFieldRow::choice));
                let soil = Memo::new(move |_| row.with(|r| r.soil));
                let name = Signal::derive(move || row.with(|r| match r.soil {
                    true => zone_slugs.with(|zones| soil_name(&r.zone_slug, zones)),
                    false => reading_name(&r.field),
                }));
                view! {
                    <FormRow name=name on_remove=Callback::new(move |_| rows.remove(number))>
                        <ReadingField
                            value=reading
                            options=readings(true)
                            on_change=set(|row, v| row.choose(&v))
                        />
                        <Show when=move || soil.get()>
                            <ProbeZoneField
                                value=Signal::derive(move || row.with(|r| r.zone_slug.clone()))
                                zone_slugs=zone_slugs
                                problem=Signal::derive(move || row.with(|r| {
                                    (r.zone_slug.trim().is_empty() && !r.device_id.trim().is_empty())
                                        .then(|| NO_ZONE.to_string())
                                }))
                                on_change=set(|row, v| row.zone_slug = v)
                            />
                        </Show>
                        <RowText
                            label="Device ID"
                            placeholder="d88b4c0100012345"
                            value=Signal::derive(move || row.with(|r| r.device_id.clone()))
                            needed=Signal::derive(move || row.with(|r| {
                                [&r.path, &r.device_type, &r.zone_slug].iter().any(|text| !text.trim().is_empty())
                            }))
                            on_input=set(|row, v| row.device_id = v)
                        />
                        {(!tuya).then(|| view! {
                            <RowText
                                label="Device type"
                                placeholder="THSensor"
                                value=Signal::derive(move || row.with(|r| r.device_type.clone()))
                                on_input=set(|row, v| row.device_type = v)
                            />
                        })}
                        <RowText
                            label=path_label
                            placeholder=path_example
                            value=Signal::derive(move || row.with(|r| r.path.clone()))
                            needed=Signal::derive(move || row.with(DeviceFieldRow::needs_path))
                            on_input=set(|row, v| row.path = v)
                        />
                        <UnitFields
                            reading=reading
                            scale=Signal::derive(move || row.with(|r| r.scale.clone()))
                            on_change=Callback::new(move |scale| rows.change(number, move |row| row.scale = scale))
                        />
                    </FormRow>
                }
            }
        </For>
        <Button variant="secondary" on_click=Callback::new(move |_| rows.add(DeviceFieldRow::new_default()))>
            "+ Add a reading"
        </Button>
    }
}

// ===================================================================
// Group C: HA passthrough field_map (map of WeatherField -> HA entity_id)
// ===================================================================
//
// HaPassthroughConfig.field_map is a BTreeMap<WeatherField name, entity_id>:
// each reading is fed by exactly one HA entity. (soil_zone_map -- per-zone soil
// entities -- is bound in the zone editor, not here.) The entity_id is a free
// text input rather than a dropdown so the editor works on every surface
// regardless of whether HA discovery has loaded.

/// One field_map entry as editable strings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HaFieldRow {
    pub field: String,
    pub entity_id: String,
    /// When the entity starts its daily total over. Only for rain today;
    /// stored once per source, as `rain_resets_at`.
    pub reset: RainReset,
}

/// Parse HaPassthroughConfig.field_map (an object) into stable field-sorted rows.
pub fn parse_ha_field_map(config: &serde_json::Value) -> Vec<HaFieldRow> {
    let mut rows: Vec<HaFieldRow> = config
        .get("field_map")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .map(|(field, ent)| HaFieldRow {
                    reset: if is_rain_today(field) {
                        RainReset::from_json(config, "rain_resets_at")
                    } else {
                        RainReset::default()
                    },
                    field: field.clone(),
                    entity_id: ent.as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    rows.sort_by(|a, b| a.field.cmp(&b.field));
    rows
}

/// Write rows back into `field_map`, preserving base_url, bearer_token, and
/// soil_zone_map. Rows with an empty field or entity are dropped; a duplicate
/// field keeps the last (BTreeMap semantics).
pub fn apply_ha_field_map(config: &mut serde_json::Value, rows: &[HaFieldRow]) {
    if !config.is_object() {
        *config = serde_json::json!({});
    }
    let mut map = serde_json::Map::new();
    for r in rows {
        let field = r.field.trim();
        let ent = r.entity_id.trim();
        if field.is_empty() || ent.is_empty() {
            continue;
        }
        map.insert(
            field.to_string(),
            serde_json::Value::String(ent.to_string()),
        );
    }
    if let Some(obj) = config.as_object_mut() {
        obj.insert("field_map".into(), serde_json::Value::Object(map));
    }
    let rain = rows
        .iter()
        .rev()
        .find(|r| is_rain_today(&r.field) && !r.entity_id.trim().is_empty());
    rain.map(|r| r.reset.clone())
        .unwrap_or_default()
        .write(config, "rain_resets_at", true);
}

/// The entity of Home Assistant behind each reading. Its unit comes with it.
#[component]
pub fn HaFieldMapEditor(config_text: RwSignal<String>) -> impl IntoView {
    let rows = Rows::new(config_text, parse_ha_field_map, apply_ha_field_map);
    let options = || {
        let mut all = readings(false);
        all.push(Opt::new("RainLastMinIn", "Rain last minute"));
        all
    };
    view! {
        <p class="form-part__intro">
            "The entity behind each reading. Its ID is in Home Assistant under Settings, Devices, Entities. Take the original sensor, not one that LocalSky sends to Home Assistant."
        </p>
        <p class="form-part__intro">
            "The rain sensor of WeatherFlow in Home Assistant is Rain last minute: LocalSky adds it up. Rain today is for a total of the day. "
            <a href=crate::docs::doc_url("migrating-from-ha#keeping-weatherflow-in-home-assistant")>"WeatherFlow setup guide"</a>
        </p>
        <For each=move || rows.numbers() key=|number| *number let:number>
            {
                let row = rows.row(number);
                let set = move |change: fn(&mut HaFieldRow, String)| {
                    Callback::new(move |v: String| rows.change(number, move |row| change(row, v)))
                };
                let rain = Memo::new(move |_| row.with(|r| is_rain_today(&r.field)));
                let name = Signal::derive(move || row.with(|r| match r.field.as_str() {
                    "RainLastMinIn" => "Rain last minute".to_string(),
                    field => reading_name(field),
                }));
                view! {
                    <FormRow name=name on_remove=Callback::new(move |_| rows.remove(number))>
                        <ReadingField
                            value=Signal::derive(move || row.with(|r| reading_key(&r.field)))
                            options=options()
                            on_change=set(|row, v| row.field = v)
                        />
                        <RowText
                            label="Entity ID"
                            placeholder="sensor.outdoor_temperature"
                            value=Signal::derive(move || row.with(|r| r.entity_id.clone()))
                            needed=Signal::stored(false)
                            on_input=set(|row, v| row.entity_id = v)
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
        <Button variant="secondary" on_click=Callback::new(move |_| rows.add(HaFieldRow {
            field: DEFAULT_FIELD.to_string(),
            ..HaFieldRow::default()
        }))>
            "+ Add a reading"
        </Button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ha_field_map_round_trip_preserves_other_keys() {
        let cfg: serde_json::Value = serde_json::from_str(
            r#"{"base_url":"http://ha:8123","bearer_token":"t",
                "field_map":{"air_temp_f":"sensor.temp","wind_mph":"sensor.wind"},
                "soil_zone_map":{"sensor.soil1":"back_yard"}}"#,
        )
        .unwrap();
        let rows = parse_ha_field_map(&cfg);
        // Field-sorted: air_temp_f before wind_mph.
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].field, "air_temp_f");
        assert_eq!(rows[0].entity_id, "sensor.temp");
        let mut out = cfg.clone();
        apply_ha_field_map(&mut out, &rows);
        assert_eq!(out["base_url"], "http://ha:8123");
        assert_eq!(out["bearer_token"], "t");
        // soil_zone_map untouched.
        assert_eq!(out["soil_zone_map"]["sensor.soil1"], "back_yard");
        assert_eq!(out["field_map"]["air_temp_f"], "sensor.temp");
        assert_eq!(out["field_map"]["wind_mph"], "sensor.wind");
    }

    #[test]
    fn ha_rows_missing_field_or_entity_are_dropped() {
        let mut cfg = serde_json::json!({});
        let rows = vec![
            HaFieldRow {
                field: "air_temp_f".into(),
                entity_id: "".into(),
                ..HaFieldRow::default()
            },
            HaFieldRow {
                field: "".into(),
                entity_id: "sensor.x".into(),
                ..HaFieldRow::default()
            },
            HaFieldRow {
                field: "wind_mph".into(),
                entity_id: "sensor.wind".into(),
                ..HaFieldRow::default()
            },
        ];
        apply_ha_field_map(&mut cfg, &rows);
        let map = cfg["field_map"].as_object().unwrap();
        assert_eq!(map.len(), 1);
        assert!(map.contains_key("wind_mph"));
    }

    /// The time rides on the rain mapping, leaves with it, and a source
    /// without one is written back exactly as before.
    #[test]
    fn a_reset_time_round_trips_on_the_rain_mapping_only() {
        let nine = RainReset {
            at: Some("09:00".into()),
            left: true,
        };
        let mut cfg = serde_json::json!({});
        let mut row = FieldMapRow {
            field: "rain_today_in".into(),
            reset: nine.clone(),
            ..FieldMapRow::new_default()
        };
        apply_field_map(&mut cfg, &[row.clone()]);
        assert_eq!(cfg["fields"][0]["resets_at"], "09:00");
        assert_eq!(parse_field_map(&cfg)[0].reset.at.as_deref(), Some("09:00"));
        row.zone_slug = "bed".into();
        apply_field_map(&mut cfg, &[row.clone(), FieldMapRow::new_default()]);
        assert!(!cfg.to_string().contains("resets_at"));

        let mut ha = serde_json::json!({});
        let mut rain = HaFieldRow {
            field: "rain_today_in".into(),
            entity_id: "sensor.rain".into(),
            reset: nine,
        };
        apply_ha_field_map(&mut ha, &[rain.clone()]);
        assert_eq!(ha["rain_resets_at"], "09:00");
        assert_eq!(
            parse_ha_field_map(&ha)[0].reset.at.as_deref(),
            Some("09:00")
        );
        rain.field = "wind_mph".into();
        apply_ha_field_map(&mut ha, &[rain]);
        assert!(ha.get("rain_resets_at").is_none());
    }

    #[test]
    fn field_map_round_trip_preserves_connection_keys() {
        let cfg: serde_json::Value = serde_json::from_str(
            r#"{
                "url": "https://api.example.test/obs",
                "method": "GET",
                "poll_interval_s": 300,
                "fields": [
                    {"field": "air_temp_f", "json_path": "current.temp_f",
                     "zone_slug": null, "scale": 1.0, "offset": 0.0},
                    {"field": "", "json_path": "soil.0.pct",
                     "zone_slug": "back_yard", "scale": 1.0, "offset": 0.0}
                ]
            }"#,
        )
        .unwrap();

        let rows = parse_field_map(&cfg);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].field, "air_temp_f");
        assert_eq!(rows[0].json_path, "current.temp_f");
        assert_eq!(rows[1].zone_slug, "back_yard");

        let mut out = cfg.clone();
        apply_field_map(&mut out, &rows);
        // Connection keys survive untouched.
        assert_eq!(out["url"], "https://api.example.test/obs");
        assert_eq!(out["method"], "GET");
        assert_eq!(out["poll_interval_s"], 300);
        // Mappings survive with identical fields.
        assert_eq!(out["fields"][0]["field"], "air_temp_f");
        assert_eq!(out["fields"][0]["json_path"], "current.temp_f");
        assert_eq!(out["fields"][1]["zone_slug"], "back_yard");
    }

    #[test]
    fn blank_optional_fields_serialize_to_null() {
        let mut cfg = serde_json::json!({ "url": "u" });
        let mut row = FieldMapRow::new_default();
        row.json_path = "temp".into();
        // zone_slug left blank.
        apply_field_map(&mut cfg, &[row]);
        let f = &cfg["fields"][0];
        assert_eq!(f["field"], DEFAULT_FIELD);
        assert_eq!(f["json_path"], "temp");
        assert!(f["zone_slug"].is_null());
    }

    #[test]
    fn rows_with_no_field_and_no_zone_are_dropped() {
        let mut cfg = serde_json::json!({});
        let blank = FieldMapRow {
            field: String::new(),
            ..FieldMapRow::new_default()
        };
        let real = FieldMapRow::new_default();
        apply_field_map(&mut cfg, &[blank, real]);
        let arr = cfg["fields"].as_array().unwrap();
        assert_eq!(arr.len(), 1, "the field-less, zone-less row is dropped");
        assert_eq!(arr[0]["field"], DEFAULT_FIELD);
    }

    #[test]
    fn new_default_row_is_identity_transform() {
        let r = FieldMapRow::new_default();
        assert_eq!(r.field, "air_temp_f");
        assert_eq!(r.scale, Scale::default());
    }

    /// A probe without a zone is no reading, and must not be stored as the
    /// weather reading the row had before.
    #[test]
    fn a_soil_probe_is_stored_with_its_zone_or_not_at_all() {
        let mut row = FieldMapRow::new_default();
        row.json_path = "soil.0".into();
        row.choose(SOIL_CHOICE);
        assert_eq!(row.choice(), SOIL_CHOICE);
        let mut cfg = serde_json::json!({});
        apply_field_map(&mut cfg, &[row.clone()]);
        assert!(cfg["fields"].as_array().unwrap().is_empty());
        row.zone_slug = "bed".into();
        apply_field_map(&mut cfg, &[row.clone()]);
        assert_eq!(cfg["fields"][0]["zone_slug"], "bed");
        assert!(parse_field_map(&cfg)[0].soil);
        row.choose("wind_mph");
        assert_eq!(
            (row.choice().as_str(), row.zone_slug.as_str()),
            ("wind_mph", "")
        );
    }

    #[test]
    fn yolink_device_map_round_trip() {
        let cfg: serde_json::Value = serde_json::from_str(
            r#"{"client_id":"u","client_secret":"s","device_field_map":[
              {"field":"air_temp_f","zone_slug":null,"device_id":"dev1",
               "device_type":"THSensor","state_path":"temperature","scale":1.0,"offset":0.0}
            ]}"#,
        )
        .unwrap();
        let rows = parse_device_field_map(&cfg, "yolink");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device_type, "THSensor");
        assert_eq!(rows[0].path, "temperature");
        let mut out = cfg.clone();
        apply_device_field_map(&mut out, &rows, "yolink");
        assert_eq!(out["client_id"], "u");
        assert_eq!(out["device_field_map"][0]["state_path"], "temperature");
        assert_eq!(out["device_field_map"][0]["device_type"], "THSensor");
    }

    #[test]
    fn tuya_device_map_uses_status_code() {
        let cfg: serde_json::Value = serde_json::from_str(
            r#"{"client_id":"u","client_secret":"s","device_field_map":[
              {"field":"air_temp_f","device_id":"dev1","status_code":"temp_current","scale":0.1,"offset":0.0}
            ]}"#,
        )
        .unwrap();
        let rows = parse_device_field_map(&cfg, "tuya_cloud");
        assert_eq!(rows[0].path, "temp_current");
        assert_eq!(rows[0].device_type, "");
        let mut out = cfg.clone();
        apply_device_field_map(&mut out, &rows, "tuya_cloud");
        assert_eq!(out["device_field_map"][0]["status_code"], "temp_current");
        assert!(out["device_field_map"][0].get("state_path").is_none());
    }

    #[test]
    fn device_rows_missing_id_or_path_are_dropped() {
        let mut cfg = serde_json::json!({});
        let no_id = DeviceFieldRow {
            device_id: "".into(),
            path: "x".into(),
            ..DeviceFieldRow::new_default()
        };
        let no_path = DeviceFieldRow {
            device_id: "d".into(),
            path: "".into(),
            ..DeviceFieldRow::new_default()
        };
        let ok = DeviceFieldRow {
            device_id: "d".into(),
            path: "p".into(),
            ..DeviceFieldRow::new_default()
        };
        apply_device_field_map(&mut cfg, &[no_id, no_path, ok], "tuya_cloud");
        assert_eq!(cfg["device_field_map"].as_array().unwrap().len(), 1);
    }
}
