// The zones of an MQTT controller: for each, the topic that starts and stops
// it, the two messages, and the topic the board reports its state on. The rows
// are read out of `zone_command_map` in the configuration text and written back
// into it at every change, so the surrounding Save stores them.

use leptos::prelude::*;
use serde_json::{Map, Value};

use crate::components::sources_form::mapping::{ProbeZoneField, RowText, Rows};
use crate::components::ui::{Button, FormRow};

const ZONES: &str = "zone_command_map";

#[derive(Clone, Debug, Default, PartialEq)]
struct ZoneRow {
    zone: String,
    topic: String,
    start: String,
    stop: String,
    state_topic: String,
    state_field: String,
    /// The entry as it is stored, for the parts without a field here.
    stored: Map<String, Value>,
}

impl ZoneRow {
    fn entry(&self) -> Map<String, Value> {
        let mut entry = self.stored.clone();
        for (key, text) in [
            ("topic", self.topic.trim()),
            ("on_payload", self.start.as_str()),
            ("off_payload", self.stop.as_str()),
            ("state_topic", self.state_topic.trim()),
            ("state_json_path", self.state_field.trim()),
        ] {
            if text.is_empty() {
                entry.remove(key);
            } else {
                entry.insert(key.into(), text.into());
            }
        }
        entry
    }
    fn reports_state(&self) -> bool {
        !self.state_topic.trim().is_empty()
    }
}

fn read(config: &Value) -> Vec<ZoneRow> {
    let zones = config.get(ZONES).and_then(Value::as_object);
    let row = |(zone, entry): (&String, &Value)| {
        let text = |key: &str| {
            let text = entry.get(key).and_then(Value::as_str);
            text.unwrap_or_default().to_string()
        };
        ZoneRow {
            zone: zone.clone(),
            topic: text("topic"),
            start: text("on_payload"),
            stop: text("off_payload"),
            state_topic: text("state_topic"),
            state_field: text("state_json_path"),
            stored: entry.as_object().cloned().unwrap_or_default(),
        }
    };
    zones.into_iter().flatten().map(row).collect()
}

/// A row without its zone or its topic is not finished, and not written.
fn write(config: &mut Value, rows: &[ZoneRow]) {
    let zones: Map<String, Value> = rows
        .iter()
        .filter(|row| !row.zone.is_empty() && !row.topic.trim().is_empty())
        .map(|row| (row.zone.clone(), Value::Object(row.entry())))
        .collect();
    if !config.is_object() {
        *config = Value::Object(Map::new());
    }
    config[ZONES] = Value::Object(zones);
}

#[component]
pub fn MqttZones(
    config_text: RwSignal<String>,
    /// The zones there are, by slug and name.
    zones: Vec<(String, String)>,
) -> impl IntoView {
    let rows = Rows::new(config_text, read, write);
    let zones = Memo::new(move |_| zones.clone());
    view! {
        <For each=move || rows.numbers() key=|number| *number let:number>
            {
                let row = rows.row(number);
                let set = move |change: fn(&mut ZoneRow, String)| {
                    Callback::new(move |v: String| rows.change(number, move |row| change(row, v)))
                };
                let name = Signal::derive(move || {
                    let zone = row.with(|row| row.zone.clone());
                    zones
                        .with(|zones| zones.iter().find(|(slug, _)| *slug == zone).cloned())
                        .map_or("A zone".to_string(), |(_, name)| name)
                });
                let zone_problem = Signal::derive(move || {
                    let (zone, topic) = row.with(|row| (row.zone.clone(), row.topic.clone()));
                    if zone.is_empty() {
                        return (!topic.trim().is_empty())
                            .then(|| "Choose a zone, or this is not saved.".to_string());
                    }
                    rows.another(number, |row| row.zone == zone)
                        .then(|| "This zone is in the list twice. Only the last one counts.".to_string())
                });
                view! {
                    <FormRow name=name on_remove=Callback::new(move |_| rows.remove(number))>
                        <ProbeZoneField
                            value=Signal::derive(move || row.with(|row| row.zone.clone()))
                            zone_slugs=zones
                            problem=zone_problem
                            on_change=set(|row, v| row.zone = v)
                        />
                        <RowText
                            label="Topic that starts and stops it"
                            placeholder="localsky-irrig/switch/zone_1/command"
                            value=Signal::derive(move || row.with(|row| row.topic.clone()))
                            needed=Signal::derive(move || row.with(|row| !row.zone.is_empty()))
                            on_input=set(|row, v| row.topic = v)
                        />
                        <RowText
                            label="Message to start"
                            placeholder="ON"
                            value=Signal::derive(move || row.with(|row| row.start.clone()))
                            on_input=set(|row, v| row.start = v)
                        />
                        <RowText
                            label="Message to stop"
                            placeholder="OFF"
                            value=Signal::derive(move || row.with(|row| row.stop.clone()))
                            on_input=set(|row, v| row.stop = v)
                        />
                        <RowText
                            label="Topic it reports its state on (optional)"
                            helptext="With it, LocalSky knows that a valve really closed."
                            placeholder="localsky-irrig/switch/zone_1/state"
                            value=Signal::derive(move || row.with(|row| row.state_topic.clone()))
                            on_input=set(|row, v| row.state_topic = v)
                        />
                        <Show when=move || row.with(ZoneRow::reports_state)>
                            <RowText
                                label="Field that says on or off (optional)"
                                helptext="Only when that topic sends JSON."
                                placeholder="state"
                                value=Signal::derive(move || row.with(|row| row.state_field.clone()))
                                on_input=set(|row, v| row.state_field = v)
                            />
                        </Show>
                    </FormRow>
                }
            }
        </For>
        <Show
            when=move || zones.with(|zones| !zones.is_empty())
            fallback=|| view! {
                <p class="source-editor__hint">
                    "Add your zones first. Then edit this controller under Settings, Devices and give each one its topic."
                </p>
            }
        >
            <Button variant="secondary" on_click=Callback::new(move |_| rows.add(ZoneRow::default()))>
                "+ Add a zone"
            </Button>
        </Show>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_zone_is_stored_as_the_engine_reads_it_and_keeps_what_has_no_field() {
        let mut config = json!({
            "broker_host": "192.0.2.10",
            "zone_command_map": {
                "back_yard": {
                    "topic": "z/back/set", "on_payload": "1", "off_payload": "0",
                    "retain": true, "state_topic": "z/back", "state_on_payload": "open"
                }
            }
        });
        let mut rows = read(&config);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].start.as_str(), rows[0].stop.as_str()), ("1", "0"));
        rows[0].state_field = " state_l1 ".into();
        rows.push(ZoneRow {
            zone: "front".into(),
            topic: " z/front/set ".into(),
            ..ZoneRow::default()
        });
        // Neither of these is finished.
        rows.push(ZoneRow {
            zone: "side".into(),
            ..ZoneRow::default()
        });
        rows.push(ZoneRow {
            topic: "z/none/set".into(),
            ..ZoneRow::default()
        });
        write(&mut config, &rows);
        assert_eq!(config["broker_host"], "192.0.2.10");
        let stored: crate::config::schema::MqttCommandConfig =
            serde_json::from_value(config).unwrap();
        let zones = stored.zone_command_map;
        assert_eq!(zones.keys().collect::<Vec<_>>(), ["back_yard", "front"]);
        let back = &zones["back_yard"];
        assert!(back.retain);
        assert_eq!(back.state_on_payload.as_deref(), Some("open"));
        assert_eq!(back.state_json_path.as_deref(), Some("state_l1"));
        let front = &zones["front"];
        assert_eq!(front.topic, "z/front/set");
        assert_eq!(
            (front.on_payload.as_str(), front.off_payload.as_str()),
            ("ON", "OFF")
        );
        assert_eq!(front.state_topic, None);
    }

    #[test]
    fn a_text_without_zones_has_no_rows() {
        assert!(read(&Value::Null).is_empty());
        let mut config = Value::Null;
        write(&mut config, &[]);
        assert_eq!(config, json!({ "zone_command_map": {} }));
    }
}
