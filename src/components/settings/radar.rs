// SettingsRadar. Operator surface for ui.radar in /data/localsky.toml:
// which layers are on when the Live Radar map opens (for browsers with no
// stored per-browser preference), which radar sources the map offers, and
// whether the server keeps the radar pictures for every device.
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
//            around to compare renderings). The one exception is a source
//            this server draws itself (`RadarProvider::is_ours`): it is
//            listed only where it can work.
//
// The catalog itself (descriptors + region logic) lives in
// src/radar_catalog.rs and is shared with the radar map's data
// attributes; this page only reads identity + display fields from it.

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

use super::page::{FormDraft, SettingsPage};
use crate::components::settings_ui::SettingsLoadError;
use crate::components::ui::{Panel, SegmentedControl, SkeletonRows, Toggle};

/// What the page stores. The lists are in catalog order, so a switch that was
/// flipped there and back is no change.
#[derive(Clone, Debug, PartialEq)]
struct RadarDraft {
    custom: bool,
    /// The chosen sources; empty for Recommended.
    providers: Vec<String>,
    default_layers: Vec<String>,
    keep_tiles: bool,
}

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

    // Radar pictures kept on the server (ui.radar.keep_tiles). `kept_bytes`
    // is None where the server keeps none at all, on the demo or without a
    // data folder: the switch would do nothing there, so it is not shown.
    let keep_tiles = RwSignal::new(true);
    let kept_bytes: RwSignal<Option<u64>> = RwSignal::new(None);
    // Whether the pictures are kept, as the switch stands now.
    let kept = Signal::derive(move || kept_bytes.get().is_some() && keep_tiles.get());

    let loaded = RwSignal::new(false);
    // Initial-load state: Some(err) when the config GET failed. The editor body is
    // replaced by a Retry banner in that case; `load_retry` bumps to re-run the
    // load effect.
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let load_retry = RwSignal::new(0u32);

    // A choice that is not listed for now stays in the lists.
    let form = FormDraft::new(move || {
        let custom = custom.get();
        let in_order = |ids: &mut dyn Iterator<Item = String>, list: RwSignal<Vec<String>>| {
            list.with(|chosen| ids.filter(|id| chosen.contains(id)).collect::<Vec<_>>())
        };
        let overlays = feature_rows(lat.get(), lon.get())
            .into_iter()
            .map(|(id, _)| id);
        RadarDraft {
            custom,
            providers: if custom {
                in_order(&mut catalog_ids(), enabled)
            } else {
                Vec::new()
            },
            default_layers: in_order(&mut catalog_ids().chain(overlays), defaults),
            keep_tiles: keep_tiles.get(),
        }
    });
    let fill = move |draft: RadarDraft| {
        custom.set(draft.custom);
        mode.set(if draft.custom { "custom" } else { "auto" }.to_string());
        keep_tiles.set(draft.keep_tiles);
        enabled.set(if draft.providers.is_empty() {
            recommended_ids(
                lat.get_untracked(),
                lon.get_untracked(),
                kept.get_untracked(),
            )
        } else {
            draft.providers
        });
        defaults.set(draft.default_layers);
    };

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = load_retry.get();
            wasm_bindgen_futures::spawn_local(async move {
                let answer = fetch_radar_ui().await;
                let bytes = fetch_kept_bytes().await;
                if loaded.is_disposed() {
                    return;
                }
                match answer {
                    Ok(d) => {
                        lat.set(d.lat);
                        lon.set(d.lon);
                        has_radar_source.set(d.has_radar_source);
                        kept_bytes.set(bytes);
                        fill(d.stored);
                        form.loaded();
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
            enabled.set(recommended_ids(
                lat.get_untracked(),
                lon.get_untracked(),
                kept.get_untracked(),
            ));
        }
    });

    // Every source the map could offer at this home.
    let possible_rows = move || provider_rows(lat.get(), lon.get(), kept.get());

    // The sources the map offers right now: the chosen list in Custom, the
    // catalog's picks for the station in Recommended.
    let offered = move || -> Vec<String> {
        if custom.get() {
            let chosen = enabled.get();
            possible_rows()
                .into_iter()
                .map(|(id, ..)| id)
                .filter(|id| chosen.contains(id))
                .collect()
        } else {
            recommended_ids(lat.get(), lon.get(), kept.get())
        }
    };

    // An empty Custom menu would round-trip as Auto (empty = Auto in
    // the schema), silently undoing the user's mode choice. Gate Save.
    let can_save = move || !custom.get() || !offered().is_empty();

    let on_save = Callback::new(move |()| {
        let allowed = can_save();
        if !allowed {
            form.fail("Switch on at least one source, or choose Recommended.".to_string());
        }
        #[cfg(feature = "hydrate")]
        if allowed {
            let keeps = kept_bytes.get_untracked().is_some();
            form.save(move |draft| async move {
                patch_radar_ui(draft, keeps).await?;
                if keeps {
                    kept_bytes.set(fetch_kept_bytes().await);
                }
                Ok(crate::voice::SAVED_LIVE)
            });
        }
    });

    // "When the map opens": one switch per offered source and per overlay.
    let start_sources = move || {
        let offered = offered();
        // A second animated source is the first one's backup and has no layer.
        let backups: Vec<String> = animated_ids()
            .into_iter()
            .filter(|id| offered.contains(id))
            .skip(1)
            .collect();
        possible_rows()
            .into_iter()
            .filter(|(id, ..)| offered.contains(id) && !backups.contains(id))
            .map(|(id, label, ..)| {
                view! { <li>{list_switch("start", defaults, id, label, None)}</li> }
            })
            .collect_view()
    };
    // Reactive on lat/lon: the tropical overlay's label localizes once the
    // configured station loads.
    let start_overlays = move || {
        feature_rows(lat.get(), lon.get())
            .into_iter()
            .map(|(id, label)| {
                view! { <li>{list_switch("start", defaults, id, label, None)}</li> }
            })
            .collect_view()
    };

    // "Radar sources", Recommended: what the station's location resolves to,
    // as plain rows without a control.
    let recommended_rows = move || {
        let rec = recommended_ids(lat.get(), lon.get(), kept.get());
        possible_rows()
            .into_iter()
            .filter(|(id, ..)| rec.contains(id))
            .map(|(_, label, coverage, attribution, credit_url)| {
                view! {
                    <li class="radar-settings__source">
                        <span class="radar-settings__source-name">{label}</span>
                        <span class="radar-settings__source-meta">
                            {source_meta(coverage, attribution, credit_url)}
                        </span>
                    </li>
                }
            })
            .collect_view()
    };

    // "Radar sources", Custom: every possible source with a switch, in two
    // groups: the ones recommended for the station, then the rest. Any source
    // is allowed anywhere; the quiet line says where it has coverage.
    let custom_rows = move |want_recommended: bool| {
        let rec = recommended_ids(lat.get(), lon.get(), kept.get());
        possible_rows()
            .into_iter()
            .filter(|(id, ..)| rec.contains(id) == want_recommended)
            .map(|(id, label, coverage, attribution, credit_url)| {
                let meta = source_meta(coverage, attribution, credit_url).into_any();
                view! { <li>{list_switch("offer", enabled, id, label, Some(meta))}</li> }
            })
            .collect_view()
    };
    let has_other = move || {
        let rec = recommended_ids(lat.get(), lon.get(), kept.get());
        possible_rows().iter().any(|(id, ..)| !rec.contains(id))
    };

    view! {
        <SettingsPage
            title="Radar"
            help="radar"
            intro="Which layers are on when the map opens, and which radar sources it offers."
        >

            // A failed initial GET replaces the whole editor with a Retry banner
            // rather than a form seeded with placeholder Auto/40,-75 defaults (a
            // Save from which would overwrite the real ui.radar block). Until it
            // has loaded there is a skeleton, for the same reason.
            <Show
                when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=load_retry/> }
            >
            <Show when=move || loaded.get() fallback=|| view! { <SkeletonRows count=4/> }>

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

            <Panel title="Radar sources".to_string()>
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

                <Show when=move || !can_save()>
                    <p class="setup-result setup-result--err" role="alert">
                        "Switch on at least one source to save a custom list."
                    </p>
                </Show>
            </Panel>

            <Show when=move || kept_bytes.get().is_some()>
                <Panel title="Radar pictures".to_string()>
                    <div class="radar-settings__keep">
                        <Toggle
                            checked=keep_tiles
                            id="radar-keep-tiles"
                            label="Keep radar pictures on this server"
                            helptext="Each picture is fetched once and shared by every device that opens the map."
                        />
                        <Show when=move || keep_tiles.get()>
                            <p class="radar-settings__kept">
                                {move || kept_bytes.get().map(kept_label)}
                            </p>
                        </Show>
                    </div>
                </Panel>
            </Show>

            </Show>
            </Show>
            {form.bar(on_save, fill)}
        </SettingsPage>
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
    meta: Option<AnyView>,
) -> impl IntoView {
    let dom_id = format!("radar-{scope}-{id}");
    let on_id = id.clone();
    let is_on = Signal::derive(move || list.get().contains(&on_id));
    let meta_line = meta.map(|meta| view! { <span class="ui-toggle__helptext">{meta}</span> });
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
/// data it is, with the link the source asks for.
fn source_meta(
    coverage: String,
    attribution: String,
    credit_url: Option<&'static str>,
) -> impl IntoView {
    let credit = match credit_url {
        Some(url) => {
            view! { <a href=url target="_blank" rel="noopener">{attribution}</a> }.into_any()
        }
        None => attribution.into_any(),
    };
    view! { {format!("{coverage} · ")}{credit} }
}

/// "38 MB kept".
fn kept_label(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    match bytes {
        0 => "Nothing kept yet".to_string(),
        b if b < MB => "Less than 1 MB kept".to_string(),
        b => format!("{} MB kept", (b + MB / 2) / MB),
    }
}

// ---- Catalog access -----------------------------------------------------
// Thin adapters over crate::radar_catalog so this page touches the catalog
// API in exactly one place. The settings UI only needs identity + display
// fields; kind/url/wms-layer plumbing stays radar.rs + radar.js business.

/// (id, label, coverage label, attribution, its link) per provider that can
/// be offered at this home, catalog order. `kept` says whether the server
/// keeps radar pictures.
fn provider_rows(
    lat: f64,
    lon: f64,
    kept: bool,
) -> Vec<(String, String, String, String, Option<&'static str>)> {
    crate::radar_catalog::providers()
        .iter()
        .filter(|p| p.possible(lat, lon, kept))
        .map(|p| {
            (
                p.id.to_string(),
                p.label.to_string(),
                p.coverage_label.to_string(),
                p.attribution.to_string(),
                p.attribution_url,
            )
        })
        .collect()
}

/// Every provider id, catalog order.
fn catalog_ids() -> impl Iterator<Item = String> {
    crate::radar_catalog::providers()
        .iter()
        .map(|p| p.id.to_string())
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
fn recommended_ids(lat: f64, lon: f64, kept: bool) -> Vec<String> {
    crate::radar_catalog::recommended(lat, lon, kept)
        .iter()
        .map(|p| p.id.to_string())
        .collect()
}

// ---- /api/config round-trip ----------------------------------------------

#[cfg(feature = "hydrate")]
#[derive(Clone, Debug)]
struct RadarUi {
    lat: f64,
    lon: f64,
    stored: RadarDraft,
    /// True when an enabled source supplies radar map tiles (an Open-Meteo
    /// source with include_radar). False -> the "no radar source" banner shows.
    has_radar_source: bool,
}

/// How much the server keeps; None where it keeps no radar pictures.
#[cfg(feature = "hydrate")]
async fn fetch_kept_bytes() -> Option<u64> {
    let answer = gloo_net::http::Request::get("/api/v1/radar/tiles")
        .send()
        .await
        .ok()?;
    if !answer.ok() {
        return None;
    }
    let body: serde_json::Value = answer.json().await.ok()?;
    body.get("kept_bytes")?.as_u64()
}

#[cfg(feature = "hydrate")]
async fn fetch_radar_ui() -> Result<RadarUi, String> {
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
    let providers = str_list("providers");
    Ok(RadarUi {
        lat: loc
            .and_then(|l| l.get("lat"))
            .and_then(|v| v.as_f64())
            .unwrap_or(40.0),
        lon: loc
            .and_then(|l| l.get("lon"))
            .and_then(|v| v.as_f64())
            .unwrap_or(-75.0),
        stored: RadarDraft {
            custom: !providers.is_empty(),
            providers,
            default_layers,
            keep_tiles: radar
                .and_then(|r| r.get("keep_tiles"))
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
        },
        has_radar_source,
    })
}

/// `keeps`: this server keeps radar pictures, so its switch is on the page.
#[cfg(feature = "hydrate")]
async fn patch_radar_ui(draft: RadarDraft, keeps: bool) -> Result<(), String> {
    // Re-read the live document right before the PUT so the radar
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
    radar_obj.insert("providers".into(), serde_json::json!(draft.providers));
    radar_obj.insert(
        "default_layers".into(),
        serde_json::json!(draft.default_layers),
    );
    if keeps {
        radar_obj.insert("keep_tiles".into(), serde_json::json!(draft.keep_tiles));
    }
    crate::components::config_client::put_config(&cfg)
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::{kept_label, provider_rows};

    #[test]
    fn the_bureaus_line_says_what_it_is_and_only_where_it_works() {
        let row = |lat, lon, kept| {
            provider_rows(lat, lon, kept)
                .into_iter()
                .find(|(id, ..)| id == "bom")
        };
        let (_, label, coverage, credit, link) = row(-33.9, 151.2, true).unwrap();
        assert_eq!(label, "Bureau of Meteorology (Australia)");
        assert_eq!(coverage, "Radars around your home, for your own use");
        assert_eq!(credit, "Bureau of Meteorology");
        assert_eq!(link, Some("https://www.bom.gov.au/"));
        assert_eq!(row(28.5, -81.4, true), None);
        assert_eq!(row(-33.9, 151.2, false), None);
    }

    #[test]
    fn the_kept_size_reads_plainly() {
        assert_eq!(kept_label(0), "Nothing kept yet");
        assert_eq!(kept_label(4096), "Less than 1 MB kept");
        assert_eq!(kept_label(38 * 1024 * 1024 + 9), "38 MB kept");
    }
}
