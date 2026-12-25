// NotificationsStep. Optional outbound channels. None enabled is fine;
// the dashboard works without push. Every field is persisted into the
// wizard draft (load on mount, save on change) so the choices survive
// step navigation AND reach the server-side apply; without that wiring
// the inputs were bare local signals that silently reset on remount, so
// the Review step always read "None".

use leptos::prelude::*;

use crate::components::settings::notification_test::same_address;
use crate::components::setup::shell::{next_step_href, prev_step_href, SetupFooter};
use crate::components::ui::{FormField, HelpHint, Panel, Toggle};

/// Reconstruct the single ntfy topic URL the wizard collects from the
/// stored (base_url, topic) pair, e.g. ("https://ntfy.sh", "my-topic")
/// -> "https://ntfy.sh/my-topic". Used only by the hydrate-side load.
#[cfg(feature = "hydrate")]
fn join_ntfy_url(base_url: &str, topic: &str) -> String {
    if base_url.is_empty() || topic.is_empty() {
        return String::new();
    }
    format!("{}/{}", base_url.trim_end_matches('/'), topic)
}

/// Split a full ntfy topic URL into the (base_url, topic) pair the schema
/// stores. The last path segment is the topic; everything before it is the
/// base. Returns None when either side would be empty (no usable channel).
fn split_ntfy_url(url: &str) -> Option<(String, String)> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let trimmed = url.trim_end_matches('/');
    let (base, topic) = trimmed.rsplit_once('/')?;
    let topic = topic.trim();
    if base.is_empty() || topic.is_empty() {
        return None;
    }
    Some((base.to_string(), topic.to_string()))
}

#[component]
pub fn NotificationsStep() -> impl IntoView {
    let push_enabled = RwSignal::new(false);
    let mqtt_enabled = RwSignal::new(false);
    let mqtt_host = RwSignal::new(String::new());
    let ntfy_url = RwSignal::new(String::new());
    let slack_url = RwSignal::new(String::new());

    // The base URL the saved access token belongs to; none without a token.
    let ntfy_token_url = RwSignal::new(None::<String>);
    let ntfy_moved = Signal::derive(move || {
        ntfy_token_url.get().is_some_and(|saved| {
            !split_ntfy_url(&ntfy_url.get()).is_some_and(|(base, _)| same_address(&saved, &base))
        })
    });

    let draft = RwSignal::new(serde_json::Value::Null);
    let loaded = RwSignal::new(false);
    // The broker as it was when the step opened. The draft's own entry is
    // rewritten with every key typed, so it cannot say what was saved.
    let saved_mqtt = RwSignal::new(serde_json::Value::Null);
    let broker_moved = Signal::derive(move || {
        saved_mqtt.with(|saved| has_login(saved) && !same_host(saved, mqtt_host.get().trim()))
    });

    // Load the draft on mount and hydrate the five inputs from
    // config.notifications.* so a returning user sees their prior choices.
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Some(d) = crate::components::setup::draft::fetch().await {
                let notif = d
                    .get("config")
                    .and_then(|c| c.get("notifications"))
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);

                push_enabled.set(
                    notif.get("web_push").is_some_and(|v| !v.is_null())
                        && notif
                            .get("web_push_enabled")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true),
                );

                let mqtt = notif
                    .get("mqtt")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                mqtt_enabled.set(!mqtt.is_null());
                mqtt_host.set(
                    mqtt.get("host")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                );
                saved_mqtt.set(mqtt);

                let ntfy = notif
                    .get("ntfy")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                let ntfy_base = ntfy.get("base_url").and_then(|v| v.as_str()).unwrap_or("");
                let ntfy_topic = ntfy.get("topic").and_then(|v| v.as_str()).unwrap_or("");
                ntfy_url.set(join_ntfy_url(ntfy_base, ntfy_topic));
                ntfy_token_url.set(saved_token(Some(&ntfy)).map(|_| ntfy_base.to_string()));

                slack_url.set(
                    notif
                        .get("slack")
                        .and_then(|s| s.get("webhook_url"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                );

                draft.set(d);
                loaded.set(true);
            }
        });
    });

    // Persist the five fields into config.notifications whenever any of them
    // changes after load. Each channel is an Option<...> in the schema, so a
    // disabled/blank channel is written as null and an enabled one as a
    // fully-formed object (the PUT deserializes the draft into a typed Config,
    // so a partial object would 422 and lose the whole save). web_push VAPID
    // keys are server-side (env/boot); the wizard only records intent, so an
    // enabled web_push is a placeholder object that env_compat overwrites with
    // the real keypair at boot. The changed-guard makes the post-hydration
    // re-run a no-op (the draft already holds the loaded values), so only a
    // real user edit triggers a save. `leaving` is true once, when the step
    // goes away: only then is a changed ntfy address written over an entry
    // with a saved access token (see `ntfy_entry`).
    let persist = move |leaving: bool| {
        let push = push_enabled.get_untracked();
        let mqtt_on = mqtt_enabled.get_untracked();
        let host = mqtt_host.get_untracked().trim().to_string();
        let ntfy_raw = ntfy_url.get_untracked();
        let slack_v = slack_url.get_untracked().trim().to_string();
        if !loaded.get_untracked() {
            return;
        }
        let web_push = retained_push_config(
            draft
                .get_untracked()
                .pointer("/config/notifications/web_push"),
            push,
        );
        let mqtt = if mqtt_on && !host.is_empty() {
            mqtt_entry(&saved_mqtt.get_untracked(), &host)
        } else {
            serde_json::Value::Null
        };
        let ntfy = ntfy_entry(
            draft.get_untracked().pointer("/config/notifications/ntfy"),
            &ntfy_raw,
            leaving,
        );
        let slack = if slack_v.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::json!({ "webhook_url": slack_v })
        };

        let mut changed = false;
        draft.update(|d| {
            let Some(notif) = d
                .get_mut("config")
                .and_then(|c| c.get_mut("notifications"))
                .and_then(|n| n.as_object_mut())
            else {
                return;
            };
            for (key, next) in [
                ("web_push", web_push),
                ("web_push_enabled", serde_json::json!(push)),
                ("mqtt", mqtt),
                ("ntfy", ntfy),
                ("slack", slack),
            ] {
                if notif.get(key) != Some(&next) {
                    notif.insert(key.into(), next);
                    changed = true;
                }
            }
        });
        if !changed {
            return;
        }
        let candidate = draft.get_untracked();
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            let _ = crate::components::setup::draft::save(&candidate).await;
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = candidate;
    };
    Effect::new(move |_| {
        // Track all five inputs so any edit saves.
        push_enabled.track();
        mqtt_enabled.track();
        mqtt_host.track();
        ntfy_url.track();
        slack_url.track();
        persist(false);
    });
    // The next step's load waits for this save (setup::draft).
    on_cleanup(move || persist(true));

    view! {
        <div class="setup-step">
            <h2 class="setup-step__title">"Notifications "<span class="setup-step__optional">"optional"</span><HelpHint topic="notifications"/></h2>
            <p class="setup-step__body">
                "Where should LocalSky send zone-start, zone-stop, daily "
                "verdict, and anomaly events? Every channel is independent; "
                "you can enable any combination, or none. Web Push lives on "
                "the device (subscribe per browser); the other channels are "
                "deployment-wide."
            </p>

            <Panel title="Web Push (per device)".to_string()>
                <Toggle
                    checked=push_enabled
                    label="Enable browser push notifications".to_string()
                    helptext="Requires a VAPID keypair on the server. Subscribe per device after the dashboard mounts.".to_string()
                />
            </Panel>

            <Panel title="MQTT (Home Assistant discovery)".to_string()>
                <Toggle
                    checked=mqtt_enabled
                    label="Publish sensors to MQTT".to_string()
                    helptext="Creates sensor.localsky_* entities in HA automatically (no manual YAML).".to_string()
                />
                <Show when=move || mqtt_enabled.get()>
                    <FormField
                        label="MQTT broker host".to_string()
                        helptext="e.g. 10.0.0.5".to_string()
                        error=Signal::derive(|| None::<String>)
                    >
                        <input
                            type="text"
                            class="ui-input"
                            placeholder="broker.local"
                            prop:value=move || mqtt_host.get()
                            on:input=move |ev| mqtt_host.set(event_target_value(&ev))
                        />
                        <div class="notify-token" aria-live="polite">
                            <Show when=move || broker_moved.get()>
                                <p class="ui-form-field__helptext">
                                    "The saved login is removed, because the broker changed. After setup, enter the new broker's login in Settings, Notifications."
                                </p>
                            </Show>
                        </div>
                    </FormField>
                </Show>
            </Panel>

            <Panel title="ntfy (free, self-hostable)".to_string()>
                <FormField
                    label="ntfy topic URL".to_string()
                    helptext="e.g. https://ntfy.sh/your-private-topic. Leave blank to disable.".to_string()
                    error=Signal::derive(|| None::<String>)
                >
                    <input
                        type="url"
                        class="ui-input"
                        placeholder="https://ntfy.sh/..."
                        prop:value=move || ntfy_url.get()
                        on:input=move |ev| ntfy_url.set(event_target_value(&ev))
                    />
                    <div class="notify-token" aria-live="polite">
                        <Show when=move || ntfy_moved.get()>
                            <p class="ui-form-field__helptext">
                                "The saved access token is removed when you leave this step, because the address changed. After setup, enter it again for the new server in Settings, Notifications."
                            </p>
                        </Show>
                    </div>
                </FormField>
            </Panel>

            <Panel title="Slack".to_string()>
                <FormField
                    label="Incoming webhook URL".to_string()
                    helptext="Slack incoming webhook target. Leave blank to disable.".to_string()
                    error=Signal::derive(|| None::<String>)
                >
                    <input
                        type="url"
                        class="ui-input"
                        placeholder="https://hooks.slack.com/services/..."
                        prop:value=move || slack_url.get()
                        on:input=move |ev| slack_url.set(event_target_value(&ev))
                    />
                </FormField>
            </Panel>

            <SetupFooter
                prev=prev_step_href("notifications")
                next=next_step_href("notifications")
            />
        </div>
    }
}

fn retained_push_config(existing: Option<&serde_json::Value>, enabled: bool) -> serde_json::Value {
    if let Some(config) = existing.filter(|v| !v.is_null()) {
        return config.clone();
    }
    if enabled {
        serde_json::json!({ "vapid_public": "", "vapid_private_path": "", "vapid_subject": "" })
    } else {
        serde_json::Value::Null
    }
}

/// The entry's access token (redacted in the draft the browser holds).
fn saved_token(existing: Option<&serde_json::Value>) -> Option<&str> {
    existing?
        .get("auth_token")?
        .as_str()
        .filter(|token| !token.is_empty())
}

/// The ntfy entry for the URL in the field. This step has no field for the
/// access token, so an entry keeps the one it has while its address stays the
/// same. With another address, or none, the entry is left as it is until the
/// user leaves the step: a half-typed address must not cost the token, and
/// putting the old one back undoes the change. On leaving, the token goes; it
/// never follows a changed address.
fn ntfy_entry(
    existing: Option<&serde_json::Value>,
    typed: &str,
    leaving: bool,
) -> serde_json::Value {
    let next = split_ntfy_url(typed);
    let mut kept = serde_json::Value::Null;
    if let (Some(entry), Some(token)) = (existing, saved_token(existing)) {
        let saved_url = entry["base_url"].as_str().unwrap_or_default();
        if matches!(&next, Some((base, _)) if same_address(saved_url, base)) {
            kept = token.into();
        } else if !leaving {
            return entry.clone();
        }
    }
    match next {
        Some((base_url, topic)) => {
            serde_json::json!({ "base_url": base_url, "topic": topic, "auth_token": kept })
        }
        None => serde_json::Value::Null,
    }
}

fn same_host(saved: &serde_json::Value, host: &str) -> bool {
    saved.get("host").and_then(|v| v.as_str()) == Some(host)
}

fn has_login(saved: &serde_json::Value) -> bool {
    ["username", "password"].iter().any(|key| {
        saved
            .get(key)
            .and_then(|v| v.as_str())
            .is_some_and(|v| !v.is_empty())
    })
}

/// The broker settings this step leaves behind. It asks for the host only, so
/// everything else stays as it was saved when the step opened: port,
/// encryption, discovery prefix and what is published. Another host loses the
/// login, which never follows a changed address; the old host, typed back,
/// has it again.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn mqtt_entry(saved: &serde_json::Value, host: &str) -> serde_json::Value {
    if saved.is_object() {
        let mut entry = saved.clone();
        if !same_host(saved, host) {
            entry["host"] = host.into();
            entry["username"] = serde_json::Value::Null;
            entry["password"] = serde_json::Value::Null;
        }
        return entry;
    }
    serde_json::json!({
        "host": host,
        "port": 1883,
        "tls": false,
        "username": serde_json::Value::Null,
        "password": serde_json::Value::Null,
        "discovery_prefix": "homeassistant",
        "publish_enabled": true,
        "subscribe_enabled": false,
    })
}

#[cfg(test)]
mod notification_key_tests {
    use super::*;
    #[test]
    fn a_saved_broker_keeps_what_the_step_does_not_ask_for() {
        let saved = serde_json::json!({
            "host": "broker.local", "port": 8883, "tls": true, "username": "sky",
            "password": "***redacted***", "discovery_prefix": "ha",
            "publish_enabled": false, "subscribe_enabled": true,
        });
        assert_eq!(mqtt_entry(&saved, "broker.local"), saved);
        assert!(has_login(&saved));
        // Another host: only the login goes.
        let mut moved = saved.clone();
        moved["host"] = "other.local".into();
        moved["username"] = serde_json::Value::Null;
        moved["password"] = serde_json::Value::Null;
        assert_eq!(mqtt_entry(&saved, "other.local"), moved);
        assert!(!has_login(&moved));
        // No broker yet: the usual defaults.
        let first = mqtt_entry(&serde_json::Value::Null, "broker.local");
        assert_eq!(first["port"], 1883);
        assert_eq!(first["tls"], false);
    }

    #[test]
    fn a_saved_token_stays_with_its_address() {
        let entry = serde_json::json!({ "base_url": "https://ntfy.example/", "topic": "lawn", "auth_token": "***redacted***" });
        let next = |typed: &str, leaving| ntfy_entry(Some(&entry), typed, leaving);
        // Another topic on the same server is saved at once, with the token.
        for leaving in [false, true] {
            let garden = next("https://ntfy.example/garden", leaving);
            assert_eq!(garden["topic"], "garden");
            assert_eq!(garden["auth_token"], "***redacted***");
        }
        // Another address, or a half-typed one, waits for the user to leave.
        for typed in [
            "",
            "https:/",
            "https://ntfy.example",
            "https://new.example/lawn",
        ] {
            assert_eq!(next(typed, false), entry, "{typed}");
        }
        assert!(next("", true).is_null());
        let moved = next("https://new.example/lawn", true);
        assert_eq!(moved["base_url"], "https://new.example");
        assert!(moved["auth_token"].is_null());
    }
    #[test]
    fn an_entry_without_a_token_is_saved_as_it_is_typed() {
        let entry = serde_json::json!({ "base_url": "https://ntfy.example", "topic": "lawn", "auth_token": null });
        for existing in [None, Some(&serde_json::Value::Null), Some(&entry)] {
            let typed = ntfy_entry(existing, "https://new.example/lawn", false);
            assert_eq!(typed["base_url"], "https://new.example");
            assert!(typed["auth_token"].is_null());
            assert!(ntfy_entry(existing, "", false).is_null());
        }
    }
    #[test]
    fn revisiting_or_pausing_setup_retains_the_subscription_keypair() {
        let keys = serde_json::json!({ "vapid_public": "existing-public-key", "vapid_private_path": "/data/existing.pem", "vapid_subject": "https://example.test" });
        assert_eq!(retained_push_config(Some(&keys), true), keys);
        assert_eq!(retained_push_config(Some(&keys), false), keys);
        assert!(retained_push_config(None, false).is_null());
        assert_eq!(retained_push_config(None, true)["vapid_public"], "");
    }
}
