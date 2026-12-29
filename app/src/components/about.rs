// /about. What this installation is and how it is doing, where help is, what
// happens to your data, and whose work LocalSky uses. The facts are in the
// page when it is loaded, and come from /api/v1/health, /api/v1/updates and
// /api/v1/info for a reader who gets here from another page. Every row stands
// from the start with a dash, so nothing moves when its value arrives.

use leptos::prelude::*;

use crate::components::ui::{DiagnosticDetails, LinkRow, PageHead, Panel};
use crate::config::kind_labels::friendly_source_name;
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
                .map(|s| serde_json::json!({ "id": s.get("id"), "enabled": s.get("enabled") }))
                .collect()
        });
        let controllers: Option<Vec<Json>> = list("controllers").map(|all| {
            all.iter()
                .map(|c| serde_json::json!({ "id": c.get("id") }))
                .collect()
        });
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

/// How it is doing, and since when.
pub(crate) fn status_label(health: &Json) -> Option<String> {
    let running = health
        .get("uptime_s")
        .and_then(Json::as_i64)
        .map(uptime_label);
    Some(match (health.get("status")?.as_str()?, running) {
        ("ok", Some(time)) => format!("Working for {time}"),
        ("ok", None) => "Working".to_string(),
        ("degraded", Some(time)) => format!("Needs attention, running for {time}"),
        ("degraded", None) => "Needs attention".to_string(),
        ("wizard", _) => "Setup is not finished".to_string(),
        (other, _) => other.to_string(),
    })
}

/// "Tempest, Open-Meteo and NWS": by name while they fit on a line, else how
/// many of `what` there are.
fn named(ids: &[&str], what: &str) -> Option<String> {
    let names: Vec<String> = ids.iter().map(|id| friendly_source_name(id)).collect();
    Some(match names.as_slice() {
        [] => return None,
        [one] => one.clone(),
        [first @ .., last] if first.len() < 3 => format!("{} and {last}", first.join(", ")),
        many => format!("{} {what}", many.len()),
    })
}

fn ids(rows: &[Json]) -> Vec<&str> {
    rows.iter()
        .filter(|row| row.get("enabled").and_then(Json::as_bool).unwrap_or(true))
        .filter_map(|row| row.get("id")?.as_str())
        .collect()
}

/// The sources that are switched on. One that is listed but off reads nothing.
fn sources_label(health: &Json) -> Option<String> {
    let on = ids(health.get("sources")?.as_array()?);
    Some(named(&on, "sources").unwrap_or_else(|| "No source yet".to_string()))
}

/// What runs the sprinklers. LocalSky decides the watering on every
/// installation; one that is still being moved over from Home Assistant reads
/// its weather and zones out of Home Assistant, and the row says so.
fn watering_label(health: &Json) -> Option<String> {
    let controllers = ids(health.get("controllers")?.as_array()?);
    let Some(controllers) = named(&controllers, "controllers") else {
        return Some("No controller yet".to_string());
    };
    let from_ha = health
        .pointer("/ha/snapshot_source")
        .and_then(Json::as_str)
        .is_some_and(|s| s != "standalone");
    Some(if from_ha {
        format!("{controllers}, readings from Home Assistant")
    } else {
        controllers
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
    let to = |href: &'static str, name: &'static str| view! { <a href=href target="_blank" rel="noopener">{name}</a> };

    let what_it_is = if install.has_irrigation {
        "LocalSky shows the weather at your house and decides from it when your yard needs water. It runs on your own hardware."
    } else {
        "LocalSky shows the weather at your house. It runs on your own hardware."
    };

    view! {
        <div class="about-page">
            <PageHead title="About" intro=what_it_is/>

            <Panel title="This installation">
                <dl class="facts">
                    <dt>"Version"</dt>
                    <dd>
                        <span class="about-version">{version}</span>
                        {move || match updates.get() {
                            Some(found) => update_state(&found),
                            None => view! { <span>"-"</span> }.into_any(),
                        }}
                    </dd>
                    {fact("Status", health, status_label)}
                    {fact("Weather from", health, sources_label)}
                    {install.has_irrigation.then(|| fact("Watering with", health, watering_label))}
                    // For a report of a problem, and for nobody else.
                    <div class="nerd-only">{fact("Build", info, build_label)}</div>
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

            <Panel title="Credits">
                <dl class="facts">
                    <dt>"Forecast"</dt>
                    <dd>{to("https://open-meteo.com/", "Open-Meteo")}", and the weather services you connect"</dd>
                    <dt>"Radar and map"</dt>
                    <dd>
                        {to("https://www.rainviewer.com/", "RainViewer")}", "
                        {to("https://librewxr.net/", "LibreWXR")}" and "
                        {to("https://www.openstreetmap.org/copyright", "OpenStreetMap")}
                    </dd>
                    {install.has_irrigation.then(|| view! {
                        <dt>"Water needs"</dt>
                        <dd>
                            {to("https://www.fao.org/4/x0490e/x0490e00.htm", "United Nations guide to crop water")}
                            ", with figures for lawns from the "
                            <a href=doc_url("grass-species") target="_blank" rel="noopener">"University of Florida"</a>
                            " and for soils from the US Department of Agriculture"
                        </dd>
                        <dt>"Inspired by"</dt>
                        <dd>
                            {to("https://github.com/jeroenterheerdt/HAsmartirrigation", "Smart Irrigation")}" and "
                            {to("https://github.com/rgc99/irrigation_unlimited", "Irrigation Unlimited")}
                            " for Home Assistant"
                        </dd>
                    })}
                    <dt>"License"</dt>
                    <dd>
                        "Open source, Apache 2.0. "
                        <a href=README_URL target="_blank" rel="noopener">"Source code on GitHub"</a>
                    </dd>
                </dl>
            </Panel>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_sources_that_are_switched_on_are_named() {
        let health = json!({ "sources": [
            { "id": "tempest_lan", "enabled": true },
            { "id": "nws", "enabled": false },
            { "id": "roof_station" },
        ] });
        assert_eq!(
            sources_label(&health).as_deref(),
            Some("Tempest and Roof Station")
        );
        assert_eq!(
            sources_label(&json!({ "sources": [] })).as_deref(),
            Some("No source yet")
        );
        assert_eq!(sources_label(&json!({})), None);
        // A long list is a number, not a paragraph.
        let many: Vec<Json> = (0..6)
            .map(|n| json!({ "id": format!("station_{n}") }))
            .collect();
        assert_eq!(
            sources_label(&json!({ "sources": many })).as_deref(),
            Some("6 sources")
        );
    }

    #[test]
    fn watering_names_controllers_and_home_assistant_readings() {
        let own = json!({ "controllers": [{ "id": "front_garden" }], "ha": { "snapshot_source": "standalone" } });
        assert_eq!(watering_label(&own).as_deref(), Some("Front Garden"));
        let moving = json!({
            "controllers": [{ "id": "front_garden" }, { "id": "back_garden" }],
            "ha": { "snapshot_source": "home_assistant" },
        });
        assert_eq!(
            watering_label(&moving).as_deref(),
            Some("Front Garden and Back Garden, readings from Home Assistant")
        );
        assert_eq!(
            watering_label(&json!({ "controllers": [] })).as_deref(),
            Some("No controller yet")
        );
    }

    #[test]
    fn status_is_said_in_words_with_how_long_it_runs() {
        let said = |v: Json| status_label(&v);
        assert_eq!(
            said(json!({ "status": "ok", "uptime_s": 57_600 })).as_deref(),
            Some("Working for 16 hours")
        );
        assert_eq!(said(json!({ "status": "ok" })).as_deref(), Some("Working"));
        assert_eq!(
            said(json!({ "status": "degraded", "uptime_s": 60 })).as_deref(),
            Some("Needs attention, running for 60 seconds")
        );
        assert_eq!(said(json!({})), None);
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
