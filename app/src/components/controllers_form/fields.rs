// Declarative per-kind scalar field schema for the controller editor, the
// controller-side mirror of sources_form::field_schema. It renders the
// connection settings (host/url/tokens/poll cadence) a beginner fills by hand
// as labeled inputs, two-way-synced to the raw `config_text` JSON, while nested
// zone maps (zone_command_map, zone_*_map) stay in the advanced JSON editor and
// are populated by "Scan zones". Reuses the proven field_row renderer + flush
// pattern so there's one rendering/sync path, not two. The one per-zone setting
// with a field of its own is `state_json_path`, on every MQTT zone that has a
// state topic.

use leptos::prelude::*;
use serde_json::Value;

use crate::components::sources_form::field_schema::{field_row, FieldSpec};
use crate::components::ui::FormField;

/// Scalar connection fields offered as a guided form for each controller kind.
/// Nested maps are intentionally omitted here (they live in the JSON editor).
pub fn controller_fields(kind: &str) -> Vec<FieldSpec> {
    match kind {
        "opensprinkler_direct" => vec![
            FieldSpec::text(
                "host",
                "Host / IP",
                "The controller's LAN address.",
                true,
                "192.0.2.50",
            ),
            FieldSpec::int("port", "Port", "HTTP port (default 80).", 80.0),
            FieldSpec::secret(
                "password_md5",
                "Password (MD5)",
                "md5(password), lowercased. The setup wizard computes this for you.",
                true,
                "",
            ),
            FieldSpec::int(
                "poll_interval_s",
                "Poll interval (seconds)",
                "How often to read controller status.",
                10.0,
            ),
        ],
        "esphome_native" => vec![
            FieldSpec::text(
                "host",
                "Address",
                "The device's IP address, or a name your server can look up. Names that end in .local often do not work from a container.",
                true,
                "192.0.2.60",
            ),
            FieldSpec::secret(
                "encryption_key",
                "Encryption key",
                "In the device's ESPHome configuration under api, encryption, key. Leave it empty only for a device without encryption.",
                false,
                "",
            ),
            FieldSpec::int(
                "port",
                "Port",
                "The port of ESPHome's API, 6053 unless the device's configuration says otherwise.",
                6053.0,
            ),
        ],
        "http_generic" => vec![
            FieldSpec::text(
                "base_url",
                "Base URL",
                "The board's address, e.g. http://192.0.2.50",
                true,
                "http://192.0.2.50",
            ),
            FieldSpec::secret(
                "bearer_token",
                "Bearer token",
                "Optional. Sent as Authorization: Bearer <token>. Leave blank for an open board.",
                false,
                "",
            ),
            FieldSpec::int(
                "poll_interval_s",
                "Poll interval (seconds)",
                "How often to read board status.",
                10.0,
            ),
        ],
        "mqtt_command" => vec![
            FieldSpec::text(
                "broker_host",
                "Broker host",
                "MQTT broker LAN address.",
                true,
                "192.0.2.10",
            ),
            FieldSpec::int(
                "broker_port",
                "Broker port",
                "Default 1883. Brokers usually take encrypted connections on 8883.",
                1883.0,
            ),
            FieldSpec::boolean(
                "tls",
                "Encrypted connection (TLS)",
                "For a broker that accepts TLS, usually on port 8883. Its certificate must come from a public authority or your own, set with LOCALSKY_EXTRA_CA_CERTS.",
                false,
            ),
            FieldSpec::text(
                "username",
                "Username",
                "Optional broker username.",
                false,
                "",
            ),
            FieldSpec::secret(
                "password",
                "Password",
                "Optional broker password.",
                false,
                "",
            ),
            FieldSpec::text(
                "availability_topic",
                "Availability topic",
                "Optional. The board's online/offline (LWT) topic.",
                false,
                "localsky-irrig/status",
            ),
            FieldSpec::text(
                "flow_topic",
                "Flow topic",
                "Optional. A topic publishing a numeric flow rate (gal/min).",
                false,
                "",
            ),
        ],
        "ha_service_call" => vec![
            FieldSpec::text(
                "base_url",
                "Home Assistant URL",
                "e.g. http://homeassistant.local:8123",
                true,
                "http://homeassistant.local:8123",
            ),
            FieldSpec::secret(
                "bearer_token",
                "Long-lived token",
                "A Home Assistant long-lived access token.",
                true,
                "",
            ),
            FieldSpec::text_default(
                "start_service",
                "Start service",
                "domain.service to start a zone.",
                "script.os_zone_toggle",
                "",
            ),
            FieldSpec::text_default(
                "stop_service",
                "Stop service",
                "domain.service to stop a zone.",
                "opensprinkler.stop",
                "",
            ),
        ],
        "rachio" => vec![
            FieldSpec::secret("api_token", "API token", "Rachio API token.", true, ""),
            FieldSpec::text("device_id", "Device ID", "Rachio device id.", true, ""),
        ],
        "hydrawise" => vec![
            FieldSpec::secret("api_key", "API key", "Hydrawise account API key.", true, ""),
            FieldSpec::int_required(
                "controller_id",
                "Controller ID",
                "Hydrawise controller id.",
                "",
            ),
        ],
        "bhyve" => vec![
            FieldSpec::text("email", "Email", "Orbit B-hyve account email.", true, ""),
            FieldSpec::secret("password", "Password", "B-hyve account password.", true, ""),
            FieldSpec::text("device_id", "Device ID", "B-hyve device id.", true, ""),
        ],
        "rainbird" => vec![
            FieldSpec::text("email", "Email", "Rain Bird account email.", true, ""),
            FieldSpec::secret(
                "password",
                "Password",
                "Rain Bird account password.",
                true,
                "",
            ),
            FieldSpec::text(
                "controller_id",
                "Controller ID",
                "Rain Bird controller serial / id.",
                true,
                "",
            ),
            FieldSpec::text_default(
                "base_url",
                "API base URL",
                "Override only if Rain Bird rotates hosts.",
                "https://rdz-rest.rainbird.com",
                "",
            ),
        ],
        "dry_run" => vec![FieldSpec::boolean(
            "simulate_runs",
            "Show pretend runs on the dashboard",
            "Off is what you want. LocalSky still notices water your own system puts down, \n             so the dashboard stays true to your yard. Turn this on only to fill the \n             history with made-up runs for a demo.",
            false,
        )],
        _ => vec![],
    }
}

/// The zones of an MQTT config that read their state back.
fn zones_with_state(config: &Value) -> Vec<String> {
    let zones = config.get("zone_command_map").and_then(Value::as_object);
    let zones = zones.into_iter().flatten();
    zones
        .filter(|(_, zone)| zone.get("state_topic").is_some_and(Value::is_string))
        .map(|(slug, _)| slug.clone())
        .collect()
}

/// The field of a zone's JSON state, empty when none is named.
fn state_field(config: &Value, zone: &str) -> String {
    let path = &config["zone_command_map"][zone]["state_json_path"];
    path.as_str().unwrap_or_default().to_string()
}

fn set_state_field(config: &mut Value, zone: &str, path: &str) {
    let entry = config
        .get_mut("zone_command_map")
        .and_then(|m| m.get_mut(zone));
    let Some(entry) = entry.and_then(Value::as_object_mut) else {
        return;
    };
    if path.trim().is_empty() {
        entry.remove("state_json_path");
    } else {
        entry.insert("state_json_path".into(), path.trim().into());
    }
}

/// Labeled connection form for a controller kind, two-way-synced to
/// `config_text`. Mirrors sources_form::SourceConfigForm (including its
/// self-edit guard + fresh-read flush) so only this kind's scalar keys are
/// written and any nested map keys in the JSON are structurally preserved.
#[component]
pub fn ControllerConfigForm(
    config_text: RwSignal<String>,
    #[prop(into)] kind: Signal<String>,
) -> impl IntoView {
    let cfg = RwSignal::new(
        serde_json::from_str::<serde_json::Value>(&config_text.get_untracked())
            .unwrap_or(serde_json::Value::Null),
    );
    // See sources_form: a value-based guard would loop because flush()
    // normalizes the JSON, so a flag marks writes WE caused.
    let self_edit = RwSignal::new(false);

    let flush = move || {
        let mut fresh: serde_json::Value =
            serde_json::from_str(&config_text.get_untracked()).unwrap_or(serde_json::json!({}));
        let mine = cfg.get_untracked();
        for spec in controller_fields(&kind.get_untracked()) {
            match mine.get(spec.key) {
                Some(v) => {
                    if let Some(obj) = fresh.as_object_mut() {
                        obj.insert(spec.key.to_string(), v.clone());
                    } else {
                        fresh = serde_json::json!({ spec.key: v.clone() });
                    }
                }
                None => {
                    if let Some(obj) = fresh.as_object_mut() {
                        obj.remove(spec.key);
                    }
                }
            }
        }
        self_edit.set(true);
        config_text.set(serde_json::to_string_pretty(&fresh).unwrap_or_else(|_| "{}".into()));
    };

    // The rows follow the zones, not the text: typing must not redraw the input.
    let state_zones = Memo::new(move |_| {
        if kind.get() == "mqtt_command" {
            cfg.with(zones_with_state)
        } else {
            Vec::new()
        }
    });
    let state_row = move |(row, zone): (usize, String)| {
        let label = format!("State field for {zone}");
        let hint = if row == 0 {
            "Only when the zone's state topic sends JSON: the name of the field that says on or off, for example state."
        } else {
            ""
        };
        let shown = zone.clone();
        view! {
            <FormField
                label=label
                helptext=hint.to_string()
                error=Signal::derive(|| None::<String>)
            >
                <input
                    type="text"
                    class="ui-input"
                    prop:value=move || cfg.with(|c| state_field(c, &shown))
                    on:input=move |ev| {
                        let path = event_target_value(&ev);
                        let Ok(mut fresh) = serde_json::from_str(&config_text.get_untracked()) else {
                            return;
                        };
                        set_state_field(&mut fresh, &zone, &path);
                        cfg.update(|c| set_state_field(c, &zone, &path));
                        self_edit.set(true);
                        config_text.set(serde_json::to_string_pretty(&fresh).unwrap_or_else(|_| "{}".into()));
                    }
                />
            </FormField>
        }
    };

    // Re-seed `cfg` when config_text changes from OUTSIDE this form (the JSON
    // textarea, or the kind-swap template reset in the parent).
    Effect::new(move |_| {
        let text = config_text.get();
        if self_edit.get_untracked() {
            self_edit.set(false);
            return;
        }
        let parsed =
            serde_json::from_str::<serde_json::Value>(&text).unwrap_or(serde_json::Value::Null);
        if parsed != cfg.get_untracked() {
            cfg.set(parsed);
        }
    });

    view! {
        <div class="controller-config-form">
            {move || {
                controller_fields(&kind.get())
                    .iter()
                    .map(|spec| field_row(spec, cfg, flush))
                    .collect_view()
            }}
            {move || state_zones.get().into_iter().enumerate().map(state_row).collect_view()}
        </div>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

    #[test]
    fn every_buildable_kind_has_connection_fields() {
        // The kinds offered in the picker should each render at least one
        // guided field (dry_run has its single toggle). Mirrors the parity
        // test in mod.rs but for the structured form.
        for kind in [
            "opensprinkler_direct",
            "esphome_native",
            "http_generic",
            "mqtt_command",
            "ha_service_call",
            "rachio",
            "hydrawise",
            "bhyve",
            "rainbird",
            "dry_run",
        ] {
            assert!(
                !controller_fields(kind).is_empty(),
                "controller_fields(`{kind}`) should expose at least one field"
            );
        }
        // An unknown kind yields no guided fields (JSON-only).
        assert!(controller_fields("future_kind").is_empty());
    }

    #[test]
    fn field_keys_match_schema_serde_keys() {
        // Guard against a typo'd key that would silently never persist. Spot-check
        // the DIY kinds whose fields this iteration introduced.
        let http: Vec<_> = controller_fields("http_generic")
            .iter()
            .map(|f| f.key)
            .collect();
        assert_eq!(http, vec!["base_url", "bearer_token", "poll_interval_s"]);
        let esphome: Vec<_> = controller_fields("esphome_native")
            .iter()
            .map(|f| f.key)
            .collect();
        assert_eq!(esphome, vec!["host", "encryption_key", "port"]);
        let mqtt: Vec<_> = controller_fields("mqtt_command")
            .iter()
            .map(|f| f.key)
            .collect();
        assert!(mqtt.contains(&"broker_host"));
        assert!(mqtt.contains(&"availability_topic"));
        assert!(mqtt.contains(&"flow_topic"));
    }

    #[test]
    fn a_state_field_is_offered_and_kept_for_each_zone_with_a_state_topic() {
        let mut config = serde_json::json!({
            "broker_host": "192.0.2.10",
            "zone_command_map": {
                "back_yard": { "topic": "z/back/set", "state_topic": "z/back" },
                "front": { "topic": "z/front/set", "state_topic": null },
                "side": { "topic": "z/side/set" }
            }
        });
        assert_eq!(zones_with_state(&config), ["back_yard"]);
        assert_eq!(state_field(&config, "back_yard"), "");
        // What the engine reads from what the form writes.
        let stored = |config: &Value| {
            let config: crate::config::schema::MqttCommandConfig =
                serde_json::from_value(config.clone()).unwrap();
            config.zone_command_map["back_yard"].state_json_path.clone()
        };
        set_state_field(&mut config, "back_yard", " state_l1 ");
        assert_eq!(state_field(&config, "back_yard"), "state_l1");
        assert_eq!(stored(&config).as_deref(), Some("state_l1"));
        set_state_field(&mut config, "back_yard", "");
        assert_eq!(stored(&config), None);
        // A zone the text no longer has is not brought back.
        let before = config.clone();
        set_state_field(&mut config, "gone", "state");
        assert_eq!(config, before);
        assert!(zones_with_state(&Value::Null).is_empty());
    }
}
