// /about. What this installation is and how it is doing, where help is, what
// happens to your data, and what LocalSky is built on. The facts are in the
// page when it is loaded, and come from /api/v1/health, /api/v1/updates and
// /api/v1/info for a reader who gets here from another page. Every row stands
// from the start with a dash, so nothing moves when its value arrives.

use leptos::prelude::*;

use crate::components::ui::{DiagnosticDetails, LinkRow, PageHead, Panel};
use crate::docs::{doc_url, ISSUES_URL, README_URL, REPO_URL};
use crate::first_frame::PageRows;
use crate::install_facts::InstallFacts;
use serde::{Deserialize, Serialize};

type Json = serde_json::Value;

/// What About opens with (`first_frame`): the answers to its requests, cut to
/// what its rows read.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AboutRows {
    health: Json,
    updates: Json,
    info: Json,
}

#[cfg(feature = "ssr")]
impl AboutRows {
    /// From the answers of `/api/v1/health` and `/api/v1/updates`.
    pub fn new(health: &impl Serialize, updates: &impl Serialize) -> Option<Self> {
        let health = serde_json::to_value(health).ok()?;
        let updates = serde_json::to_value(updates).ok()?;
        let info = serde_json::json!({
            "build_revision": option_env!("GIT_SHA").unwrap_or("dev"),
        });
        // The health answer leaves out a list with nothing in it, and so does
        // this: null reads as unknown, like a field that is not there.
        let list = |name: &str| health.get(name).and_then(Json::as_array);
        let sources: Option<Vec<Json>> = list("sources").map(|all| {
            all.iter()
                .map(|s| serde_json::json!({ "enabled": s.get("enabled") }))
                .collect()
        });
        let controllers: Option<Vec<Json>> =
            list("controllers").map(|all| vec![serde_json::json!({}); all.len()]);
        let shown = serde_json::json!({
            "status": health.get("status"),
            "uptime_s": health.get("uptime_s"),
            "sources": sources,
            "controllers": controllers,
            "ha": { "snapshot_source": health.pointer("/ha/snapshot_source") },
        });
        Some(Self {
            health: shown,
            updates,
            info,
        })
    }
}

fn uptime_label(s: i64) -> String {
    match s {
        s if s < 120 => format!("{s} seconds"),
        s if s < 7_200 => format!("{} minutes", s / 60),
        s if s < 172_800 => format!("{} hours", s / 3_600),
        s => format!("{} days", s / 86_400),
    }
}

fn status_label(health: &Json) -> Option<String> {
    Some(match health.get("status")?.as_str()? {
        "ok" => "Working".to_string(),
        "degraded" => "Needs attention".to_string(),
        "wizard" => "Setup is not finished".to_string(),
        other => other.to_string(),
    })
}

fn running_label(health: &Json) -> Option<String> {
    Some(uptime_label(health.get("uptime_s")?.as_i64()?))
}

/// The sources that are switched on. One that is listed but off reads nothing.
fn sources_label(health: &Json) -> Option<String> {
    let on = health
        .get("sources")?
        .as_array()?
        .iter()
        .filter(|s| s.get("enabled").and_then(Json::as_bool).unwrap_or(true))
        .count();
    Some(match on {
        0 => "None yet".to_string(),
        1 => "1 source".to_string(),
        n => format!("{n} sources"),
    })
}

/// How many controllers there are. LocalSky decides the watering on every
/// installation; one that is still being moved over from Home Assistant reads
/// its weather and zones out of Home Assistant, and the row says so.
fn watering_label(health: &Json) -> Option<String> {
    let count = match health.get("controllers")?.as_array()?.len() {
        0 => return Some("No controller yet".to_string()),
        1 => "1 controller".to_string(),
        n => format!("{n} controllers"),
    };
    let from_ha = health
        .pointer("/ha/snapshot_source")
        .and_then(Json::as_str)
        .is_some_and(|s| s != "standalone");
    Some(if from_ha {
        format!("{count}, readings from Home Assistant")
    } else {
        count
    })
}

fn build_label(info: &Json) -> Option<String> {
    let revision = info.get("build_revision")?.as_str()?;
    (!revision.is_empty()).then(|| revision.chars().take(9).collect())
}

/// What the update check last found, with the one thing to do about it.
fn update_state(updates: &Json) -> AnyView {
    let on = |key: &str| updates.get(key).and_then(Json::as_bool).unwrap_or(false);
    let failed = updates
        .get("diagnostic")
        .filter(|value| !value.is_null())
        .cloned();
    let checked = updates
        .get("checked_at_epoch")
        .and_then(Json::as_i64)
        .is_some();
    if let Some(record) = failed {
        view! {
            <span>"The check for a new version failed."</span>
            <DiagnosticDetails record=record/>
        }
        .into_any()
    } else if on("update_available") {
        let latest = updates
            .get("latest")
            .and_then(Json::as_str)
            .unwrap_or("A new version")
            .to_string();
        let notes = updates
            .get("release_url")
            .and_then(Json::as_str)
            .unwrap_or(REPO_URL)
            .to_string();
        view! {
            <a href=notes target="_blank" rel="noopener">{format!("{latest} is available")}</a>
            <span>". "</span>
            <a href=doc_url("upgrading") target="_blank" rel="noopener">"How to update"</a>
        }
        .into_any()
    } else if on("check_enabled") && checked {
        view! { <span>"Up to date"</span> }.into_any()
    } else if on("check_enabled") {
        view! { <span>"Checking"</span> }.into_any()
    } else {
        view! {
            <span>"Not checking. "</span>
            <a href="/settings?section=advanced">"Turn it on in Settings, Advanced"</a>
        }
        .into_any()
    }
}

#[component]
pub fn AboutPage() -> impl IntoView {
    let version = env!("CARGO_PKG_VERSION");
    let install = InstallFacts::current();
    let (known_health, known_updates, known_info) = match PageRows::brought() {
        Some(PageRows::About(rows)) => (Some(rows.health), Some(rows.updates), Some(rows.info)),
        _ => (None, None, None),
    };
    let health: RwSignal<Option<Json>> = RwSignal::new(known_health);
    let updates: RwSignal<Option<Json>> = RwSignal::new(known_updates);
    let info: RwSignal<Option<Json>> = RwSignal::new(known_info);

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        if health.with_untracked(Option::is_some) {
            return;
        }
        for (path, told) in [
            ("/api/v1/health", health),
            ("/api/v1/updates", updates),
            ("/api/v1/info", info),
        ] {
            leptos::task::spawn_local(async move {
                let asked = gloo_net::http::Request::get(&crate::base::url(path))
                    .send()
                    .await;
                // An error answer has a body too, and it is not the answer.
                if let Ok(answer) = asked {
                    if answer.ok() {
                        if let Ok(value) = answer.json::<Json>().await {
                            told.set(Some(value));
                        }
                    }
                }
            });
        }
    });
    #[cfg(not(feature = "hydrate"))]
    let _ = (health, updates, info);

    let fact =
        |name: &'static str, from: RwSignal<Option<Json>>, read: fn(&Json) -> Option<String>| {
            view! {
                <dt>{name}</dt>
                <dd>
                    {move || from.with(|v| v.as_ref().and_then(read)).unwrap_or_else(|| "-".into())}
                </dd>
            }
        };

    let what_it_is = if install.has_irrigation {
        "LocalSky shows the weather at your house and decides from it when your yard needs water. It runs on your own hardware."
    } else {
        "LocalSky shows the weather at your house. It runs on your own hardware."
    };

    view! {
        <div class="about-page">
            <PageHead title="About" intro=what_it_is/>

            <Panel title="This installation">
                <div class="about-id">
                    <img src=crate::base::url("/brand-mark.svg") alt="" width="40" height="40"/>
                    <div>
                        <p class="about-id__name">"LocalSky"</p>
                        <p class="about-id__version">{format!("Version {version}")}</p>
                    </div>
                </div>
                <dl class="facts">
                    <dt>"Updates"</dt>
                    <dd>
                        {move || match updates.get() {
                            Some(found) => update_state(&found),
                            None => view! { <span>"-"</span> }.into_any(),
                        }}
                    </dd>
                    {fact("Status", health, status_label)}
                    {fact("Running for", health, running_label)}
                    {fact("Weather from", health, sources_label)}
                    {install.has_irrigation.then(|| fact("Watering", health, watering_label))}
                    {fact("Build", info, build_label)}
                </dl>
            </Panel>

            <Panel title="Help">
                <div class="link-rows">
                    // The guide ships inside the image and is served from this
                    // installation, so it opens without the internet and
                    // matches the running version.
                    <LinkRow
                        href=doc_url("index")
                        icon="info"
                        title="The guide"
                        subtitle="How to use LocalSky and look after it. This copy came with your installation and opens without the internet."
                        outside=true
                    />
                    <LinkRow
                        href="/settings?section=help"
                        icon="search"
                        title="More help"
                        subtitle="Guides by subject and how to read the charts."
                    />
                    <LinkRow
                        href="/setup"
                        icon="wizard"
                        title="Setup wizard"
                        subtitle="Go through the guided setup again. Your settings stay until you save a change."
                    />
                    <LinkRow
                        href=ISSUES_URL
                        icon="alert-triangle"
                        title="Report a problem"
                        subtitle="Opens LocalSky's list of known problems on GitHub."
                        outside=true
                    />
                </div>
            </Panel>

            <Panel title="Your data">
                {if install.demo {
                    view! {
                        <p class="about-text">
                            "This is the public demo with a made-up yard, and it counts page visits. "
                            "An installation of your own keeps what it records to itself."
                        </p>
                    }.into_any()
                } else {
                    view! {
                        <p class="about-text">
                            "Everything LocalSky records stays on this installation. LocalSky has no cloud "
                            "account, and it sends no usage statistics unless you switch them on yourself."
                        </p>
                    }.into_any()
                }}
                <p class="about-text">
                    "It goes online for the forecast, radar pictures, the update check and any online "
                    "service you connect, such as a cloud controller or a notification service. "
                    <a href=doc_url("standalone") target="_blank" rel="noopener">"What needs the internet"</a>
                </p>
            </Panel>

            <Panel title="Built on">
                <ul class="setup-source-list">
                    <li>
                        "FAO Irrigation and Drainage Paper No. 56 (Allen et al., 1998) "
                        "for how much water plants use in a day."
                    </li>
                    <li>"ASCE-EWRI Standardized Reference Evapotranspiration Equation (2005)."</li>
                    <li>
                        "UF/IFAS Extension turfgrass publications (ENH6, ENH8, ENH11, "
                        "ENH19, ENH62, ENH1115)."
                    </li>
                    <li>
                        "USDA NRCS National Irrigation Guide (Part 652) for how fast soil "
                        "takes up water and how much it holds."
                    </li>
                    <li>
                        "Home Assistant's Smart Irrigation and Irrigation Unlimited "
                        "integrations, which came first and showed the way."
                    </li>
                    <li>
                        "Open-Meteo, RainViewer, Leaflet, Leptos, rumqttc, rusqlite, "
                        "tokio and reqwest."
                    </li>
                </ul>
                <p class="about-text">
                    "LocalSky is open source under the Apache-2.0 license. "
                    <a href=README_URL target="_blank" rel="noopener">"Source code on GitHub"</a>
                </p>
            </Panel>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_sources_that_are_switched_on_are_counted() {
        let health = json!({ "sources": [
            { "id": "a", "enabled": true },
            { "id": "b", "enabled": false },
            { "id": "c" },
        ] });
        assert_eq!(sources_label(&health).as_deref(), Some("2 sources"));
        assert_eq!(
            sources_label(&json!({ "sources": [] })).as_deref(),
            Some("None yet")
        );
        assert_eq!(sources_label(&json!({})), None);
    }

    #[test]
    fn watering_counts_controllers_and_names_home_assistant_readings() {
        let own = json!({ "controllers": [{}], "ha": { "snapshot_source": "standalone" } });
        assert_eq!(watering_label(&own).as_deref(), Some("1 controller"));
        let moving =
            json!({ "controllers": [{}, {}], "ha": { "snapshot_source": "home_assistant" } });
        assert_eq!(
            watering_label(&moving).as_deref(),
            Some("2 controllers, readings from Home Assistant")
        );
        assert_eq!(
            watering_label(&json!({ "controllers": [] })).as_deref(),
            Some("No controller yet")
        );
    }

    #[test]
    fn status_is_said_in_words() {
        assert_eq!(
            status_label(&json!({ "status": "ok" })).as_deref(),
            Some("Working")
        );
        assert_eq!(
            status_label(&json!({ "status": "degraded" })).as_deref(),
            Some("Needs attention")
        );
        assert_eq!(status_label(&json!({})), None);
    }

    #[test]
    fn an_unknown_build_is_not_shown_as_empty() {
        assert_eq!(build_label(&json!({ "build_revision": "" })), None);
        assert_eq!(
            build_label(&json!({ "build_revision": "3bd5db11aa22" })).as_deref(),
            Some("3bd5db11a")
        );
    }
}
