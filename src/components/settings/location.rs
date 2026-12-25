// SettingsLocation. Edit deployment.location in /data/localsky.toml.
// Reads + writes via /api/config; round-trips through PUT so the
// engine picks up new lat/lon on the next tick.
//
// Live validation matches the wizard's LocationStep. Nothing is sent
// while validation fails.

use leptos::prelude::*;

use super::page::{FormDraft, SettingsPage};
use crate::components::geo_search::{GeoPick, GeoSearch};
use crate::components::settings_ui::SettingsLoadError;
use crate::components::ui::{FormField, Panel, SkeletonRows};

#[component]
pub fn SettingsLocation() -> impl IntoView {
    let lat = RwSignal::new(0.0f64);
    let lon = RwSignal::new(0.0f64);
    let elevation = RwSignal::new(0.0f64);
    // True once the user types in the elevation field, so the
    // location-driven auto-fill stops clobbering their manual value.
    let elevation_user_edited = RwSignal::new(false);
    let tz = RwSignal::new(String::new());
    let display_name = RwSignal::new(String::new());

    let loaded = RwSignal::new(false);
    // Initial-load state: Some(err) when the config GET failed. The editor body is
    // replaced by a Retry banner in that case; `load_retry` bumps to re-run the
    // load effect.
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let load_retry = RwSignal::new(0u32);
    let form = FormDraft::new(move || LocationDraft {
        lat: lat.get(),
        lon: lon.get(),
        elevation: elevation.get(),
        tz: tz.get(),
        display_name: display_name.get(),
    });
    let fill = move |d: LocationDraft| {
        lat.set(d.lat);
        lon.set(d.lon);
        elevation.set(d.elevation);
        // A persisted non-zero elevation is treated as a manual
        // value: don't auto-overwrite it on the next location set.
        elevation_user_edited.set(d.elevation != 0.0);
        tz.set(d.tz);
        display_name.set(d.display_name);
    };

    // Load current config on mount.
    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = load_retry.get();
            wasm_bindgen_futures::spawn_local(async move {
                match crate::components::config_client::get_config().await {
                    Ok(cfg) => {
                        fill(LocationDraft::from_config(&cfg));
                        form.loaded();
                        loaded.set(true);
                        load_error.set(None);
                    }
                    Err(e) => load_error.set(Some(e)),
                }
            });
        });
    }

    let lat_err: Signal<Option<String>> = Signal::derive(move || {
        let v = lat.get();
        if !(-90.0..=90.0).contains(&v) {
            Some(format!("Latitude must be between -90 and 90 (got {v:.4})"))
        } else {
            None
        }
    });
    let lon_err: Signal<Option<String>> = Signal::derive(move || {
        let v = lon.get();
        if !(-180.0..=180.0).contains(&v) {
            Some(format!(
                "Longitude must be between -180 and 180 (got {v:.4})"
            ))
        } else {
            None
        }
    });

    let on_save = Callback::new(move |()| {
        if lat_err.get_untracked().is_some() || lon_err.get_untracked().is_some() {
            form.fail("Correct the coordinate marked above.".to_string());
        } else {
            #[cfg(feature = "hydrate")]
            form.save(patch_location);
        }
    });
    // A looked-up value is for the place it was asked for: by the time it
    // comes, Discard may have put the old one back.
    #[cfg(feature = "hydrate")]
    let still_at = move |la: f64, lo: f64| {
        lat.try_get_untracked() == Some(la) && lon.try_get_untracked() == Some(lo)
    };

    // Fill the timezone from the chosen lat/lon (offline tz lookup).
    let suggest_tz = move || {
        #[cfg(feature = "hydrate")]
        {
            let la = lat.get_untracked();
            let lo = lon.get_untracked();
            if la == 0.0 && lo == 0.0 {
                return;
            }
            wasm_bindgen_futures::spawn_local(async move {
                let url = format!("/api/v1/location/timezone?lat={la}&lon={lo}");
                if let Ok(resp) = gloo_net::http::Request::get(&url).send().await {
                    if let Ok(v) = resp.json::<serde_json::Value>().await {
                        if let Some(name) = v.get("timezone").and_then(|t| t.as_str()) {
                            if still_at(la, lo) {
                                tz.set(name.to_string());
                            }
                        }
                    }
                }
            });
        }
    };

    // Prefill the elevation from the chosen lat/lon (Open-Meteo). Meters in ->
    // meters stored (elevation_m is meters), so no unit conversion. Skips when
    // the user has manually edited the field. Quiet failure: stays editable.
    let suggest_elevation = move || {
        #[cfg(feature = "hydrate")]
        {
            let la = lat.get_untracked();
            let lo = lon.get_untracked();
            if (la == 0.0 && lo == 0.0) || elevation_user_edited.get_untracked() {
                return;
            }
            wasm_bindgen_futures::spawn_local(async move {
                let url = format!("/api/v1/location/elevation?lat={la}&lon={lo}");
                if let Ok(resp) = gloo_net::http::Request::get(&url).send().await {
                    if resp.ok() {
                        if let Ok(v) = resp.json::<serde_json::Value>().await {
                            if let Some(m) = v.get("elevation_m").and_then(|e| e.as_f64()) {
                                if still_at(la, lo) && !elevation_user_edited.get_untracked() {
                                    elevation.set(m.round());
                                }
                            }
                        }
                    }
                }
            });
        }
    };

    // Address search (the same GeoSearch box as the setup wizard) so editing
    // your location later is as easy as setting it the first time, no
    // decimal coordinates required. A picked place is a new location:
    // re-derive its elevation over any earlier auto-fill (the user can
    // still edit after) and its timezone.
    let on_pick = Callback::new(move |pick: GeoPick| {
        lat.set(pick.lat);
        lon.set(pick.lon);
        elevation_user_edited.set(false);
        suggest_tz();
        suggest_elevation();
    });

    view! {
        <SettingsPage
            title="Location"
            help="location"
            intro="Where your yard is, for its weather, its sun and its clock."
        >
            // A failed initial GET replaces the whole editor with a Retry banner
            // rather than a form seeded with 0,0 (a VALID coordinate a Save would
            // write over the real location).
            <Show
                when=move || load_error.get().is_none()
                fallback=move || view! { <SettingsLoadError error=load_error retry=load_retry/> }
            >

            <Panel title="Coordinates">
                // Closed until the config has loaded: a pick before that
                // would be overwritten by the load, silently.
                <GeoSearch
                    disabled=Signal::derive(move || !loaded.get())
                    position=Signal::derive(move || {
                        let (la, lo) = (lat.get(), lon.get());
                        (!(la == 0.0 && lo == 0.0)).then_some((la, lo))
                    })
                    on_pick=on_pick
                />
                <div class="grid settings-field-grid">
                <FormField
                    label="Latitude"
                    helptext="Negative south of the equator."
                    error=lat_err
                >
                    <input
                        type="number"
                        step="0.0001"
                        class="ui-input"
                        prop:value=move || lat.get()
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                                lat.set(v);
                            }
                        }
                    />
                </FormField>

                <FormField
                    label="Longitude"
                    helptext="Negative west of Greenwich."
                    error=lon_err
                >
                    <input
                        type="number"
                        step="0.0001"
                        class="ui-input"
                        prop:value=move || lon.get()
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                                lon.set(v);
                            }
                        }
                    />
                </FormField>

                <FormField
                    label="Elevation (m)"
                    helptext="Filled in from the coordinates until you edit it."
                >
                    <input
                        type="number"
                        step="1"
                        class="ui-input"
                        prop:value=move || elevation.get()
                        on:input=move |ev| {
                            if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                                elevation.set(v);
                                elevation_user_edited.set(true);
                            }
                        }
                    />
                </FormField>
                </div>
            </Panel>

            <Panel title="Name and time">
                <div class="grid settings-field-grid">
                <FormField
                    label="Deployment name"
                    helptext="Used in the dashboard title and for the device Home Assistant finds over MQTT."
                >
                    <input
                        type="text"
                        class="ui-input"
                        placeholder="LocalSky"
                        prop:value=move || display_name.get()
                        on:input=move |ev| display_name.set(event_target_value(&ev))
                    />
                </FormField>

                <FormField
                    label="Timezone"
                    helptext="Leave blank to take it from the coordinates."
                >
                    <input
                        type="text"
                        class="ui-input"
                        placeholder="America/New_York"
                        prop:value=move || tz.get()
                        on:input=move |ev| tz.set(event_target_value(&ev))
                    />
                </FormField>
                </div>
            </Panel>

            </Show>

            <Show when=move || !loaded.get() && load_error.get().is_none()>
                <SkeletonRows count=3/>
            </Show>
            {form.bar(on_save, fill)}
        </SettingsPage>
    }
}

#[derive(Clone, PartialEq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
struct LocationDraft {
    lat: f64,
    lon: f64,
    elevation: f64,
    tz: String,
    display_name: String,
}

#[cfg(feature = "hydrate")]
impl LocationDraft {
    /// Pull the location fields out of a config document (as returned by
    /// `config_client::get_config`). Missing fields read as 0.0 / empty,
    /// matching the form's initial state.
    fn from_config(val: &serde_json::Value) -> Self {
        let loc = val.get("deployment").and_then(|d| d.get("location"));
        LocationDraft {
            lat: loc
                .and_then(|l| l.get("lat"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
            lon: loc
                .and_then(|l| l.get("lon"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
            elevation: loc
                .and_then(|l| l.get("elevation_m"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
            tz: val
                .get("deployment")
                .and_then(|d| d.get("timezone"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            display_name: val
                .get("deployment")
                .and_then(|d| d.get("display_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        }
    }
}

/// Read-modify-write of deployment.location (+ timezone / display_name)
/// through the shared config client. A failed re-read is an error, never
/// a PUT of whatever body came back.
#[cfg(feature = "hydrate")]
async fn patch_location(d: LocationDraft) -> Result<&'static str, String> {
    use crate::components::config_client::{get_config, put_config};
    let mut cfg = get_config().await?;
    if let Some(dep) = cfg.get_mut("deployment") {
        if let Some(loc) = dep.get_mut("location") {
            if let Some(obj) = loc.as_object_mut() {
                obj.insert("lat".into(), serde_json::json!(d.lat));
                obj.insert("lon".into(), serde_json::json!(d.lon));
                obj.insert("elevation_m".into(), serde_json::json!(d.elevation));
            }
        }
        if let Some(obj) = dep.as_object_mut() {
            obj.insert(
                "timezone".into(),
                if d.tz.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::json!(d.tz)
                },
            );
            if !d.display_name.is_empty() {
                obj.insert("display_name".into(), serde_json::json!(d.display_name));
            }
        }
    }
    put_config(&cfg).await.map(|_| crate::voice::SAVED_LIVE)
}
