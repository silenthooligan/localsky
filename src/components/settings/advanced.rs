// SettingsAdvanced. Nerd mode toggle + kiosk mode toggle + source
// freshness + earlier versions + backup + the raw configuration.

use crate::components::ui::DiagnosticDetails;
use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

use super::config_history::ConfigHistory;
use super::page::{FormDraft, SettingsPage};
use crate::app::NerdMode;
use crate::components::ui::{ConfirmSheet, Panel, Toggle};

// The bundle waiting on the restore confirm, between the file pick and
// the answer. Only the wasm build ever holds one; the SSR build compiles
// the same shape with nothing in it.
#[cfg(feature = "hydrate")]
type PendingBundle = Option<web_sys::File>;
#[cfg(not(feature = "hydrate"))]
type PendingBundle = Option<()>;

#[component]
pub fn SettingsAdvanced() -> impl IntoView {
    // Nerd mode is a global app-level signal provided in app.rs (see the
    // NerdMode newtype). The Toggle below mutates it directly; the
    // app-level Effect handles localStorage persistence + the
    // data-nerd attribute on <html>. If for any reason the context
    // isn't installed, fall back to a local-only signal so the page
    // still renders.
    let nerd_mode = use_context::<NerdMode>()
        .map(|n| n.0)
        .unwrap_or_else(|| RwSignal::new(false));
    let readonly = RwSignal::new(false);
    let update_check = RwSignal::new(false);
    let update_status: RwSignal<UpdateStatus> = RwSignal::new(UpdateStatus::Idle);
    let toml = RwSignal::new(String::new());
    // Read the file again: another version became the configuration.
    let toml_retry = RwSignal::new(0u32);
    let toml_form = FormDraft::new(move || toml.get());
    // The server refused a save that both drops a zone key and adds one,
    // because that is what a zone rename looks like from its side and a
    // zone's slug keys its history, its Home Assistant entities and its
    // retained MQTT topics. Its own prose shows in the bar, and the editor
    // offers the one answer to it: these are two unrelated zones.
    let zone_key_refused = RwSignal::new(false);
    let save_toml = move |allow_zone_key_change: bool| {
        #[cfg(feature = "hydrate")]
        toml_form.save(move |body| async move {
            let answer = save_raw_toml(body, allow_zone_key_change).await;
            zone_key_refused.set(matches!(answer, Err(SaveRawError::ZoneKeyRenamed(_))));
            match answer {
                Ok(()) => Ok(crate::voice::SAVED_NEEDS_RESTART),
                Err(SaveRawError::ZoneKeyRenamed(why)) => Err(why),
                Err(SaveRawError::Other(why)) => Err(format!("Not saved: {why}")),
            }
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = allow_zone_key_change;
    };
    let restore_msg = RwSignal::new(String::new());
    let restore_input = NodeRef::<leptos::html::Input>::new();
    // A restore is destructive, so the file pick asks before it uploads.
    // The picked bundle waits here between the pick and the answer: a
    // StoredValue rather than a signal because nothing renders it, and
    // new_local because a web_sys::File is a JS handle the default
    // (Send) arena will not take.
    let restore_confirm = RwSignal::new(false);
    let pending_bundle: StoredValue<PendingBundle, LocalStorage> = StoredValue::new_local(None);

    // Restore upload, step one: the pick stages the bundle and opens the
    // confirm sheet. It uploads nothing on its own.
    let on_restore_file = move |ev: leptos::ev::Event| {
        #[cfg(feature = "hydrate")]
        {
            use wasm_bindgen::JsCast;
            let Some(input) = ev
                .target()
                .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
            else {
                return;
            };
            let Some(file) = input.files().and_then(|f| f.item(0)) else {
                return;
            };
            // Clear the picker now rather than on the answer: re-selecting
            // the same file has to fire another change event whether the
            // confirm was taken or dismissed, and the File handle taken
            // above stays valid once the input is emptied.
            input.set_value("");
            pending_bundle.set_value(Some(file));
            restore_confirm.set(true);
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = ev;
    };

    // Restore upload, step two: POST the staged bundle as multipart to
    // /api/v1/backup/restore and surface the server's note. Only the
    // confirm sheet reaches this.
    let do_restore = Callback::new(move |()| {
        #[cfg(feature = "hydrate")]
        {
            let Some(file) = pending_bundle.get_value() else {
                return;
            };
            pending_bundle.set_value(None);
            restore_msg.set("Uploading…".into());
            wasm_bindgen_futures::spawn_local(async move {
                let form = web_sys::FormData::new().ok();
                let Some(form) = form else {
                    restore_msg.set("FormData unavailable".into());
                    return;
                };
                let _ = form.append_with_blob_and_filename("bundle", &file, &file.name());
                let result = async {
                    let resp = gloo_net::http::Request::post("/api/v1/backup/restore")
                        .body(form)
                        .map_err(|e| e.to_string())?
                        .send()
                        .await
                        .map_err(|e| e.to_string())?;
                    let v = resp
                        .json::<serde_json::Value>()
                        .await
                        .map_err(|e| e.to_string())?;
                    if resp.ok() {
                        Ok(v.get("note")
                            .and_then(|n| n.as_str())
                            .unwrap_or("restored")
                            .to_string())
                    } else {
                        Err(v
                            .get("error")
                            .and_then(|e| e.as_str())
                            .unwrap_or("restore failed")
                            .to_string())
                    }
                }
                .await;
                match result {
                    Ok(note) => restore_msg.set(format!("Restore accepted: {note}")),
                    Err(e) => restore_msg.set(format!("Restore failed: {e}")),
                }
            });
        }
        #[cfg(not(feature = "hydrate"))]
        let _ = pending_bundle;
    });

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            if let Some(win) = web_sys::window() {
                if let Ok(Some(storage)) = win.local_storage() {
                    if let Ok(Some(v)) = storage.get_item("readonly") {
                        readonly.set(v == "1" || v == "true");
                    }
                    if let Ok(Some(v)) = storage.get_item("update_check") {
                        update_check.set(v == "1" || v == "true");
                    }
                }
            }
        });
        // Persist + apply readonly on change. We also flip the
        // data-readonly attribute live so the user can see the effect
        // immediately without reloading.
        Effect::new(move |_| {
            let v = readonly.get();
            if let Some(win) = web_sys::window() {
                if let Ok(Some(storage)) = win.local_storage() {
                    let _ = storage.set_item("readonly", if v { "1" } else { "0" });
                }
                if let Some(doc) = win.document() {
                    if let Some(html) = doc.document_element() {
                        if v {
                            let _ = html.set_attribute("data-readonly", "true");
                        } else {
                            let _ = html.remove_attribute("data-readonly");
                        }
                    }
                }
            }
        });
        // Persist update_check toggle.
        Effect::new(move |_| {
            let v = update_check.get();
            if let Some(win) = web_sys::window() {
                if let Ok(Some(storage)) = win.local_storage() {
                    let _ = storage.set_item("update_check", if v { "1" } else { "0" });
                }
            }
            if v {
                wasm_bindgen_futures::spawn_local(async move {
                    update_status.set(UpdateStatus::Checking);
                    match fetch_update_status().await {
                        Ok(s) => update_status.set(s),
                        Err(e) => update_status.set(UpdateStatus::Error(e)),
                    }
                });
            } else {
                update_status.set(UpdateStatus::Idle);
            }
        });
    }

    view! {
        <SettingsPage
            title="Advanced"
            help="advanced"
            intro="Switches for this device, the state of your sources, backups and the configuration file."
        >
            <Panel title="This device">
                <div class="settings-rows">
                    <Toggle
                        checked=nerd_mode
                        label="Nerd mode"
                        helptext="Shows soil estimates, the watering math and every rule check."
                    />
                    <Toggle
                        checked=readonly
                        label="Kiosk mode"
                        helptext="Hides the watering and editing controls, for a shared screen."
                    />
                    <div>
                        <Toggle
                            checked=update_check
                            label="Check for new releases"
                            helptext="Asks localsky.io once a day. The request carries this device's address and nothing else."
                        />
                        <UpdateStatusLine status=update_status/>
                    </div>
                </div>
            </Panel>

            <div id="source-freshness"><Panel title="Source freshness">
                <SourceStatusList/>
            </Panel></div>

            <ConfigHistory on_restored=Callback::new(move |()| toml_retry.update(|n| *n += 1))/>

            <div id="backup"><Panel title="Backup and restore">
                <p class="settings-note">
                    "A backup holds the configuration and the history, not the push keys. Restoring one replaces what is here and needs a restart."
                </p>
                <div class="settings-actions">
                    <crate::components::ui::Button variant="secondary" size="sm" href="/api/v1/backup" download=true>
                        "Download backup"
                    </crate::components::ui::Button>
                    <crate::components::ui::Button variant="secondary" size="sm"
                        on_click=Callback::new(move |_| {
                            #[cfg(feature = "hydrate")]
                            if let Some(input) = restore_input.get() { input.click(); }
                        })>"Restore from bundle…"</crate::components::ui::Button>
                    <input node_ref=restore_input type="file" accept=".tar.gz,.tgz,application/gzip"
                        hidden=true on:change=on_restore_file/>

                </div>
                {move || {
                    let m = restore_msg.get();
                    (!m.is_empty()).then(|| view! {
                        <p class="settings-note" role="status">{m}</p>
                    })
                }}
            </Panel></div>

            <Panel title="Raw TOML editor">
                <p class="settings-note">
                    "The whole configuration file, stored passwords and keys included. It is checked before it is saved."
                </p>
                <RawTomlEditor text=toml form=toml_form retry=toml_retry/>
                {move || (zone_key_refused.get() && !toml_form.problem().get().is_empty()).then(|| view! {
                    <div class="settings-actions">
                        <crate::components::ui::Button variant="secondary" on_click=Callback::new(move |_| save_toml(true))>
                            "These are unrelated zones, save anyway"
                        </crate::components::ui::Button>
                    </div>
                })}
            </Panel>

            // Always mounted; hidden until the file picker stages a bundle.
            // Its Restore button is the only path to the upload.
            <ConfirmSheet
                visible=restore_confirm
                title="Restore from this bundle?"
                body=Signal::derive(|| {
                    "It replaces the current configuration and history database \
                     at the next container restart."
                        .to_string()
                })
                confirm_label=Signal::derive(|| "Restore".to_string())
                danger=true
                on_confirm=do_restore
            />
            {toml_form.bar(
                Callback::new(move |()| save_toml(false)),
                move |text| toml.set(text),
            )}
        </SettingsPage>
    }
}

/// A configured source reported by the health API.
#[derive(Clone, Default)]
struct SourceStatusRow {
    label: String,
    diagnostic: Option<serde_json::Value>,
    last_epoch: i64,
    enabled: bool,
    unlocated: bool,
    status: String,
}

#[component]
fn SourceStatusList() -> impl IntoView {
    // Empty until the first /api/v1/health fetch lands; SSR + first frame show
    // the "loading" caption so the DOM matches before hydration.
    let rows: RwSignal<Vec<SourceStatusRow>> = RwSignal::new(Vec::new());
    let loaded = RwSignal::new(false);
    let failed = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            while !rows.is_disposed() {
                let next = fetch_source_status().await;
                if rows.is_disposed() {
                    break;
                }
                failed.set(next.is_err());
                rows.set(next.unwrap_or_default());
                loaded.set(true);
                gloo_timers::future::TimeoutFuture::new(30_000).await;
            }
        });
    });

    view! {
        <Show
            when=move || !rows.get().is_empty()
            fallback=move || {
                let msg = if failed.get() {
                    "Source status is unavailable. Retrying automatically…"
                } else if loaded.get() {
                    "No source status available. Review sources under Devices."
                } else {
                    "Loading source freshness…"
                };
                view! { <p class="settings-note">{msg}</p> }
            }
        >
            <ul class="source-status-list">
                {move || rows.get().into_iter().map(|r| view! { <SourceStatusRowView row=r/> }.into_any()).collect::<Vec<_>>()}
            </ul>
        </Show>
    }
}

#[component]
fn SourceStatusRowView(row: SourceStatusRow) -> impl IntoView {
    let label = row.label;
    let age_s = if row.last_epoch > 0 {
        (crate::timefmt::now_epoch() - row.last_epoch).max(0)
    } else {
        i64::MAX
    };
    let state = super::source_status::presentation(&row.status, row.enabled, row.unlocated);
    let status_class = match state.tone {
        "fresh" => "source-status-pill source-status-pill-fresh",
        "stale" => "source-status-pill source-status-pill-stale",
        "offline" => "source-status-pill source-status-pill-offline",
        _ => "source-status-pill source-status-pill-waiting",
    };
    let age_text = if age_s == i64::MAX {
        "no data yet".to_string()
    } else if age_s < 60 {
        format!("{age_s}s ago")
    } else if age_s < 3600 {
        format!("{}m ago", age_s / 60)
    } else {
        format!("{:.1}h ago", age_s as f64 / 3600.0)
    };
    view! {
        <li class="source-status-row">
            <span class="source-status-label">{label}<small>{state.meaning}</small></span>
            <span class=status_class>{state.label}</span>
            <span class="source-status-age" title="Last observation">{age_text}</span>
            {row.diagnostic.map(|record| view! { <DiagnosticDetails record=record/> })}
        </li>
    }
}

#[derive(Clone, Default)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current: String,
        latest: String,
    },
    Available {
        current: String,
        latest: String,
        url: String,
    },
    Error(String),
}

#[component]
fn UpdateStatusLine(status: RwSignal<UpdateStatus>) -> impl IntoView {
    view! {
        <div>
            {move || match status.get() {
                UpdateStatus::Idle => ().into_any(),
                UpdateStatus::Checking => view! {
                    <p class="settings-note">
                        "Looking for a newer release."
                    </p>
                }.into_any(),
                UpdateStatus::UpToDate { current, latest } => view! {
                    <p class="settings-note">
                        {format!("LocalSky v{current} is the latest release (GitHub: v{latest}).")}
                    </p>
                }.into_any(),
                UpdateStatus::Available { current, latest, url } => view! {
                    <p class="settings-note">
                        {format!("Update available: v{latest} (running v{current}). ")}
                        <a href=url target="_blank" rel="noopener">"Release notes"</a>
                    </p>
                }.into_any(),
                UpdateStatus::Error(e) => view! {
                    <p class="settings-note">
                        {format!("Update check failed: {e}")}
                    </p>
                }.into_any(),
            }}
        </div>
    }
}

#[cfg(feature = "hydrate")]
async fn fetch_update_status() -> Result<UpdateStatus, String> {
    use gloo_net::http::Request;
    use serde_json::Value;

    // Cache window: skip the network if we checked within the last 24h.
    if let Some(win) = web_sys::window() {
        if let Ok(Some(storage)) = win.local_storage() {
            if let (Ok(Some(ts)), Ok(Some(json))) = (
                storage.get_item("update_check_at"),
                storage.get_item("update_check_result"),
            ) {
                if let (Ok(ts), Some(parsed)) = (
                    ts.parse::<i64>(),
                    serde_json::from_str::<CachedUpdate>(&json).ok(),
                ) {
                    let now = crate::timefmt::now_epoch();
                    if now - ts < 24 * 3600 {
                        return Ok(parsed.into_status());
                    }
                }
            }
        }
    }

    // Fetch current running version from /api/v1/info.
    let current = Request::get("/api/v1/info")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json::<Value>()
        .await
        .map_err(|e| e.to_string())?;
    let current_version = current
        .get("service_version")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();

    // Fetch the latest published version from the project manifest.
    let latest = Request::get("https://localsky.io/latest.json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !latest.ok() {
        return Err(format!("update server returned HTTP {}", latest.status()));
    }
    let latest_json: Value = latest.json().await.map_err(|e| e.to_string())?;
    let latest_tag = latest_json
        .get("tag_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim_start_matches('v')
        .to_string();
    let latest_url = latest_json
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("https://github.com/silenthooligan/localsky/releases")
        .to_string();

    let status = if latest_tag.is_empty() {
        UpdateStatus::Error("update server returned no version".to_string())
    } else if version_newer(&latest_tag, &current_version) {
        UpdateStatus::Available {
            current: current_version,
            latest: latest_tag,
            url: latest_url,
        }
    } else {
        UpdateStatus::UpToDate {
            current: current_version,
            latest: latest_tag,
        }
    };

    // Persist for the cache window.
    if let Some(win) = web_sys::window() {
        if let Ok(Some(storage)) = win.local_storage() {
            let _ = storage.set_item("update_check_at", &crate::timefmt::now_epoch().to_string());
            let cached = CachedUpdate::from_status(&status);
            if let Ok(json) = serde_json::to_string(&cached) {
                let _ = storage.set_item("update_check_result", &json);
            }
        }
    }

    Ok(status)
}

/// Lexical SemVer-ish comparison. Splits on '.' and '-' and compares
/// numeric segments numerically, falling back to string compare for
/// pre-release labels. Good enough for "is X.Y.Z newer than A.B.C".
#[cfg(feature = "hydrate")]
fn version_newer(candidate: &str, baseline: &str) -> bool {
    fn parts(s: &str) -> Vec<(u64, String)> {
        s.split(['.', '-'])
            .map(|p| {
                let n = p
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>();
                let rest = p.chars().skip(n.len()).collect::<String>();
                (n.parse::<u64>().unwrap_or(0), rest)
            })
            .collect()
    }
    let a = parts(candidate);
    let b = parts(baseline);
    let n = a.len().max(b.len());
    for i in 0..n {
        let ai = a.get(i).cloned().unwrap_or((0, String::new()));
        let bi = b.get(i).cloned().unwrap_or((0, String::new()));
        match ai.0.cmp(&bi.0) {
            std::cmp::Ordering::Greater => return true,
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Equal => {}
        }
        match ai.1.cmp(&bi.1) {
            std::cmp::Ordering::Greater => return true,
            std::cmp::Ordering::Less => return false,
            std::cmp::Ordering::Equal => {}
        }
    }
    false
}

#[derive(serde::Serialize, serde::Deserialize)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
struct CachedUpdate {
    kind: String,
    current: String,
    latest: String,
    url: String,
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
impl CachedUpdate {
    fn from_status(s: &UpdateStatus) -> Self {
        match s {
            UpdateStatus::UpToDate { current, latest } => Self {
                kind: "up_to_date".into(),
                current: current.clone(),
                latest: latest.clone(),
                url: String::new(),
            },
            UpdateStatus::Available {
                current,
                latest,
                url,
            } => Self {
                kind: "available".into(),
                current: current.clone(),
                latest: latest.clone(),
                url: url.clone(),
            },
            _ => Self {
                kind: "idle".into(),
                current: String::new(),
                latest: String::new(),
                url: String::new(),
            },
        }
    }

    fn into_status(self) -> UpdateStatus {
        match self.kind.as_str() {
            "up_to_date" => UpdateStatus::UpToDate {
                current: self.current,
                latest: self.latest,
            },
            "available" => UpdateStatus::Available {
                current: self.current,
                latest: self.latest,
                url: self.url,
            },
            _ => UpdateStatus::Idle,
        }
    }
}

/// Build the freshness rows off the CONFIGURED sources reported by
/// /api/v1/health (its `sources` array, one entry per configured source with a
/// server-computed `status`, `last_seen_epoch`, and `kind`). This replaces the
/// old three-hardcoded-rows approach so a Davis / NWS / Open-Meteo-only user
/// sees their actual sources, never a phantom "Tempest weather station" or a
/// mislabeled "Open-Meteo forecast" row. Each row is labeled by the source id
/// plus a friendly kind label. Returns None on a transport failure (the panel
/// keeps its loading/empty state); Some(empty) when health reports no sources.
#[cfg(feature = "hydrate")]
async fn fetch_source_status() -> Result<Vec<SourceStatusRow>, ()> {
    use gloo_net::http::Request;
    use serde_json::Value;
    let response = Request::get("/api/v1/health")
        .send()
        .await
        .map_err(|_| ())?;
    if !response.ok() {
        return Err(());
    }
    let health = response.json::<Value>().await.map_err(|_| ())?;
    if !health["status"].is_string() {
        return Err(());
    }
    let sources = health.get("sources").and_then(Value::as_array);
    let Some(sources) = sources else {
        return Ok(Vec::new());
    };
    let rows = sources
        .iter()
        .map(|s| {
            let id = s
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind = s.get("kind").and_then(Value::as_str).unwrap_or("");
            // "id (Friendly kind)", e.g. "tempest_lan (Tempest UDP (LAN))". The
            // kind label is the same one the source forms use, so an unknown
            // kind reads "Unknown" rather than a raw slug.
            let pretty = crate::components::sources_form::kind_pretty(kind);
            let label = if pretty == "Unknown" || id.is_empty() {
                if id.is_empty() {
                    pretty.to_string()
                } else {
                    id
                }
            } else {
                format!("{id} ({pretty})")
            };
            SourceStatusRow {
                label,
                enabled: s["enabled"].as_bool().unwrap_or(true),
                unlocated: s["note"]
                    .as_str()
                    .is_some_and(|n| n.contains("no location")),
                diagnostic: s.get("error").filter(|value| !value.is_null()).cloned(),
                last_epoch: s
                    .get("last_seen_epoch")
                    .and_then(Value::as_i64)
                    .unwrap_or(0),
                status: s
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            }
        })
        .collect();
    Ok(rows)
}

// ------------------------------------------------------------
// Raw TOML editor.
//
// Loads /data/localsky.toml as plain text from GET /api/v1/config/raw,
// renders in a textarea, PUTs back as text/plain. Server-side validates
// (TOML parse + schema invariants) before writing.
// ------------------------------------------------------------

/// Pull the readable half out of an `ApiError` body, falling back to the
/// raw text when it is not the shape we expect. The status span used to
/// print the whole JSON object, which buried the explanation inside
/// escaped braces.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn api_error_parts(body: &str) -> (Option<String>, String) {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => {
            let code = v.get("error").and_then(|e| e.as_str()).map(str::to_string);
            let detail = v
                .get("detail")
                .and_then(|d| d.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| body.to_string());
            (code, detail)
        }
        Err(_) => (None, body.to_string()),
    }
}

#[component]
fn RawTomlEditor(
    text: RwSignal<String>,
    form: FormDraft<String>,
    retry: RwSignal<u32>,
) -> impl IntoView {
    // Why the file could not be read. With nothing loaded the form has
    // nothing to save, so an empty editor never goes over the real file.
    let load_error = RwSignal::new(None::<String>);
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        retry.track();
        wasm_bindgen_futures::spawn_local(async move {
            match fetch_raw_toml().await {
                Ok(s) => {
                    text.set(s);
                    form.loaded();
                    load_error.set(None);
                }
                Err(e) => load_error.set(Some(e)),
            }
        });
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = (form, retry);

    view! {
        {move || load_error.get().map(|e| view! {
            <p class="setup-result setup-result--err" role="alert">{format!("The file could not be read: {e}")}</p>
        })}
        <textarea
            class="raw-toml-textarea"
            hidden=move || load_error.get().is_some()
            spellcheck="false"
            autocomplete="off"
            on:input=move |ev| {
                let v = event_target_value(&ev);
                text.set(v);
            }
            prop:value=move || text.get()
        />
    }
}

#[cfg(feature = "hydrate")]
async fn fetch_raw_toml() -> Result<String, String> {
    let resp = gloo_net::http::Request::get("/api/v1/config/raw")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    // An error body (auth page, JSON error) must not land in the
    // textarea, where saving it back would clobber the real config.
    if !resp.ok() {
        let status = resp.status();
        let (_, detail) = api_error_parts(&resp.text().await.unwrap_or_default());
        return Err(if detail.trim().is_empty() {
            format!("the server answered {status}")
        } else {
            detail
        });
    }
    resp.text().await.map_err(|e| e.to_string())
}

/// A failed raw save, split so the caller can offer a retry for the one
/// refusal that has one.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum SaveRawError {
    /// `422 zone_key_renamed`, carrying the server's explanation.
    ZoneKeyRenamed(String),
    Other(String),
}

#[cfg(feature = "hydrate")]
async fn save_raw_toml(body: String, allow_zone_key_change: bool) -> Result<(), SaveRawError> {
    // The flag is the operator's affirmation, threaded as the query param
    // the server's own refusal message names.
    let url = if allow_zone_key_change {
        "/api/v1/config/raw?allow_zone_key_change=1"
    } else {
        "/api/v1/config/raw"
    };
    let resp = gloo_net::http::Request::put(url)
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(body)
        .map_err(|e| SaveRawError::Other(e.to_string()))?
        .send()
        .await
        .map_err(|e| SaveRawError::Other(e.to_string()))?;
    if resp.ok() {
        return Ok(());
    }
    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    // Show the prose, not the JSON envelope: this body's detail is several
    // sentences of explanation and it used to arrive with escaped braces
    // around it.
    let (code, detail) = api_error_parts(&raw);
    if code.as_deref() == Some("zone_key_renamed") {
        Err(SaveRawError::ZoneKeyRenamed(detail))
    } else {
        Err(SaveRawError::Other(format!("{status} {detail}")))
    }
}
