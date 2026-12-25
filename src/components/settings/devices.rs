// SettingsDevices, the hub for everything LocalSky works with, in three views
// chosen with one control and kept in the address (`view=`):
//   devices   the owner's own sources and controllers, one row each (default)
//   services  every weather service (settings/cloud_weather.rs)
//   priority  which source provides each reading (settings/data_sources.rs)
// Native devices are edited in place via the shared SourceEditorPanel /
// ControllerEditorPanel; HA-origin devices are read-only (managed in Home
// Assistant). Discovered LAN gateways can be adopted as a source with one
// click. Deep links, also from "+ Add" buttons elsewhere:
//   /settings?section=devices&add=source        open the add-source form
//   /settings?section=devices&add=controller    open the add-controller form
//   /settings?section=devices&adopt=<host>       adopt a discovered gateway as a source
//   /settings?section=devices&discover=1         auto-run LAN discovery

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;
#[cfg(feature = "hydrate")]
use leptos_router::hooks::use_query_map;
use leptos_router::hooks::{use_location, use_navigate};
use leptos_router::NavigateOptions;
use serde::{Deserialize, Serialize};

#[cfg(feature = "hydrate")]
use crate::components::config_client::{get_config, put_config};
use crate::components::controllers_form::{
    apply_zone_binds, bind_message, BindOutcome, ControllerEditorPanel, ZoneBind,
};
#[cfg(feature = "hydrate")]
use crate::components::settings::cloud_weather::CloudCatalog;
use crate::components::settings::SettingsPage;
#[cfg(feature = "hydrate")]
use crate::components::sources_form::rain_reset::focus_reset_field;
use crate::components::sources_form::rain_reset::{
    with_reset_time, RainFall, RainFallNotice, RainResetLine,
};
use crate::components::sources_form::SourceEditorPanel;
use crate::components::ui::{
    Button, ConfirmSheet, EmptyState, Icon, SegmentedControl, Sheet, Toggle,
};
use crate::first_frame::PageRows;

/// Frontend mirror of `crate::devices::Device`. `kind` and `origin` arrive as
/// the snake_case strings the API serializes; `source_id` backlinks a native
/// device to its editable config entry.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Device {
    id: String,
    kind: String,
    name: String,
    #[serde(default)]
    model: Option<String>,
    origin: String,
    #[serde(default)]
    source_id: Option<String>,
    #[serde(default)]
    online: Option<bool>,
    #[serde(default)]
    also_in_ha: bool,
    /// The config-entry enabled flag: `Some(true)`/`Some(false)` for a native
    /// source/controller device (a real on/off toggle backs it), `None` for an
    /// HA-imported device that has no LocalSky config entry (no toggle shown).
    #[serde(default)]
    enabled: Option<bool>,
    /// The `SourceKind` serde tag slug (`open_meteo`, `tempest_ws`,
    /// `ecowitt_gw_poll`, ...) for a native SOURCE device, so the card can join
    /// the cloud catalog for a status word. `None` for controllers + HA devices.
    #[serde(default)]
    source_kind: Option<String>,
    #[serde(default)]
    children: Vec<DeviceChild>,
}

/// Mirror of `crate::devices::DeviceChild` with the flattened child-kind tag.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct DeviceChild {
    /// Canonical address (`source:<src>:<key>`), the SAME spec string a
    /// zone's `soil_sensor_id` carries. This is what the inline soil
    /// bind/remove actions address a probe by.
    #[serde(default)]
    id: String,
    label: String,
    #[serde(default)]
    role: Option<String>,
}

/// What Devices opens with (`first_frame`): the answers to its first requests.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DeviceRows {
    devices: Vec<Device>,
    /// The kinds of source with a row under Weather services.
    services: Vec<String>,
    /// All of it, as `/api/config` gives it, without its secrets: a row that
    /// is switched or bound here writes the whole document.
    config: serde_json::Value,
}

#[cfg(feature = "ssr")]
impl DeviceRows {
    /// Whether the page at this address opens with the owner's own devices.
    pub fn opens_at(path: &str, search: &str) -> bool {
        let page = match path.trim_end_matches('/') {
            "/settings/devices" => true,
            "/settings" => search.split('&').any(|kv| kv == "section=devices"),
            _ => false,
        };
        page && view_of(search) == "devices"
    }

    /// `config` comes without its secrets (`api::config::as_shown`).
    pub fn new(devices: &[crate::devices::Device], config: serde_json::Value) -> Option<Self> {
        let devices = serde_json::to_value(devices).ok()?;
        Some(Self {
            devices: serde_json::from_value(devices).ok()?,
            services: crate::sources::cloud_catalog::cloud_kinds()
                .iter()
                .filter_map(crate::sources::cloud_catalog::cloud_meta)
                .map(|meta| meta.kind.to_string())
                .collect(),
            config,
        })
    }
}

/// Frontend mirror of `crate::discovery::DiscoveredGateway`.
#[derive(Clone, Debug, Deserialize)]
struct DiscoveredGateway {
    vendor: String,
    mac: String,
    ip: String,
    model: String,
    suggested_host: String,
}

/// What the detail pane is showing. List is the default browse view; the rest
/// are the in-place add/edit forms.
#[derive(Clone, PartialEq)]
enum Sel {
    List,
    AddSource,
    EditSource(serde_json::Value),
    AdoptGateway(serde_json::Value),
    AddController,
    EditController(serde_json::Value),
}

#[cfg(feature = "hydrate")]
async fn fetch_devices() -> Result<Vec<Device>, String> {
    use gloo_net::http::Request;
    let resp = Request::get("/api/v1/devices")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::load_error_message(
            resp.status(),
            &body,
        ));
    }
    resp.json::<Vec<Device>>().await.map_err(|e| e.to_string())
}

#[cfg(feature = "hydrate")]
async fn fetch_discover() -> Result<Vec<DiscoveredGateway>, String> {
    use gloo_net::http::Request;
    let resp = Request::get("/api/v1/devices/discover")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::load_error_message(
            resp.status(),
            &body,
        ));
    }
    resp.json::<Vec<DiscoveredGateway>>()
        .await
        .map_err(|e| e.to_string())
}

/// GET the cloud source catalog, to know which kinds of source are weather
/// services with a row of their own. A miss reads as an empty catalog: every
/// source is then shown among the devices.
#[cfg(feature = "hydrate")]
async fn fetch_services() -> Result<Vec<String>, String> {
    use gloo_net::http::Request;
    let resp = Request::get("/api/config/source_catalog")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::load_error_message(
            resp.status(),
            &body,
        ));
    }
    let catalog = resp.json::<CloudCatalog>().await;
    let entries = catalog.map_err(|e| e.to_string())?.cloud_sources;
    Ok(entries.into_iter().map(|entry| entry.kind).collect())
}

/// Human label for a device kind (the row's second word).
fn kind_label(kind: &str) -> &'static str {
    match kind {
        "weather_gateway" => "LAN weather gateway",
        "weather_cloud" => "Cloud weather service",
        "irrigation_controller" => "Irrigation controller",
        "ha_bridge" => "Home Assistant bridge",
        _ => "Data feed",
    }
}

/// The config array, entry id and display noun a device card's on/off switch
/// writes: `controller:<id>` lives in `controllers`, everything else in
/// `sources`.
fn toggle_target(device_id: &str) -> (&'static str, String, &'static str) {
    match device_id.strip_prefix("controller:") {
        Some(id) => ("controllers", id.to_string(), "Controller"),
        None => (
            "sources",
            device_id
                .strip_prefix("source:")
                .unwrap_or(device_id)
                .to_string(),
            "Source",
        ),
    }
}

/// True when a device `kind` string is a LOCAL weather source: a real station or
/// hub on the user's network, not a cloud service. `classify_source`
/// (devices/builder.rs:86) folds EVERY LAN station family (Tempest udp/ws,
/// Ecowitt local + gateway-poll, Davis WLL, YoLink, LaCrosse) into the single
/// `DeviceKind::WeatherGateway` -> wire string "weather_gateway", so that one
/// string is the local-hardware signal. "weather_cloud" is deliberately EXCLUDED
/// (it is a cloud service, never local hardware), which is the whole fix: a
/// station owner must read as having local hardware so the panel leads local, not
/// cloud-first. Kept as its own predicate (not an inline `== "weather_gateway"`)
/// so the local-vs-cloud intent is explicit and any future local source kind has
/// one place to land.
fn is_local_weather_source(kind: &str) -> bool {
    kind == "weather_gateway"
}

/// Look up a config array entry (`sources` or `controllers`) by id.
fn find_entry(config: &serde_json::Value, array: &str, id: &str) -> Option<serde_json::Value> {
    config
        .get(array)
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(id))
                .cloned()
        })
}

/// The ids of every source EXCEPT `exclude_id`, so the editor can reject a
/// rename that collides with a sibling before it corrupts anything.
fn ids_except(config: &serde_json::Value, array: &str, exclude_id: &str) -> Vec<String> {
    config
        .get(array)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| e.get("id").and_then(|v| v.as_str()))
                .filter(|id| *id != exclude_id)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What the server answers to a save, for the editor it came from. The two
/// signals end with the editor.
#[derive(Clone, Copy)]
struct SaveAnswer {
    /// Why the entry was not stored. Shown beside the editor's Save.
    problem: RwSignal<String>,
    saving: RwSignal<bool>,
}

#[component]
pub fn SettingsDevices() -> impl IntoView {
    // The list, when the page was opened here.
    let brought = match PageRows::brought() {
        Some(PageRows::Devices(rows)) => Some(rows),
        _ => None,
    };
    let opened_with_rows = brought.is_some();
    let rows = brought.unwrap_or_default();
    let devices: RwSignal<Vec<Device>> = RwSignal::new(rows.devices);
    let config: RwSignal<serde_json::Value> = RwSignal::new(rows.config);
    // The kinds that are weather services: a configured one has its row in that
    // view. Refetched with the devices after every toggle or removal.
    let services: RwSignal<Vec<String>> = RwSignal::new(rows.services);
    // Bumped after a device-card toggle/remove so the CloudWeatherServices panel
    // (which owns its OWN catalog signal for the matrix + discovery) refetches;
    // otherwise a removed/disabled source would stay stale in that panel.
    let panel_reload = RwSignal::new(0u32);
    let loaded = RwSignal::new(opened_with_rows);
    let error = RwSignal::new(String::new());
    let sel: RwSignal<Sel> = RwSignal::new(Sel::List);
    let result_msg = RwSignal::new(String::new());
    let result_ok = RwSignal::new(false);
    // Persistent, dismissible restart-required banner. Populated only when a
    // save returns restart_required=true (a newly added source/controller that
    // needs a boot-wired connection); routine edits hot-reload and leave it
    // empty. `restart_dismissed` hides it after the user acknowledges.
    let restart_reasons: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    let restart_dismissed = RwSignal::new(false);

    let discovered: RwSignal<Vec<DiscoveredGateway>> = RwSignal::new(Vec::new());
    let discovering = RwSignal::new(false);
    let discovered_once = RwSignal::new(false);

    // A rain gauge whose daily total fell in the middle of the day: its card
    // proposes that time as the reset time. The button opens the editor with
    // the time filled in and the cursor on it; Save is the user's.
    let focus_reset_time = RwSignal::new(false);
    // The health API's word and last report for each source.
    let health: RwSignal<Vec<SourceHealth>> = RwSignal::new(Vec::new());
    // The sheet with the three ways to add a device.
    let add_open = RwSignal::new(false);

    // The view is URL state, so it survives a reload, a shared link and Back.
    let loc = use_location();
    let view_key = Memo::new(move |_| view_of(&loc.search.get()));
    let picked = RwSignal::new(view_key.get_untracked().to_string());
    Effect::new(move |_| picked.set(view_key.get().to_string()));
    let navigate = use_navigate();
    let go = Callback::new(move |(view, scroll): (String, bool)| {
        // The standalone address keeps its path.
        let to = if loc
            .pathname
            .get_untracked()
            .trim_end_matches('/')
            .ends_with("/settings/devices")
        {
            format!("/settings/devices?view={view}")
        } else {
            format!("/settings?section=devices&view={view}")
        };
        navigate(
            &to,
            NavigateOptions {
                scroll,
                ..Default::default()
            },
        );
    });
    // The control stays where it is on the screen.
    let go_view = Callback::new(move |view: String| go.run((view, false)));
    let rain_fall = RainFall::new(Callback::new(move |(id, minute): (String, u32)| {
        if let Some(mut entry) = find_entry(&config.get_untracked(), "sources", &id) {
            focus_reset_time.set(with_reset_time(&mut entry, minute));
            sel.set(Sel::EditSource(entry));
        }
    }));

    // Called only from the hydrate-gated effects below; SSR builds never
    // invoke it.
    #[allow(unused_variables)]
    let refresh = move || {
        #[cfg(feature = "hydrate")]
        wasm_bindgen_futures::spawn_local(async move {
            // The catalog first: it decides which sources are rows here, so a
            // weather service never shows as a device for a moment.
            if let Ok(kinds) = fetch_services().await {
                services.set(kinds);
            }
            match fetch_devices().await {
                Ok(list) => devices.set(list),
                Err(e) => error.set(e),
            }
            if let Ok(cfg) = get_config().await {
                config.set(cfg);
            }
            loaded.set(true);
        });
    };

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            if !opened_with_rows {
                refresh();
            }
        });
        // The word on each row follows the device list.
        Effect::new(move |_| {
            devices.track();
            wasm_bindgen_futures::spawn_local(async move {
                if let Some(sources) = fetch_health().await {
                    let _ = health.try_set(sources);
                }
            });
        });
        // Another address (a view, the section in the rail, Back) leaves an
        // open editor. One that opens a form is handled below. The config is
        // read again too: a view may have saved to it, and the rows here write
        // the whole document from this copy.
        Effect::new(move |before: Option<String>| {
            let now = loc.search.get();
            if before.is_some_and(|b| b != now) {
                sel.set(Sel::List);
                wasm_bindgen_futures::spawn_local(async move {
                    if let Ok(cfg) = get_config().await {
                        if config.try_with_untracked(|mine| *mine != cfg) == Some(true) {
                            let _ = config.try_set(cfg);
                        }
                    }
                });
            }
            now
        });
        // Deep-link handling from query params: ?add=source|controller opens the
        // matching add form, ?adopt=<host> opens the adopt-gateway form, and
        // ?discover=1 kicks off the LAN scan on mount (so a "find my gateway"
        // deep-link lands the user with discovery already running, no extra
        // click). Each branch is exclusive; a malformed value is a no-op, never a
        // dead-end.
        let q = use_query_map();
        Effect::new(move |_| {
            let q = q.get();
            if let Some(add) = q.get("add") {
                match add.as_str() {
                    "source" => sel.set(Sel::AddSource),
                    "controller" => sel.set(Sel::AddController),
                    _ => {}
                }
            } else if let Some(host) = q.get("adopt") {
                sel.set(Sel::AdoptGateway(serde_json::json!({
                    "kind": "ecowitt_gw_poll",
                    "config": { "host": host.to_string(), "poll_interval_s": 30 }
                })));
            } else if q.get("discover").is_some_and(|d| d == "1") {
                // Same scan as the "Scan the network" button (on_discover); run it
                // once on mount so the deep-link is live, not inert. Guarded so a
                // re-run while a scan is in flight does not double-fire.
                if !discovering.get_untracked() {
                    discovering.set(true);
                    wasm_bindgen_futures::spawn_local(async move {
                        if let Ok(list) = fetch_discover().await {
                            discovered.set(list);
                        }
                        discovering.set(false);
                        discovered_once.set(true);
                    });
                }
            }
        });
    }

    // Persist a committed source/controller entry: merge into the right config
    // array (controllers get default-exclusivity), PUT, then refresh devices.
    // A refused save leaves the form as it was typed and says why beside its
    // Save. If the editor was closed meanwhile, the list says it.
    let persist_entry = Callback::new(move |(mut entry, form): (serde_json::Value, SaveAnswer)| {
        let is_controller = entry.get("default").is_some();
        let array = if is_controller {
            "controllers"
        } else {
            "sources"
        };
        let id = entry
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        // A rename carries the previous id (from the source editor) so we replace
        // the right slot and migrate references to it. Strip it before storing.
        let old_id = entry
            .as_object_mut()
            .and_then(|o| o.remove("old_id"))
            .and_then(|v| v.as_str().map(str::to_string))
            .filter(|s| !s.is_empty() && *s != id);
        // The slot to overwrite: the OLD id on a rename, otherwise the current id.
        let match_id = old_id.clone().unwrap_or_else(|| id.clone());
        let before = config.get_untracked();
        let mut cfg = before.clone();
        if !cfg.is_object() {
            cfg = serde_json::json!({});
        }
        if is_controller && entry.get("default").and_then(|v| v.as_bool()) == Some(true) {
            if let Some(arr) = cfg.get_mut("controllers").and_then(|v| v.as_array_mut()) {
                for c in arr.iter_mut() {
                    if c.get("id").and_then(|v| v.as_str()) != Some(id.as_str()) {
                        if let Some(obj) = c.as_object_mut() {
                            obj.insert("default".into(), serde_json::Value::Bool(false));
                        }
                    }
                }
            }
        }
        if let Some(arr) = cfg.as_object_mut().and_then(|o| {
            o.entry(array)
                .or_insert(serde_json::json!([]))
                .as_array_mut()
        }) {
            if let Some(slot) = arr
                .iter_mut()
                .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(match_id.as_str()))
            {
                *slot = entry;
            } else {
                arr.push(entry);
            }
        }
        // Rename: repoint every reference to the old id at the new id so a rename
        // never orphans anything. A SOURCE rename repoints per-reading picks, the
        // forecast source pin, and zone soil bindings. A CONTROLLER rename repoints
        // every zone whose controller_id named the old id (the sole config
        // reference to a controller id), so no zone is left firing from a gone
        // controller (which would trip zone controller_id_invalid).
        if let Some(old) = &old_id {
            if is_controller {
                migrate_controller_id_refs(&mut cfg, old, &id);
            } else {
                migrate_source_id_refs(&mut cfg, old, &id);
            }
        }
        config.set(cfg.clone());
        result_msg.set(String::new());
        // The PUT body is the same config plus a TRANSIENT rename hint. On a
        // rename the entry now lives under the NEW id, but its redacted secrets
        // ("***redacted***" from the GET) are only restorable from the OLD stored
        // id, so the server needs the mapping to unredact them; without it the
        // sentinel survives and the PUT 400s. The hint is stripped server-side
        // before validate/persist and never touches the local config signal.
        let mut put_body = cfg;
        if let Some(old) = &old_id {
            let mut renames = serde_json::Map::new();
            renames.insert(id.clone(), serde_json::Value::String(old.clone()));
            put_body["__renames"] = serde_json::Value::Object(renames);
        }
        form.saving.set(true);
        #[cfg(feature = "hydrate")]
        wasm_bindgen_futures::spawn_local(async move {
            let answer = put_config(&put_body).await;
            if answer.is_err() {
                // The optimistic config.set above may hold a rename's mutated
                // state (new id + migrated refs) that the server rejected.
                // Take the authoritative config, or at least the one before
                // this save, so the local signal is not left dirty for the
                // next save attempt (which would otherwise miss the old slot
                // and pile on more entries).
                config.set(get_config().await.unwrap_or(before));
            }
            // A signal that hands its value back is gone, and the editor with it.
            let closed = form.saving.try_set(false).is_some();
            match answer {
                Ok(outcome) => {
                    crate::components::settings_ui::toast_saved(
                        result_msg,
                        result_ok,
                        outcome.save_confirmation(),
                    );
                    // A newly added source/controller that needs a boot-wired
                    // connection raises the dismissible banner with the server's
                    // reasons; an empty list (the hot-reload path) clears it.
                    restart_dismissed.set(false);
                    restart_reasons.set(outcome.restart_reasons);
                    if !closed {
                        sel.set(Sel::List);
                    }
                    // give the registry a beat to reload, then refresh the list
                    match fetch_devices().await {
                        Ok(list) => devices.set(list),
                        Err(e) => error.set(e),
                    }
                }
                Err(e) => {
                    if let Some(e) = form.problem.try_set(e) {
                        result_ok.set(false);
                        result_msg.set(e);
                    }
                }
            }
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = (put_body, before, form.problem);
    });

    // Apply the controller editor's bulk-bind table. This writes the ZONES
    // half of the config from inside a CONTROLLER editor, so it is threaded
    // in explicitly rather than routed through persist_entry (which owns
    // controller/source entries and would misread a zone write as one).
    // Commit-immediately, matching this page's idiom for every other edit.
    // `problem` is the table's own line: what stopped a bind is said there.
    let bind_zones_for = move |controller_id: String, problem: RwSignal<String>| {
        Callback::new(move |binds: Vec<ZoneBind>| {
            let mut cfg = config.get_untracked();
            let outcome = apply_zone_binds(&mut cfg, &controller_id, &binds);
            if !matches!(outcome, BindOutcome::Applied { bound: 1.., .. }) {
                problem.set(bind_message(&outcome));
                return;
            }
            config.set(cfg.clone());
            #[cfg(feature = "hydrate")]
            wasm_bindgen_futures::spawn_local(async move {
                match put_config(&cfg).await {
                    // `saved`, not `outcome`: the enclosing closure's `outcome`
                    // is the BindOutcome from apply_zone_binds above.
                    Ok(saved) => {
                        crate::components::settings_ui::toast_saved(
                            result_msg,
                            result_ok,
                            "Zones bound. A new binding takes effect on the next start.",
                        );
                        restart_dismissed.set(false);
                        restart_reasons.set(saved.restart_reasons);
                    }
                    Err(e) => {
                        if let Some(e) = problem.try_set(e) {
                            result_ok.set(false);
                            result_msg.set(e);
                        }
                        // Re-pull the authoritative config so a rejected bind
                        // does not leave the local signal dirty.
                        if let Ok(fresh) = get_config().await {
                            config.set(fresh);
                        }
                    }
                }
            });
            #[cfg(not(feature = "hydrate"))]
            let _ = cfg;
        })
    };

    /// Existing zones as (slug, display name, current controller_station)
    /// for the bulk-bind table. The station lets each scanned row pre-select
    /// the zone it is already bound to, so checking a working install cannot
    /// read as "nothing here is bound yet".
    fn zone_options(cfg: &serde_json::Value) -> Vec<(String, String, String)> {
        cfg.get("zones")
            .and_then(|z| z.as_object())
            .map(|m| {
                m.iter()
                    .map(|(slug, z)| {
                        (
                            slug.clone(),
                            z.get("display_name")
                                .and_then(|v| v.as_str())
                                .unwrap_or(slug)
                                .to_string(),
                            z.get("controller_station")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    let on_cancel = Callback::new(move |()| sel.set(Sel::List));

    // Refetch BOTH the device list AND the cloud catalog after a mutation, so a
    // toggled/removed source stops rendering everywhere at once (the card status
    // word reads the catalog; a removed cloud source must also drop back into the
    // panel's discovery list, which the catalog's `already_configured` drives).
    // Also re-pulls the authoritative config so the local signal is never left
    // dirty. Only the hydrate build runs it.
    #[cfg(feature = "hydrate")]
    let refetch_after_mutation = move || {
        wasm_bindgen_futures::spawn_local(async move {
            if let Ok(cfg) = get_config().await {
                config.set(cfg);
            }
            if let Ok(kinds) = fetch_services().await {
                services.set(kinds);
            }
            match fetch_devices().await {
                Ok(list) => devices.set(list),
                Err(e) => error.set(e),
            }
            // Tell the CloudWeatherServices panel (its own catalog signal) to
            // refetch so its matrix + discovery are not left stale.
            panel_reload.update(|n| *n += 1);
        });
    };

    // TOGGLE a native source on/off from its device card. Flips that source
    // entry's `enabled` flag in config (OPTIMISTIC: set the local signal first),
    // PUTs, and on error re-pulls config+devices+catalog so the optimistic state is
    // not left dirty. `source_id` is the REAL config source id (never a kind-join),
    // taken from the device's `source_id` backlink stripped of its "source:" prefix.
    #[allow(unused_variables)]
    let on_toggle = Callback::new(move |(device_id, on): (String, bool)| {
        let mut cfg = config.get();
        // The device id says which config array the entry lives in:
        // `source:<id>` or `controller:<id>`.
        let (array, entry_id, noun) = toggle_target(&device_id);
        // Optimistically flip the entry in the local config signal so the card
        // reflects the new state immediately.
        if let Some(arr) = cfg.get_mut(array).and_then(|v| v.as_array_mut()) {
            if let Some(slot) = arr
                .iter_mut()
                .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(entry_id.as_str()))
            {
                if let Some(obj) = slot.as_object_mut() {
                    obj.insert("enabled".into(), serde_json::Value::Bool(on));
                }
            }
        }
        config.set(cfg.clone());
        result_msg.set(String::new());
        #[cfg(feature = "hydrate")]
        wasm_bindgen_futures::spawn_local(async move {
            match put_config(&cfg).await {
                Ok(outcome) => {
                    crate::components::settings_ui::toast_saved(
                        result_msg,
                        result_ok,
                        &outcome.confirmation(&format!(
                            "{noun} turned {}.",
                            if on { "on" } else { "off" }
                        )),
                    );
                    restart_dismissed.set(false);
                    restart_reasons.set(outcome.restart_reasons);
                    if let Ok(list) = fetch_devices().await {
                        devices.set(list);
                    }
                    if let Ok(kinds) = fetch_services().await {
                        services.set(kinds);
                    }
                    // Refresh the CloudWeatherServices panel (its own catalog) too.
                    panel_reload.update(|n| *n += 1);
                }
                Err(e) => {
                    result_ok.set(false);
                    result_msg.set(e);
                    refetch_after_mutation();
                }
            }
        });
    });

    // REMOVE a native source from its device card. REFERENCE-SAFE: before the PUT
    // it drops the source from config.sources AND clears every reference to that id
    // (per-reading picks, the forecast pin, zone soil bindings) via
    // `clear_source_id_refs`, so nothing dangles on a gone source. The confirm sheet
    // names the FRIENDLY source (the device name), never the raw id/slug. On success
    // it refetches devices + catalog (so the removed source stops rendering in the
    // card list AND reappears in the panel's discovery list).
    //
    // Two-step, on the shared ConfirmSheet idiom: a sheet does not block and hand
    // back a bool the way the old native confirm() did, so the handler splits. The
    // card's Remove only STAGES the source id and opens the sheet (mounted once in
    // the page view below); `do_remove_source` runs from its on_confirm.
    let pending_remove_source: RwSignal<Option<String>> = RwSignal::new(None);
    let remove_source_open = RwSignal::new(false);
    let on_remove = Callback::new(move |source_id: String| {
        pending_remove_source.set(Some(source_id));
        remove_source_open.set(true);
    });
    // Runs from the sheet's on_confirm, after it has closed. The staged id is
    // deliberately NOT cleared here: the sheet fades out over ~180ms and keeps
    // painting its body (which reads this signal for the source name) the whole
    // time, so clearing it would blank the name mid-exit. Every open overwrites
    // it, so a stale value is inert.
    let do_remove_source = Callback::new(move |()| {
        let Some(source_id) = pending_remove_source.get_untracked() else {
            return;
        };
        let mut cfg = config.get();
        // Drop the source entry.
        if let Some(arr) = cfg.get_mut("sources").and_then(|v| v.as_array_mut()) {
            arr.retain(|e| e.get("id").and_then(|v| v.as_str()) != Some(source_id.as_str()));
        }
        // Clean every reference to the gone id (all three kinds) so nothing orphans.
        clear_source_id_refs(&mut cfg, &source_id);
        config.set(cfg.clone());
        result_msg.set(String::new());
        #[cfg(feature = "hydrate")]
        wasm_bindgen_futures::spawn_local(async move {
            match put_config(&cfg).await {
                Ok(outcome) => {
                    crate::components::settings_ui::toast_saved(
                        result_msg,
                        result_ok,
                        &outcome.confirmation("Source removed."),
                    );
                    restart_dismissed.set(false);
                    restart_reasons.set(outcome.restart_reasons);
                    sel.set(Sel::List);
                    if let Ok(list) = fetch_devices().await {
                        devices.set(list);
                    }
                    if let Ok(kinds) = fetch_services().await {
                        services.set(kinds);
                    }
                    // Refresh the CloudWeatherServices panel: the removed source
                    // must reappear in its discovery list (and drop from the matrix).
                    panel_reload.update(|n| *n += 1);
                }
                Err(e) => {
                    result_ok.set(false);
                    result_msg.set(e);
                    refetch_after_mutation();
                }
            }
        });
    });

    // BIND a soil probe to a zone (or unbind: empty slug) straight from its
    // device card. One binding per probe: any zone currently holding this
    // probe id is cleared first, then the chosen zone (if any) takes it. Same
    // read-modify-write + put_config path as every other card mutation.
    let on_bind_soil = Callback::new(move |(probe_id, zone_slug): (String, String)| {
        let mut cfg = config.get();
        if let Some(zones) = cfg.get_mut("zones").and_then(|v| v.as_object_mut()) {
            crate::config::soil::bind_json(zones, &probe_id, &zone_slug);
        }
        config.set(cfg.clone());
        result_msg.set(String::new());
        #[cfg(feature = "hydrate")]
        wasm_bindgen_futures::spawn_local(async move {
            match put_config(&cfg).await {
                Ok(outcome) => {
                    crate::components::settings_ui::toast_saved(
                        result_msg,
                        result_ok,
                        if zone_slug.is_empty() {
                            "Probe unbound. The zone waters on schedule and forecast."
                        } else {
                            "Probe bound to the zone."
                        },
                    );
                    restart_dismissed.set(false);
                    restart_reasons.set(outcome.restart_reasons);
                    // No device-list refetch here on purpose: rebuilding the
                    // card list collapses the expanded card the user is
                    // binding probes on, and a bind only mutates zone config
                    // (which the soil rows already read reactively from the
                    // config signal). The children themselves are unchanged.
                }
                Err(e) => {
                    result_ok.set(false);
                    result_msg.set(e);
                    refetch_after_mutation();
                }
            }
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = zone_slug;
    });

    // REMOVE a soil probe from its device card: clears any zone binding (which
    // also silences that zone's offline warning) and, when the gateway login is
    // configured on the source, unregisters the sensor on the gateway too. Same
    // endpoint the soil-probe manager uses; the result toast reports each side
    // honestly.
    //
    // Same two-step as the source removal above: the card's Remove stages the
    // probe id and opens its own ConfirmSheet (a separate question, so a separate
    // sheet); `do_remove_soil` runs from that sheet's on_confirm.
    let pending_remove_probe: RwSignal<Option<String>> = RwSignal::new(None);
    let remove_probe_open = RwSignal::new(false);
    let on_remove_soil = Callback::new(move |probe_id: String| {
        pending_remove_probe.set(Some(probe_id));
        remove_probe_open.set(true);
    });
    let do_remove_soil = Callback::new(move |()| {
        let Some(probe_id) = pending_remove_probe.get_untracked() else {
            return;
        };
        pending_remove_probe.set(None);
        #[cfg(feature = "hydrate")]
        {
            result_msg.set(String::new());
            wasm_bindgen_futures::spawn_local(async move {
                match crate::components::settings::sensors::remove_soil_probe(probe_id, true).await
                {
                    Ok(r) => {
                        crate::components::settings_ui::toast_saved(
                            result_msg,
                            result_ok,
                            &format!(
                                "Probe removed ({} zone binding{} cleared). {}",
                                r.zones_unbound,
                                if r.zones_unbound == 1 { "" } else { "s" },
                                r.detail
                            ),
                        );
                        if let Ok(list) = fetch_devices().await {
                            devices.set(list);
                        }
                        if let Ok(cfg) = get_config().await {
                            config.set(cfg);
                        }
                    }
                    Err(e) => {
                        result_ok.set(false);
                        result_msg.set(e);
                    }
                }
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = probe_id;
    });

    // Edit dispatch from a device card: resolve the device id to its config
    // entry and open the right editor. Card only calls this for editable cards.
    let on_edit = Callback::new(move |dev_id: String| {
        let cfg = config.get();
        if let Some(rest) = dev_id.strip_prefix("source:") {
            if let Some(entry) = find_entry(&cfg, "sources", rest) {
                sel.set(Sel::EditSource(entry));
            }
        } else if let Some(rest) = dev_id.strip_prefix("controller:") {
            if let Some(entry) = find_entry(&cfg, "controllers", rest) {
                sel.set(Sel::EditController(entry));
            }
        }
    });

    // "Change" on a row's reset line: its editor, at that field.
    let on_change_reset = Callback::new(move |id: String| {
        focus_reset_time.set(true);
        on_edit.run(format!("source:{id}"));
    });

    // When an editor opens (sel leaves List), bring the top of the page into
    // view. Clicking Edit on a card far down the list otherwise leaves the
    // browser scrolled where the click happened, so the editor swaps in above
    // the fold and reads as "it shifted down". Defer past the DOM swap (the same
    // TimeoutFuture(0) trick used elsewhere), then scroll to the top.
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let opening = !matches!(sel.get(), Sel::List);
        if opening {
            wasm_bindgen_futures::spawn_local(async move {
                gloo_timers::future::TimeoutFuture::new(0).await;
                let Some(win) = web_sys::window() else {
                    return;
                };
                win.scroll_to_with_x_and_y(0.0, 0.0);
                // Opened for the reset time: go to it.
                if focus_reset_time.get_untracked() {
                    focus_reset_time.set(false);
                    focus_reset_field();
                }
            });
        }
    });

    let on_adopt = Callback::new(move |host: String| {
        sel.set(Sel::AdoptGateway(serde_json::json!({
            "kind": "ecowitt_gw_poll",
            "config": { "host": host, "poll_interval_s": 30 }
        })));
    });

    let on_discover = move || {
        #[cfg(feature = "hydrate")]
        {
            discovering.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                if let Ok(list) = fetch_discover().await {
                    discovered.set(list);
                }
                discovering.set(false);
                discovered_once.set(true);
            });
        }
    };

    // What is on the page: the owner's own devices as rows, in two lists. A
    // weather service in use has its row under Weather services, so here one
    // line names it (exactly once, see `shown_in_services`).
    let device_lists = move || {
        let all = devices.get();
        if all.is_empty() {
            if !loaded.get() {
                return view! { <p class="settings-empty">"Loading devices\u{2026}"</p> }
                    .into_any();
            }
            if !error.get().is_empty() {
                return view! { <p class="settings-empty">"Could not load devices."</p> }
                    .into_any();
            }
            return view! {
                // FIRST-RUN ONLY: the model in one glance. A user with devices
                // already knows it.
                <div class="entity-pipeline" aria-hidden="true">
                    <span class="entity-badge entity-badge--source">"Source"</span>
                    <span class="entity-pipeline__rel">"carries \u{2192}"</span>
                    <span class="entity-badge entity-badge--sensor">"Sensors"</span>
                    <span class="entity-pipeline__rel" class:u-muted=true>"bind to \u{2192}"</span>
                    <span class="entity-badge entity-badge--zone" class:u-muted=true>"Zones"</span>
                    <span class="entity-pipeline__rel" class:u-muted=true>"\u{2190} run by"</span>
                    <span class="entity-badge entity-badge--controller" class:u-muted=true>"Controller"</span>
                </div>
                // The shared empty state has a link; it opens the same sheet as
                // the button does, and works as a link without one.
                <div on:click=move |ev| {
                    if is_link_click(&ev) {
                        ev.prevent_default();
                        add_open.set(true);
                    }
                }>
                    <EmptyState
                        title="No devices yet"
                        body="Add a weather source or a controller, or scan your network."
                        cta_label="Add a device"
                        cta_href="/settings?section=devices&add=source"
                    />
                </div>
            }
            .into_any();
        }
        let services: Vec<Device> = services.with(|kinds| {
            all.iter()
                .filter(|d| shown_in_services(d, &all, kinds))
                .cloned()
                .collect()
        });
        let (controllers, sources): (Vec<_>, Vec<_>) = all
            .into_iter()
            .filter(|d| !services.iter().any(|s| s.id == d.id))
            .partition(|d| d.kind == "irrigation_controller");
        let rows = |list: Vec<Device>| {
            list.into_iter()
                .map(|dev| {
                    view! {
                        <DeviceRow
                            dev=dev
                            health=health
                            config=config
                            rain_fall=rain_fall
                            on_edit=on_edit
                            on_change_reset=on_change_reset
                            on_toggle=on_toggle
                            on_remove=on_remove
                            on_bind_soil=on_bind_soil
                            on_remove_soil=on_remove_soil
                        />
                    }
                })
                .collect_view()
        };
        let on_names: Vec<String> = services
            .iter()
            .filter(|d| d.enabled != Some(false))
            .filter_map(|d| d.source_kind.as_deref())
            .map(crate::components::sources_form::friendly_source_name)
            .collect();
        view! {
            <section class="panel">
                <h2 class="device-list__title">
                    "Weather sources"
                    <span class="settings-checklist__count">{sources.len()}</span>
                </h2>
                {if sources.is_empty() {
                    view! { <p class="settings-empty">"No station or sensor of your own yet."</p> }.into_any()
                } else {
                    view! { <ul class="device-list__rows">{rows(sources)}</ul> }.into_any()
                }}
                {(!on_names.is_empty()).then(|| view! {
                    <p class="device-list__services">
                        <span>{format!("Also on: {}.", on_names.join(", "))}</span>
                        <Button variant="ghost" size="sm" on_click=Callback::new(move |_| go.run(("services".into(), true)))>
                            "Weather services"
                        </Button>
                    </p>
                })}
            </section>
            <section class="panel">
                <h2 class="device-list__title">
                    "Controllers"
                    <span class="settings-checklist__count">{controllers.len()}</span>
                </h2>
                {if controllers.is_empty() {
                    view! { <p class="settings-empty">"No controller yet."</p> }.into_any()
                } else {
                    view! { <ul class="device-list__rows">{rows(controllers)}</ul> }.into_any()
                }}
            </section>
        }
        .into_any()
    };

    let discovery_results = move || {
        if discovering.get() {
            return view! { <p class="settings-empty" role="status">"Scanning your network\u{2026}"</p> }
                .into_any();
        }
        if !discovered_once.get() {
            return ().into_any();
        }
        let list = discovered.get();
        if list.is_empty() {
            return view! { <p class="settings-empty" role="status">"No gateways found on the LAN."</p> }
                .into_any();
        }
        view! {
            <section class="panel">
                <h2 class="device-list__title">
                    "Found on your network"
                    <span class="settings-checklist__count">{list.len()}</span>
                </h2>
                <ul class="device-list__rows">
                    {list.into_iter().map(|gw| found_row(gw, on_adopt)).collect_view()}
                </ul>
            </section>
        }
        .into_any()
    };

    // Zones the source editor's mapping rows can bind a soil probe to. The
    // editor was opened from here without them, so every soil row showed an
    // empty zone list and looked unbound, and touching it cleared the zone.
    let zone_slugs =
        Memo::new(move |_| crate::components::sources_form::zone_choices(&config.get()));

    // The editor pane (shown when sel != List), else the browse list.
    let detail = move || {
        let (problem, saving) = (RwSignal::new(String::new()), RwSignal::new(false));
        let on_commit = Callback::new(move |entry: serde_json::Value| {
            persist_entry.run((entry, SaveAnswer { problem, saving }));
        });
        match sel.get() {
        Sel::AddSource => view! {
            <SourceEditorPanel zone_slugs=zone_slugs problem=problem saving=saving on_commit=on_commit on_cancel=on_cancel/>
        }
        .into_any(),
        Sel::EditSource(entry) => {
            let cur_id = entry
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            // Read UNTRACKED: a save writes the config, and a tracked read here
            // would build the form again and drop what was typed when the
            // server refuses it.
            let siblings = ids_except(&config.get_untracked(), "sources", &cur_id);
            let saved = find_entry(&config.get_untracked(), "sources", &cur_id);
            view! {
                <SourceEditorPanel existing=Some(entry) saved=saved sibling_ids=siblings zone_slugs=zone_slugs problem=problem saving=saving on_commit=on_commit on_cancel=on_cancel/>
            }
            .into_any()
        }
        Sel::AdoptGateway(prefill) => view! {
            <SourceEditorPanel existing=Some(prefill) zone_slugs=zone_slugs problem=problem saving=saving on_commit=on_commit on_cancel=on_cancel/>
        }
        .into_any(),
        Sel::AddController => view! {
            // No bulk-bind table while ADDING: the controller has no id in
            // the config yet, so there is nothing for a zone to point at.
            // Save it, then reopen it to bind.
            <ControllerEditorPanel problem=problem saving=saving on_commit=on_commit on_cancel=on_cancel/>
        }
        .into_any(),
        Sel::EditController(entry) => {
            let cur_id = entry
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            // Both lists are mount-time snapshots the editor takes by value.
            // Read UNTRACKED: a bind writes the zones half of the config from
            // inside this panel, and a tracked read here would re-run this
            // arm and remount the editor, throwing away the scan results the
            // moment they were used.
            let siblings = ids_except(&config.get_untracked(), "controllers", &cur_id);
            let zone_opts = zone_options(&config.get_untracked());
            let bind_problem = RwSignal::new(String::new());
            view! {
                <ControllerEditorPanel
                    existing=Some(entry)
                    sibling_ids=siblings
                    problem=problem
                    saving=saving
                    on_commit=on_commit
                    on_cancel=on_cancel
                    zone_options=zone_opts
                    bind_problem=bind_problem
                    on_bind_zones=bind_zones_for(cur_id, bind_problem)
                />
            }
            .into_any()
        }
        Sel::List => view! {
            <div class="devices-bar">
                <SegmentedControl
                    value=picked
                    options=VIEWS.iter().map(|(key, label)| (key.to_string(), label.to_string())).collect()
                    aria_label="Devices view"
                    on_change=go_view
                />
                // With no device yet, the empty state below has the button.
                {move || (view_key.get() == "devices" && !(loaded.get() && devices.with(|d| d.is_empty()))).then(|| view! {
                    <Button variant="primary" on_click=Callback::new(move |_| add_open.set(true))>
                        "Add a device"
                    </Button>
                })}
            </div>
            {move || {
                let m = result_msg.get();
                (!m.is_empty()).then(|| {
                    let cls = if result_ok.get() { "setup-result setup-result--ok" } else { "setup-result setup-result--err" };
                    view! { <p class=cls role="status">{m}</p> }
                })
            }}
            {move || match view_key.get() {
                "services" => view! {
                    <crate::components::settings::CloudWeatherServices
                        show_chain=false
                        for_hardware=Signal::derive(move || {
                            // True when the user has ANY local weather hardware (a
                            // LAN station OR a gateway): one device kind.
                            devices.with(|d| d.iter().any(|d| is_local_weather_source(&d.kind)))
                        })
                        on_changed=Callback::new(move |()| refresh())
                        // A kind with several key fields is added in the full
                        // editor: a prefilled ADD (id editable, kind seeded).
                        on_edit_full=Callback::new(move |kind: String| {
                            sel.set(Sel::AdoptGateway(serde_json::json!({ "kind": kind })));
                        })
                        on_edit=Callback::new(move |kind: String| {
                            if let Some(entry) = config.with_untracked(|c| first_of_kind(c, &kind)) {
                                sel.set(Sel::EditSource(entry));
                            }
                        })
                        on_remove=Callback::new(move |kind: String| {
                            let id = config.with_untracked(|c| first_of_kind(c, &kind))
                                .and_then(|e| e.get("id").and_then(|v| v.as_str()).map(str::to_string));
                            if let Some(id) = id {
                                on_remove.run(id);
                            }
                        })
                        // A toggle or removal outside the panel bumps this, so
                        // its own catalog is read again.
                        reload_trigger=panel_reload
                    />
                    <crate::components::settings::forecast_tracks::ForecastTracks/>
                }
                .into_any(),
                "priority" => view! { <crate::components::settings::SettingsDataSources/> }.into_any(),
                _ => view! { {discovery_results} {device_lists} }.into_any(),
            }}
        }
        .into_any(),
    }
    };

    // An editor brings its own title, so the page's steps back for it.
    let editing = Signal::derive(move || sel.with(|s| !matches!(s, Sel::List)));
    view! {
        <SettingsPage
            title="Devices"
            help="devices"
            intro="The stations, controllers and weather services LocalSky works with."
            editing=editing
        >
            <crate::components::settings::RestartBanner reasons=restart_reasons dismissed=restart_dismissed/>
            {detail}
            <Sheet open=add_open title="Add a device">
                <ul class="device-choices">
                    {add_choice("Weather source", "A station, gauge, gateway or feed that brings readings in.", Callback::new(move |()| {
                        add_open.set(false);
                        sel.set(Sel::AddSource);
                    }))}
                    {add_choice("Controller", "The irrigation controller that runs your zones.", Callback::new(move |()| {
                        add_open.set(false);
                        sel.set(Sel::AddController);
                    }))}
                    {add_choice("Scan the network", "Look for a weather gateway on your network.", Callback::new(move |()| {
                        add_open.set(false);
                        on_discover();
                    }))}
                </ul>
            </Sheet>
            // Both removal confirms are mounted here, once and
            // unconditionally: a card's Remove only stages what the question is
            // about and opens the matching sheet. One sheet per question.
            <ConfirmSheet
                visible=remove_source_open
                title="Remove this source?"
                body=Signal::derive(move || {
                    // Names the FRIENDLY source, resolved the same way the old
                    // confirm() did: the device whose backlink is the staged id.
                    let id = pending_remove_source.get().unwrap_or_default();
                    let friendly = devices
                        .get()
                        .into_iter()
                        .find(|d| d.source_id.as_deref() == Some(id.as_str()))
                        .map(|d| d.name)
                        .unwrap_or_else(|| id.clone());
                    format!(
                        "This deletes \u{201c}{friendly}\u{201d} and clears every reading \
                         pick, forecast pin, and zone soil sensor that used it. This \
                         cannot be undone."
                    )
                })
                confirm_label=Signal::derive(|| "Remove source".to_string())
                danger=true
                on_confirm=do_remove_source
            />
            <ConfirmSheet
                visible=remove_probe_open
                title="Remove this soil probe?"
                body=Signal::derive(|| crate::voice::REMOVE_PROBE_BODY.to_string())
                confirm_label=Signal::derive(|| "Remove probe".to_string())
                danger=true
                on_confirm=do_remove_soil
            />
        </SettingsPage>
    }
}

/// A discovered (not-yet-configured) gateway: model, IP, MAC, and an Adopt
/// action that opens the add-source form prefilled.
fn found_row(gw: DiscoveredGateway, on_adopt: Callback<String>) -> impl IntoView {
    let title = if gw.model.is_empty() {
        format!("{} gateway", gw.vendor)
    } else {
        gw.model.clone()
    };
    let subtitle = format!("{} · {}", gw.ip, gw.mac);
    let host = gw.suggested_host.clone();
    view! {
        <li class="device-row">
            <div class="device-row__id">
                <span class="device-row__name">{title}</span>
                <span class="device-row__kind">{subtitle}</span>
            </div>
            <div class="device-row__control">
                <Button variant="secondary" size="sm" on_click=Callback::new(move |_| on_adopt.run(host.clone()))>
                    "Adopt as source"
                </Button>
            </div>
        </li>
    }
}

/// Repoint every config reference to a renamed source id from `old` to `new`:
/// the per-reading picks (`field_source_overrides` values), the forecast source
/// pin (`forecast_provider`), and each zone's soil binding
/// (`soil_sensor_id = "source:<id>:soilmoisture_<zone>"`). Called only on a
/// source rename so it never leaves an orphan, which would blank a pick or a
/// soil sensor and trip zone_soil_source_missing. Operates on the config JSON
/// (the same value persist_entry PUTs), so all three migrations land atomically
/// with the rename in one save.
fn migrate_source_id_refs(cfg: &mut serde_json::Value, old: &str, new: &str) {
    let Some(root) = cfg.as_object_mut() else {
        return;
    };
    // Per-reading picks: field -> source id, so the VALUES reference the source.
    if let Some(map) = root
        .get_mut("field_source_overrides")
        .and_then(|v| v.as_object_mut())
    {
        for v in map.values_mut() {
            if v.as_str() == Some(old) {
                *v = serde_json::Value::String(new.to_string());
            }
        }
    }
    // Forecast source pin: a bare source id.
    if root.get("forecast_provider").and_then(|v| v.as_str()) == Some(old) {
        root.insert(
            "forecast_provider".into(),
            serde_json::Value::String(new.to_string()),
        );
    }
    // Zone soil bindings: "source:<old>:soilmoisture_<zone>" -> repoint the id,
    // preserving the rest of the composite key.
    let old_prefix = format!("source:{old}:");
    if let Some(zones) = root.get_mut("zones").and_then(|v| v.as_object_mut()) {
        for z in zones.values_mut() {
            let Some(zobj) = z.as_object_mut() else {
                continue;
            };
            let repointed = zobj
                .get("soil_sensor_id")
                .and_then(|v| v.as_str())
                .and_then(|s| s.strip_prefix(&old_prefix))
                .map(|rest| format!("source:{new}:{rest}"));
            if let Some(probes) = zobj.get_mut("soil_probes").and_then(|v| v.as_array_mut()) {
                for probe in probes {
                    if let Some(rest) = probe
                        .get("sensor_id")
                        .and_then(|v| v.as_str())
                        .and_then(|s| s.strip_prefix(&old_prefix))
                    {
                        probe["sensor_id"] = serde_json::json!(format!("source:{new}:{rest}"));
                    }
                }
            }
            if let Some(newval) = repointed {
                zobj.insert("soil_sensor_id".into(), serde_json::Value::String(newval));
            }
        }
    }
    // Per-field priority + backup chains: field -> ORDERED [source id, ...].
    // The chain editor (data_sources.rs) made this the CANONICAL store for
    // per-field ownership (it clears field_source_overrides on save), so a
    // rename that skipped it silently dropped the user's custom order and left
    // the chain editor rendering a struck-through ghost row. Rewrite every
    // occurrence of `old` inside each chain, preserving order.
    if let Some(chains) = root
        .get_mut("field_source_chains")
        .and_then(|v| v.as_object_mut())
    {
        for chain in chains.values_mut() {
            if let Some(arr) = chain.as_array_mut() {
                for entry in arr.iter_mut() {
                    if entry.as_str() == Some(old) {
                        *entry = serde_json::Value::String(new.to_string());
                    }
                }
            }
        }
    }
}

/// Repoint every config reference to a renamed controller id from `old` to
/// `new`. The AUDITED reference set is a single kind: each zone's
/// `controller_id` (which zone fires from which controller). Called only on a
/// controller rename so it never leaves a zone pinned to a gone controller,
/// which would trip `controller_id_invalid` on save/load. Operates on the config
/// JSON (the same value `persist_entry` PUTs), so the migration lands atomically
/// with the rename in one save. Mirrors `migrate_source_id_refs`.
///
/// Deliberately NOT touched:
///   * `ControllerEntry.default` is a boolean intrinsic to the renamed entry
///     (not an id reference), so it rides along with the entry unchanged.
///   * The `controller_id` fields inside Hydrawise / Rain Bird configs are VENDOR
///     device serials living INSIDE the renamed entry's own config, not
///     references to a LocalSky controller id, so they must not be rewritten.
///   * Historical run records (runs / active_runs, keyed by controller_id) are
///     an immutable audit log, not config, and are left as-is exactly like a
///     source rename leaves history alone.
fn migrate_controller_id_refs(cfg: &mut serde_json::Value, old: &str, new: &str) {
    let Some(root) = cfg.as_object_mut() else {
        return;
    };
    // Zones: each zone's `controller_id` names the controller that fires it. This
    // is the only config reference to a controller id; repoint every zone that
    // named the old id, leaving zones on other controllers untouched.
    if let Some(zones) = root.get_mut("zones").and_then(|v| v.as_object_mut()) {
        for z in zones.values_mut() {
            let Some(zobj) = z.as_object_mut() else {
                continue;
            };
            if zobj.get("controller_id").and_then(|v| v.as_str()) == Some(old) {
                zobj.insert(
                    "controller_id".into(),
                    serde_json::Value::String(new.to_string()),
                );
            }
        }
    }
}

/// The REMOVE-variant of `migrate_source_id_refs`: when a source is deleted, clear
/// every config reference to its id so nothing points at a now-gone source (which
/// would blank a pick / a soil sensor and trip zone_soil_source_missing). It clears
/// the SAME three reference kinds the rename migrates, but by REMOVAL rather than
/// repoint:
///   * per-reading picks (`field_source_overrides` values == id) -> drop the entry,
///     so the reading falls back to Auto,
///   * the forecast source pin (`forecast_provider` == id) -> set to null,
///   * each zone soil binding (`soil_sensor_id` starting "source:<id>:") -> null.
/// Called by the host's on_remove BEFORE the PUT (on the same config value that is
/// PUT), so the delete + the reference cleanup land atomically in one save.
/// Unrelated references (a different source's picks / pin / soil) are untouched.
fn clear_source_id_refs(cfg: &mut serde_json::Value, id: &str) {
    let Some(root) = cfg.as_object_mut() else {
        return;
    };
    // Per-reading picks: drop every field whose VALUE pins the removed id, so the
    // reading returns to Auto rather than dangling on a gone source.
    if let Some(map) = root
        .get_mut("field_source_overrides")
        .and_then(|v| v.as_object_mut())
    {
        map.retain(|_, v| v.as_str() != Some(id));
    }
    // Forecast source pin: null it if it named the removed id.
    if root.get("forecast_provider").and_then(|v| v.as_str()) == Some(id) {
        root.insert("forecast_provider".into(), serde_json::Value::Null);
    }
    // Zone soil bindings: null any "source:<id>:soilmoisture_<zone>" so the zone
    // no longer references the gone source.
    let prefix = format!("source:{id}:");
    if let Some(zones) = root.get_mut("zones").and_then(|v| v.as_object_mut()) {
        for z in zones.values_mut() {
            let Some(zobj) = z.as_object_mut() else {
                continue;
            };
            let points_at_removed = zobj
                .get("soil_sensor_id")
                .and_then(|v| v.as_str())
                .is_some_and(|s| s.starts_with(&prefix));
            if let Some(probes) = zobj.get_mut("soil_probes").and_then(|v| v.as_array_mut()) {
                probes.retain(|p| {
                    !p.get("sensor_id")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| s.starts_with(&prefix))
                });
            }
            if points_at_removed {
                zobj.insert("soil_sensor_id".into(), serde_json::Value::Null);
            }
        }
    }
    // Per-field chains: drop the removed id from every chain, and drop a chain
    // that becomes empty (so the field returns to Automatic order rather than
    // rendering a permanent struck-through ghost row + a false "primary is off"
    // warning in the chain editor).
    if let Some(chains) = root
        .get_mut("field_source_chains")
        .and_then(|v| v.as_object_mut())
    {
        for chain in chains.values_mut() {
            if let Some(arr) = chain.as_array_mut() {
                arr.retain(|entry| entry.as_str() != Some(id));
            }
        }
        chains.retain(|_, chain| chain.as_array().is_some_and(|a| !a.is_empty()));
    }
}

/// The three views of the page: the key in the address, and its name.
const VIEWS: [(&str, &str); 3] = [
    ("devices", "Your devices"),
    ("services", "Weather services"),
    ("priority", "Reading priority"),
];

/// The view an address names. The old Data sources address is Reading
/// priority; anything unknown is the devices.
fn view_of(search: &str) -> &'static str {
    let param = |name: &str| {
        search
            .trim_start_matches('?')
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
    };
    let key =
        param("view").or_else(|| (param("section") == Some("data-sources")).then_some("priority"));
    VIEWS
        .iter()
        .map(|(k, _)| *k)
        .find(|k| Some(*k) == key)
        .unwrap_or("devices")
}

/// The first source entry of a kind, the one a weather service's row is about.
fn first_of_kind(config: &serde_json::Value, kind: &str) -> Option<serde_json::Value> {
    config
        .get("sources")?
        .as_array()?
        .iter()
        .find(|e| e.get("kind").and_then(|v| v.as_str()) == Some(kind))
        .cloned()
}

/// True when a source has its row under Weather services instead of here. A
/// station read through its maker's cloud is the owner's own hardware and stays
/// here too, and so does every source of a kind there is more than one of: the
/// service's row can only stand for one.
fn shown_in_services(dev: &Device, all: &[Device], services: &[String]) -> bool {
    let Some(kind) = dev.source_kind.as_deref() else {
        return false;
    };
    dev.origin == "native"
        && !matches!(kind, "ambient_weather" | "netatmo" | "lacrosse")
        && services.iter().any(|service| service == kind)
        && all
            .iter()
            .filter(|d| d.source_kind.as_deref() == Some(kind))
            .count()
            == 1
}

/// True for a click on a link inside the element that listens.
fn is_link_click(ev: &leptos::ev::MouseEvent) -> bool {
    #[cfg(feature = "hydrate")]
    {
        event_target::<web_sys::Element>(ev)
            .closest("a")
            .is_ok_and(|a| a.is_some())
    }
    #[cfg(not(feature = "hydrate"))]
    {
        let _ = ev;
        false
    }
}

/// One way to add a device, in the sheet: what it is, and what it is for.
fn add_choice(name: &'static str, what_for: &'static str, choose: Callback<()>) -> impl IntoView {
    view! {
        <li>
            <button type="button" class="device-choice" on:click=move |_| choose.run(())>
                <span class="device-choice__name">{name}</span>
                " "
                <span class="device-choice__for">{what_for}</span>
                <Icon name="chevron-right" size=18u32/>
            </button>
        </li>
    }
}

/// What the health API knows about one source.
#[derive(Clone, Debug, Default, Deserialize)]
struct SourceHealth {
    id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    last_seen_epoch: Option<i64>,
}

#[cfg(feature = "hydrate")]
async fn fetch_health() -> Option<Vec<SourceHealth>> {
    #[derive(Deserialize)]
    struct Health {
        #[serde(default)]
        sources: Vec<SourceHealth>,
    }
    let resp = gloo_net::http::Request::get("/api/v1/health")
        .send()
        .await
        .ok()?;
    // Degraded health answers with an error status and the same body.
    resp.json::<Health>().await.ok().map(|h| h.sources)
}

/// The state word of a device and its color: what the health API says about a
/// source, else what its switch says.
fn state_word(dev: &Device, health: Option<&SourceHealth>) -> (&'static str, &'static str) {
    if dev.enabled == Some(false) {
        return ("dim", "Off");
    }
    if let Some(h) = health.filter(|h| !h.status.is_empty()) {
        let shown = super::source_status::presentation(&h.status, true, false);
        let slug = match shown.tone {
            "fresh" => "owner",
            "stale" => "warn",
            "offline" => "fault",
            _ => "neutral",
        };
        return (slug, shown.label);
    }
    if dev.online == Some(false) {
        return ("fault", "Offline");
    }
    ("neutral", "On")
}

/// One device: its name, kind and state, its switch and Edit at the right end,
/// then its readings and what can be done with it. Nothing opens.
#[component]
fn DeviceRow(
    dev: Device,
    health: RwSignal<Vec<SourceHealth>>,
    // Live config, for the soil rows and the reset line: a change made here or
    // anywhere shows without a refetch of the device list.
    config: RwSignal<serde_json::Value>,
    rain_fall: RainFall,
    on_edit: Callback<String>,
    on_change_reset: Callback<String>,
    on_toggle: Callback<(String, bool)>,
    on_remove: Callback<String>,
    on_bind_soil: Callback<(String, String)>,
    on_remove_soil: Callback<String>,
) -> impl IntoView {
    let name = dev.name.clone();
    let native = dev.origin == "native";
    // Every native, config-backed device is editable. The hub is the only way
    // to a controller's editor; a device Home Assistant manages has none.
    let native_controller = native && dev.id.starts_with("controller:");
    let native_source = native && dev.id.starts_with("source:");
    // The REAL config source id: Edit, the switch and Remove all address the
    // exact config entry, never one found by its kind.
    let source_id = native_source.then(|| {
        dev.source_id
            .clone()
            .unwrap_or_else(|| dev.id.trim_start_matches("source:").to_string())
    });
    let kind = match &dev.model {
        Some(m) if *m != dev.name => format!("{m} \u{00b7} {}", kind_label(&dev.kind)),
        _ => kind_label(&dev.kind).to_string(),
    };

    let state = {
        let dev = dev.clone();
        let id = source_id.clone();
        move || {
            if !native {
                return view! { "Managed in Home Assistant" }.into_any();
            }
            health.with(|all| {
                let mine = all.iter().find(|h| Some(&h.id) == id.as_ref());
                let (slug, word) = state_word(&dev, mine);
                let ago = mine
                    .and_then(|h| h.last_seen_epoch)
                    .filter(|e| *e > 0 && dev.enabled != Some(false))
                    .map(|e| format!(" \u{00b7} {}", super::cloud_weather::relative_ago(e)));
                view! { <span class=format!("cloud-word cloud-word--{slug}")>{word}</span>{ago} }
                    .into_any()
            })
        }
    };

    let switch = (native && dev.enabled.is_some()).then(|| {
        let id = dev.id.clone();
        view! {
            <Toggle
                id=format!("use-{}", dev.id)
                checked=RwSignal::new(dev.enabled != Some(false))
                label=format!("Use {name}")
                on_change=Callback::new(move |on| on_toggle.run((id.clone(), on)))
            />
        }
    });
    let edit = (native_source || native_controller).then(|| {
        let id = dev.id.clone();
        view! {
            <Button
                variant="secondary"
                size="sm"
                aria_label=format!("Edit {name}")
                on_click=Callback::new(move |_| on_edit.run(id.clone()))
            >
                "Edit"
            </Button>
        }
    });

    // Soil probes are bound to a zone here, so each has a line of its own; every
    // other reading (or zone) is named in one sentence.
    let (probes, others): (Vec<_>, Vec<_>) = dev
        .children
        .iter()
        .cloned()
        .partition(|c| c.role.as_deref() == Some("soil") && !c.id.is_empty());
    let has_soil = dev
        .children
        .iter()
        .any(|c| c.role.as_deref() == Some("soil"));
    let readings = if dev.children.is_empty() {
        "No sensors or zones listed yet.".to_string()
    } else {
        others
            .iter()
            .map(|c| c.label.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let probe_rows = probes
        .into_iter()
        .map(|c| probe_row(c, config, on_bind_soil, on_remove_soil))
        .collect_view();

    let quiet_link = |label: &'static str| {
        view! {
            <Button variant="ghost" size="sm" href="/settings?section=sensors" aria_label=format!("{label}: {name}")>
                {label}
            </Button>
        }
    };
    let probes_btn = has_soil.then(|| quiet_link("Manage probes"));
    let flow_btn = native_controller.then(|| quiet_link("Flow meter"));
    let remove_btn = source_id.clone().map(|id| {
        view! {
            <Button
                variant="ghost"
                size="sm"
                aria_label=format!("Remove {name}")
                on_click=Callback::new(move |_| on_remove.run(id.clone()))
            >
                "Remove"
            </Button>
        }
    });

    view! {
        <li class="device-row">
            <div class="device-row__id">
                <span class="device-row__name">{name.clone()}</span>
                <span class="device-row__kind">
                    {kind}
                    {(dev.also_in_ha && native).then_some(" \u{00b7} Also in Home Assistant")}
                </span>
            </div>
            <span class="device-row__status">{state}</span>
            <div class="device-row__control">{switch}{edit}</div>
            <div class="device-row__more">
                {(!readings.is_empty()).then(|| view! { <p class="device-row__readings">{readings}</p> })}
                {source_id.clone().map(|id| view! {
                    <RainResetLine source_id=id name=name.clone() config=config on_change=on_change_reset/>
                })}
                {source_id.map(|id| view! {
                    <RainFallNotice source_id=id config=config fall=rain_fall/>
                })}
                {has_soil.then(|| view! { <ul class="device-row__probes">{probe_rows}</ul> })}
                <div class="device-row__actions">{probes_btn}{flow_btn}{remove_btn}</div>
            </div>
        </li>
    }
}

/// A soil probe under its device: the zone it is bound to, and Remove.
fn probe_row(
    probe: DeviceChild,
    config: RwSignal<serde_json::Value>,
    on_bind_soil: Callback<(String, String)>,
    on_remove_soil: Callback<String>,
) -> impl IntoView {
    let label = probe.label;
    let pid = probe.id;
    let remove_pid = pid.clone();
    let select = move || {
        // (slug, name) of every zone, and the one that holds this probe.
        let mut bound: Option<String> = None;
        let zones: Vec<(String, String)> = config.with(|cfg| {
            cfg.get("zones")
                .and_then(|z| z.as_object())
                .map(|zones| {
                    zones
                        .iter()
                        .map(|(slug, z)| {
                            if crate::config::soil::json_bindings(z)
                                .iter()
                                .any(|p| p.sensor_id == pid)
                            {
                                bound = Some(slug.clone());
                            }
                            let name = z.get("display_name").and_then(|v| v.as_str());
                            (slug.clone(), name.unwrap_or(slug).to_string())
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        let pid = pid.clone();
        view! {
            <select
                class="device-row__zone"
                aria-label="Bind probe to a zone"
                on:change=move |ev| on_bind_soil.run((pid.clone(), event_target_value(&ev)))
            >
                <option value="" selected=bound.is_none()>"Not bound"</option>
                {zones
                    .into_iter()
                    .map(|(slug, name)| {
                        let is_bound = bound.as_deref() == Some(slug.as_str());
                        view! { <option value=slug selected=is_bound>{name}</option> }
                    })
                    .collect_view()}
            </select>
        }
    };
    view! {
        <li>
            <span class="device-row__probe">{label.clone()}</span>
            {select}
            <button
                type="button"
                class="soil-card__remove"
                aria-label=format!("Remove probe {label}")
                title="Remove this probe: clears its zone binding, and unregisters it on the gateway when the gateway login is set"
                on:click=move |_| on_remove_soil.run(remove_pid.clone())
            >
                "Remove"
            </button>
        </li>
    }
}

#[cfg(test)]
mod tests {
    use super::toggle_target;

    /// The card's switch writes the entry the device id names: a controller
    /// lives in `controllers`, a source in `sources`.
    #[test]
    fn toggle_routes_controllers_and_sources_to_their_arrays() {
        assert_eq!(
            toggle_target("controller:OpenSprinkler"),
            ("controllers", "OpenSprinkler".to_string(), "Controller")
        );
        assert_eq!(
            toggle_target("source:mqtt"),
            ("sources", "mqtt".to_string(), "Source")
        );
    }

    /// Every address of the page lands on a view, the old ones too.
    #[test]
    fn an_address_names_its_view() {
        for (search, view) in [
            ("", "devices"),
            ("?section=devices", "devices"),
            ("?section=devices&view=services", "services"),
            ("view=priority", "priority"),
            ("?section=data-sources", "priority"),
            ("?section=data-sources&view=devices", "devices"),
            ("?view=nonsense", "devices"),
        ] {
            assert_eq!(super::view_of(search), view, "{search}");
        }
    }

    /// A weather service in use has its row under Weather services, unless
    /// that row could not stand for it.
    #[test]
    fn a_source_is_shown_where_it_can_be_managed() {
        let device = |id: &str, kind: &str| -> super::Device {
            serde_json::from_value(serde_json::json!({
                "id": format!("source:{id}"), "kind": "weather_cloud", "name": id,
                "origin": "native", "source_kind": kind, "enabled": true
            }))
            .unwrap()
        };
        let services = ["nws", "open_meteo", "ambient_weather"].map(String::from);
        let all = [
            device("nws", "nws"),
            device("a", "open_meteo"),
            device("b", "open_meteo"),
            device("yard", "ambient_weather"),
            device("gauge", "mqtt"),
        ];
        let shown: Vec<bool> = all
            .iter()
            .map(|d| super::shown_in_services(d, &all, &services))
            .collect();
        assert_eq!(shown, [true, false, false, false, false]);
        assert!(!super::shown_in_services(&all[0], &all, &[]));
    }

    use super::{clear_source_id_refs, migrate_controller_id_refs, migrate_source_id_refs};

    // Removing a source must CLEAR all three reference kinds so nothing dangles on
    // the gone id: per-reading picks whose VALUE is the id drop out (back to Auto),
    // the forecast pin nulls if it named the id, and each zone soil binding starting
    // "source:<id>:" nulls. Unrelated references (a different source's pick / pin /
    // soil) are untouched.
    #[test]
    fn remove_clears_every_reference() {
        let mut cfg = serde_json::json!({
            "field_source_overrides": {
                "wind_speed": "ecowitt_gw",   // -> dropped
                "rain_rate": "noaa_mrms"      // unrelated, untouched
            },
            "field_source_chains": {
                // The removed id is dropped from each chain; a chain that
                // becomes empty is removed entirely, one that still has entries
                // keeps them in order.
                "temp_f": ["tempest", "ecowitt_gw", "open_meteo"],
                "pressure": ["ecowitt_gw"]
            },
            "forecast_provider": "ecowitt_gw", // -> nulled
            "zones": {
                "front_lawn": {
                    "soil_sensor_id": "source:ecowitt_gw:soilmoisture_front_lawn" // -> nulled
                },
                "back_bed": {
                    "soil_sensor_id": "source:other_src:soilmoisture_back_bed" // untouched
                },
                "no_soil": { "soil_sensor_id": serde_json::Value::Null }
            }
        });

        clear_source_id_refs(&mut cfg, "ecowitt_gw");

        // Pick that pinned the removed source is gone; the unrelated pick survives.
        assert!(cfg["field_source_overrides"].get("wind_speed").is_none());
        assert_eq!(cfg["field_source_overrides"]["rain_rate"], "noaa_mrms");
        // Chain drops the removed id but keeps order; a chain emptied by the
        // removal is dropped so the field returns to Automatic.
        assert_eq!(
            cfg["field_source_chains"]["temp_f"],
            serde_json::json!(["tempest", "open_meteo"])
        );
        assert!(cfg["field_source_chains"].get("pressure").is_none());
        // Forecast pin nulled.
        assert!(cfg["forecast_provider"].is_null());
        // The removed source's zone soil binding nulled; the other zone untouched.
        assert!(cfg["zones"]["front_lawn"]["soil_sensor_id"].is_null());
        assert_eq!(
            cfg["zones"]["back_bed"]["soil_sensor_id"],
            "source:other_src:soilmoisture_back_bed"
        );
        assert!(cfg["zones"]["no_soil"]["soil_sensor_id"].is_null());
    }

    // Removing a source nothing references is a clean no-op (and must not panic on a
    // config missing the optional sections).
    #[test]
    fn remove_with_no_references_is_noop() {
        let mut cfg = serde_json::json!({ "sources": [] });
        clear_source_id_refs(&mut cfg, "gone");
        assert_eq!(cfg, serde_json::json!({ "sources": [] }));
    }

    // A source rename must repoint ALL three reference kinds so nothing orphans:
    // per-reading picks (field_source_overrides values), the forecast pin, and
    // zone soil bindings ("source:<id>:...") . Unrelated references stay put.
    #[test]
    fn rename_migrates_every_reference() {
        let mut cfg = serde_json::json!({
            "field_source_overrides": {
                "wind_speed": "ecowitt_gw",   // -> new id
                "rain_rate": "noaa_mrms"      // unrelated, untouched
            },
            "field_source_chains": {
                // Order preserved; only the renamed id is rewritten.
                "temp_f": ["tempest", "ecowitt_gw", "open_meteo"],
                "rain_rate": ["noaa_mrms", "open_meteo"] // no renamed id, untouched
            },
            "forecast_provider": "ecowitt_gw", // -> new id
            "zones": {
                "front_lawn": {
                    "soil_sensor_id": "source:ecowitt_gw:soilmoisture_front_lawn"
                },
                "back_bed": {
                    "soil_sensor_id": "source:other_src:soilmoisture_back_bed" // untouched
                },
                "no_soil": { "soil_sensor_id": serde_json::Value::Null }
            }
        });

        migrate_source_id_refs(&mut cfg, "ecowitt_gw", "yard_soil");

        assert_eq!(cfg["field_source_overrides"]["wind_speed"], "yard_soil");
        assert_eq!(cfg["field_source_overrides"]["rain_rate"], "noaa_mrms");
        assert_eq!(
            cfg["field_source_chains"]["temp_f"],
            serde_json::json!(["tempest", "yard_soil", "open_meteo"])
        );
        assert_eq!(
            cfg["field_source_chains"]["rain_rate"],
            serde_json::json!(["noaa_mrms", "open_meteo"])
        );
        assert_eq!(cfg["forecast_provider"], "yard_soil");
        assert_eq!(
            cfg["zones"]["front_lawn"]["soil_sensor_id"],
            "source:yard_soil:soilmoisture_front_lawn"
        );
        assert_eq!(
            cfg["zones"]["back_bed"]["soil_sensor_id"],
            "source:other_src:soilmoisture_back_bed"
        );
        assert!(cfg["zones"]["no_soil"]["soil_sensor_id"].is_null());
    }

    // Renaming a source that nothing references must be a clean no-op (and must
    // not panic on missing keys / a config without the optional sections).
    #[test]
    fn rename_with_no_references_is_noop() {
        let mut cfg = serde_json::json!({ "sources": [] });
        migrate_source_id_refs(&mut cfg, "a", "b");
        assert_eq!(cfg, serde_json::json!({ "sources": [] }));
    }

    // A controller rename must repoint the ONE audited reference kind (each zone's
    // controller_id) so no zone is left firing from a gone controller. Zones on a
    // different controller, and zones with an empty controller_id (default-target),
    // stay put. The VENDOR controller_id inside a Rain Bird / Hydrawise config is a
    // device serial, not a LocalSky controller reference, so it must NOT be
    // rewritten by the rename.
    #[test]
    fn controller_rename_migrates_every_reference() {
        let mut cfg = serde_json::json!({
            "controllers": [{
                "id": "rainbird_1",
                "kind": "rainbird",
                // The vendor device serial: same field NAME, must be left alone.
                "config": { "controller_id": "SN-99" }
            }],
            "zones": {
                "front_lawn": { "controller_id": "os_main" },   // -> new id
                "back_bed":   { "controller_id": "ha_backup" }, // unrelated, untouched
                "no_ctrl":    { "controller_id": "" }           // default target, untouched
            }
        });

        migrate_controller_id_refs(&mut cfg, "os_main", "sprinkler_box");

        // The zone that named the old id is repointed.
        assert_eq!(cfg["zones"]["front_lawn"]["controller_id"], "sprinkler_box");
        // A zone on a different controller is untouched.
        assert_eq!(cfg["zones"]["back_bed"]["controller_id"], "ha_backup");
        // A default-target zone (empty controller_id) is untouched.
        assert_eq!(cfg["zones"]["no_ctrl"]["controller_id"], "");
        // The VENDOR serial inside the controller's own config is NOT rewritten.
        assert_eq!(cfg["controllers"][0]["config"]["controller_id"], "SN-99");
    }

    // Renaming a controller that no zone references must be a clean no-op (and must
    // not panic on missing keys / a config without a zones section).
    #[test]
    fn controller_rename_with_no_references_is_noop() {
        let mut cfg = serde_json::json!({ "controllers": [] });
        migrate_controller_id_refs(&mut cfg, "a", "b");
        assert_eq!(cfg, serde_json::json!({ "controllers": [] }));
    }
}
