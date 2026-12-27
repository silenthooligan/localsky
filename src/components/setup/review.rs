// ReviewStep. Final page of the wizard: what was chosen, with a link back
// into each step, and "Save and finish", which POSTs /api/wizard/apply.
//
// The apply takes effect live where it can and answers with what only a start
// can wire: controllers, zone-to-station bindings, weather sources.
//
//   * On a first setup that is everything, and nothing runs yet that a restart
//     could disturb. LocalSky starts again by itself and the page goes on to
//     the dashboard.
//   * An installation that was set up before may be watering. It keeps its
//     question: the same RestartBanner as in Settings. The step does not walk
//     on to a dashboard that reads "configured" about a yard the running
//     process does not know yet.

use leptos::prelude::*;

use crate::components::config_client::outcome_from_body;
use crate::components::settings::data_sources::{Restart, RestartOverlay};
use crate::components::settings::RestartBanner;
use crate::components::setup::shell::{use_setup, SetupFooter};
use crate::components::sources_form::friendly_source_name;
use crate::components::ui::{Button, SkeletonRows};

/// How watering decides, in one sentence. Nothing without zones: then there is
/// no watering to decide on.
fn watering_sentence(draft: &serde_json::Value) -> Option<&'static str> {
    draft
        .pointer("/config/zones")?
        .as_object()
        .filter(|zones| !zones.is_empty())?;
    let model = draft
        .pointer("/config/engine/scheduling_model")
        .and_then(|v| v.as_str());
    Some(match model {
        Some("weekly") => {
            "LocalSky waters each zone toward a weekly amount and counts the rain against it."
        }
        // Soil, also where the key is absent (SchedulingModel::default).
        _ => "LocalSky waters a zone when its soil has dried out.",
    })
}

/// One summary row: section label, computed value text, Edit link target.
/// A setup for weather only has no watering rows, unless the draft holds
/// something of it from before.
fn summary_rows(
    draft: &serde_json::Value,
    weather_only: bool,
) -> Vec<(&'static str, String, &'static str)> {
    let cfg = draft.get("config").cloned().unwrap_or_default();

    let loc = cfg
        .get("deployment")
        .and_then(|d| d.get("location"))
        .cloned()
        .unwrap_or_default();
    let lat = loc.get("lat").and_then(|v| v.as_f64());
    let lon = loc.get("lon").and_then(|v| v.as_f64());
    let tz = cfg
        .get("deployment")
        .and_then(|d| d.get("timezone"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let location_text = match (lat, lon) {
        (Some(lat), Some(lon)) if lat != 0.0 || lon != 0.0 => {
            let tz_note = tz
                .map(|t| format!(", {t}"))
                .unwrap_or_else(|| ", time zone worked out from the place".into());
            format!("{lat:.4}, {lon:.4}{tz_note}")
        }
        _ => "Not set. LocalSky needs it for the forecast and for sunrise.".into(),
    };

    let sources = cfg
        .get("sources")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let on: Vec<String> = sources
        .iter()
        .filter(|s| s.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
        .filter_map(|s| s.get("kind").and_then(|k| k.as_str()))
        .map(friendly_source_name)
        .collect();
    let sources_text = if sources.is_empty() {
        // Finishing adds them (WizardStore::finalize_for_apply).
        "The free services for your place".into()
    } else if on.is_empty() {
        "None is on, so there is no forecast".into()
    } else {
        on.join(", ")
    };

    let controllers = cfg
        .get("controllers")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let controllers_text = if controllers.is_empty() {
        "None yet. You can add one in Settings.".into()
    } else {
        let names: Vec<String> = controllers
            .iter()
            .filter_map(|c| {
                let id = c.get("id")?.as_str()?;
                let default = c.get("default").and_then(|d| d.as_bool()) == Some(true);
                Some(if default {
                    format!("{id} (default)")
                } else {
                    id.to_string()
                })
            })
            .collect();
        names.join(", ")
    };

    let zones = cfg
        .get("zones")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let zones_text = if zones.is_empty() {
        "None yet. You can add them in Settings.".into()
    } else {
        let names: Vec<String> = zones
            .values()
            .filter_map(|z| z.get("display_name").and_then(|n| n.as_str()))
            .map(str::to_string)
            .collect();
        format!("{}: {}", zones.len(), names.join(", "))
    };

    // Soil-probe bindings: how many zones carry a non-null soil_sensor_id.
    let bound_count = zones
        .values()
        .filter(|z| !crate::config::soil::json_bindings(z).is_empty())
        .count();
    let sensors_text = if bound_count == 0 {
        "None. You can add them later in Settings.".into()
    } else {
        format!(
            "{bound_count} zone{} bound to a soil probe",
            if bound_count == 1 { "" } else { "s" }
        )
    };

    let llm = cfg.get("llm").cloned().unwrap_or(serde_json::Value::Null);
    let llm_text = if llm.is_null() {
        "Off".into()
    } else {
        llm.get("provider")
            .and_then(|p| p.as_str())
            .map(|p| match p {
                "auto" => "Looks for one when LocalSky starts".to_string(),
                "ollama" => "Ollama".to_string(),
                "llamacpp" => "llama.cpp".to_string(),
                "openai_compat" => "OpenAI-compatible".to_string(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| "Configured".into())
    };

    let notif = cfg
        .get("notifications")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    let channels: Vec<&str> = [
        ("web_push", "Push"),
        ("mqtt", "MQTT"),
        ("ntfy", "ntfy"),
        ("slack", "Slack"),
        ("email", "Email"),
    ]
    .iter()
    .filter(|(key, _)| {
        if *key == "web_push" {
            // One switch; the server makes its key by itself.
            return notif
                .get("web_push_enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
        }
        notif.get(*key).map(|v| !v.is_null()).unwrap_or(false)
    })
    .map(|(_, label)| *label)
    .collect();
    let notif_text = if channels.is_empty() {
        "None".into()
    } else {
        channels.join(", ")
    };

    let mut rows = vec![
        ("Location", location_text, "/setup/location"),
        ("Weather", sources_text, "/setup/sources"),
    ];
    if !weather_only || !controllers.is_empty() || !zones.is_empty() {
        rows.extend([
            ("Controllers", controllers_text, "/setup/controllers"),
            ("Zones", zones_text, "/setup/zones"),
            (
                "Watering rules",
                crate::components::setup::rules::rules_summary(&cfg),
                "/setup/rules",
            ),
            ("Soil probes", sensors_text, "/setup/sensors"),
            ("AI explanations", llm_text, "/setup/llm"),
        ]);
    }
    rows.push(("Notifications", notif_text, "/setup/notifications"));
    rows
}

/// What the review step does with a successful apply. The answer carries the
/// restart contract (`restart_required` + `restart_reasons`) and `first_setup`.
/// The reasons are the server's, one per line.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum AfterApply {
    /// Everything took effect live.
    OpenDashboard,
    /// A first setup: restart, then open the dashboard. The reasons are for the
    /// question, should LocalSky not take the restart.
    Start(Vec<String>),
    /// Set up before, and part of the change waits for a restart: ask.
    Ask(Vec<String>),
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn after_apply(body: &serde_json::Value) -> AfterApply {
    let is = |key: &str| body.get(key).and_then(|v| v.as_bool()) == Some(true);
    if !is("first_setup") && !is("restart_required") {
        return AfterApply::OpenDashboard;
    }
    let mut reasons = outcome_from_body(body).restart_reasons;
    // The server derives the flag from a non-empty list. The banner hides on an
    // empty one, so there is always a line to show.
    if reasons.is_empty() {
        reasons.push("Part of this setup takes effect the next time LocalSky starts.".into());
    }
    if is("first_setup") {
        AfterApply::Start(reasons)
    } else {
        AfterApply::Ask(reasons)
    }
}

/// Replace, not assign: a back gesture after setup must land on the dashboard,
/// never in the wizard that is done.
#[cfg(feature = "hydrate")]
fn open_dashboard() {
    if let Some(win) = web_sys::window() {
        let _ = win.location().replace(&crate::base::url("/"));
    }
}

#[component]
pub fn ReviewStep() -> impl IntoView {
    let setup = use_setup();
    let applying = RwSignal::new(false);
    let problem = RwSignal::new(String::new());
    let draft = RwSignal::new(serde_json::Value::Null);
    // The settings to look over are here, or did not come.
    let asked = RwSignal::new(false);
    // The shared restart banner's two signals, wired as the settings pages wire
    // them: an empty `reasons` keeps it hidden, and `dismissed` resets on each
    // apply so a fresh restart-required answer re-shows it.
    let restart_reasons: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    let restart_dismissed = RwSignal::new(false);
    let starting = RwSignal::new(Restart::No);
    // Latched once the apply succeeds. The apply CONSUMES the draft, so a
    // second click can only fail, and an earlier step has nothing to show.
    let applied = RwSignal::new(false);
    // The settings are not the ones this setup was started from, and the page
    // says so: another Save and finish replaces them.
    let replace = RwSignal::new(false);

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            if let Some(d) = crate::components::setup::draft::fetch().await {
                draft.set(d);
            }
            asked.set(true);
        });
    });

    #[allow(unused_variables)]
    let ask = move |reasons: Vec<String>| {
        restart_dismissed.set(false);
        restart_reasons.set(reasons);
    };
    let on_apply = move |_| {
        applying.set(true);
        problem.set(String::new());
        #[cfg(feature = "hydrate")]
        leptos::task::spawn_local(async move {
            let started_from = draft.with_untracked(|d| d["based_on"].as_str().map(str::to_string));
            let started_from = started_from.filter(|_| !replace.get_untracked());
            match call_apply(started_from).await {
                Ok(body) => {
                    applied.set(true);
                    // Arm the one-time "start here" card on the Weather home
                    // (welcome_card.rs reads this): the settings are saved.
                    if let Some(win) = web_sys::window() {
                        if let Ok(Some(storage)) = win.local_storage() {
                            let _ = storage.set_item("first_run_done", "0");
                        }
                    }
                    match after_apply(&body) {
                        AfterApply::OpenDashboard => open_dashboard(),
                        AfterApply::Start(reasons) => {
                            use crate::components::settings::data_sources::restart;
                            starting.set(Restart::Away);
                            if restart(false, starting).await.is_ok() {
                                open_dashboard();
                            } else {
                                starting.set(Restart::No);
                                ask(reasons);
                            }
                        }
                        AfterApply::Ask(reasons) => ask(reasons),
                    }
                }
                Err(e) if e == CHANGED_SINCE => {
                    replace.set(true);
                    problem.set(e);
                }
                Err(e) => problem.set(e),
            }
            applying.set(false);
        });
        // SSR path: no-op; the button is only meaningfully interactive
        // after hydrate.
        #[cfg(not(feature = "hydrate"))]
        {
            applying.set(false);
            let _ = replace;
        }
    };

    view! {
        // The buttons wait for the settings they save (`_setup.scss`).
        <div class="setup-step" class:is-loading=move || !asked.get()>
            // In the page flow while the app-level notice, which takes over,
            // is on its way.
            <RestartBanner reasons=restart_reasons dismissed=restart_dismissed/>
            <RestartOverlay title="Starting LocalSky with your settings" state=starting/>
            <h2 class="setup-step__title">"Everything look right?"</h2>
            <p class="setup-step__body">
                {move || if setup.configured.get() {
                    "Your running setup changes when you select Save and finish. A backup of your previous settings is kept."
                } else {
                    "LocalSky starts with these settings when you select Save and finish."
                }}
            </p>

            {move || (!asked.get()).then(|| view! {
                <p class="sr-only" role="status">"Loading your settings\u{2026}"</p>
                <SkeletonRows count=5/>
            })}
            {move || {
                let d = draft.get();
                (!d.is_null()).then(|| {
                    let rows = summary_rows(&d, setup.weather_only.get())
                        .into_iter()
                        .map(|(label, value, href)| view! {
                            <div class="review-row">
                                <span class="review-row__label">{label}</span>
                                <span class="review-row__value">{value}</span>
                                <a class="review-row__edit" href=href>"Edit"</a>
                            </div>
                        })
                        .collect_view();
                    view! {
                        <div class="review-table">{rows}</div>
                        {watering_sentence(&d).map(|text| view! {
                            <p class="setup-step__body">{text}</p>
                        })}
                    }
                })
            }}

            <Show when=move || !problem.get().is_empty()>
                <p class="setup-result setup-result--err" role="alert">{move || problem.get()}</p>
            </Show>

            // The footer goes with the step that is done. What is left is the
            // way on.
            {move || if restart_reasons.with(Vec::is_empty) {
                view! {
                    <SetupFooter step="review">
                        <Button
                            variant="primary"
                            disabled=Signal::derive(move || applying.get() || applied.get())
                            on_click=Callback::new(on_apply)
                        >
                            {move || if applying.get() { "Saving…" } else { "Save and finish" }}
                        </Button>
                    </SetupFooter>
                }.into_any()
            } else {
                view! { <Button variant="ghost" href="/".to_string()>"Open the dashboard"</Button> }.into_any()
            }}
        </div>
    }
}

/// What the step says when the setup would go over settings it does not know.
#[cfg(feature = "hydrate")]
const CHANGED_SINCE: &str = "Nothing is saved yet. The settings changed since you opened setup, or LocalSky restarted. What you entered is still here. Save and finish again to replace the current settings.";

/// POST the apply and hand back its body, which says what is left to do.
/// `started_from` is the revision of the settings the draft replaces.
#[cfg(feature = "hydrate")]
async fn call_apply(started_from: Option<String>) -> Result<serde_json::Value, String> {
    use gloo_net::http::Request;
    let mut req = Request::post("/api/wizard/apply");
    if let Some(revision) = started_from {
        req = req.header(crate::config::REVISION_HEADER, &revision);
    }
    match req.send().await {
        Ok(r) if r.ok() => {
            // A 2xx whose body will not parse reads as "nothing to restart",
            // the same safe default the shared config client takes.
            let body = r.json::<serde_json::Value>().await;
            Ok(body.unwrap_or(serde_json::Value::Null))
        }
        Ok(r) => {
            let status = r.status();
            let body = r.text().await.unwrap_or_default();
            let refusal = serde_json::from_str::<serde_json::Value>(&body).unwrap_or_default();
            if refusal["error"] == "config_changed" {
                return Err(CHANGED_SINCE.to_string());
            }
            Err(format!("Apply failed (HTTP {status}): {body}"))
        }
        Err(e) => Err(format!("Network error: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A first setup starts LocalSky by itself. The reasons go along for the
    /// question that follows when the restart is refused.
    #[test]
    fn a_first_setup_starts_by_itself() {
        let body = serde_json::json!({
            "saved": 12,
            "first_setup": true,
            "restart_required": true,
            "restart_reasons": ["Your weather sources are not connected yet."],
        });
        assert_eq!(
            after_apply(&body),
            AfterApply::Start(vec!["Your weather sources are not connected yet.".into()])
        );
        // Also with nothing left to connect: a first setup has one way out.
        assert!(matches!(
            after_apply(&serde_json::json!({ "saved": 1, "first_setup": true })),
            AfterApply::Start(_)
        ));
    }

    /// A valve moved to another station is on disk and not in the running app.
    /// An installation that was set up before is asked, with the reasons, and
    /// is not taken to a dashboard that knows nothing of the change.
    #[test]
    fn a_change_that_waits_for_a_restart_asks_and_keeps_the_reasons() {
        let body = serde_json::json!({
            "saved": 12,
            "first_setup": false,
            "restart_required": true,
            "restart_reasons": [
                "a zone moved to a different controller or station",
                "an irrigation controller was added",
            ],
        });
        match after_apply(&body) {
            AfterApply::Ask(reasons) => {
                assert_eq!(reasons.len(), 2, "{reasons:?}");
                assert!(reasons[0].contains("station"), "{reasons:?}");
                assert!(reasons[1].contains("controller"), "{reasons:?}");
            }
            other => panic!("a restart-required apply must ask: {other:?}"),
        }
    }

    /// An apply that took effect whole asks for nothing. An answer without any
    /// of the fields reads the same way.
    #[test]
    fn an_apply_with_nothing_left_to_start_opens_the_dashboard() {
        for body in [
            serde_json::json!({
                "saved": 1, "first_setup": false,
                "restart_required": false, "restart_reasons": []
            }),
            serde_json::json!({ "saved": 1 }),
        ] {
            assert_eq!(after_apply(&body), AfterApply::OpenDashboard);
        }
    }

    /// The banner hides on an empty list, so a flagged answer always speaks.
    #[test]
    fn a_flagged_apply_with_no_reasons_still_speaks() {
        match after_apply(&serde_json::json!({ "restart_required": true })) {
            AfterApply::Ask(reasons) => {
                assert_eq!(reasons.len(), 1, "{reasons:?}");
                assert!(!reasons[0].trim().is_empty(), "{reasons:?}");
            }
            other => panic!("a flagged restart must ask: {other:?}"),
        }
    }

    /// What the tests above cannot see: the step acts on the answer, asks with
    /// the settings pages' own banner, and does not leave while it asks.
    #[test]
    fn the_step_acts_on_the_answer_and_stays_while_it_asks() {
        let src = include_str!("review.rs").replace("\r\n", "\n");
        let code = crate::engine::clock::code_only(&crate::engine::clock::without_tests(&src));
        assert!(code.contains("match after_apply(&body)"));
        assert!(code.contains("<RestartBanner"));
        let ask = code
            .split("let ask = ")
            .nth(1)
            .and_then(|rest| rest.split("};").next())
            .expect("the question is a closure in this file");
        assert!(ask.contains("restart_reasons.set(reasons)"), "{ask}");
        assert!(!ask.contains("open_dashboard"), "{ask}");
        assert_eq!(code.matches("location().replace").count(), 1);
    }

    fn labels(draft: &serde_json::Value, weather_only: bool) -> Vec<&'static str> {
        summary_rows(draft, weather_only)
            .into_iter()
            .map(|(label, ..)| label)
            .collect()
    }

    #[test]
    fn a_weather_only_review_has_no_watering_rows() {
        let draft = serde_json::json!({ "config": { "controllers": [], "zones": {} } });
        assert_eq!(
            labels(&draft, true),
            ["Location", "Weather", "Notifications"]
        );
        assert_eq!(labels(&draft, false).len(), 8);
        // Zones from before the answer changed are still in the setup.
        let draft = serde_json::json!({ "config": { "zones": { "lawn": {} } } });
        assert_eq!(labels(&draft, true).len(), 8);
    }

    #[test]
    fn the_review_names_the_weather_services_that_are_on() {
        let weather = |sources: serde_json::Value| {
            let draft = serde_json::json!({ "config": { "sources": sources } });
            summary_rows(&draft, true)[1].1.clone()
        };
        assert_eq!(
            weather(serde_json::json!([
                { "kind": "open_meteo", "enabled": true },
                { "kind": "nws", "enabled": false },
                { "kind": "noaa_mrms" },
            ])),
            "Open-Meteo, NOAA radar rain"
        );
        assert!(
            weather(serde_json::json!([{ "kind": "nws", "enabled": false }]))
                .starts_with("None is on")
        );
        // Not opened yet: finishing adds the services of the place.
        assert_eq!(
            weather(serde_json::json!([])),
            "The free services for your place"
        );
    }

    /// One sentence on how watering decides, and none where nothing is watered.
    #[test]
    fn the_review_says_how_watering_decides() {
        let with = |model: serde_json::Value, zones: serde_json::Value| {
            watering_sentence(&serde_json::json!({ "config": {
                "engine": { "scheduling_model": model }, "zones": zones } }))
        };
        let lawn = serde_json::json!({ "lawn": {} });
        assert!(with("soil".into(), lawn.clone())
            .unwrap()
            .contains("dried out"));
        assert!(with("weekly".into(), lawn.clone())
            .unwrap()
            .contains("weekly amount"));
        assert_eq!(
            with(serde_json::Value::Null, lawn.clone()),
            with("soil".into(), lawn)
        );
        assert_eq!(with("soil".into(), serde_json::json!({})), None);
    }
}
