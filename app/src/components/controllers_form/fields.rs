// Declarative per-kind scalar field schema for the controller editor, the
// controller-side mirror of sources_form::field_schema. It renders the
// connection settings (host/url/tokens/poll cadence) a beginner fills by hand
// as labeled inputs, two-way-synced to the raw `config_text` JSON. The nested
// zone maps are not here: "Scan zones" fills them, and the zones of an MQTT
// controller have rows of their own (mqtt_zones.rs). Reuses the proven field_row
// renderer + flush pattern so there's one rendering/sync path, not two.

use leptos::prelude::*;

use crate::components::sources_form::field_schema::{field_row, FieldSpec};

/// Scalar connection fields offered as a guided form for each controller kind.
/// Nested maps are intentionally omitted here.
pub fn controller_fields(kind: &str) -> Vec<FieldSpec> {
    match kind {
        "opensprinkler_direct" => vec![
            FieldSpec::text(
                "host",
                "Address",
                "The IP address your router gives the controller.",
                true,
                "192.0.2.50",
            ),
            FieldSpec::int("port", "Port", "", 80.0),
            FieldSpec::secret(
                "password_md5",
                "Password",
                "The one you use in the OpenSprinkler app, or its MD5 hash. A new controller has opendoor.",
                true,
                "",
            ),
            FieldSpec::int(
                "poll_interval_s",
                "Ask for its state every (seconds)",
                "",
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
                "Address",
                "The address of the board, with http:// in front.",
                true,
                "http://192.0.2.50",
            ),
            FieldSpec::secret(
                "bearer_token",
                "Token (optional)",
                "Only for a board that asks for one.",
                false,
                "",
            ),
            FieldSpec::int(
                "poll_interval_s",
                "Ask for its state every (seconds)",
                "",
                10.0,
            ),
        ],
        "mqtt_command" => vec![
            FieldSpec::text(
                "broker_host",
                "Broker host",
                "",
                true,
                "192.0.2.10",
            ),
            FieldSpec::int(
                "broker_port",
                "Broker port",
                "1883, or 8883 for an encrypted connection.",
                1883.0,
            ),
            FieldSpec::boolean(
                "tls",
                "Encrypted connection (TLS)",
                "The broker's certificate has to be from a public authority, or from your own one set with LOCALSKY_EXTRA_CA_CERTS.",
                false,
            ),
            FieldSpec::text(
                "username",
                "User name (optional)",
                "",
                false,
                "",
            ),
            FieldSpec::secret(
                "password",
                "Password (optional)",
                "",
                false,
                "",
            ),
            FieldSpec::text(
                "availability_topic",
                "Topic that says whether the board is online (optional)",
                "",
                false,
                "localsky-irrig/status",
            ),
            FieldSpec::text(
                "flow_topic",
                "Topic of a flow meter (optional)",
                "It reports gallons a minute.",
                false,
                "",
            ),
        ],
        "ha_service_call" => vec![
            FieldSpec::text(
                "base_url",
                "Home Assistant URL",
                "",
                true,
                "http://homeassistant.local:8123",
            ),
            FieldSpec::secret(
                "bearer_token",
                "Long-lived token",
                "In Home Assistant: your profile, Security, Long-lived access tokens.",
                true,
                "",
            ),
            FieldSpec::text_default(
                "start_service",
                "Action that starts a zone",
                "Its name in Home Assistant, such as script.start_zone.",
                "script.os_zone_toggle",
                "",
            ),
            FieldSpec::text_default(
                "stop_service",
                "Action that stops a zone",
                "",
                "opensprinkler.stop",
                "",
            ),
        ],
        "rachio" => vec![
            FieldSpec::secret("api_token", "API token", "In the Rachio app: Account Settings, Get API key.", true, ""),
            FieldSpec::text("device_id", "Device ID", "", true, ""),
        ],
        "hydrawise" => vec![
            FieldSpec::secret("api_key", "API key", "On hydrawise.com: Account Details, Generate API Key.", true, ""),
            FieldSpec::int_required(
                "controller_id",
                "Controller ID",
                "",
                "",
            ),
        ],
        "bhyve" => vec![
            FieldSpec::text("email", "Email", "The one you sign in to the B-hyve app with.", true, ""),
            FieldSpec::secret("password", "Password", "", true, ""),
            FieldSpec::text("device_id", "Device ID", "", true, ""),
        ],
        "rainbird" => vec![
            FieldSpec::text("email", "Email", "The one you sign in to the Rain Bird app with.", true, ""),
            FieldSpec::secret(
                "password",
                "Password",
                "",
                true,
                "",
            ),
            FieldSpec::text(
                "controller_id",
                "Controller ID",
                "The serial number of the controller.",
                true,
                "",
            ),
            FieldSpec::text_default(
                "base_url",
                "Address of the Rain Bird service",
                "Change it only when Rain Bird moves.",
                "https://rdz-rest.rainbird.com",
                "",
            ),
        ],
        "dry_run" => vec![FieldSpec::boolean(
            "simulate_runs",
            "Show pretend runs on the dashboard",
            "Only to fill the history with made-up runs, for a demo.",
            false,
        )],
        _ => vec![],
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
}
