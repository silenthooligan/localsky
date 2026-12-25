// SettingsRadar. Operator surface for ui.radar in /data/localsky.toml:
// which layers are on when the Live Radar map opens (for browsers with no
// stored per-browser preference), and which radar sources the map offers.
// Round-trips through /api/config like every other settings page; the
// map rebuilds its overlay menu from the new lists on the next load.
//
// The page is two lists built from the shared switch. "When the map opens"
// comes first because it is what an owner comes to change, and it lists only
// the sources the map offers, so there is no setting that does nothing.
// The map animates one source at a time: public/radar.js plays the first
// offered source of the animated kind and keeps a second one as its backup
// feed, with no layer of its own. So only the first one gets a switch here.
//
// Provider selection is Auto-vs-Custom:
//   Auto   = ui.radar.providers stays empty and the catalog's
//            recommended() set for the station lat/lon applies (global
//            composites always, regional sources when in coverage).
//   Custom = ui.radar.providers holds exactly the chosen menu. Any
//            provider is allowed anywhere; that freedom is the point
//            (a station in Europe can keep a US reflectivity layer
//            around to compare renderings).
//
// The catalog itself (descriptors + region logic) lives in
// src/radar_catalog.rs and is shared with the radar map's data
// attributes; this page only reads identity + display fields from it.

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

use crate::components::settings_ui::{SettingsLoadError, SettingsResult};
use crate::components::ui::{Button, HelpHint, Panel, SegmentedControl, SkeletonRows};

#[component]
pub fn SettingsRadar() -> impl IntoView {
    // false = Auto (providers list empty), true = Custom (explicit menu).
    let custom = RwSignal::new(false);
    // The same choice as text, for the segmented control ("auto" or
    // "custom"). `custom` stays what the rest of the page reads.
    let mode = RwSignal::new("auto".to_string());
    // Custom-mode provider menu. Seeded from the config list, or from
    // the recommended set when the config says Auto, so flipping the
    // pill to Custom starts from what Auto resolves to instead of zero.
    let enabled: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    // Default-visible layer ids (providers + feature overlays).
    let defaults: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    // Station location, for showing what Auto resolves to. The
    // fallbacks match the radar map's no-config coordinates.
    let lat = RwSignal::new(40.0f64);
    let lon = RwSignal::new(-75.0f64);
    // Whether an enabled source supplies radar map tiles (Open-Meteo with
    // include_radar). Drives the "no radar source" banner. Defaults true so the
    // banner never flashes before the config loads.
    let has_radar_source = RwSignal::new(true);

    let loaded = RwSignal::new(false);
    // Initial-load state: Some(err) when the config GET failed. The editor body is
    // replaced by a Retry banner in that case; `load_retry` bumps to re-run the
    // load effect.
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let load_retry = RwSignal::new(0u32);
    let saving = RwSignal::new(false);
    let result_msg = RwSignal::new(String::new());
    let result_ok = RwSignal::new(false);

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = load_retry.get();
            wasm_bindgen_futures::spawn_local(async move {
                match fetch_radar_ui().await {
                    Ok(d) => {
                        lat.set(d.lat);
                        lon.set(d.lon);
                        has_radar_source.set(d.has_radar_source);
                        let custom_now = !d.providers.is_empty();
                        custom.set(custom_now);
                        mode.set(if custom_now { "custom" } else { "auto" }.to_string());
                        enabled.set(if d.providers.is_empty() {
                            recommended_ids(d.lat, d.lon)
                        } else {
                            d.providers
                        });
                        defaults.set(d.default_layers);
                        loaded.set(true);
                        load_error.set(None);
                    }
                    Err(e) => load_error.set(Some(e)),
                }
            });
        });
    }

    let on_mode = Callback::new(move |next: String| {
        let to_custom = next == "custom";
        custom.set(to_custom);
        // Entering Custom with an empty menu seeds from the recommended set so
        // the user edits the recommendation instead of a blank list.
        if to_custom && enabled.get_untracked().is_empty() {
            enabled.set(recommended_ids(lat.get_untracked(), lon.get_untracked()));
        }
    });

    // An empty Custom menu would round-trip as Auto (empty = Auto in
    // the schema), silently undoing the user's mode choice. Gate Save.
    let can_save = move || !custom.get() || !enabled.get().is_empty();

    let on_save = move |_| {
        if saving.get() || !can_save() || !loaded.get() {
            return;
        }
        saving.set(true);
        result_msg.set(String::new());
        // Stored lists keep catalog order regardless of click order so
        // the resulting config diff is stable across edits.
        let providers_out: Vec<String> = if custom.get() {
            let chosen = enabled.get();
            provider_rows()
                .into_iter()
                .map(|(id, ..)| id)
                .filter(|id| chosen.contains(id))
                .collect()
        } else {
            Vec::new()
        };
        let chosen_defaults = defaults.get();
        let layers_out: Vec<String> = provider_rows()
            .into_iter()
            .map(|(id, ..)| id)
            .chain(
                feature_rows(lat.get(), lon.get())
                    .into_iter()
                    .map(|(id, _)| id),
            )
            .filter(|id| chosen_defaults.contains(id))
            .collect();
        #[cfg(feature = "hydrate")]
        {
            wasm_bindgen_futures::spawn_local(async move {
                match patch_radar_ui(providers_out, layers_out).await {
                    Ok(()) => {
                        crate::components::settings_ui::toast_saved(
                            result_msg,
                            result_ok,
                            crate::voice::SAVED_LIVE,
                        );
                    }
                    Err(e) => {
                        result_ok.set(false);
                        result_msg.set(e);
                    }
                }
                saving.set(false);
            });
        }
        #[cfg(not(feature = "hydrate"))]
        {
            saving.set(false);
            let _ = (providers_out, layers_out);
        }
    };

    // The sources the map offers right now: the chosen list in Custom, the
    // catalog's picks for the station in Recommended.
    let offered = move || {
        if custom.get() {
            enabled.get()
        } else {
            recommended_ids(lat.get(), lon.get())
        }
    };

    // "When the map opens": one switch per offered source and per overlay.
    let start_sources = move || {
        let offered = offered();
        // A second animated source is the first one's backup and has no layer.
        let backups: Vec<String> = animated_ids()
            .into_iter()
            .filter(|id| offered.contains(id))
            .skip(1)
            .collect();
        provider_rows()
            .into_iter()
            .filter(|(id, ..)| offered.contains(id) && !backups.contains(id))
            .map(|(id, label, ..)| {
                view! { <li>{list_switch("start", defaults, id, label, String::new())}</li> }
            })
            .collect_view()
    };
    // Reactive on lat/lon: the tropical overlay's label localizes once the
    // configured station loads.
    let start_overlays = move || {
        feature_rows(lat.get(), lon.get())
            .into_iter()
            .map(|(id, label)| {
                view! { <li>{list_switch("start", defaults, id, label, String::new())}</li> }
            })
            .collect_view()
    };

    // "Radar sources", Recommended: what the station's location resolves to,
    // as plain rows without a control.
    let recommended_rows = move || {
        let rec = recommended_ids(lat.get(), lon.get());
        provider_rows()
            .into_iter()
            .filter(|(id, ..)| rec.contains(id))
            .map(|(_, label, coverage, attribution)| {
                view! {
                    <li class="radar-settings__source">
                        <span class="radar-settings__source-name">{label}</span>
                        <span class="radar-settings__source-meta">
                            {source_meta(&coverage, &attribution)}
                        </span>
                    </li>
                }
            })
            .collect_view()
    };

    // "Radar sources", Custom: every catalog source with a switch, in two
    // groups: the ones recommended for the station, then the rest. Any source
    // is allowed anywhere; the quiet line says where it has coverage.
    let custom_rows = move |want_recommended: bool| {
        let rec = recommended_ids(lat.get(), lon.get());
        provider_rows()
            .into_iter()
            .filter(|(id, ..)| rec.contains(id) == want_recommended)
            .map(|(id, label, coverage, attribution)| {
                let meta = source_meta(&coverage, &attribution);
                view! { <li>{list_switch("offer", enabled, id, label, meta)}</li> }
            })
            .collect_view()
    };
    let has_other = move || {
        let rec = recommended_ids(lat.get(), lon.get());
        provider_rows().iter().any(|(id, ..)| !rec.contains(id))
    };

    view! {
        <div class="settings-page">
            <header class="settings-page__header">
                <a class="settings-page__back" href="/settings">"← Settings"</a>
                <h1 class="settings-page__title">"Radar"<HelpHint topic="radar"/></h1>
                <p class="settings-page__subtitle">
                    "Which layers are on when the map opens, and which radar sources it offers."
                </p>
            </header>

            // A failed initial GET replaces the whole editor with a Retry banner
            // rather than a form seeded with placeholder Auto/40,-75 defaults (a
            // Save from which would overwrite the real ui.radar block).
            <Show
                when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=load_retry/> }
            >

            // Radar imagery comes from a radar-capable weather source: an
            // enabled Open-Meteo source with "Provide radar" on, which is the
            // default for a fresh install. This banner shows ONLY when that is
            // missing (the user turned radar off on their Open-Meteo source, or
            // has no Open-Meteo source at all), because then the precipitation
            // overlay has nothing to fetch. The radar-tile layers below
            // (RainViewer, NEXRAD, and the rest) are public services that still
            // render, so the map is not blank, only its precipitation overlay.
            <Show when=move || !has_radar_source.get()>
                <p class="setup-result setup-result--err" role="alert" class:u-mb4-only=true>
                    "The radar precipitation overlay needs an Open-Meteo source "
                    "with radar turned on. Open Settings -> Devices, add or edit your "
                    "Open-Meteo source, and switch \"Provide radar\" on. It is on by "
                    "default for new installs, so you only land here if it was turned "
                    "off. The other radar layers below still work without it."
                </p>
            </Show>

            <Panel title="When the map opens".to_string()>
                <p class="radar-settings__hint">
                    "These layers are on when the map opens. A layer someone "
                    "switches on the map itself stays their choice in that browser."
                </p>
                <h3 class="radar-settings__group-title" id="radar-start-sources">"Radar layers"</h3>
                <Show
                    when=move || !offered().is_empty()
                    fallback=|| view! {
                        <p class="radar-settings__hint">
                            "No radar source is switched on under Radar sources."
                        </p>
                    }
                >
                    <ul class="radar-settings__list" aria-labelledby="radar-start-sources">
                        {start_sources}
                    </ul>
                </Show>
                <h3 class="radar-settings__group-title" id="radar-start-overlays">"Overlays"</h3>
                <ul class="radar-settings__list" aria-labelledby="radar-start-overlays">
                    {start_overlays}
                </ul>
            </Panel>

            <Panel title="Radar sources".to_string() help_topic="radar">
                <div class="radar-settings__mode">
                    <SegmentedControl
                        value=mode
                        options=vec![
                            ("auto".into(), "Recommended".into()),
                            ("custom".into(), "Custom".into()),
                        ]
                        aria_label="Which radar sources the map offers".to_string()
                        on_change=on_mode
                    />
                </div>

                {move || if custom.get() {
                    view! {
                        <p class="radar-settings__hint">
                            "The map offers the sources you switch on."
                        </p>
                        <h3 class="radar-settings__group-title">"Recommended for your location"</h3>
                        <ul class="radar-settings__list">{custom_rows(true)}</ul>
                        <Show when=has_other>
                            <h3 class="radar-settings__group-title">"Other sources"</h3>
                            <ul class="radar-settings__list">{move || custom_rows(false)}</ul>
                        </Show>
                    }
                    .into_any()
                } else {
                    view! {
                        <p class="radar-settings__hint">
                            "The map offers the sources that cover your location."
                        </p>
                        <ul class="radar-settings__list">{recommended_rows()}</ul>
                    }
                    .into_any()
                }}

                <Show when=move || custom.get() && enabled.get().is_empty()>
                    <p class="setup-result setup-result--err" role="alert">
                        "Switch on at least one source to save a custom list."
                    </p>
                </Show>
            </Panel>

            <div class="settings-actions">
                <Button
                    variant="primary"
                    on_click=Callback::new(on_save)
                    disabled=Signal::derive(move || saving.get() || !loaded.get() || !can_save())
                >
                    {move || if saving.get() { "Saving…" } else { "Save changes" }}
                </Button>
            </div>
            </Show>

            <SettingsResult result_msg=result_msg result_ok=result_ok/>

            <Show when=move || !loaded.get() && load_error.get().is_none()>
                <SkeletonRows count=4/>
            </Show>
        </div>
    }
}

/// One row of a list: a name, an optional quiet second line, and the shared
/// switch. The switch puts `id` in `list` or takes it out. The markup is
/// `ui::Toggle`'s, which wants one bool signal per switch; these rows are
/// views of a list instead.
fn list_switch(
    scope: &'static str,
    list: RwSignal<Vec<String>>,
    id: String,
    label: String,
    meta: String,
) -> impl IntoView {
    let dom_id = format!("radar-{scope}-{id}");
    let on_id = id.clone();
    let is_on = Signal::derive(move || list.get().contains(&on_id));
    let meta_line =
        (!meta.is_empty()).then(move || view! { <span class="ui-toggle__helptext">{meta}</span> });
    view! {
        <div class="ui-toggle">
            <label for=dom_id.clone() class="ui-toggle__label-block">
                <div class="ui-toggle__label-text">
                    <span class="ui-toggle__label">{label}</span>
                    {meta_line}
                </div>
            </label>
            <button
                id=dom_id
                type="button"
                role="switch"
                aria-checked=move || if is_on.get() { "true" } else { "false" }
                class="ui-toggle__switch"
                class:ui-toggle__switch--on=move || is_on.get()
                on:click=move |_| {
                    list.update(|v| {
                        if let Some(pos) = v.iter().position(|e| *e == id) {
                            v.remove(pos);
                        } else {
                            v.push(id.clone());
                        }
                    });
                }
            >
                <span class="ui-toggle__thumb"></span>
            </button>
        </div>
    }
}

/// The quiet line under a source's name: where it has coverage, then whose
/// data it is.
fn source_meta(coverage: &str, attribution: &str) -> String {
    format!("{coverage} · {attribution}")
}

// ---- Catalog access -----------------------------------------------------
// Thin adapters over crate::radar_catalog so this page touches the catalog
// API in exactly one place. The settings UI only needs identity + display
// fields; kind/url/wms-layer plumbing stays radar.rs + radar.js business.

/// (id, label, coverage label, attribution) per provider, catalog order.
fn provider_rows() -> Vec<(String, String, String, String)> {
    crate::radar_catalog::providers()
        .iter()
        .map(|p| {
            (
                p.id.to_string(),
                p.label.to_string(),
                p.coverage_label.to_string(),
                p.attribution.to_string(),
            )
        })
        .collect()
}

/// (id, label) per feature overlay, catalog order. Takes the station
/// coordinates because the tropical entry's label localizes to the
/// home basin ("Hurricanes (NOAA NHC)" / "Typhoons (JMA / RSMC
/// Tokyo)" / "Cyclones (BOM)"); ids never vary.
fn feature_rows(lat: f64, lon: f64) -> Vec<(String, String)> {
    crate::radar_catalog::features(lat, lon)
        .into_iter()
        .map(|f| (f.id.to_string(), f.label))
        .collect()
}

/// Ids of the sources the map can animate, catalog order. The map plays the
/// first one it is offered and keeps the next as a backup feed.
fn animated_ids() -> Vec<String> {
    crate::radar_catalog::providers()
        .iter()
        .filter(|p| p.kind == crate::radar_catalog::ProviderKind::Rainviewer)
        .map(|p| p.id.to_string())
        .collect()
}

/// Provider ids the catalog recommends for a station location (the
/// Auto set).
fn recommended_ids(lat: f64, lon: f64) -> Vec<String> {
    crate::radar_catalog::recommended(lat, lon)
        .iter()
        .map(|p| p.id.to_string())
        .collect()
}

// ---- /api/config round-trip ----------------------------------------------

#[cfg(feature = "hydrate")]
#[derive(Clone, Debug)]
struct RadarUiDraft {
    lat: f64,
    lon: f64,
    providers: Vec<String>,
    default_layers: Vec<String>,
    /// True when an enabled source supplies radar map tiles (an Open-Meteo
    /// source with include_radar). False -> the "no radar source" banner shows.
    has_radar_source: bool,
}

#[cfg(feature = "hydrate")]
async fn fetch_radar_ui() -> Result<RadarUiDraft, String> {
    let val = crate::components::config_client::get_config().await?;
    let radar = val.get("ui").and_then(|u| u.get("radar"));
    let str_list = |key: &str| -> Vec<String> {
        radar
            .and_then(|r| r.get(key))
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    // Canonicalize legacy default-layer ids (precip / nexrad /
    // lightning) and drop ones the catalog does not know, deduping in
    // case a hand-edited config lists both the legacy and the catalog
    // spelling of the same layer.
    let mut default_layers: Vec<String> = Vec::new();
    for raw in str_list("default_layers") {
        if let Some(id) = crate::radar_catalog::canonical_layer_id(&raw) {
            if !default_layers.iter().any(|e| e == id) {
                default_layers.push(id.to_string());
            }
        }
    }
    let loc = val.get("deployment").and_then(|d| d.get("location"));
    // A radar-capable source = an enabled Open-Meteo source with
    // include_radar=true (it powers the precipitation nowcast tiles). Detected
    // straight off the config JSON so this page needs no extra round-trip.
    let has_radar_source = val
        .get("sources")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter().any(|s| {
                s.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false)
                    && s.get("kind").and_then(|v| v.as_str()) == Some("open_meteo")
                    && s.get("config")
                        .and_then(|c| c.get("include_radar"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    Ok(RadarUiDraft {
        lat: loc
            .and_then(|l| l.get("lat"))
            .and_then(|v| v.as_f64())
            .unwrap_or(40.0),
        lon: loc
            .and_then(|l| l.get("lon"))
            .and_then(|v| v.as_f64())
            .unwrap_or(-75.0),
        providers: str_list("providers"),
        default_layers,
        has_radar_source,
    })
}

#[cfg(feature = "hydrate")]
async fn patch_radar_ui(providers: Vec<String>, default_layers: Vec<String>) -> Result<(), String> {
    // Re-read the live document right before the PUT so the two radar
    // fields are the only thing this page rewrites.
    let mut cfg = crate::components::config_client::get_config().await?;
    let root = cfg
        .as_object_mut()
        .ok_or_else(|| "config is not a table".to_string())?;
    // ui (and ui.radar) may be absent in configs written before the
    // radar block existed; create the tables on the way down.
    let ui = root.entry("ui").or_insert_with(|| serde_json::json!({}));
    let ui_obj = ui
        .as_object_mut()
        .ok_or_else(|| "ui is not a table".to_string())?;
    let radar = ui_obj
        .entry("radar")
        .or_insert_with(|| serde_json::json!({}));
    let radar_obj = radar
        .as_object_mut()
        .ok_or_else(|| "ui.radar is not a table".to_string())?;
    radar_obj.insert("providers".into(), serde_json::json!(providers));
    radar_obj.insert("default_layers".into(), serde_json::json!(default_layers));
    crate::components::config_client::put_config(&cfg)
        .await
        .map(|_| ())
}
