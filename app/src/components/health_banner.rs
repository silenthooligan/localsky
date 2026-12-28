// HealthBanner. Hydrate-only poll of /api/v1/health every 60s. It fires on two
// things. SILENCE: no weather source has reported for an hour, so the readings on
// the page are old; it says since when, what watering does meanwhile and what to
// check. And a TRUE coverage gap: a headline READING with no live owner AND no
// enabled source to bring it. That names the FIELD and the fix ("No rain source
// for your area; add NWS or Open-Meteo"), never an internal source id, and never
// calls a healthy backup offline. Dismissing snoozes that exact gap set for the
// session (a new gap re-raises the banner). SSR and the first hydrate frame
// render nothing, so the DOM matches.
//
// It reads the SAME honest source-status taxonomy the STATUS agent exposes:
// `offline` is the ONLY genuine-fault state (watching / standby / falling_through
// are the chain working, never a fault), and the `conditions[]` provenance is
// the live per-field ownership. A field is a gap only when nobody owns it AND no
// source is switched on. A source that is switched on and does not answer is not
// missing: adding another is not the fix, and the silence says what is.
//
// SOIL anomalies are deliberately NOT surfaced here: this banner is global
// (rendered on every page, including the weather home), and soil-probe
// offline/suspect conditions belong on irrigation + zones, where the
// `AnomalyBanner` is the single owner of them. Listing soil faults here too
// duplicated the AnomalyBanner and pushed soil warnings onto the weather tab.

use leptos::prelude::*;

use crate::components::ui::Icon;

/// The headline reading the banner guards, by its /api/health `conditions[]`
/// display name, paired with the homeowner fix line when it has no owner and no
/// backup. Rain is the load-bearing irrigation input, so it leads; the fix names
/// the keyless services that cover it with no hardware. (Other fields fall back
/// to the soft warming-up captions on their own pages; only a rain gap is loud
/// enough to raise the global banner.)
#[cfg(any(feature = "hydrate", test))]
const RAIN_FIELD: &str = "Rain";

/// What the banner has to say. Default = nothing.
#[derive(Clone, Debug, Default, PartialEq)]
struct Trouble {
    /// Complete sentences, each with its fix.
    gaps: Vec<String>,
    /// No weather source reports.
    silence: Option<Silence>,
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq)]
struct Silence {
    /// The last report of any of them; None when there never was one.
    since: Option<i64>,
    /// Weather services are among them; without one, only the home's own
    /// stations stopped.
    services: bool,
}

#[component]
pub fn HealthBanner(snap: ReadSignal<crate::model::IrrigationSnapshot>) -> impl IntoView {
    let trouble: RwSignal<Trouble> = RwSignal::new(Trouble::default());

    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            loop {
                let next = async {
                    let resp = gloo_net::http::Request::get("/api/v1/health")
                        .send()
                        .await
                        .ok()?;
                    let v = resp.json::<serde_json::Value>().await.ok()?;
                    let mut gaps = listener_conflicts(&v);
                    gaps.extend(coverage_gaps(&v));
                    Some(Trouble {
                        gaps,
                        silence: weather_silence(&v),
                    })
                }
                .await;
                if let Some(next) = next {
                    trouble.set(next);
                }
                gloo_timers::future::TimeoutFuture::new(60_000).await;
            }
        });
    });

    view! { <TroubleBanner snap trouble/> }
}

/// What the last answer had to say, until it is dismissed.
#[component]
fn TroubleBanner(
    snap: ReadSignal<crate::model::IrrigationSnapshot>,
    trouble: RwSignal<Trouble>,
) -> impl IntoView {
    // What the user dismissed.
    let snoozed: RwSignal<Trouble> = RwSignal::new(Trouble::default());
    let has_irrigation = use_context::<crate::app::HasIrrigation>();

    let dismiss = move |_| {
        snoozed.set(trouble.get_untracked());
    };

    move || {
        let now = trouble.get();
        if snoozed.get() == now {
            return ().into_any();
        }
        if now == Trouble::default() {
            return ().into_any();
        }
        let waters = has_irrigation.is_some_and(|h| h.0.get());
        // Each gap is already a complete, homeowner-facing sentence (the field
        // and its fix).
        let mut label = now.gaps.join(" ");
        let link = if let Some(silence) = &now.silence {
            let tz = snap.with(|s| s.timezone.clone());
            label = [silence_text(silence, waters, &tz), label].join(" ");
            "Your devices"
        } else {
            label.push_str(" Decisions keep using the freshest data available.");
            "Add a source"
        };
        view! {
            <div class="health-banner" role="status">
                <span class="health-banner__icon" aria-hidden="true">
                    <Icon name="alert-triangle" size=16/>
                </span>
                <span class="health-banner__text">{label}</span>
                <a class="health-banner__link" href="/settings?section=devices">{link}</a>
                <button
                    type="button"
                    class="health-banner__dismiss"
                    aria-label="Dismiss health warning"
                    on:click=dismiss
                >
                    <Icon name="x" size=14/>
                </button>
            </div>
        }
        .into_any()
    }
}

/// The silence in words: since when, what watering does, what to check.
fn silence_text(silence: &Silence, waters: bool, tz: &str) -> String {
    let what = match silence.since {
        Some(epoch) => format!(
            "No weather source has reported since {}, so the readings are old.",
            crate::components::connection::since_text(epoch, tz)
        ),
        None => "No weather source has reported yet.".to_string(),
    };
    if !silence.services {
        return format!("{what} Check that your weather station is on and on the same network.");
    }
    // The forecast counts for `forecast::snapshot::FORECAST_MAX_AGE_S`.
    let watering = match (waters, silence.since) {
        (false, _) => "",
        (true, Some(_)) => {
            " LocalSky waters by its last forecast for up to six hours, then skips watering until \
             a source answers."
        }
        (true, None) => " Automatic watering is skipped until one does.",
    };
    format!("{what}{watering} Check that the LocalSky server has internet.")
}

/// Whether every weather source that is switched on has gone silent, and since
/// when. None while one of them reports.
#[cfg(any(feature = "hydrate", test))]
fn weather_silence(v: &serde_json::Value) -> Option<Silence> {
    const QUIET_S: i64 = 3_600;
    // The first answers after a start take a moment.
    const STARTING_S: u64 = 180;
    if v["uptime_s"].as_u64()? < STARTING_S {
        return None;
    }
    let mut since: Option<i64> = None;
    let mut any = false;
    let mut services = false;
    for source in v["sources"].as_array()? {
        let kind = source["kind"].as_str().unwrap_or_default();
        // Switched off, or not asked while no location is set. A rain radar and
        // a lightning feed are silent whenever nothing falls or flashes.
        if source["enabled"].as_bool() != Some(true)
            || source["note"].is_string()
            || matches!(kind, "noaa_mrms" | "blitzortung")
        {
            continue;
        }
        any = true;
        let quiet_for = source["stale_for_s"].as_i64();
        if quiet_for.is_some_and(|s| s < QUIET_S) {
            return None;
        }
        // A weather service says itself when it cannot be reached, and passes
        // on reports that are an hour old by nature. A station of the home's
        // own just stops.
        let service = matches!(
            kind,
            "open_meteo"
                | "nws"
                | "met_norway"
                | "openweather"
                | "pirate_weather"
                | "weatherkit"
                | "synoptic"
        );
        let offline = source["status"].as_str() == Some("offline");
        if !offline && (service || quiet_for.is_none()) {
            return None;
        }
        services |= service;
        since = since.max(source["last_seen_epoch"].as_i64());
    }
    any.then_some(Silence { since, services })
}

/// A configured station LocalSky cannot read, which is not a coverage gap
/// and would otherwise stay invisible here.
///
/// The gap logic below asks "does some source own this reading", and
/// under a station outage the forecast fallback still owns them, so a
/// blocked station never registers. But the operator configured a
/// station and is not getting it, and on a machine shared with Home
/// Assistant that is the single most likely thing to go wrong. It used
/// to surface only as a line in a container log.
#[cfg(feature = "hydrate")]
fn listener_conflicts(v: &serde_json::Value) -> Vec<String> {
    let l = &v["ha"]["tempest_listener"];
    let state = l["state"].as_str().unwrap_or("");
    if state != "address_in_use" && state != "error" {
        return Vec::new();
    }
    // Rebuild the typed status so the WORDS live in one place and are
    // covered by their own tests, rather than being written twice.
    let bind_addr = l["bind_addr"].as_str().unwrap_or_default().to_string();
    let detail = l["detail"].as_str().unwrap_or_default().to_string();
    let status = if state == "address_in_use" {
        crate::tempest::status::ListenerStatus::AddressInUse { bind_addr, detail }
    } else {
        crate::tempest::status::ListenerStatus::Error { bind_addr, detail }
    };
    let mut line = format!("{}. {}", status.headline(), status.detail());
    if let Some(first) = status.actions().first() {
        line.push(' ');
        line.push_str(first);
    }
    vec![line]
}

/// Derive the TRUE coverage gaps from a parsed /api/health payload. A gap is a
/// headline reading with ZERO live owner AND ZERO enabled source:
///   * live owner: the field appears in `conditions[]` (the live per-field
///     provenance), so SOME source is driving it right now.
///   * enabled source: it brings the field, or will once it answers.
/// Only when BOTH are absent for a field is it a real gap, and only then do we
/// name the field and its fix. Returns homeowner-facing sentences (no source
/// ids). An empty Vec means every guarded reading is covered.
#[cfg(any(feature = "hydrate", test))]
fn coverage_gaps(v: &serde_json::Value) -> Vec<String> {
    // No detail to judge on: an anonymous caller on an auth-required instance
    // gets liveness only (sources/conditions trimmed off), and a wizard-state
    // instance has no sources yet. With no source detail we cannot tell a real
    // gap from a hidden one, so we stay silent rather than raise a phantom gap.
    let has_source_detail = v
        .get("sources")
        .and_then(|s| s.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    if !has_source_detail {
        return Vec::new();
    }
    // A field has a live owner iff it appears in the conditions provenance.
    let owned = |field: &str| -> bool {
        v.get("conditions")
            .and_then(|c| c.as_array())
            .map(|arr| {
                arr.iter()
                    .any(|c| c.get("field").and_then(|f| f.as_str()) == Some(field))
            })
            .unwrap_or(false)
    };
    // We cannot read per-source field capability off the health payload, so a
    // single enabled source counts as one that covers the field.
    let has_enabled_source = v
        .get("sources")
        .and_then(|s| s.as_array())
        .map(|arr| {
            arr.iter()
                .any(|s| s.get("enabled").and_then(|e| e.as_bool()) == Some(true))
        })
        .unwrap_or(false);

    let mut out = Vec::new();
    // Rain: the load-bearing irrigation reading. A gap here means no source can
    // tell the engine whether it has rained, so it cannot honor a rain skip.
    if !owned(RAIN_FIELD) && !has_enabled_source {
        out.push(
            "No rain source for your area yet; add NWS or Open-Meteo (free, no \
             key) under Devices so skip-on-rain works."
                .to_string(),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_789_286_400;

    fn source(kind: &str, status: &str, quiet_for: Option<i64>) -> serde_json::Value {
        json!({
            "id": kind, "kind": kind, "enabled": true, "status": status,
            "last_seen_epoch": quiet_for.map(|s| NOW - s), "stale_for_s": quiet_for,
        })
    }

    fn health(sources: Vec<serde_json::Value>) -> serde_json::Value {
        json!({ "uptime_s": 9_000, "sources": sources, "conditions": [] })
    }

    fn since(quiet_for: i64) -> Option<Silence> {
        Some(Silence {
            since: Some(NOW - quiet_for),
            services: true,
        })
    }

    #[test]
    fn silence_is_every_source_quiet_for_an_hour() {
        let internet_gone = || source("open_meteo", "offline", Some(7_200));
        // The provenance never expires, so a station that stopped is "active".
        let station_gone = || source("tempest_udp", "active", Some(4_000));
        assert_eq!(
            weather_silence(&health(vec![internet_gone(), station_gone()])),
            since(4_000)
        );
        assert_eq!(
            weather_silence(&health(vec![
                internet_gone(),
                source("tempest_udp", "active", Some(12))
            ])),
            None,
            "the station still reports"
        );
        assert_eq!(
            weather_silence(&health(vec![source("open_meteo", "offline", Some(900))])),
            None,
            "one missed request is not an hour"
        );
        assert_eq!(
            weather_silence(&health(vec![source("nws", "active", Some(4_000))])),
            None,
            "a report an hour old is what that service passes on"
        );
        assert_eq!(
            weather_silence(&health(vec![
                internet_gone(),
                source("noaa_mrms", "watching", None)
            ])),
            since(7_200),
            "a quiet radar brings no reading either way"
        );
    }

    #[test]
    fn a_station_that_stopped_is_not_the_internet() {
        let alone = weather_silence(&health(vec![source("tempest_udp", "active", Some(4_000))]));
        let alone = alone.expect("the only source is silent");
        assert!(!alone.services);
        let text = silence_text(&alone, true, "UTC");
        assert!(text.contains("your weather station is on"), "{text}");
        assert!(!text.contains("internet"), "{text}");
        assert!(!text.contains("forecast"), "{text}");
    }

    #[test]
    fn a_home_that_never_heard_from_its_sources_is_told_so_after_the_start() {
        let mut v = health(vec![source("open_meteo", "offline", None)]);
        assert_eq!(
            weather_silence(&v),
            Some(Silence {
                since: None,
                services: true
            })
        );
        assert!(
            coverage_gaps(&v).is_empty(),
            "a source is there; adding one is not the fix"
        );
        v["uptime_s"] = json!(20);
        assert_eq!(weather_silence(&v), None);

        // Not asked, because no location is set: the home page says that.
        let mut v = health(vec![source("open_meteo", "offline", None)]);
        v["sources"][0]["note"] = json!("not polled: no location is configured yet");
        assert_eq!(weather_silence(&v), None);

        // Nothing switched on: now a source is what is missing.
        let mut v = health(vec![source("open_meteo", "offline", None)]);
        v["sources"][0]["enabled"] = json!(false);
        assert_eq!(weather_silence(&v), None);
        assert_eq!(coverage_gaps(&v).len(), 1);
    }

    /// A source starts with the save, so a restart that something else waits
    /// for does not explain why none reports.
    #[cfg(feature = "ssr")]
    #[test]
    fn a_silence_is_told_while_something_waits_for_a_restart() {
        let owner = Owner::new();
        owner.set();
        let (snap, _) = signal(crate::model::IrrigationSnapshot {
            restart_reasons: vec!["The settings for AI explanations changed.".into()],
            ..Default::default()
        });
        let trouble = RwSignal::new(Trouble {
            silence: since(7_200),
            ..Trouble::default()
        });
        let html = view! { <TroubleBanner snap trouble/> }.to_html();
        assert!(html.contains("No weather source has reported"), "{html}");
    }

    #[test]
    fn the_silence_says_what_watering_does_only_where_there_is_any() {
        let quiet = Silence {
            since: Some(NOW),
            services: true,
        };
        assert!(silence_text(&quiet, true, "UTC").contains("skips watering"));
        assert!(!silence_text(&quiet, false, "UTC").contains("water"));
        let six_hours = crate::forecast::snapshot::FORECAST_MAX_AGE_S;
        assert_eq!(six_hours, 6 * 3_600, "the sentence says six hours");
    }
}
