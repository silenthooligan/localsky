// ControllerEditorPanel: a self-contained add/edit form for one irrigation
// controller, mirroring sources_form::SourceEditorPanel's contract so both the
// Settings -> Controllers page and the unified Devices hub share one form.
//
// Seeds from `existing` (None = add). On save it parses the config JSON,
// assembles the `{id, default, enabled, kind, config}` entry, and hands it to
// `on_commit`, the caller persists (and is responsible for the `default`
// mutual-exclusivity across controllers). `on_cancel` dismisses the form.
//
// Keeps the "Scan zones" probe (POST /api/v1/wizard/scan_zones): it lists a
// controller's stations from the draft config without saving first, and for
// the cloud kinds that hold a zone map in their config (Rachio, Hydrawise,
// B-hyve, Rain Bird) it merges the results into that map in the JSON below
// (see merge::merge_scanned_zones). Kinds that bind zones through zone
// entries instead (OpenSprinkler, ESPHome, DIY boards, HA, dry run) get an honest
// message pointing at the Zones page.

use leptos::prelude::*;

use crate::components::sources_form::{
    friendly_source_name, normalize_source_id_full, unused_id, ConfigText, DeviceName,
};
use crate::components::ui::{Button, FormActions, FormField, FormPart, Toggle};
use crate::docs::doc_url;

mod fields;
mod merge;
mod mqtt_zones;
pub use fields::{controller_fields, ControllerConfigForm};
pub use merge::{
    apply_zone_binds, bind_message, merge_message, merge_scanned_zones, scan_opens_advanced,
    zone_slug, BindOutcome, DiscoveredZone, MergeOutcome, ZoneBind,
};
use mqtt_zones::MqttZones;

/// Controller kinds offered in the Kind picker. (value, label) pairs.
///
/// Keep this list in lockstep with the ControllerKind enum
/// (schema.rs); the `kind_picker_covers_buildable_controllers` test guards it.
pub fn controller_kind_options() -> Vec<(String, String)> {
    vec![
        ("opensprinkler_direct".into(), "OpenSprinkler".into()),
        ("esphome_native".into(), "ESPHome device".into()),
        ("http_generic".into(), "DIY board (HTTP)".into()),
        ("mqtt_command".into(), "DIY board (MQTT)".into()),
        ("ha_service_call".into(), "Home Assistant".into()),
        ("rachio".into(), "Rachio".into()),
        ("hydrawise".into(), "Hydrawise".into()),
        ("bhyve".into(), "B-hyve".into()),
        ("rainbird".into(), "Rain Bird".into()),
        ("dry_run".into(), crate::voice::watch_only::LABEL.into()),
    ]
}

/// The id a controller of this kind gets when nobody names it.
pub fn automatic_id(kind: &str) -> &str {
    match kind {
        "opensprinkler_direct" => "opensprinkler",
        "esphome_native" => "esphome",
        "http_generic" | "mqtt_command" => "diy_board",
        "ha_service_call" => "home_assistant",
        "dry_run" => "simulated",
        kind => kind,
    }
}

/// Human label for a controller kind, from the shared kind picker options.
pub fn controller_kind_pretty(kind: &str) -> String {
    controller_kind_options()
        .into_iter()
        .find(|(value, _)| value == kind)
        .map(|(_, label)| label)
        .unwrap_or_else(|| kind.to_string())
}

/// Controller kinds that can enumerate their own zones, i.e. the kinds whose
/// adapter implements `discover_zones` and for which POST
/// /api/v1/wizard/scan_zones returns a zone list rather than an error.
///
/// Client code gates on this BEFORE firing a scan, because the server cannot
/// tell the caller "this kind cannot scan" by status code alone: Hydrawise,
/// B-hyve and Rain Bird reach the adapter and answer 502 zone_scan_failed
/// with the Unsupported detail, while MQTT and Home Assistant are
/// refused earlier with 422 controller_unsupported. Both look like a
/// transient failure from the outside, and asking costs a round trip to
/// learn nothing.
///
/// Keep this in lockstep with the adapters: the
/// `scannable_kinds_are_all_real_controller_kinds` test pins every entry to
/// `controller_kind_options()`, and an adapter that grows a
/// `discover_zones` impl belongs here the same day.
pub fn can_scan_zones(kind: &str) -> bool {
    matches!(
        kind,
        "rachio" | "opensprinkler_direct" | "esphome_native" | "http_generic" | "dry_run"
    )
}

/// Controller kinds grouped by the user's MENTAL MODEL instead of a flat
/// nine-wide protocol strip, mirroring `sources_form::kind_groups`. Each group
/// carries a short caption answering "is this me?" and lists its kinds in
/// onboarding order. Returns `(group title, group caption, [kind value, ...])`.
/// Every kind in `controller_kind_options()` appears in exactly one group; the
/// `every_controller_kind_is_in_exactly_one_group` test guards that coverage so
/// a newly-added kind can't silently vanish from the grouped picker.
pub fn controller_kind_groups() -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    vec![
        (
            "On your network",
            "A controller or a board of your own, without a cloud account.",
            vec![
                "opensprinkler_direct",
                "esphome_native",
                "http_generic",
                "mqtt_command",
            ],
        ),
        (
            "Cloud account",
            "A controller that is run through its maker's service, with your account.",
            vec!["rachio", "hydrawise", "bhyve", "rainbird"],
        ),
        (
            "Home Assistant",
            "For valves that only Home Assistant can reach.",
            vec!["ha_service_call"],
        ),
        (
            "Try it out",
            "To see what LocalSky would do before it waters anything.",
            vec!["dry_run"],
        ),
    ]
}

/// True for the one recommended zero-hardware pick (DryRun): waters nothing,
/// works immediately, lets a hardware-less user explore scheduling. The picker
/// marks it so someone with no controller knows exactly where to start.
pub fn is_recommended_controller(kind: &str) -> bool {
    kind == "dry_run"
}

/// A plain-language "what this does" line for a controller kind, written for
/// someone who is NOT sure what they're looking at. Mirrors
/// `sources_form::kind_blurb`: what it is plus the one fact that decides whether
/// they can use it now (talks on the LAN, needs a cloud account/key, simulates).
pub fn controller_blurb(kind: &str) -> &'static str {
    match kind {
        "opensprinkler_direct" => {
            "An OpenSprinkler on your network. You need its address and its password."
        }
        "esphome_native" => {
            "A board that runs ESPHome, with a switch or a valve for each zone. You need its \
             address and its encryption key."
        }
        "http_generic" => {
            "A board you built yourself that switches valves when a web address is called. You \
             need its address."
        }
        "mqtt_command" => {
            "Valves that listen to MQTT, such as a board with LocalSky's own firmware. You need \
             the address of your broker."
        }
        "ha_service_call" => {
            "Sprinklers that Home Assistant already runs. You need its address and a long-lived \
             token."
        }
        "rachio" => {
            "A Rachio controller, through the Rachio service. You need an API token from your \
             account."
        }
        "hydrawise" => {
            "A Hunter Hydrawise controller, through the Hydrawise service. You need an API key \
             from your account."
        }
        "bhyve" => {
            "An Orbit B-hyve controller, through the B-hyve service. LocalSky signs in with your \
             account."
        }
        "rainbird" => {
            "A Rain Bird controller, through the Rain Bird service. LocalSky signs in with your \
             account."
        }
        "dry_run" => crate::voice::watch_only::BLURB,
        _ => "Opens and closes your valves.",
    }
}

/// Per-kind starter config JSON, auto-filled while adding.
pub fn default_config_text(kind: &str) -> String {
    match kind {
        "opensprinkler_direct" => "{\n  \"host\": \"192.0.2.10\",\n  \"port\": 80,\n  \"password_md5\": \"\",\n  \"poll_interval_s\": 10\n}".into(),
        "ha_service_call" => "{\n  \"base_url\": \"http://homeassistant.local:8123\",\n  \"bearer_token\": \"${HA_LONG_LIVED_TOKEN}\",\n  \"start_service\": \"script.os_zone_toggle\",\n  \"stop_service\": \"opensprinkler.stop\",\n  \"zone_entity_map\": {}\n}".into(),
        "esphome_native" => "{\n  \"host\": \"\",\n  \"port\": 6053,\n  \"encryption_key\": \"\",\n  \"zone_entity_map\": {}\n}".into(),
        "http_generic" => "{\n  \"base_url\": \"http://192.0.2.50\",\n  \"bearer_token\": null,\n  \"poll_interval_s\": 10\n}".into(),
        "rachio" => "{\n  \"api_token\": \"\",\n  \"device_id\": \"\",\n  \"zone_uuid_map\": {}\n}".into(),
        "hydrawise" => "{\n  \"api_key\": \"\",\n  \"controller_id\": 0,\n  \"zone_relay_map\": {}\n}".into(),
        "bhyve" => "{\n  \"email\": \"\",\n  \"password\": \"\",\n  \"device_id\": \"\",\n  \"zone_station_map\": {}\n}".into(),
        "rainbird" => "{\n  \"email\": \"\",\n  \"password\": \"\",\n  \"controller_id\": \"\",\n  \"zone_station_map\": {},\n  \"base_url\": \"https://rdz-rest.rainbird.com\"\n}".into(),
        "mqtt_command" => "{\n  \"broker_host\": \"broker.local\",\n  \"broker_port\": 1883,\n  \"username\": null,\n  \"password\": null,\n  \"availability_topic\": \"localsky-irrig/status\",\n  \"flow_topic\": null,\n  \"zone_command_map\": {}\n}".into(),
        "dry_run" => "{\n  \"simulate_runs\": false\n}".into(),
        _ => "{}".into(),
    }
}

/// Grouped controller-kind picker. Renders the kinds under the mental-model
/// groups from `controller_kind_groups()` (each with a caption), instead of a
/// flat nine-wide pill strip. One option is active at a time; selecting one
/// writes its kind string into `value`. The recommended zero-hardware pick
/// (DryRun) carries a "Recommended" tag in its tile so a hardware-less user
/// knows where to start. Keyboard + screen-reader friendly: a labeled
/// radiogroup per group, native buttons as radios. Mirrors
/// `sources_form::KindPicker`.
#[component]
fn ControllerKindPicker(
    /// The selected controller kind (two-way; the active tile reflects it).
    value: RwSignal<String>,
) -> impl IntoView {
    view! {
        <div class="source-kind-picker">
            {controller_kind_groups()
                .into_iter()
                .map(|(title, caption, kinds)| {
                    let group_label = title.to_string();
                    view! {
                        <div class="source-kind-group" role="radiogroup" aria-label=group_label>
                            <div class="source-kind-group__head">
                                <span class="source-kind-group__title">{title}</span>
                                <span class="source-kind-group__caption">{caption}</span>
                            </div>
                            <div class="source-kind-group__options">
                                {kinds
                                    .into_iter()
                                    .map(|k| controller_kind_tile(k, value))
                                    .collect_view()}
                            </div>
                        </div>
                    }
                })
                .collect_view()}
        </div>
    }
}

/// One selectable tile in the grouped controller picker. A free function (not
/// inline view! nesting) so each tile monomorphizes in its own boundary,
/// keeping recursion depth flat per the no-deep-nesting guidance.
fn controller_kind_tile(kind: &'static str, value: RwSignal<String>) -> impl IntoView {
    let label = controller_kind_options()
        .into_iter()
        .find(|(v, _)| v == kind)
        .map(|(_, l)| l)
        .unwrap_or_else(|| kind.to_string());
    let recommended = is_recommended_controller(kind);
    view! {
        <button
            class="source-kind-tile"
            class:source-kind-tile--active=move || value.get() == kind
            class:source-kind-tile--recommended=recommended
            role="radio"
            aria-checked=move || (value.get() == kind).to_string()
            type="button"
            on:click=move |_| value.set(kind.to_string())
        >
            <span class="source-kind-tile__label">{label}</span>
            {recommended.then(|| view! {
                <span class="recommended">"Recommended"</span>
            })}
        </button>
    }
}

/// Seed the bulk-bind table from a fresh scan, keeping any choice the user
/// already made for a station id the controller still reports. Returns
/// `None` when the panel was disposed mid-scan (a bare signal read then
/// panics, and wasm release is panic=abort).
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn station_bind_rows(
    scanned: RwSignal<Vec<(String, String, String)>>,
    found: &[DiscoveredZone],
    zone_options: &[(String, String, String)],
) -> Option<()> {
    let prior = scanned.try_get_untracked()?;
    let rows: Vec<(String, String, String)> = found
        .iter()
        // A vendor zone with no id cannot bind anything, and two of them
        // would collide in the prior-choice lookup below. Drop them here so
        // an unbindable row never renders.
        .filter(|z| !z.station_id.trim().is_empty())
        .map(|z| {
            let keep = prior
                .iter()
                .find(|(id, _, _)| id == &z.station_id)
                .map(|(_, _, slug)| slug.clone())
                // Fall back to the zone ALREADY bound to this vendor id.
                // Without this the first scan of a session shows every row
                // as "(leave unbound)" even for correctly bound zones, and
                // the hint ("a zone you leave blank is not changed") reads
                // as "nothing here is bound yet" -- which is how this
                // feature would talk a user into repointing a working
                // install while he is checking it.
                .or_else(|| {
                    zone_options
                        .iter()
                        .find(|(_, _, station)| station.trim() == z.station_id.trim())
                        .map(|(slug, _, _)| slug.clone())
                })
                .unwrap_or_default();
            (z.station_id.clone(), z.name.clone(), keep)
        })
        .collect();
    scanned.try_set(rows).is_none().then_some(())
}

#[component]
pub fn ControllerEditorPanel(
    #[prop(default = None)] existing: Option<serde_json::Value>,
    on_commit: Callback<serde_json::Value>,
    on_cancel: Callback<()>,
    /// Ids of the OTHER configured controllers (all except the one being edited).
    /// Used to reject a rename that collides with a sibling up front, in-form,
    /// instead of corrupting the local config and bouncing off a server 422
    /// (parity with SourceEditorPanel).
    #[prop(optional)]
    sibling_ids: Vec<String>,
    /// Existing LocalSky zones as (slug, display name, current
    /// controller_station), for the bulk-bind table a scan produces. Empty
    /// (the default) hides the table entirely.
    ///
    /// The station is load-bearing, not decoration: it is what lets each row
    /// pre-select the zone already bound to that vendor id, so a user who
    /// opens the editor to CHECK a working install is not shown seven rows
    /// reading "(leave unbound)" and invited to rebuild bindings that were
    /// already correct.
    #[prop(optional)]
    zone_options: Vec<(String, String, String)>,
    /// The zones there are, by slug and name, for a kind whose zones are
    /// entered in this form (MQTT).
    #[prop(optional)]
    zones: Vec<(String, String)>,
    /// Apply a set of zone bindings the user chose in the bulk-bind table.
    ///
    /// This is the one place a CONTROLLER editor writes the ZONES half of the
    /// config, so it is threaded explicitly rather than folded into
    /// `on_commit`: the caller owns the config and decides whether its page
    /// persists immediately (Devices) or stages behind a Save (Controllers).
    /// Absent means the table renders no Apply and is not offered.
    #[prop(optional)]
    on_bind_zones: Option<Callback<Vec<ZoneBind>>>,
    /// Why the last save did not happen, and why the last bind did not. The
    /// caller writes the server's reasons here; the form's own checks use the
    /// same two lines (parity with SourceEditorPanel).
    #[prop(optional)]
    problem: Option<RwSignal<String>>,
    #[prop(optional)] bind_problem: Option<RwSignal<String>>,
    /// The caller is storing the entry.
    #[prop(into, optional)]
    saving: Signal<bool>,
) -> impl IntoView {
    let editing = existing.is_some();
    let seed_id = existing
        .as_ref()
        .and_then(|s| s.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let seed_kind = existing
        .as_ref()
        .and_then(|s| s.get("kind"))
        .and_then(|v| v.as_str())
        .unwrap_or("opensprinkler_direct")
        .to_string();
    // Keep the stored kind VERBATIM. Kind is identity and is locked on edit now
    // (the picker is hidden), so we must NOT coerce a no-longer-offered kind
    // to a working default: that would
    // silently re-commit a DIFFERENT kind, mismatched against the stored config,
    // with no picker for the user to notice or correct. On edit the locked hint
    // already tells them to remove + re-add to change the type; meanwhile editing
    // an unrelated field (priority/enabled) still saves against the real kind.
    let seed_default = existing
        .as_ref()
        .and_then(|s| s.get("default"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let seed_enabled = existing
        .as_ref()
        .and_then(|s| s.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let seed_config = existing
        .as_ref()
        .and_then(|s| s.get("config"))
        .map(|c| serde_json::to_string_pretty(c).unwrap_or_else(|_| "{}".into()))
        .unwrap_or_else(|| default_config_text(&seed_kind));

    // The id as it was when the form opened, so a rename can tell the caller
    // which slot to replace and which references (every zone's controller_id) to
    // migrate. Mirrors sources_form::SourceEditorPanel.
    let original_id = seed_id.clone();
    let shown_id = seed_id.clone();
    let id = RwSignal::new(seed_id);
    // True once the user actually types in the ID field. Without this, saving an
    // unrelated field (default/enabled) on a controller whose STORED id is a
    // legacy non-slug would full-normalize the id on save, differ from the
    // original, and trigger a spurious rename the user never asked for. We only
    // rename when the ID field was edited.
    let id_touched = RwSignal::new(false);
    let kind = RwSignal::new(seed_kind);
    let default_flag = RwSignal::new(seed_default);
    let enabled = RwSignal::new(seed_enabled);
    let config_text = RwSignal::new(seed_config);
    let error = problem.unwrap_or_else(|| RwSignal::new(String::new()));
    let scan_msg = RwSignal::new(String::new());
    // The last scan's zones, and the LocalSky zone chosen for each. This is
    // what issue #8's reporter had no way to express: he scanned seven zones
    // and the editor gave him nowhere to say which was which.
    // (station_id, vendor name, chosen slug; empty slug = leave unbound).
    let scanned: RwSignal<Vec<(String, String, String)>> = RwSignal::new(Vec::new());
    let bind_msg = bind_problem.unwrap_or_else(|| RwSignal::new(String::new()));
    // Whether this mount can write bindings at all (a saved controller in a
    // page that threaded the callback), vs. whether there is anything to
    // bind TO. The two reasons the table cannot act read differently, so
    // they are kept apart rather than collapsed into one message.
    let can_bind_here = on_bind_zones.is_some();
    let zones = StoredValue::new(zones);
    let bindable = !zone_options.is_empty() && can_bind_here;
    // The scan continuation is detached (the panel can be disposed mid-scan),
    // so it cannot borrow `zone_options` directly. StoredValue is Copy and
    // reads with try_* like every other signal in that continuation.
    #[cfg_attr(not(feature = "hydrate"), allow(unused_variables))]
    let zone_options_for_rows = StoredValue::new(zone_options.clone());

    // While adding, swap the JSON template as the kind changes.
    #[cfg(feature = "hydrate")]
    if !editing {
        Effect::new(move |_| {
            let k = kind.get();
            config_text.set(default_config_text(&k));
        });
    }

    let on_save = move |_| {
        // The id we will store. If the user never edited the ID field, keep the
        // stored id VERBATIM (do not full-normalize a legacy non-slug id, which
        // would look like a rename the user never asked for). Only when they
        // actually typed do we normalize to a clean slug. Mirrors SourceEditorPanel.
        let id_v = if id_touched.get() && !id.with(|id| id.is_empty()) {
            normalize_source_id_full(&id.get())
        } else if original_id.is_empty() {
            unused_id(automatic_id(&kind.get()), &sibling_ids)
        } else {
            original_id.clone()
        };
        if id_v.is_empty() {
            error.set("Give it a name with at least one letter or number.".into());
            return;
        }
        let is_rename = editing && original_id != id_v;
        // A name another controller has is refused here, instead of taking that
        // one's place or bouncing off a server 422.
        if original_id != id_v && sibling_ids.contains(&id_v) {
            error.set(format!(
                "Another controller is already called {}. Choose another name.",
                friendly_source_name(&id_v)
            ));
            return;
        }
        let cfg_value: serde_json::Value = match serde_json::from_str(&config_text.get()) {
            Ok(v) => v,
            Err(e) => {
                error.set(format!("The configuration text cannot be read: {e}"));
                return;
            }
        };
        error.set(String::new());
        let mut payload = serde_json::json!({
            "id": id_v,
            "default": default_flag.get(),
            "enabled": enabled.get(),
            "kind": kind.get(),
            "config": cfg_value,
        });
        // On a RENAME carry the old id so the caller replaces the right slot,
        // repoints every zone's controller_id to the new id, and resolves the
        // entry's redacted secrets from the old id.
        if is_rename {
            payload["old_id"] = serde_json::Value::String(original_id.clone());
        }
        on_commit.run(payload);
    };

    let on_scan = move |_| {
        let cfg_value: serde_json::Value = match serde_json::from_str(&config_text.get()) {
            Ok(v) => v,
            Err(e) => {
                scan_msg.set(format!("The configuration text cannot be read: {e}"));
                return;
            }
        };
        // Consumed only by the hydrate-gated scan request below.
        #[allow(unused_variables)]
        let entry = serde_json::json!({
            "id": id.get(),
            "default": default_flag.get(),
            "enabled": enabled.get(),
            "kind": kind.get(),
            "config": cfg_value,
        });
        scan_msg.set("Scanning…".into());
        #[cfg(feature = "hydrate")]
        wasm_bindgen_futures::spawn_local(async move {
            let body = serde_json::json!({ "controller": entry });
            let req = match gloo_net::http::Request::post("/api/v1/wizard/scan_zones").json(&body) {
                Ok(r) => r,
                Err(e) => {
                    scan_msg.set(format!("encode failed: {e}"));
                    return;
                }
            };
            match req.send().await {
                Ok(resp) => {
                    let v = resp
                        .json::<serde_json::Value>()
                        .await
                        .unwrap_or(serde_json::Value::Null);
                    if let Some(zones) = v.get("zones").and_then(|z| z.as_array()) {
                        let found: Vec<DiscoveredZone> = zones
                            .iter()
                            .filter_map(|z| serde_json::from_value(z.clone()).ok())
                            .collect();
                        if found.is_empty() {
                            let _ = scanned.try_set(Vec::new());
                            scan_msg.set("No zones found on this controller.".into());
                            return;
                        }
                        // THE #8 FIX: merge the scan results into the config
                        // JSON's zone map (per kind), then report what actually
                        // happened. Re-parse config_text fresh: the user may
                        // have edited it while the scan was in flight.
                        // Detached continuation: reads are try_* with a clean
                        // bail (the panel can be disposed mid-scan; a bare
                        // read then panics and wasm-release is panic=abort).
                        let Some(text_now) = config_text.try_get_untracked() else {
                            return;
                        };
                        let mut cfg: serde_json::Value = match serde_json::from_str(&text_now) {
                            Ok(c) => c,
                            Err(e) => {
                                scan_msg.set(format!("The configuration text cannot be read: {e}"));
                                return;
                            }
                        };
                        let Some(kind_now) = kind.try_get_untracked() else {
                            return;
                        };
                        let outcome = merge_scanned_zones(&kind_now, &mut cfg, &found);
                        if scan_opens_advanced(&outcome) {
                            // The kind's zone map is still filled, and still
                            // read at dispatch as the fallback that keeps a
                            // pre-picker config watering. It is no longer the
                            // thing the user is sent to read: the bind table
                            // below is.
                            config_text.set(serde_json::to_string_pretty(&cfg).unwrap_or(text_now));
                        }
                        // FOLLOW-THROUGH (issue #8's other half). The scan used
                        // to force the Advanced fold open and scroll a wall of
                        // JSON into view, which told the user what was found
                        // but not how to say which vendor zone is which of
                        // theirs. Put the results on screen as a table of
                        // choices instead.
                        let Some(seeded) = zone_options_for_rows
                            .try_with_value(|opts| station_bind_rows(scanned, &found, opts))
                        else {
                            return;
                        };
                        if seeded.is_none() {
                            return;
                        }
                        bind_msg.set(String::new());
                        scan_msg.set(merge_message(found.len(), &outcome));
                    } else {
                        let detail = v
                            .get("detail")
                            .and_then(|d| d.as_str())
                            .unwrap_or("the controller did not answer");
                        scan_msg.set(format!("Scan failed: {detail}"));
                    }
                }
                Err(e) => scan_msg.set(format!("Scan failed: {e}")),
            }
        });
    };

    view! {
        <div id="controller-form-panel" class="source-editor">
            <h2 class="source-editor__title">
                {if editing { friendly_source_name(&shown_id) } else { "Add a controller".to_string() }}
            </h2>
            {editing.then(|| view! {
                <p class="source-editor__kind">{controller_kind_pretty(&kind.get_untracked())}</p>
            })}
            <DeviceName
                id=id
                touched=id_touched
                automatic=Signal::derive(move || friendly_source_name(automatic_id(&kind.get())))
            />
            // On ADD the type is chosen here. On EDIT it is fixed: changing a
            // live controller's kind would strand its stored keys and zones.
            {(!editing).then(|| view! {
                <FormField
                    label=crate::voice::WHAT_RUNS_YOUR_SPRINKLERS
                    helptext="No irrigation hardware yet? Choose No hardware (simulate) under Try it out."
                >
                    <ControllerKindPicker value=kind/>
                </FormField>
            })}
            <div class="source-pick" aria-live="polite">
                <p class="source-pick__blurb">{move || controller_blurb(&kind.get())}</p>
                {move || (!editing && is_recommended_controller(&kind.get())).then(|| view! {
                    <p class="source-pick__zero-config">
                        <span class="recommended">"Recommended"</span>
                        "The best choice while you have no irrigation hardware."
                    </p>
                })}
                <p class="source-pick__blurb">
                    {editing.then_some("For another type, remove this controller and add a new one. ")}
                    <a href=doc_url("controllers") target="_blank" rel="noopener noreferrer">
                        "What each controller can do"
                    </a>
                </p>
            </div>
            <Toggle
                checked=enabled
                id="controller-enabled"
                label="Switched on"
                helptext="Off keeps it set up without sending it anything."
            />
            <Toggle
                checked=default_flag
                id="controller-default"
                label="Use it for every zone without a controller of its own"
                helptext="One controller at a time can be this one."
            />

            // PRIMARY editing surface: labeled, per-kind connection fields
            // (host/url/tokens/poll cadence), two-way-synced to config_text.
            // For the cloud kinds that keep a zone map in their config, "Scan
            // zones" merges results into it (the merge module); zone-entry
            // kinds bind zones on the Zones page.
            <FormPart title="Connection">
                <ControllerConfigForm config_text=config_text kind=Signal::derive(move || kind.get())/>
                // Only for a kind that can say which zones it has.
                <Show
                    when=move || kind.with(|kind| can_scan_zones(kind))
                    fallback=move || (kind.get() != "mqtt_command").then(|| view! {
                        <p class="source-editor__hint">
                            "This controller does not say which zones it has. Enter the station of each zone when you edit the zone."
                        </p>
                    })
                >
                    <div class="source-editor__try">
                        <Button variant="secondary" on_click=Callback::new(on_scan)>
                            "Scan zones"
                        </Button>
                        {move || {
                            let m = scan_msg.get();
                            (!m.is_empty()).then(|| view! { <p class="form-effect" role="status">{m}</p> })
                        }}
                    </div>
                </Show>
            </FormPart>

            {move || (kind.get() == "mqtt_command").then(|| view! {
                <FormPart title="Its zones" intro="What LocalSky sends to start and stop each zone.">
                    <MqttZones config_text=config_text zones=zones.get_value()/>
                </FormPart>
            })}

            // BULK BIND. Each zone the controller reported, its id, and which
            // LocalSky zone fires it. This is the step the scan never had:
            // the results used to land as keys in a JSON blob, named after
            // the VENDOR's zones, which bound anything only when the two
            // sides happened to be named the same.
            {move || {
                let rows = scanned.get();
                if rows.is_empty() {
                    return None;
                }
                let opts = zone_options.clone();
                Some(view! {
                    <FormPart
                        title="Its zones"
                        intro=if bindable {
                            "Choose which of your zones each one waters. One you leave blank is not changed."
                        } else if can_bind_here {
                            "Add your zones under Settings, Zones, then scan again to say which is which."
                        } else {
                            "Save this controller first, then open it again to say which of your zones each one waters."
                        }
                    >
                        <ul class="zone-bind-list">
                            {rows
                                .into_iter()
                                .enumerate()
                                .map(|(i, (station_id, name, chosen))| {
                                    controller_bind_row(scanned, i, station_id, name, chosen, &opts, bindable)
                                })
                                .collect_view()}
                        </ul>
                        {bindable.then(|| view! {
                            <div class="source-editor__try">
                                <Button
                                    variant="secondary"
                                    on_click=Callback::new(move |_| {
                                        let binds: Vec<ZoneBind> = scanned
                                            .get_untracked()
                                            .into_iter()
                                            .filter(|(_, _, slug)| !slug.is_empty())
                                            .map(|(station_id, vendor_name, slug)| ZoneBind {
                                                station_id,
                                                vendor_name,
                                                slug,
                                            })
                                            .collect();
                                        if binds.is_empty() {
                                            bind_msg.set(bind_message(&BindOutcome::Applied {
                                                bound: 0,
                                                replaced: 0,
                                            }));
                                            return;
                                        }
                                        bind_msg.set(String::new());
                                        if let Some(cb) = on_bind_zones {
                                            cb.run(binds);
                                        }
                                    })
                                >
                                    "Use these zones"
                                </Button>
                            </div>
                        })}
                        {move || {
                            let m = bind_msg.get();
                            (!m.is_empty()).then(|| view! { <p class="source-editor__error" role="alert">{m}</p> })
                        }}
                    </FormPart>
                })
            }}

            <ConfigText config_text=config_text/>

            <FormActions why=error>
                <Button variant="secondary" on_click=Callback::new(move |_| on_cancel.run(()))>
                    "Cancel"
                </Button>
                <Button variant="primary" loading=saving on_click=Callback::new(on_save)>
                    {if editing { "Save controller changes" } else { "Add controller" }}
                </Button>
            </FormActions>
        </div>
    }
}

/// One row of the bulk-bind table. A free function so each row
/// monomorphizes in its own boundary, per the no-deep-nesting guidance.
fn controller_bind_row(
    scanned: RwSignal<Vec<(String, String, String)>>,
    index: usize,
    station_id: String,
    name: String,
    chosen: String,
    zone_options: &[(String, String, String)],
    bindable: bool,
) -> impl IntoView {
    let opts: Vec<(String, String)> = zone_options
        .iter()
        .map(|(slug, label, _)| (slug.clone(), label.clone()))
        .collect();
    let already_bound = zone_options
        .iter()
        .any(|(slug, _, station)| slug == &chosen && station.trim() == station_id.trim());
    let id_label = station_id.clone();
    view! {
        <li class="zone-bind-row">
            <span class="zone-bind-row__name">{name}</span>
            <span class="zone-bind-row__id">{id_label}</span>
            // Say which rows are already wired, so a blank row unambiguously
            // means unbound rather than unknown.
            {already_bound.then(|| view! {
                <span class="zone-bind-row__state">"In use"</span>
            })}
            {bindable.then(|| view! {
                <select
                    class="ui-input"
                    aria-label=format!("LocalSky zone for controller zone {station_id}")
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        scanned.update(|rows| {
                            if let Some(row) = rows.get_mut(index) {
                                row.2 = v;
                            }
                        });
                    }
                >
                    <option value="" selected=chosen.is_empty()>"Leave as it is"</option>
                    {opts
                        .into_iter()
                        .map(|(slug, label)| {
                            let sel = slug == chosen;
                            let text = if label.is_empty() {
                                crate::config::kind_labels::humanize_id(&slug)
                            } else {
                                label
                            };
                            view! { <option value=slug selected=sel>{text}</option> }
                        })
                        .collect_view()}
                </select>
            })}
        </li>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::{
        controller_blurb, controller_kind_groups, controller_kind_options, default_config_text,
        is_recommended_controller,
    };

    // The grouped picker must show ALL of controller_kind_options(): a kind that
    // falls out of every group would silently vanish from the add-controller UI
    // (the exact failure mode that motivated the parity fix). Mirrors the
    // sources form's `every_kind_is_in_exactly_one_group`.
    #[test]
    fn every_controller_kind_is_in_exactly_one_group() {
        let flat: std::collections::BTreeSet<String> = controller_kind_options()
            .into_iter()
            .map(|(v, _)| v)
            .collect();
        let mut grouped: Vec<&'static str> = Vec::new();
        for (_title, _caption, kinds) in controller_kind_groups() {
            grouped.extend(kinds);
        }
        let grouped_set: std::collections::BTreeSet<String> =
            grouped.iter().map(|k| k.to_string()).collect();
        assert_eq!(
            grouped.len(),
            grouped_set.len(),
            "a controller kind appears in more than one picker group"
        );
        assert_eq!(
            grouped_set, flat,
            "grouped controller picker kinds must exactly match controller_kind_options()"
        );
    }

    #[test]
    fn dry_run_is_the_only_recommended_no_hardware_pick() {
        // DryRun is the zero-hardware default surfaced in the empty state.
        assert!(is_recommended_controller("dry_run"));
        for (kind, _label) in controller_kind_options() {
            assert_eq!(
                is_recommended_controller(&kind),
                kind == "dry_run",
                "only dry_run should be the recommended no-hardware pick (got {kind})"
            );
        }
    }

    #[test]
    fn every_controller_kind_has_a_real_blurb() {
        // Each kind needs a plain-language "what this does" line; the generic
        // fallback would mean a kind slipped through unlabeled.
        for (kind, label) in controller_kind_options() {
            let blurb = controller_blurb(&kind);
            assert_ne!(
                blurb, "Opens and closes your valves.",
                "controller kind `{kind}` ({label}) has only the generic blurb fallback"
            );
            assert!(!blurb.is_empty());
        }
    }

    // Root-cause guard for the class of bug where a ControllerKind variant is
    // added to the backend but never surfaced in the UI (exactly how
    // `http_generic` shipped invisible). The sources form has the analogous
    // `coverage_kind_list_matches_default_config_text`; controllers had none.
    #[test]
    fn kind_picker_covers_buildable_controllers() {
        use crate::config::schema::ControllerKind as K;

        // Compile-time guard: adding a ControllerKind variant forces a new arm
        // here, i.e. a conscious "is this in the picker, or intentionally
        // hidden?" decision. The returned tag must match the serde
        // (tag = "kind", rename_all = "snake_case") wire string. Some(tag) =>
        // offered in the picker; None => deliberately hidden.
        fn classify(k: &K) -> Option<&'static str> {
            match k {
                K::OpensprinklerDirect(_) => Some("opensprinkler_direct"),
                K::HaServiceCall(_) => Some("ha_service_call"),
                K::Rachio(_) => Some("rachio"),
                K::Hydrawise(_) => Some("hydrawise"),
                K::Bhyve(_) => Some("bhyve"),
                K::Rainbird(_) => Some("rainbird"),
                K::MqttCommand(_) => Some("mqtt_command"),
                K::HttpGeneric(_) => Some("http_generic"),
                K::DryRun(_) => Some("dry_run"),
                K::EsphomeNative(_) => Some("esphome_native"),
            }
        }
        // Referenced so the exhaustive match above is compiled (and thus its
        // E0004 guard enforced) even though we can't enumerate variant instances
        // without samples. NOTE: the runtime assertions below check a fixed
        // allowlist (`expected`), not classify's outputs; classify's job is the
        // compile-time "every variant is consciously handled" guard.
        let _ = classify;

        let picker: std::collections::BTreeSet<String> = controller_kind_options()
            .into_iter()
            .map(|(v, _)| v)
            .collect();

        // Every picker entry must have a real (non-empty) starter template.
        // This is the exact invariant http_generic violated: an entry with no
        // template falls through to "{}" and 422s on apply.
        for kind in &picker {
            let t = default_config_text(kind);
            assert!(
                t.starts_with('{') && t != "{}",
                "default_config_text(`{kind}`) must be a real template, got `{t}`"
            );
        }

        // The buildable kinds we expect to be selectable, and ONLY those.
        let expected = [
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
        ];
        for kind in expected {
            assert!(
                picker.contains(kind),
                "kind picker is missing buildable controller `{kind}`"
            );
        }
        // Bidirectional: the picker has no surprise extras beyond `expected`
        // (so a typo'd or accidentally-added entry is caught too).
        assert_eq!(
            picker.len(),
            expected.len(),
            "kind picker has unexpected entries: {picker:?}"
        );
    }
}
