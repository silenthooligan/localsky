//! The pages carry copies of a few things the server decides, and draw some of
//! what it reports. Here the two sides are held against each other: a page
//! names nothing of the server, so these tests cannot stand beside the page.

/// The client-side DiscoveredZone must decode exactly what the ssr-side
/// ports type serializes onto the wire ({station_id, name}).
#[test]
fn discovered_zone_wire_shape_matches_ports() {
    let wire = serde_json::to_value(crate::ports::irrigation_controller::DiscoveredZone {
        station_id: "1f00aa00-0000-4000-8000-000000000001".into(),
        name: "Front Lawn".into(),
    })
    .unwrap();
    let mirrored: crate::components::controllers_form::DiscoveredZone =
        serde_json::from_value(wire).unwrap();
    assert_eq!(mirrored.station_id, "1f00aa00-0000-4000-8000-000000000001");
    assert_eq!(mirrored.name, "Front Lawn");
}

/// Stations of your own that are read through their maker's service.
const OWN_THROUGH_A_SERVICE: [&str; 3] = ["ambient_weather", "netatmo", "lacrosse"];

#[test]
fn every_service_in_the_catalog_is_told_from_a_station() {
    let mut catalog: Vec<String> = crate::sources::cloud_catalog::cloud_kinds()
        .iter()
        .map(|kind| {
            let json = serde_json::to_value(kind).unwrap();
            json["kind"].as_str().unwrap().to_string()
        })
        .filter(|kind| !OWN_THROUGH_A_SERVICE.contains(&kind.as_str()))
        .collect();
    catalog.sort();
    let mut known = crate::components::setup::sources::CLOUD_KINDS.to_vec();
    known.sort();
    assert_eq!(catalog, known);
}

/// The banner compiles for the browser, where the planner's module does
/// not, so it carries its own copy of the entity ids. This is what stops
/// the two drifting into a notice that says "This helper" about something
/// the migration definitely handled.
#[test]
fn every_retired_helper_has_a_label_of_its_own() {
    use crate::components::irrigation::ha_adoption_banner::{label_for, CONTROLS};
    for id in crate::ha_adopt::ENTITIES {
        assert_ne!(label_for(id), "This helper", "no label for {id}");
    }
    assert_eq!(
        CONTROLS.len(),
        crate::ha_adopt::CONTROL_ENTITIES.len(),
        "the browser copy of the control list has drifted"
    );
    for id in crate::ha_adopt::CONTROL_ENTITIES {
        assert!(CONTROLS.contains(&id), "{id} missing from the browser copy");
    }
}

/// Anti-drift: the label this page matches on is the label the merge actually
/// writes. The page cannot see `runtime`, which is how the vendor literal got
/// inlined there in the first place; the assertion holds the two ends together
/// in CI.
#[test]
fn the_row_matches_the_writer_label_the_merge_stamps_for_a_tempest_source() {
    use crate::components::settings::data_sources::{row_owns_live, SourceCandidate};
    use crate::config::schema::{SourceEntry, SourceKind, TempestUdpConfig};
    let entry = SourceEntry {
        id: "tempest_lan".to_string(),
        priority: 100,
        enabled: true,
        max_age_s: None,
        source: SourceKind::TempestUdp(TempestUdpConfig {
            bind_addr: "0.0.0.0:50222".to_string(),
            hub_serial: None,
        }),
    };
    let stamped = crate::runtime::writer_label(&entry);
    assert_eq!(
        stamped, "tempest_lan",
        "the merge stamps the config id, not a vendor name"
    );
    let mut row = SourceCandidate::default();
    row.id = entry.id.clone();
    row.kind = crate::config::kind_labels::source_kind_label(&entry.source).to_string();
    assert_eq!(
        row.kind, "tempest_udp",
        "this is the station kind under test"
    );
    assert!(
        row_owns_live(Some(&row), Some(stamped.as_str())),
        "the chain row must match the exact label the merge writes"
    );
}

#[test]
fn the_placeholder_is_the_one_the_server_restores() {
    assert_eq!(
        crate::components::settings::notification_test::SAVED_SECRET,
        crate::api::config::SECRET_REDACTED_SENTINEL
    );
}

#[test]
fn every_field_option_is_a_real_weather_field() {
    use crate::components::sources_form::field_map_forms::{DEFAULT_FIELD, WEATHER_FIELD_OPTIONS};
    use crate::sources::mqtt_subscribe::parse_weather_field;
    for (val, _label) in WEATHER_FIELD_OPTIONS {
        assert!(
            parse_weather_field(val).is_some(),
            "field option {val} is not a parseable WeatherField"
        );
    }
    assert_eq!(WEATHER_FIELD_OPTIONS[0].0, DEFAULT_FIELD);
}

#[test]
fn every_subscription_field_option_is_a_real_weather_field() {
    // The Reading dropdown must only offer values the MQTT adapter can
    // resolve; otherwise the subscription is silently dropped at ingest.
    use crate::components::sources_form::mapping::{readings, SOIL_CHOICE};
    use crate::components::sources_form::soil_forms::DEFAULT_SOIL_FIELD;
    use crate::sources::mqtt_subscribe::parse_weather_field;
    let offered = readings(true);
    for option in offered.iter().filter(|o| o.value != SOIL_CHOICE) {
        assert!(
            parse_weather_field(&option.value).is_some(),
            "{} is offered as a reading and is no WeatherField",
            option.value
        );
    }
    // Soil is first and stores the field the adapter reads for a zone.
    assert_eq!(offered[0].value, SOIL_CHOICE);
    assert!(parse_weather_field(DEFAULT_SOIL_FIELD).is_some());
}

mod background_job_tests {
    use crate::components::settings::home::background_jobs;
    use crate::tasks::{Tasks, STALE_AFTER, VALVE_REAPER};
    use leptos::prelude::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::time::sleep;

    /// The section as the page has it, from the tasks as health reports them.
    fn drawn(tasks: &Tasks) -> String {
        let health = serde_json::json!({ "status": "degraded", "tasks": tasks.report() });
        background_jobs(&health)
            .map(|section| section.to_html())
            .unwrap_or_default()
    }

    /// The texts between the tags, in order.
    fn texts(html: &str) -> Vec<&str> {
        let after_tags = html.split('<').filter_map(|part| part.split_once('>'));
        let texts = after_tags.map(|(_, text)| text.trim());
        texts.filter(|text| !text.is_empty()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn a_job_with_trouble_is_named_and_says_what_to_do() {
        let tasks = Tasks::new();
        let _valves = tasks.watch(VALVE_REAPER, STALE_AFTER);
        let _backups = tasks.watch("backup", STALE_AFTER);
        let _healthy = tasks.watch("sensor_recorder", STALE_AFTER * 10);
        sleep(STALE_AFTER).await;
        for name in ["schedules", "source:ecowitt_gw"] {
            let failed = Arc::new(AtomicBool::new(false));
            tasks.supervise(name, STALE_AFTER, failed, |_, failed| async move {
                assert!(failed.swap(true, Ordering::SeqCst), "the first run");
                std::future::pending::<()>().await;
            });
        }
        tasks.supervise("notifications", STALE_AFTER, (), |_, ()| async move {
            panic!("every run");
        });
        // The two that failed once run again; the third waits a second time.
        sleep(Duration::from_secs(5)).await;

        let html = drawn(&tasks);
        assert_eq!(
            texts(&html),
            [
                "Background jobs",
                "Backups",
                "Stopped. Restart LocalSky.",
                "Notifications",
                "Stopped after an error. It starts again by itself.",
                "Schedules",
                "Restarted after an error and is running again.",
                "Weather source: Ecowitt gateway",
                "Restarted after an error and is running again.",
                "Valve safety check",
                "Stopped. A valve left open would not be closed. Restart LocalSky.",
            ]
        );
        let dots = |state: &str| html.matches(&format!("__dot {state}\"")).count();
        assert_eq!((dots("is-offline"), dots("is-stale")), (2, 3), "{html}");
        for ours in ["task", "supervis", "heartbeat", "reaper", "ecowitt_gw"] {
            assert!(!html.to_lowercase().contains(ours), "{ours} in {html}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn there_is_no_section_while_every_job_works() {
        let tasks = Tasks::new();
        let _valves = tasks.watch(VALVE_REAPER, STALE_AFTER);
        assert_eq!(drawn(&tasks), "");
        // What somebody who is not signed in gets: no list at all.
        let trimmed = serde_json::json!({ "status": "degraded" });
        assert!(background_jobs(&trimmed).is_none());
    }
}

/// Settings saved here over what somebody else saved: the joined document goes
/// to the server, which has the last word on a secret.
mod saved_over_another_change {
    use crate::components::config_client::rebased;
    use crate::components::settings::notification_test::SAVED_SECRET;
    use serde_json::{json, Value};
    use std::collections::HashMap;

    fn ntfy(base_url: &str, topic: &str, auth_token: &str) -> Value {
        json!({ "notifications": { "ntfy":
            { "base_url": base_url, "topic": topic, "auth_token": auth_token } } })
    }

    /// What the server stores for a document from the browser: every saved
    /// secret back in its place, or the refusal of one whose address moved.
    fn on_the_server(mut doc: Value, stored: &Value) -> Result<Value, String> {
        let (at, saved) = ("notifications.ntfy", &stored["notifications"]["ntfy"]);
        let sent = &mut doc["notifications"]["ntfy"];
        let moved = crate::api::secret_address::restore(at, sent, saved, &HashMap::new());
        match moved.is_empty() {
            true => Ok(doc),
            false => Err(format!("{moved:?}")),
        }
    }

    /// Another server, chosen by somebody else, with the topic typed here: the
    /// old address must not come back, and the token stays with its server.
    #[test]
    fn a_topic_typed_over_a_new_server_goes_to_the_new_server() {
        let base = ntfy("https://old.example", "yard", SAVED_SECRET);
        let mine = ntfy("https://old.example", "garden", SAVED_SECRET);
        let now = ntfy("https://new.example", "yard", SAVED_SECRET);
        assert_eq!(rebased(&base, &mine, &now, false), None);
        let joined = rebased(&base, &mine, &now, true).unwrap();
        assert_eq!(joined, ntfy("https://new.example", "garden", SAVED_SECRET));
        let stored = ntfy("https://new.example", "yard", "tk_of_the_new_one");
        assert_eq!(
            on_the_server(joined, &stored).unwrap(),
            ntfy("https://new.example", "garden", "tk_of_the_new_one")
        );
    }

    /// The other half: the address typed here, over another server with a new
    /// token. The address stays, and that token does not go to it.
    #[test]
    fn an_address_typed_over_a_new_server_does_not_take_its_token() {
        let base = ntfy("https://old.example", "yard", SAVED_SECRET);
        let mine = ntfy("https://mine.example", "yard", SAVED_SECRET);
        let now = ntfy("https://new.example", "pool", SAVED_SECRET);
        let joined = rebased(&base, &mine, &now, true).unwrap();
        assert_eq!(joined, ntfy("https://mine.example", "pool", SAVED_SECRET));
        let stored = ntfy("https://new.example", "pool", "tk_of_the_new_one");
        let refused = on_the_server(joined, &stored).unwrap_err();
        assert!(refused.contains("auth_token"), "{refused}");
        assert!(!refused.contains("tk_of_the_new_one"));

        // With the token taken out, as the form does it, the save goes through.
        let mut mine = mine;
        mine["notifications"]["ntfy"]["auth_token"] = Value::Null;
        let joined = rebased(&base, &mine, &now, true).unwrap();
        assert!(joined["notifications"]["ntfy"]["auth_token"].is_null());
        assert!(on_the_server(joined, &stored).is_ok());
    }
}
