// SourcesStep: where the weather comes from.
//
// What is free at the picked place is in the draft already and shown on, so
// most people only read the first list and go on. Then their own station, then
// the services that take a key. The service lists are the ones Settings has
// (CloudWeatherServices), writing to the wizard draft (issue #7: the live
// configuration has no place yet, so a save there would be refused).

use leptos::prelude::*;

use crate::components::settings::CloudWeatherServices;
use crate::components::setup::discover::NetworkScan;
use crate::components::setup::shell::SetupFooter;
use crate::components::sources_form::{kind_caps, kind_pretty, SourceEditorPanel};
use crate::components::ui::{Button, HelpHint};

/// The weather services. A source in the draft that is none of these is the
/// person's own station and stands in their list, also when it is read through
/// its maker's service.
const CLOUD_KINDS: &[&str] = &[
    "open_meteo",
    "nws",
    "noaa_mrms",
    "met_norway",
    "synoptic",
    "pirate_weather",
    "openweather",
    "weatherkit",
];

/// The stations in the draft.
fn stations(draft: &serde_json::Value) -> Vec<serde_json::Value> {
    draft
        .pointer("/config/sources")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter(|source| {
            let kind = source.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            !CLOUD_KINDS.contains(&kind)
        })
        .cloned()
        .collect()
}

/// The add form that is open.
#[derive(Clone, PartialEq)]
enum Adding {
    No,
    Station,
    /// A service with several key fields, opened from its row.
    Service(String),
}

#[component]
pub fn SourcesStep() -> impl IntoView {
    let draft = RwSignal::new(serde_json::Value::Null);
    let adding = RwSignal::new(Adding::No);
    // Raised after this step saved an entry, so the service lists read the
    // draft again.
    let saved = RwSignal::new(0u32);
    // Raised after the service lists saved one, so this step does.
    let switched = RwSignal::new(0u32);

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        switched.track();
        leptos::task::spawn_local(async move {
            if let Some(d) = crate::components::setup::draft::fetch().await {
                draft.set(d);
            }
        });
    });

    let persist = Callback::new(move |entry: serde_json::Value| {
        let id = entry
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        draft.update(|d| {
            if let Some(arr) = d
                .pointer_mut("/config/sources")
                .and_then(|v| v.as_array_mut())
            {
                if let Some(slot) = arr
                    .iter_mut()
                    .find(|s| s.get("id").and_then(|v| v.as_str()) == Some(id.as_str()))
                {
                    *slot = entry.clone();
                } else {
                    arr.push(entry.clone());
                }
            }
        });
        let candidate = draft.get_untracked();
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            if crate::components::setup::draft::save(&candidate)
                .await
                .is_ok()
            {
                saved.update(|n| *n += 1);
            }
        });
        #[cfg(not(feature = "hydrate"))]
        let _ = candidate;
        adding.set(Adding::No);
    });
    let cancel = Callback::new(move |()| adding.set(Adding::No));

    let added = move || {
        let rows: Vec<_> = draft
            .with(stations)
            .into_iter()
            .map(|station| {
                let of = |key: &str| {
                    station
                        .get(key)
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string()
                };
                let kind = of("kind");
                view! {
                    <li class="cond-row">
                        <span class="cond-row__dot"></span>
                        <div class="cond-row__text">
                            <span class="cond-row__name">{kind_pretty(&kind).to_string()}</span>
                            <span class="cond-row__sum">{of("id")}</span>
                            <span class="source-caps__badge">{kind_caps(&kind).to_string()}</span>
                        </div>
                    </li>
                }
            })
            .collect();
        (!rows.is_empty()).then(|| view! { <ul class="cond-list">{rows}</ul> })
    };

    // The service's own form, opened from its row further up or down: bring it
    // to where the person is looking.
    let service_form: NodeRef<leptos::html::Div> = NodeRef::new();
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if let Some(form) = service_form.get() {
            form.scroll_into_view();
        }
    });

    view! {
        <div class="setup-step">
            <h2 class="setup-step__title">"Where should LocalSky get its weather?"<HelpHint topic="forecast"/></h2>
            <p class="setup-step__sub">
                "The free services are enough. If you have a weather station, its readings come first."
            </p>

            <CloudWeatherServices
                show_chain=false
                write_draft=true
                on_changed=Callback::new(move |()| switched.update(|n| *n += 1))
                on_edit_full=Callback::new(move |kind: String| adding.set(Adding::Service(kind)))
                reload_trigger=saved
            >
                <section class="setup-sources-block entity-stripe entity-stripe--sensor">
                    <div class="setup-sources-block__head">
                        <h3 class="setup-sources-block__title">"Your weather station"</h3>
                        <p class="setup-sources-block__lede">
                            "If you have one on your network, LocalSky can find it."
                        </p>
                    </div>
                    <NetworkScan mode="sources" draft=draft/>
                    {added}
                    {move || if adding.get() == Adding::Station {
                        view! { <SourceEditorPanel on_commit=persist on_cancel=cancel/> }.into_any()
                    } else {
                        view! {
                            <Button
                                variant="secondary"
                                on_click=Callback::new(move |_| adding.set(Adding::Station))
                            >"+ Add a weather station"</Button>
                        }.into_any()
                    }}
                </section>
            </CloudWeatherServices>

            {move || match adding.get() {
                Adding::Service(kind) => Some(view! {
                    <div node_ref=service_form>
                        <SourceEditorPanel
                            existing=Some(serde_json::json!({ "kind": kind }))
                            on_commit=persist
                            on_cancel=cancel
                        />
                    </div>
                }),
                _ => None,
            }}

            <SetupFooter
                step="sources"
                editing=Signal::derive(move || adding.get() != Adding::No)
            />
        </div>
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;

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
        let mut known = CLOUD_KINDS.to_vec();
        known.sort();
        assert_eq!(catalog, known);
    }

    #[test]
    fn only_the_persons_own_stations_are_listed() {
        let draft = serde_json::json!({ "config": { "sources": [
            { "id": "open_meteo", "kind": "open_meteo" },
            { "id": "tempest_lan", "kind": "tempest_udp" },
        ] } });
        let ids: Vec<_> = stations(&draft).iter().map(|s| s["id"].clone()).collect();
        assert_eq!(ids, ["tempest_lan"]);
        assert!(stations(&serde_json::Value::Null).is_empty());
    }
}
