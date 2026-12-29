// Library entry, Leptos app shell. The same module tree is used for both
// the SSR binary (compiled with feature `ssr`, runs in the axum server)
// and the WASM client (compiled with feature `hydrate`, attaches to the
// HTML the server already streamed).

// The query budget the release build needs. The overflow ("queries
// overflow the depth limit!") hits wherever leptos_axum's
// generate_route_list + LeptosRoutes + the SSR shell monomorphize the
// whole component tree in one place: that is `boot::api` in THIS crate
// since the boot moved out of main.rs. recursion_limit is per-crate, so
// the bin keeps its own copy for the day something deep lands there
// again. Compile-time only, no runtime cost.
#![recursion_limit = "512"]

// What the page and the server both compute with is a crate of its own,
// under crates/. Its modules keep the names they had here, so the rest of the
// program reads `crate::history` as before.
pub use localsky_model::{
    agronomy, explain, failure, forecast, gates_catalog, history, measure, model,
    notification_preferences, radar_catalog, reason_render, say, station_id, text, units, voice,
    weather,
};

pub mod app;
pub mod base;
pub mod components;
#[cfg(feature = "ssr")]
pub mod diagnostics;
pub mod docs;
pub mod first_frame;
pub mod install_facts;
pub mod other_pages;
pub mod tempest;
pub mod timefmt;

#[cfg(feature = "hydrate")]
pub mod push_client;

#[cfg(feature = "ssr")]
pub mod api;
#[cfg(feature = "ssr")]
pub mod auth;
// Config types, catalogs and the validator are pure and compile for the
// browser too; only its disk-touching submodules are server-gated.
pub mod config;
#[cfg(feature = "ssr")]
pub mod config_files;
#[cfg(feature = "ssr")]
pub mod controllers;
#[cfg(feature = "ssr")]
pub mod demo_data;
#[cfg(feature = "ssr")]
pub mod devices;
#[cfg(feature = "ssr")]
pub mod discovery;
#[cfg(feature = "ssr")]
pub mod docs_serve;
// The engine is in the shared crate; `engine::scripting` (the Rhai
// interpreter) stays here. What remains server-gated below is the
// machinery around the engine that genuinely needs a server: the clock
// and history the refresher owns, persistence, controllers, the API.
pub mod engine;
#[cfg(feature = "ssr")]
pub mod forecast_feed;
#[cfg(feature = "ssr")]
pub mod ha_adopt;
#[cfg(feature = "ssr")]
pub mod instance;
#[cfg(feature = "ssr")]
pub mod integrations;
#[cfg(feature = "ssr")]
pub mod live_weather;
#[cfg(feature = "ssr")]
pub mod llm;
#[cfg(feature = "ssr")]
pub mod mdns;
#[cfg(feature = "ssr")]
pub mod metrics;
#[cfg(feature = "ssr")]
pub mod net;
#[cfg(feature = "ssr")]
pub mod notifications;
#[cfg(feature = "ssr")]
pub mod page_data;
#[cfg(feature = "ssr")]
pub mod persistence;
#[cfg(feature = "ssr")]
pub mod ports;
#[cfg(feature = "ssr")]
pub mod push;
// The irrigation snapshot refresher: the ten-second tick that reads the
// stores, decides, and stores the result. It supports Home Assistant or
// native sources, which is why it is not under an integration. The
// forecast has its own poller, `forecast_feed::open_meteo`.
#[cfg(feature = "ssr")]
pub mod assembly;
#[cfg(feature = "ssr")]
pub mod boot;
#[cfg(all(test, feature = "ssr"))]
mod both_sides_tests;
#[cfg(feature = "ssr")]
pub mod logring;
#[cfg(feature = "ssr")]
pub mod refresher;
#[cfg(feature = "ssr")]
pub mod run_history;
#[cfg(feature = "ssr")]
pub mod runtime;
#[cfg(feature = "ssr")]
pub mod runtime_helpers;
#[cfg(feature = "ssr")]
pub mod scheduler;
#[cfg(feature = "ssr")]
pub mod setup_gate;
#[cfg(feature = "ssr")]
pub mod sources;
#[cfg(feature = "ssr")]
pub mod sw;
#[cfg(feature = "ssr")]
pub mod tasks;
#[cfg(feature = "ssr")]
pub mod timeutil;
#[cfg(feature = "ssr")]
pub mod tuning;
#[cfg(feature = "ssr")]
pub mod updates;
#[cfg(feature = "ssr")]
pub mod zones;

#[cfg(feature = "hydrate")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn hydrate() {
    #[cfg(not(feature = "ssr"))]
    first_frame::guard_start();
    let opened = web_sys::window().and_then(|w| w.location().pathname().ok());
    if other_pages::needed_at(&base::route_path(&opened.unwrap_or_default())) {
        wasm_bindgen_futures::spawn_local(async {
            other_pages::fetch().await;
            take_over();
        });
    } else {
        take_over();
    }
}

/// The program goes on from what the server drew. What the opened page is made
/// of has to be here by then.
#[cfg(feature = "hydrate")]
fn take_over() {
    leptos::mount::hydrate_body(app::App);
    other_pages::took_over();
    #[cfg(not(feature = "ssr"))]
    timefmt::page_started();
    register_service_worker();
    other_pages::fetch_when_settled();
}

#[cfg(feature = "hydrate")]
fn register_service_worker() {
    let win = match web_sys::window() {
        Some(w) => w,
        None => return,
    };

    // Service workers only exist in a secure context. Over plain HTTP (LAN
    // IP, a LAN hostname, local dev) navigator.serviceWorker is
    // undefined, so container.register() below throws an uncaught TypeError
    // mid-hydration. Bail cleanly so HTTP access still boots the app fully.
    if !win.is_secure_context() {
        return;
    }

    // Under an ingress/base prefix the app is an embedded panel on someone
    // else's origin; a service worker there would fight the host app's own
    // SW and the PWA flows are meaningless. Direct access keeps the PWA.
    if !crate::base::base_path().is_empty() {
        return;
    }

    // Kill switch: a stuck or buggy SW can be neutralized by setting
    //   localStorage.setItem('sw_disabled', '1')
    //   navigator.serviceWorker.getRegistrations().then(rs=>rs.forEach(r=>r.unregister()))
    // in DevTools, then reloading. The flag persists across reloads so the
    // user can debug without the SW racing them.
    if let Ok(Some(storage)) = win.local_storage() {
        if matches!(storage.get_item("sw_disabled"), Ok(Some(_))) {
            return;
        }
    }

    let container = win.navigator().service_worker();

    // Kick the registration. The Promise resolves to a ServiceWorkerRegistration;
    // we don't need to do anything with it here, the browser maintains the
    // registration in storage and we just want the install/activate cycle to run.
    // A failure is logged to the console and otherwise ignored: the app runs
    // fully without the worker.
    let promise = container.register("/sw.js");
    wasm_bindgen_futures::spawn_local(async move {
        if let Err(e) = wasm_bindgen_futures::JsFuture::from(promise).await {
            web_sys::console::warn_2(&wasm_bindgen::JsValue::from_str("sw register failed"), &e);
        }
    });
}
