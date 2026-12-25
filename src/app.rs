// Top-level Leptos shell. The server draws a page from the live stores and
// writes the same values into it (`first_frame`), so the first frame already
// shows the yard. Once it runs, the browser follows one live stream and
// replaces each signal on every snapshot the server sends.

use crate::components::{
    footer::Footer,
    forecast::{DailyForecast, HourlyForecast},
    humidity::HumidityPanel,
    install_prompt::InstallPrompt,
    irrigation::IrrigationPage,
    lightning::LightningPanel,
    mobile_nav::MobileNav,
    page_header::PageHeader,
    pressure::PressurePanel,
    radar::RadarPanel,
    rain::RainPanel,
    sidebar::Sidebar,
    solar::SolarPanel,
    weather_hero::Hero,
    wind::WindPanel,
};
use crate::forecast::snapshot::ForecastSnapshot;
use crate::model::IrrigationSnapshot;
use crate::tempest::state::Snapshot;
use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;
use leptos_meta::*;
use leptos_router::{
    components::{Route, Router, Routes},
    path,
};

/// Global "show raw engine math everywhere" toggle. Provided as context
/// so the Advanced settings toggle and every consumer (skip breakdown,
/// forecast intelligence sub-blocks, zone math, etc.) share one signal.
/// Newtype'd so use_context lookup doesn't collide with other
/// RwSignal<bool> values like is_mobile.
#[derive(Clone, Copy)]
pub struct NerdMode(pub RwSignal<bool>);

/// Household display-unit default, derived once at the app root from the
/// irrigation snapshot's `units` field (which the refresher copies from
/// `cfg.deployment.units`). Provided as context so `use_unit_prefs` can
/// resolve a device's display units against the household baseline WITHOUT a
/// per-component `/api/config` fetch. Newtype'd so the `use_context` lookup is
/// unambiguous. The irrigation signal starts from the page's own snapshot, so
/// the first frame is in the household's units on both sides.
#[derive(Clone, Copy)]
pub struct HouseholdUnits(pub Signal<crate::model::Units>);

/// The live values, for a part of the app that is not handed them.
#[derive(Clone, Copy)]
pub struct LiveValues {
    pub weather: ReadSignal<Snapshot>,
    pub irrigation: ReadSignal<IrrigationSnapshot>,
}

/// Whether this deployment has any irrigation hardware configured (at least one
/// controller OR zone). Provided as context so any component can branch the
/// information architecture on it; the stylesheet hides the irrigation-only nav
/// items from the matching `data-no-irrigation` on `<html>`. Newtype'd so the
/// `use_context` lookup is unambiguous.
///
/// SSR-safety: both the server's frame and hydrate's first frame start from the
/// same `InstallFacts`, which the server writes on `<html>`, so they agree and
/// nothing has to appear or vanish afterwards. The deferred `/api/v1/info`
/// fetch corrects a page the service worker had kept from before a change.
#[derive(Clone, Copy)]
pub struct HasIrrigation(pub RwSignal<bool>);

/// Whether a real place is configured: from the page's first frame, then from
/// `/api/v1/info`'s `location_configured`. `None` while nobody has said, which
/// draws the normal page; `Some(false)` turns the home page into its setup
/// empty state and tells the forecast panels to stop waiting on a provider
/// that was never asked.
#[derive(Clone, Copy)]
pub struct Located(pub RwSignal<Option<bool>>);

/// The configured site's (lat, lon), from the page's first frame and then
/// `/api/v1/location`, so sky glyphs can ask whether the sun is up there
/// instead of guessing from brightness or the clock. `None` while nobody has
/// said, and on an install with no location.
#[derive(Clone, Copy)]
pub struct SiteCoordinates(pub RwSignal<Option<(f64, f64)>>);

/// Target for the legacy `/settings/{sources,data-sources,controllers}`
/// aliases that redirect into the unified devices hub.
///
/// `<Redirect>` takes two code paths and, under HA ingress, they need
/// different inputs. On the server the redirect is emitted via
/// `resolve_path("", path, ..)` (base ""), so `path` must already carry the
/// ingress prefix. On the hydrated client `<Redirect>` calls `navigate(path)`,
/// which resolves against the Router base, so `path` must be the PLAIN route
/// or it double-prefixes and 404s (issue #3). cfg selects the right one per
/// build artifact (server binary = ssr, wasm = hydrate).
fn devices_redirect(path: &'static str) -> String {
    #[cfg(feature = "ssr")]
    {
        crate::base::url(path)
    }
    #[cfg(not(feature = "ssr"))]
    {
        path.to_string()
    }
}

fn setup_redirect() -> String {
    #[cfg(feature = "ssr")]
    {
        crate::base::url("/setup/welcome")
    }
    #[cfg(not(feature = "ssr"))]
    {
        "/setup/welcome".to_string()
    }
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    // What the page is drawn from. First, because the clock and the units of
    // everything below come from it.
    let first = crate::first_frame::FirstFrame::take();
    provide_context(crate::components::units_fmt::ThisDevice(StoredValue::new(
        first.units,
    )));
    let start_located = first.live.as_ref().map(|live| live.site.is_some());
    if let Some(rows) = first.rows {
        provide_context(rows);
    }

    // Shared connection state: the live stream reports into it, the
    // PageHeader pill renders it, and whatever asks the server on its own
    // checks it first: a page nobody is signed in to asks for no reading.
    let starts_signed_out = first.signed_out;
    let conn = crate::components::connection::ConnState::new(starts_signed_out);
    provide_context(conn);
    let (start_weather, start_irrigation, start_forecast, start_site) = match first.live {
        Some(live) => (live.weather, live.irrigation, live.forecast, live.site),
        // Nobody has reported anything yet: every reading is a dash, not a zero.
        None => (
            Snapshot::unreported(),
            IrrigationSnapshot::default(),
            ForecastSnapshot::default(),
            None,
        ),
    };

    // `set_*` is only invoked inside the hydrate-feature SSE effect; SSR
    // builds never write the signals, so suppress the unused warnings.
    #[allow(unused_variables)]
    let (tempest, set_tempest) = signal(start_weather);
    #[allow(unused_variables)]
    let (irrigation, set_irrigation) = signal(start_irrigation);
    provide_context(LiveValues {
        weather: tempest,
        irrigation,
    });
    provide_context(
        crate::components::settings::data_sources::RuntimeRestartPending(Signal::derive(
            move || irrigation.get().restart_required,
        )),
    );
    #[allow(unused_variables)]
    let (forecast, set_forecast) = signal(start_forecast);

    // Household display-unit default, derived from the irrigation snapshot and
    // shared via context so `use_unit_prefs` resolves household-vs-device units
    // without its own fetch.
    provide_context(HouseholdUnits(Signal::derive(move || {
        irrigation.get().units
    })));

    // Viewport flag for layout decisions. The first frame goes by what the
    // request said about the device, the same on both sides. Post-hydrate we
    // read window.matchMedia and correct the signal; descendants reading via
    // use_context::<RwSignal<bool>> get a signal-driven update, no remount.
    let is_mobile: RwSignal<bool> = RwSignal::new(first.phone);
    provide_context(is_mobile);

    // Toast hub, provided once here so any component can call
    // use_toast().success(...). The <ToastViewport/> in the shell renders
    // the live stack. Empty on SSR + hydrate's first frame (toasts only
    // ever arrive from client event handlers), so no hydration mismatch.
    provide_context(crate::components::ui::ToastHub::new());
    provide_context(crate::components::config_rows::CameBack::new());

    // Nerd mode: starts at false on both SSR and hydrate's first frame,
    // then a deferred spawn_local
    // reads localStorage("nerd_mode") and flips the signal. A second
    // effect persists changes back to localStorage and toggles the
    // `data-nerd="true"` attribute on <html>, which the stylesheet uses
    // to gate `.nerd-only` blocks and reveal the full skip-check
    // breakdown. Per-device, not per-account.
    let nerd_mode: RwSignal<bool> = RwSignal::new(false);
    // Gate persistence until the initial localStorage read has run. Without
    // this the persist Effect fires on mount (nerd_mode=false) and writes "0"
    // before the deferred read, so the read then sees "0" and the
    // server-default seed never takes for new users. Only the hydrate-gated
    // block below touches it; SSR builds leave it unused.
    #[allow(unused_variables)]
    let nerd_loaded = RwSignal::new(false);
    provide_context(NerdMode(nerd_mode));
    crate::components::settings::theme::provide_theme();
    #[cfg(feature = "hydrate")]
    let upgrade_theme = expect_context::<crate::components::settings::theme::ThemeUpgrade>();
    #[cfg(feature = "hydrate")]
    let style_preference = expect_context::<crate::components::settings::theme::StylePreference>();
    #[allow(unused_variables)]
    let install_offer = crate::components::install_prompt::provide_install_offer();

    // Irrigation-presence flag, right from the first frame. See `HasIrrigation`
    // for the SSR-match rationale.
    let has_irrigation: RwSignal<bool> =
        RwSignal::new(crate::install_facts::InstallFacts::current().has_irrigation);
    provide_context(HasIrrigation(has_irrigation));
    crate::components::irrigation::quick_run_client::provide_quick_run_client(has_irrigation);
    let located: RwSignal<Option<bool>> = RwSignal::new(start_located);
    provide_context(Located(located));
    let site: RwSignal<Option<(f64, f64)>> = RwSignal::new(start_site);
    provide_context(SiteCoordinates(site));
    #[cfg(feature = "hydrate")]
    conn.when_signed_in(move || {
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(0).await;
            let Ok(resp) = gloo_net::http::Request::get(&crate::base::url("/api/v1/location"))
                .send()
                .await
            else {
                return;
            };
            let Ok(val): Result<serde_json::Value, _> = resp.json().await else {
                return;
            };
            if val.get("located").and_then(|v| v.as_bool()) == Some(true) {
                let coordinate = |key: &str| val.get(key).and_then(|v| v.as_f64());
                if let (Some(lat), Some(lon)) = (coordinate("lat"), coordinate("lon")) {
                    // Set again, the same place draws the hours again.
                    if site.get_untracked() != Some((lat, lon)) {
                        site.set(Some((lat, lon)));
                    }
                }
            }
        });
    });
    #[cfg(feature = "hydrate")]
    {
        leptos::task::spawn_local(async move {
            // Defer past the initial hydration sweep. If we set is_mobile
            // synchronously,
            // the irrigation page's mobile/desktop branch can flip mid-walk
            // and trigger the same tachys::hydration mismatch the rest of
            // the file works to avoid.
            gloo_timers::future::TimeoutFuture::new(0).await;
            // The hydration sweep is over: say so on <html> for anything
            // that must not type into a page before its handlers exist
            // (the e2e suite waits on this attribute).
            if let Some(html) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.document_element())
            {
                let _ = html.set_attribute("data-hydrated", "true");
            }
            if let Some(win) = web_sys::window() {
                if let Ok(Some(mql)) = win.match_media("(max-width: 760px)") {
                    // Set again, the same layout draws the Irrigation page again.
                    if is_mobile.get_untracked() != mql.matches() {
                        is_mobile.set(mql.matches());
                    }
                    // React to viewport changes (rotation, browser-window resize,
                    // pinch-out, devtools open). Closure::forget is fine because
                    // the listener lives for the page lifetime.
                    use wasm_bindgen::closure::Closure;
                    use wasm_bindgen::JsCast;
                    let cb =
                        Closure::<dyn FnMut(_)>::new(move |ev: web_sys::MediaQueryListEvent| {
                            is_mobile.set(ev.matches());
                        });
                    let _ =
                        mql.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
                    cb.forget();
                }
            }
        });
    }

    // Tracks whether the device has an EXPLICIT prior nerd-mode choice in
    // localStorage. When false (a new device), the /api/v1/info fetch below seeds
    // the signal from the server's `nerd_mode_default` instead of hard-coding the
    // user into either mode. Only the hydrate-gated blocks touch it.
    #[allow(unused_variables)]
    let nerd_choice_explicit = RwSignal::new(false);

    // Nerd-mode hydration: same deferred-init pattern as is_mobile so
    // SSR + hydrate's first frame both see `false` and the DOM tree
    // matches. After the hydration walker finishes we read
    // localStorage("nerd_mode") and flip the signal; the persist
    // Effect below then applies data-nerd to <html> and the
    // stylesheet does the rest.
    #[cfg(feature = "hydrate")]
    {
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(0).await;
            if let Some(win) = web_sys::window() {
                if let Ok(Some(storage)) = win.local_storage() {
                    match storage.get_item("nerd_mode") {
                        // Respect an explicit prior choice. A new device with no
                        // stored value is LEFT at Simple (false) here; the
                        // /api/v1/info fetch below then seeds it from the server's
                        // `nerd_mode_default` knob, so "show the math" is one tap
                        // away but is no longer forced on by default (design #3).
                        Ok(Some(v)) => {
                            nerd_mode.set(v == "1" || v == "true");
                            nerd_choice_explicit.set(true);
                        }
                        _ => {}
                    }
                }
            }
            nerd_loaded.set(true);
        });
        Effect::new(move |_| {
            let v = nerd_mode.get();
            // Don't persist/clobber until the initial read has settled.
            if !nerd_loaded.get() {
                return;
            }
            if let Some(win) = web_sys::window() {
                if let Ok(Some(storage)) = win.local_storage() {
                    let _ = storage.set_item("nerd_mode", if v { "1" } else { "0" });
                }
                if let Some(doc) = win.document() {
                    if let Some(html) = doc.document_element() {
                        if v {
                            let _ = html.set_attribute("data-nerd", "true");
                        } else {
                            let _ = html.remove_attribute("data-nerd");
                        }
                    }
                }
            }
        });
    }

    // One-shot fetch of /api/v1/info on hydrate. Three things ride on it:
    //   - dry_run / demo / has_irrigation -> the same `InstallFacts` the page
    //     was served with, read again: the page itself may be a copy the
    //     service worker kept.
    //   - location_configured -> the Located signal.
    //   - nerd_mode_default -> seeds Simple-vs-Nerd for a NEW device that has no
    //     explicit prior choice, instead of hard-coding new users into Nerd mode
    //     (design #3). An explicit localStorage choice always wins.
    #[cfg(feature = "hydrate")]
    {
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(0).await;
            let Ok(resp) = gloo_net::http::Request::get("/api/v1/info").send().await else {
                return;
            };
            let Ok(val): Result<serde_json::Value, _> = resp.json().await else {
                return;
            };
            let dry_run = val
                .get("dry_run")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let demo = val.get("demo").and_then(|v| v.as_bool()).unwrap_or(false);
            // Pre-1.13.0 servers omit these; absence is the safe default
            // (weather-only nav stays as-is, Simple mode) so an older backend
            // degrades gracefully rather than stripping the nav.
            let irrigation = val
                .get("has_irrigation")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let nerd_default = val
                .get("nerd_mode_default")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            // A server too old to say is assumed located: the page it
            // serves is the one it always served.
            let location_configured = val
                .get("location_configured")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            has_irrigation.set(irrigation);
            if let Some(html) = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.document_element())
            {
                crate::install_facts::InstallFacts {
                    has_irrigation: irrigation,
                    dry_run,
                    demo,
                }
                .write_to(&html);
            }
            located.set(Some(location_configured));
            // One question per visit: the theme first, the installation once
            // that is settled. A page nobody is signed in to asks neither.
            let stamped = val
                .get("default_style")
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            let asks = upgrade_theme.resolve(style_preference, stamped, location_configured, demo);
            if !asks && !starts_signed_out {
                install_offer.start();
            }
            // Seed nerd mode from the server default ONLY for a device with no
            // explicit prior choice. The localStorage read above has already run
            // (both are spawn_local'd after the same 0ms defer, and this one then
            // awaits a network round-trip), so `nerd_choice_explicit` is settled.
            if !nerd_choice_explicit.get_untracked() {
                nerd_mode.set(nerd_default);
            }
        });
    }

    // App-level tuning summary: the one report fetch behind the Zones nav
    // badge and the page-level tuning surfaces (ZonesPage, IrrigationPage
    // consume the same signal via use_tuning_report). Also provides the
    // app-wide TuningEpoch, so an Apply / snooze / dismiss / undo from any
    // surface re-fetches the shared report and every consumer (badge
    // included) updates in place. SSR + hydrate's first frame both see no
    // report, so no badge renders until the client fetch resolves.
    crate::components::zones::tuning::provide_tuning_summary();

    // On the client, follow the page's one live stream and overwrite the
    // matching signal on every event. Runs only after hydration, and only for
    // somebody who may read. follow_live owns retry/backoff + health reporting.
    #[cfg(feature = "hydrate")]
    {
        use crate::components::connection::{follow_live, spawn_conn_watchdog};
        conn.when_signed_in(move || {
            follow_live(set_tempest, set_irrigation, set_forecast, conn);
            spawn_conn_watchdog(conn);
        });
    }

    // Router base: under an ingress prefix the browser's location includes
    // the prefix, so the client router must strip it before matching. The
    // server receives prefix-stripped paths and must match with no base.
    let router_base = if cfg!(feature = "ssr") {
        String::new()
    } else {
        crate::base::base_path()
    };

    view! {
        // The leptos CSS link now lives in the shell <head> as a
        // <HashedStylesheet> (hash-files); a hardcoded /pkg/localsky.css here
        // would 404 against the content-hashed filename on disk.
        <Title text="LocalSky"/>

        <Router base=router_base>
            <div class="app-shell">
                // Skip link lives inside the hydration root. Putting it as a
                // sibling of <App/> in the body shell desyncs SSR vs hydrate
                // (tachys walks body.firstChild expecting <div> and finds <a>
                // instead, panicking with failed_to_cast_element at
                // hydration.rs:163).
                <a href="#main-content" class="skip-link">"Skip to main content"</a>
                <RouteFocus/>
                <Sidebar/>
                // tabindex="-1" makes the landmark programmatically
                // focusable: the skip link and RouteFocus both target it.
                <main class="page" id="main-content" tabindex="-1">
                    <PageHeader/>
                    // Both sides start from the same frame, so they agree.
                    {(!starts_signed_out).then(|| view! {
                        <crate::components::connection::SignedOutBanner/>
                    })}
                    <crate::components::connection::UpdatedBanner/>
                    <crate::components::connection::LostBanner snap=irrigation/>
                    <crate::components::health_banner::HealthBanner snap=irrigation/>
                    <crate::components::irrigation::controller_banner::ControllerBanner snap=irrigation/>
                    <crate::components::settings::data_sources::RuntimeRestartBanner snap=irrigation/>
                    <crate::components::irrigation::running_banner::RunningBanner snap=irrigation/>
                <Routes fallback=|| view! { <NotFound/> }>
                    <Route path=path!("/")
                        view=move || view! {
                            <Title text="LocalSky · Weather"/>
                            <WeatherHome snap=tempest forecast=forecast irrigation=irrigation/>
                        }/>
                    <Route path=path!("/irrigation/decisions")
                        view=move || view! {
                            <Title text="LocalSky · Watering decisions"/>
                            <crate::components::irrigation::WateringDecisionsPage snap=irrigation/>
                        }/>
                    <Route path=path!("/irrigation")
                        view=move || view! {
                            <Title text="LocalSky · Irrigation · Today"/>
                            <IrrigationPage snap=irrigation/>
                        }/>
                    <Route path=path!("/week")
                        view=move || view! {
                            <Title text="LocalSky · Watering Week"/>
                            <crate::components::watering_week::WateringWeekPage snap=irrigation/>
                        }/>
                    // ── v2 top-level destinations ──────────────────────
                    // Zones canvas + the Analyze triad (Simulator / Rule
                    // Lab / History) are promoted to peers of Weather and
                    // Irrigation. Stubs today; each real screen lands here.
                    <Route path=path!("/zones")
                        view=move || view! {
                            <Title text="LocalSky · Zones"/>
                            <crate::components::zones::ZonesPage snap=irrigation/>
                        }/>
                    <Route path=path!("/zones/:slug")
                        view=move || view! {
                            <Title text="LocalSky · Zone"/>
                            <crate::components::zones::ZoneDetailPage snap=irrigation/>
                        }/>
                    <Route path=path!("/simulator")
                        view=move || view! {
                            <Title text="LocalSky · Simulator"/>
                            <crate::components::simulator::SimulatorPage snap=irrigation/>
                        }/>
                    <Route path=path!("/rules")
                        view=move || view! {
                            <Title text="LocalSky · Rule Lab"/>
                            <crate::components::rules::RuleLabPage snap=irrigation/>
                        }/>
                    <Route path=path!("/history")
                        view=|| view! {
                            <Title text="LocalSky · History"/>
                            <crate::components::historyview::HistoryPage/>
                        }/>
                    <Route path=path!("/sensors")
                        view=move || view! {
                            <Title text="LocalSky · Sensors"/>
                            <crate::components::sensors::SensorsPage snap=irrigation weather=tempest/>
                        }/>
                    <Route path=path!("/settings")
                        view=|| view! {
                            <Title text="LocalSky · Settings"/>
                            <crate::components::settings::SettingsHome/>
                        }/>
                    <Route path=path!("/settings/theme")
                        view=|| view! {
                            <Title text="LocalSky · Theme"/>
                            <crate::components::settings::SettingsTheme/>
                        }/>
                    <Route path=path!("/settings/units")
                        view=|| view! {
                            <Title text="LocalSky · Units"/>
                            <crate::components::settings::SettingsUnits/>
                        }/>
                    <Route path=path!("/settings/location")
                        view=|| view! {
                            <Title text="LocalSky · Location"/>
                            <crate::components::settings::SettingsLocation/>
                        }/>
                    <Route path=path!("/settings/llm")
                        view=|| view! {
                            <Title text="LocalSky · LLM"/>
                            <crate::components::settings::SettingsLlm/>
                        }/>
                    <Route path=path!("/settings/account")
                        view=move || view! {
                            <Title text="LocalSky · Settings · Account"/>
                            <crate::components::settings::SettingsAccount/>
                        }/>
                    <Route path=path!("/settings/notifications")
                        view=|| view! {
                            <Title text="LocalSky · Notifications"/>
                            <crate::components::settings::SettingsNotifications/>
                        }/>
                    // Deprecated source/controller editors: the unified Devices
                    // hub (/settings/devices) replaced both (design #4, redundant
                    // surfaces). Keep the URLs alive but repoint them at the hub so
                    // stale deep-links + the in-app links that still point here land
                    // on the live editor instead of the orphaned raw-JSON pages.
                    // <Redirect> issues a real server redirect under SSR and a
                    // client navigate after hydration.
                    // Legacy source/controller/data-source editors fold into the
                    // unified Devices hub inside the settings SHELL (master-detail
                    // with the left section rail), so deep links + stale in-app
                    // links land on the live editor with the rail intact instead
                    // of the bare /settings/devices route (which drops the rail)
                    // or an orphaned raw-JSON page. Which source provides a
                    // reading is that hub's Reading priority view, so
                    // /settings/data-sources points there.
                    <Route path=path!("/settings/sources")
                        view=|| view! {
                            <leptos_router::components::Redirect
                                path=devices_redirect("/settings?section=devices")/>
                        }/>
                    <Route path=path!("/settings/data-sources")
                        view=|| view! {
                            <leptos_router::components::Redirect
                                path=devices_redirect("/settings?section=devices&view=priority")/>
                        }/>
                    <Route path=path!("/settings/controllers")
                        view=|| view! {
                            <leptos_router::components::Redirect
                                path=devices_redirect("/settings?section=devices")/>
                        }/>
                    <Route path=path!("/settings/help")
                        view=move || view! {
                            <Title text="LocalSky · Settings · Help"/>
                            <crate::components::settings::help::SettingsHelp/>
                        }/>
                    <Route path=path!("/settings/home-assistant")
                        view=move || view! {
                            <Title text="LocalSky · Settings · Home Assistant"/>
                            <crate::components::settings::SettingsHomeAssistant/>
                        }/>
                    <Route path=path!("/settings/devices")
                        view=|| view! {
                            <Title text="LocalSky · Devices"/>
                            <crate::components::settings::SettingsDevices/>
                        }/>
                    <Route path=path!("/settings/sensors")
                        view=|| view! {
                            <Title text="LocalSky · Sensors"/>
                            <crate::components::settings::SettingsSensors/>
                        }/>
                    <Route path=path!("/settings/zones")
                        view=|| view! {
                            <Title text="LocalSky · Zones"/>
                            <crate::components::settings::SettingsZones/>
                        }/>
                    <Route path=path!("/settings/skip-rules")
                        view=|| view! {
                            <Title text="LocalSky · Skip rules"/>
                            <crate::components::settings::SettingsSkipRules/>
                        }/>
                    <Route path=path!("/settings/engine")
                        view=|| view! {
                            <Title text="LocalSky · Engine"/>
                            <crate::components::settings::SettingsEngine/>
                        }/>
                    <Route path=path!("/settings/restrictions")
                        view=|| view! {
                            <Title text="LocalSky · Watering restrictions"/>
                            <crate::components::settings::SettingsRestrictions/>
                        }/>
                    <Route path=path!("/settings/schedules")
                        view=|| view! {
                            <Title text="LocalSky · Manual schedules"/>
                            <crate::components::settings::SettingsSchedules/>
                        }/>
                    <Route path=path!("/settings/radar")
                        view=|| view! {
                            <Title text="LocalSky · Radar"/>
                            <crate::components::settings::SettingsRadar/>
                        }/>
                    <Route path=path!("/settings/history")
                        view=move || view! { <crate::components::settings::SettingsHistory/> }/>
                    <Route path=path!("/settings/advanced")
                        view=|| view! {
                            <Title text="LocalSky · Advanced"/>
                            <crate::components::settings::SettingsAdvanced/>
                        }/>
                    <Route path=path!("/setup")
                        view=|| view! {
                            <leptos_router::components::Redirect path=setup_redirect()/>
                        }/>
                    <Route path=path!("/setup/:step")
                        view=|| view! {
                            <Title text="LocalSky · Setup"/>
                            <crate::components::setup::SetupShell/>
                        }/>
                    <Route path=path!("/login")
                        view=move || view! {
                            <Title text="LocalSky · Sign in"/>
                            <crate::components::login::LoginPage/>
                        }/>
                    <Route path=path!("/about")
                        view=|| view! {
                            <Title text="LocalSky · About"/>
                            <crate::components::about::AboutPage/>
                        }/>
                </Routes>
                // Bottom-tab nav. Always rendered; SCSS hides it at desktop
                // widths. Lives outside <Routes> so it persists across route
                // transitions and never unmounts/remounts (which would lose
                // the active highlight animation).
                    <MobileNav/>
                // Feedback: the last quiet row of the page, outside
                // <Routes> so it persists across navigation. CSS hides it
                // in kiosk/readonly modes and on the login gate.
                <crate::components::feedback::Feedback/>
                </main>
                <crate::components::ui::ToastViewport/>
            </div>
        </Router>
    }
}

/// Invisible helper mounted inside the Router: moves keyboard focus to
/// the #main-content landmark on client-side route changes. Every nav
/// path calls navigate() with prevent_default, so the browser's native
/// full-load focus reset never happens; without this, focus stays on
/// the clicked control and screen readers get no page-change cue. The
/// first (hydration) run only records the path, so initial load never
/// steals focus. Renders nothing; all DOM work is hydrate-only and uses
/// non-panicking accessors.
#[component]
fn RouteFocus() -> impl IntoView {
    #[cfg(feature = "hydrate")]
    {
        use wasm_bindgen::JsCast;
        let pathname = leptos_router::hooks::use_location().pathname;
        Effect::new(move |prev: Option<Option<String>>| {
            let path = pathname.try_get();
            // First run: remember where we are, do not move focus.
            let Some(prev) = prev else {
                return path;
            };
            if path.is_some() && prev != path {
                if let Some(el) = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.get_element_by_id("main-content"))
                    .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                {
                    // The router owns scrolling (including hash/history
                    // navigation). Focusing the full page with implicit
                    // scrolling can cancel its smooth scroll-to-top while a
                    // shorter route mounts, leaving About at the bottom.
                    let options = web_sys::FocusOptions::new();
                    options.set_prevent_scroll(true);
                    let _ = el.focus_with_options(&options);
                }
            }
            path
        });
    }
}

#[component]
fn WeatherHome(
    snap: ReadSignal<Snapshot>,
    forecast: ReadSignal<ForecastSnapshot>,
    irrigation: ReadSignal<IrrigationSnapshot>,
) -> impl IntoView {
    // Split into sibling helper fns and type-erase each via .into_any() so
    // the inner view trees don't propagate up into WeatherHome's
    // monomorphized type. Without the erasure, rustc walks every nested
    // HtmlElement+ attrs tuple and overflows its query depth at the grid.
    //
    // Desktop: current conditions and compact observation stacks on the left,
    // radar spanning their height on the right. Phones see conditions then radar.
    // Nothing configured: one setup card instead of a dashboard of
    // skeletons for nowhere. SSR never lands here (the setup gate sends
    // an unconfigured install to /setup); this is the client's answer
    // once /api/v1/info says the config has no place in it.
    // A memo, so the page is drawn again only when this answer changes and not
    // when /info confirms it: a second drawing takes the classes off the radar
    // map that Leaflet put there.
    let located = use_context::<Located>().map(|l| l.0);
    let unplaced = Memo::new(move |_| located.is_some_and(|l| l.get() == Some(false)));
    move || {
        if unplaced.get() {
            return view! {
                <crate::components::ui::EmptyState
                    icon="location"
                    title="Set up LocalSky"
                    body="Tell it where the yard is and it starts forecasting in about a minute. Sprinklers are optional."
                    cta_label="Start setup"
                    cta_href="/setup"
                />
            }
            .into_any();
        }
        view! {
        {view! { <crate::components::welcome_card::WelcomeCard/> }.into_any()}
        // Front-door watering verdict (design #4): a compact, persistent strip
        // above the weather grid for irrigation deployments, so the product's
        // "aha" (will it water tonight, and why) is visible on the Weather home
        // and deep-links into /irrigation. Weather-only installs render nothing.
        {view! { <HomeWateringVerdict snap=irrigation/> }.into_any()}
        <div class="weather-grid">
            {render_hero(snap).into_any()}
            {render_radar().into_any()}
            <div class="weather-observations">
                    {view! { <WindPanel snap irrigation/> }.into_any()}
                    {view! { <LightningPanel snap/> }.into_any()}
                    {view! { <RainPanel snap/> }.into_any()}
                    {view! { <HumidityPanel snap/> }.into_any()}
                    {view! { <SolarPanel snap/> }.into_any()}
                    {view! { <PressurePanel snap/> }.into_any()}
                    {view! { <crate::components::station_offer::StationOffer snap/> }.into_any()}
            </div>
            <div class="weather-extra">
                // Condition-aware cards: render only while a winter / fog /
                // storm / heat condition actually holds at this location, so
                // the dashboard surfaces what matters locally (mountain vs
                // coastal vs plains) and stays quiet on a calm day.
                {view! { <crate::components::forecast::ConditionCards snap=forecast/> }.into_any()}
                {view! { <HourlyForecast snap=forecast/> }.into_any()}
                {view! { <DailyForecast snap=forecast/> }.into_any()}
            </div>
        </div>
        // The two offers LocalSky makes, after what the page is for and never
        // both in one visit (see `InstallOffer`). Above the page they filled a
        // phone's first screen, on every page and in front of the sign-in form.
        {view! { <crate::components::settings::theme::ThemeUpgradeChoice/> }.into_any()}
        {view! { <InstallPrompt/> }.into_any()}
        {render_footer(snap).into_any()}
        }
        .into_any()
    }
}

fn render_hero(snap: ReadSignal<Snapshot>) -> impl IntoView {
    // The condition is the server's `sky`, judged from every source.
    view! { <Hero snap/> }
}

fn render_radar() -> impl IntoView {
    view! {
        <section class="radar">
            <RadarPanel/>
        </section>
    }
}

fn render_footer(snap: ReadSignal<Snapshot>) -> impl IntoView {
    view! { <Footer snap/> }
}

/// Compact, persistent watering-verdict strip for the Weather home (design #4).
/// Built entirely from the irrigation snapshot the shell already holds: one
/// short verdict word (WATER / SKIP / PAUSED / WATERING NOW / OFFLINE), one
/// plain-language reason line, and a deep link into /irrigation for the full
/// hero. Deliberately small: it surfaces the product's "aha" on the front door
/// without duplicating the irrigation hero's stat grid.
///
/// Only renders on irrigation deployments. The inner structure is fixed (no Vec-length-dependent children), so the snapshot
/// SSE swap only changes text, never the child count, keeping hydration sound.
#[component]
fn HomeWateringVerdict(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    use crate::components::irrigation::hero::{resolve_next_run, skip_tag_string_with_rules};
    use crate::components::units_fmt::use_unit_prefs;
    use crate::components::verdict::{verdict_label, verdict_token};
    use crate::reason_render::render_skip_reason;

    let has_irrigation = use_context::<HasIrrigation>().map(|h| h.0);
    let prefs = use_unit_prefs();

    // One coarse state, mirroring the irrigation hero's phase ladder so the two
    // surfaces never disagree: offline / running / paused / skip / run. This
    // strip is a thin PRESENTER over the hero's honest resolver, not a second
    // decision: a scheduled slot the engine predicts will SKIP must theme amber
    // (skip) and say so, NEVER a blue "WATER / Next run HH:MM" (the W6
    // regression: the old ladder returned "run" for any next_run_epoch > 0,
    // even when resolve_next_run says the slot skips).
    let state = move || {
        let s = snap.get();
        // The hero's phase ladder, so the home strip and the hero can never
        // disagree about what the yard is doing.
        use crate::components::irrigation::hero::{resolve_phase, HeroPhase};
        // An empty snapshot says "unreachable". Before the first update that
        // is not an answer, only that nobody has asked yet.
        if !s.has_arrived() {
            return "loading";
        }
        match resolve_phase(&s) {
            HeroPhase::Offline => "off",
            HeroPhase::Running => "run-now",
            HeroPhase::Paused => "paused",
            HeroPhase::OpenSkip | HeroPhase::SlotSkips(_) => "skip",
            HeroPhase::SlotRuns(_) => "run",
            // No morning to name: a setup step, a polar night or a fortnight
            // the district refuses. Not a run.
            HeroPhase::NoRun if s.next_run_state != crate::model::NextRunState::At => "none",
            HeroPhase::NoRun => "run",
        }
    };

    // Short verdict word, colored by the shared verdict token.
    let word = move || match state() {
        "loading" => "CHECKING".to_string(),
        "off" => "OFFLINE".to_string(),
        "run-now" => "WATERING NOW".to_string(),
        "paused" => "PAUSED".to_string(),
        // A skip state reads SKIP regardless of the morning skip_check.verdict
        // (which may say WATER for a slot that already ran this morning while
        // the NEXT slot skips); the state() ladder already decided this is a
        // skip, so word it as one. A future run must not inherit today's skip.
        "skip" => verdict_label("skip").to_string(),
        "none" => crate::components::irrigation::hero::no_run_eyebrow(snap.get().next_run_state)
            .to_string(),
        _ => verdict_label("run").to_string(),
    };
    let word_color = move || match state() {
        "loading" | "off" => "var(--text-faint)".to_string(),
        "paused" => "var(--verdict-wind)".to_string(),
        "run-now" | "run" => verdict_token("run").to_string(),
        // Hold color follows the same slot as the word, not the morning verdict.
        "skip" => verdict_token("skip").to_string(),
        "none" => "var(--text-faint)".to_string(),
        _ => verdict_token(&snap.get().skip_check.verdict).to_string(),
    };

    // One-line reason. For a scheduled run, lead with WHEN (24h, deployment-local
    // via timefmt); for a skip/pause, the plain-English skip reason; offline says
    // so. Never the full stat breakdown, that lives on /irrigation.
    let reason = move || {
        let s = snap.get();
        match state() {
            "loading" => "Waiting for the first update".to_string(),
            "off" => "Irrigation backend unreachable".to_string(),
            "run-now" => {
                if let Some(z) = s.zones.iter().find(|z| z.is_running()) {
                    format!("{} running now", z.name)
                } else {
                    "A zone is running now".to_string()
                }
            }
            "paused" => render_skip_reason(&s.skip_check, prefs.get()),
            "none" => crate::components::irrigation::hero::no_run_tag(s.next_run_state)
                .unwrap_or("")
                .to_string(),
            "skip" => {
                // A skipping state has two shapes that must read honestly:
                //   - an OPEN-ENDED skip (no scheduled slot): the morning
                //     skip_check is the live reason.
                //   - a SCHEDULED slot the engine predicts will SKIP: the
                //     morning skip_check describes a DIFFERENT (already-passed)
                //     window, so use the hero's resolver to surface the slot's
                //     own reason + an explicit "Re-checks HH:MM", never a green
                //     "Next run". Reuses the hero's skip_tag_string so the strip
                //     and the hero word the skip identically.
                if s.next_run_epoch > 0 {
                    skip_tag_string_with_rules(
                        &resolve_next_run(&s),
                        &s.timezone,
                        s.allowed_days_phrase().as_deref(),
                    )
                } else {
                    render_skip_reason(&s.skip_check, prefs.get())
                }
            }
            _ => {
                // Scheduled run. Lead with the next-run time in the deployment's
                // 24h local clock (WAVE-1 timefmt, never the browser TZ).
                if s.next_run_epoch > 0 {
                    let tz = s.timezone.as_str();
                    // FULL day name ("Sunday"): "Sun" in run prose reads as sunshine
                    // (a weather reason), not a day.
                    let day = crate::timefmt::format_wday_full(s.next_run_epoch, tz);
                    let hm = crate::timefmt::format_hm(s.next_run_epoch, tz);
                    if day.is_empty() {
                        format!("Next run {hm}")
                    } else {
                        format!("Next run {day} {hm}")
                    }
                } else {
                    "Watering scheduled".to_string()
                }
            }
        }
    };

    // The whole strip is an anchor into /irrigation (the full hero). Plain <a> so
    // default navigation works if the WASM intercept misses; the global click
    // shim + leptos router handle the in-app transition. The responsive grid
    // gives the explanation its own row on phones. Dynamic colors track SSE.
    let wrap_style = move || {
        format!(
            "padding:var(--space-3) var(--space-4);margin-bottom:var(--space-3);\
             background:var(--elev-1);border:1px solid var(--elev-border-strong);\
             border-left:3px solid {c};border-radius:var(--radius-lg);\
             box-shadow:var(--shadow-1);text-decoration:none;color:inherit;",
            c = word_color()
        )
    };
    let glyph_style = move || format!("flex:none;display:flex;color:{c};", c = word_color());
    let word_style = move || {
        format!(
            "flex:none;font-family:var(--font-mono);font-weight:700;\
             letter-spacing:0.04em;font-size:var(--text-body-sm);color:{c};",
            c = word_color()
        )
    };
    // Gate on irrigation presence. When the context is somehow absent (it is
    // always provided at app root), default to showing it.
    // The strip is rebuilt inside this reactive closure each run; `word`,
    // `reason`, and the style closures are all Copy (they capture only Copy
    // signals), so they re-copy into the inner view on every re-render.
    move || {
        let show = has_irrigation.map(|h| h.get()).unwrap_or(true);
        show.then(|| {
            view! {
                <a
                    class="home-watering-verdict is-interactive"
                    href=crate::base::url("/irrigation")
                    aria-label="Open the irrigation dashboard"
                    style=wrap_style
                >
                    <span aria-hidden="true" style=glyph_style>
                        <crate::components::ui::Icon name="droplet" size=20u32/>
                    </span>
                    <span style=word_style>
                        {word}
                    </span>
                    <span style="flex:1;min-width:0;color:var(--text-soft);\
                                 font-size:var(--text-body-sm);line-height:1.45;">
                        {reason}
                    </span>
                    <span aria-hidden="true" style="flex:none;display:flex;color:var(--text-faint);">
                        <crate::components::ui::Icon name="chevron-right" size=18u32/>
                    </span>
                </a>
            }
        })
    }
}

#[component]
fn NotFound() -> impl IntoView {
    view! { <div class="not-found">"404, no such page"</div> }
}

/// Server-side HTML shell that wraps the app render in a full <html>
/// document. leptos_axum hands this to axum to send as the response body
/// AND uses the same fn for the file_and_error_handler fallback.
//
// viewport-fit=cover is what makes env(safe-area-inset-*) return non-zero
// on notched iPhones. The bottom-tab nav and the standalone-PWA chrome
// both need that for safe-area padding to actually take effect.
/// Optional analytics tag for operators who run a PUBLIC instance and
/// want to measure visits with their own tool (Umami, Plausible, any
/// script-tag tracker). Strictly opt-in via two env vars read at SSR:
/// LOCALSKY_ANALYTICS_SRC (script URL) and LOCALSKY_ANALYTICS_WEBSITE_ID
/// (data-website-id). Both unset (the default) renders nothing, which
/// keeps the no-telemetry promise: a stock install never loads or sends
/// anything anywhere.
fn analytics_tag() -> Option<impl IntoView> {
    let src = std::env::var("LOCALSKY_ANALYTICS_SRC").ok()?;
    let id = std::env::var("LOCALSKY_ANALYTICS_WEBSITE_ID").ok()?;
    if src.is_empty() || id.is_empty() {
        return None;
    }
    let host_url = std::env::var("LOCALSKY_ANALYTICS_HOST_URL").unwrap_or_default();
    Some(view! {
        <script
            defer
            src=src
            data-website-id=id
            data-host-url=host_url
        ></script>
    })
}

pub fn shell(options: LeptosOptions) -> impl IntoView {
    // Ingress/prefix support (see src/base.rs). The prefix is read from the
    // per-request X-Ingress-Path header; "" for direct access. It feeds:
    //   - HydrationScripts root (prefixed /pkg/* asset URLs),
    //   - the head's static asset links,
    //   - a <meta> tag the hydrated client reads back,
    //   - a fetch/EventSource shim so the WASM app's root-relative network
    //     calls are translated at the boundary (no per-call-site changes).
    // The PWA manifest is only linked unprefixed: installing the PWA from
    // inside an embedded ingress panel is not a meaningful flow, and the
    // service worker is likewise skipped under a prefix (see lib.rs).
    let base = crate::base::base_path();
    // What the stylesheet and the app's first frame go by, read back in the
    // browser by `InstallFacts::current`.
    let facts = crate::install_facts::InstallFacts::current();
    let manifest_link = base
        .is_empty()
        .then(|| view! { <link rel="manifest" href="/manifest.webmanifest"/> });
    // base is sanitized to [A-Za-z0-9/_-.] so single-quoted embedding is
    // injection-safe.
    //
    // The Request branch must MATERIALIZE the body (arrayBuffer) and build a
    // fresh Request from bytes, never `new Request(url, oldRequest)`: that
    // constructor re-streams the source body, and Chromium only allows
    // streamed uploads over HTTP/2, so every bodied PUT/POST through plain
    // HTTP ingress died with "Failed to fetch" AFTER losing this try block
    // (the wizard's draft saves, the license accept, every settings save on
    // HAOS). GET/HEAD have no body and keep the cheap one-arg copy. The
    // wrapper is async, which is transparent to callers (fetch already
    // returns a promise).
    let shim = if base.is_empty() {
        String::new()
    } else {
        format!(
            "(function(){{\
               var B='{base}';\
               var f=window.fetch;\
               window.fetch=async function(i,n){{\
                 try{{\
                   if(typeof i==='string'||i instanceof URL){{\
                     var s=String(i);\
                     if(s[0]==='/'&&s[1]!=='/'&&s.indexOf(B+'/')!==0)i=B+s;\
                   }}else if(i instanceof Request){{\
                     var u=new URL(i.url);\
                     if(u.origin===location.origin&&u.pathname.indexOf(B+'/')!==0&&u.pathname!==B){{\
                       var t=B+u.pathname+u.search+u.hash;\
                       if(i.method==='GET'||i.method==='HEAD'){{\
                         i=new Request(t,i);\
                       }}else{{\
                         var y=await i.clone().arrayBuffer();\
                         i=new Request(t,{{method:i.method,headers:i.headers,\
                           body:y.byteLength?y:undefined,mode:i.mode,\
                           credentials:i.credentials,cache:i.cache,\
                           redirect:i.redirect,referrer:i.referrer,\
                           referrerPolicy:i.referrerPolicy,integrity:i.integrity,\
                           keepalive:i.keepalive,signal:i.signal}});\
                       }}\
                     }}\
                   }}\
                 }}catch(e){{}}\
                 return f.call(this,i,n);\
               }};\
               var E=window.EventSource;\
               if(E){{\
                 var W=function(u,c){{\
                   var s=String(u);\
                   if(s[0]==='/'&&s[1]!=='/'&&s.indexOf(B+'/')!==0)s=B+s;\
                   return new E(s,c);\
                 }};\
                 W.prototype=E.prototype;\
                 window.EventSource=W;\
               }}\
               document.addEventListener('click',function(ev){{\
                 var a=ev.target&&ev.target.closest?ev.target.closest('a[href]'):null;\
                 if(!a)return;\
                 var h=a.getAttribute('href');\
                 if(h&&h[0]==='/'&&h[1]!=='/'&&h.indexOf(B+'/')!==0&&h!==B){{\
                   a.setAttribute('href',B+h);\
                 }}\
               }},true);\
             }})();"
        )
    };
    view! {
        <!DOCTYPE html>
        <html
            lang="en"
            data-style=crate::components::settings::theme::page_style()
            data-no-irrigation=(!facts.has_irrigation).then_some("true")
            data-dry-run=facts.dry_run.then_some("true")
            data-demo=facts.demo.then_some("true")
        >
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover"/>
                <meta name="localsky-base" content=base.clone()/>
                {crate::components::radar::head_notes()}
                <script>{shim}</script>
                <AutoReload options=options.clone() />
                <HydrationScripts options=options.clone() root=base.clone()/>
                // Content-hashed leptos CSS link (hash-files). Emits
                // /pkg/localsky.<hash>.css carrying the ingress prefix (root),
                // so a new build busts the CSS cache too. Replaces the old
                // hardcoded /pkg/localsky.css <Stylesheet> in the App component.
                <HashedStylesheet options=options.clone() id="leptos" root=base.clone()/>
                <MetaTags/>
                <link rel="icon" type="image/svg+xml" href=crate::base::url("/favicon.svg")/>
                <link rel="apple-touch-icon" href=crate::base::url("/icons/apple-touch-180.png")/>
                {manifest_link}
                <meta name="theme-color" content="#0d1413"/>
                <meta name="apple-mobile-web-app-capable" content="yes"/>
                <meta name="apple-mobile-web-app-status-bar-style" content="black-translucent"/>
                <meta name="apple-mobile-web-app-title" content="LocalSky"/>
                // Operator-opt-in analytics. LocalSky itself sends nothing,
                // ever; this renders a tracker tag ONLY when the operator
                // sets both env vars (used by the hosted public demo, useful
                // for anyone running a public instance). Unset = no tag.
                {analytics_tag()}
                // Leaflet 1.9.4, vendored under /vendor/leaflet and served
                // by us (BSD-2, see NOTICE), so a LAN-only install renders
                // the map with no script fetched from anyone else. The
                // files are byte-identical to the published release: the
                // SRI hashes the unpkg tags used to carry are recorded in
                // NOTICE.
                <link rel="stylesheet" href=crate::base::url("/vendor/leaflet/leaflet.css")/>
                // Leaflet + radar.js load once at app boot, not per-route.
                // When these were inside RadarPanel's view, every route
                // swap re-inserted the script tags and the browser
                // re-executed the radar.js IIFE, stacking MutationObservers
                // and racing closures so the second visit to /weather
                // sometimes showed a dead map until reload. The IIFE's
                // existing observer (in /public/radar.js) handles mount/
                // unmount of #radar-map on its own once it's set up once.
                <script src=crate::base::url("/vendor/leaflet/leaflet.js") defer></script>
                // leaflet-velocity 2.1.4 (the wind feature's particle
                // layer), vendored under /vendor/ and served by us:
                // local-first like everything else (CSIRO BSD-style +
                // MIT windy core, header retained in the file; see
                // NOTICE). Deferred scripts execute in document order,
                // so it runs after leaflet.js (it extends window.L) and
                // before radar.js; radar.js only builds the layer when
                // L.velocityLayer exists, so a failed load degrades to
                // the wind feature being skipped.
                <script src=crate::base::url("/vendor/leaflet-velocity.min.js") defer></script>
                <script src=crate::base::url("/radar.js") defer></script>
                // Location pin picker (public/geo-picker.js): mounts a
                // Leaflet map on the wizard's and Settings' "Pick on map"
                // canvas when it appears, the same observer contract as
                // radar.js, loaded once here for the same reason.
                <script src=crate::base::url("/geo-picker.js") defer></script>
                // Theme + kiosk-mode bootstrap. Runs synchronously before
                // first paint so [data-theme="..."] and [data-readonly]
                // attributes apply with no flash. Theme reads
                // localStorage.theme ("dark"|"light"|"hc"|"auto"); kiosk
                // mode reads localStorage.readonly ("1"|"true") and
                // adds data-readonly="true" so CSS rules can hide
                // destructive controls before any user interaction.
                //
                // The same pre-hydration script also captures
                // beforeinstallprompt: Chrome fires it once, often before
                // the WASM bundle has hydrated, so the listener stashes the
                // event on window.__lsBipEvent (and suppresses the default
                // mini-infobar); install_prompt.rs checks the stash after
                // hydration and can still offer the native install flow.
                <script>{r#"
                    try {
                        var t = localStorage.getItem('theme');
                        // Without a choice of this browser the server's stands.
                        var style = localStorage.getItem('style');
                        if (['slate','field','classic'].indexOf(style) >= 0) {
                            document.documentElement.setAttribute('data-style', style);
                        }
                        if (['light','hc','auto'].indexOf(t) >= 0) {
                            document.documentElement.setAttribute('data-theme', t);
                            // The menu in the header names the mode the page wears.
                            document.addEventListener('DOMContentLoaded', function () {
                                var menu = document.querySelector('.appearance-control select');
                                if (menu) menu.value = t;
                            });
                        }
                        var ro = localStorage.getItem('readonly');
                        if (ro === '1' || ro === 'true') {
                            document.documentElement.setAttribute('data-readonly', 'true');
                        }
                    } catch (e) { /* localStorage blocked in private mode */ }
                    // Back within this document while the program still loads:
                    // it would start on another page than the one drawn here.
                    var drawn = location.pathname + location.search;
                    addEventListener('popstate', function () {
                        if (!document.documentElement.hasAttribute('data-hydrated')
                            && location.pathname + location.search !== drawn) location.reload();
                    });
                    function syncBrowserTheme() {
                        var meta = document.querySelector('meta[name="theme-color"]');
                        var color = getComputedStyle(document.documentElement).getPropertyValue('--bg-deep').trim();
                        if (meta && color) meta.setAttribute('content', color);
                    }
                    syncBrowserTheme();
                    new MutationObserver(syncBrowserTheme).observe(document.documentElement,
                        { attributes: true, attributeFilter: ['data-theme', 'data-style'] });
                    window.matchMedia('(prefers-color-scheme: light)').addEventListener('change', syncBrowserTheme);
                    window.addEventListener('beforeinstallprompt', function (e) {
                        e.preventDefault();
                        window.__lsBipEvent = e;
                    });
                "#}</script>
            </head>
            <body>
                <App/>
            </body>
        </html>
    }
}
