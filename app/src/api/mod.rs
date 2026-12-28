// HTTP API mounted at /api and /api/v1 on the SSR server.
//
// /api/v1 is the canonical, stable contract. The bare /api/* aliases are
// kept for backwards-compat with v0.1 clients and the in-app radar/dashboard
// fetches; new clients (e.g. the HACS integration) should use /api/v1/*.
//
// Endpoints (under /api/v1):
//   GET  /info                       service + API version
//   GET  /openapi.json               what every route takes and answers
//   GET  /snapshot                   current Tempest snapshot
//   GET  /stream                     SSE feed of Tempest snapshots
//   GET  /irrigation/snapshot        current irrigation snapshot
//   GET  /irrigation/stream          SSE feed of irrigation snapshots
//   GET  /irrigation/history         365-day SQLite history
//   POST /irrigation/action          run/stop/pause/skip a zone
//   GET  /forecast/snapshot          current Open-Meteo forecast snapshot
//   GET  /forecast/stream            SSE feed of forecast snapshots
//   GET  /live/stream                all three on one connection (live.rs)
//   GET  /weather/history            observed-weather series (24h sparklines)
//   GET  /llm/explanation            LLM advisor verdict-explanation
//   GET  /llm/anomalies              LLM advisor anomaly summary
//   POST /notifications/test         send one test message (ntfy or Slack)
//   GET  /config                     read current localsky.toml (secrets redacted)
//   PUT  /config                     write localsky.toml
//   POST /config/rollback?to=<v>     restore a prior config snapshot
//   GET  /config/schema              JSON Schema for tooling
//   GET  /wizard/draft               first-run wizard draft state
//   PUT  /wizard/draft               update draft
//   POST /wizard/apply               write the draft as the live config
//   GET  /health                     per-source freshness + controller summary
//   GET  /sensors/manifest           declarative entity inventory for HACS
//   GET  /sources/openmeteo/models   Open-Meteo forecast model catalog
//   GET  /radar/windgrid             U/V wind grid for the map's velocity layer
//                                    (wired in boot::api: it needs the config
//                                    store for the model + its own cache)
//   GET  /radar/tropical             all-basin tropical cyclone GeoJSON
//                                    (NHC/CPHC + JMA + JTWC normalized
//                                    server-side; wired in boot::api with
//                                    its own 10-minute cache)
//   GET  /radar/frames/{provider}    the animated radar's frame list and
//   GET  /radar/tiles/{provider}/..  tiles, kept on this server
//   GET  /radar/tiles                how much is kept (wired in boot::api)

pub mod auth;
pub mod backup;
pub mod config;
pub mod describe;
pub mod devices;
pub mod diagnostics;
pub mod diagnostics_summary;
pub mod error_boundary;
pub mod forecast;
pub mod health;
pub mod info;
pub mod ingest;
pub mod irrigation;
pub mod live;
pub mod location;
pub mod manifest;
pub mod notification_stop;
pub mod notifications;
pub mod photos;
pub mod precip;
pub mod quick_run;
pub mod radar_tiles;
pub mod secret_address;
pub mod sensors;
pub mod sources;
pub mod system;
pub mod tropical;
pub mod weather;
pub mod windgrid;
pub mod wizard;

#[cfg(test)]
mod snapshot_tests;

use crate::forecast_feed::ForecastStore;
use crate::live_weather::TempestStore;
use crate::llm::AdvisorState;
use crate::refresher::{IrrigationStore, SnapshotSource};
use axum::{
    extract::{OriginalUri, State},
    response::{
        sse::{Event, KeepAlive, Sse},
        Json,
    },
    routing::get,
    Router,
};
use futures::stream::Stream;
use std::{convert::Infallible, sync::Arc, time::Duration};

/// Everything the core API routers read, built once by the boot and
/// mounted at both `/api` and `/api/v1` from one `router()` call.
#[derive(Clone)]
pub struct ApiState {
    pub tempest: Arc<TempestStore>,
    pub irrigation: Arc<IrrigationStore>,
    pub forecast: Arc<ForecastStore>,
    pub advisor: AdvisorState,
    pub history: Option<crate::persistence::Database>,
    /// Routes the POST /action vacation-pause + one-day override to local
    /// state (native) vs HA helpers (HA).
    pub source: SnapshotSource,
    /// Device topology (gateways/controllers + their sensors/zones) for
    /// the MA-style /devices view.
    pub devices: crate::devices::DeviceRegistry,
    /// HA controller entity prefix for the POST /action handler.
    pub sprinkler_prefix: String,
    /// Config store for the manifest's capability gates and for POST
    /// /action's threshold writes.
    pub cfg_store: Arc<crate::config_files::FileConfigStore>,
    /// The live watering policy: POST /action reads the adoption markers
    /// off the same handle the refresher reads them from.
    pub watering_policy: Arc<arc_swap::ArcSwap<crate::refresher::WateringPolicy>>,
    /// Manual zone dispatch plumbing; None in demo mode, where the zone
    /// actions answer 503.
    pub dispatch: Option<irrigation::DispatchState>,
    /// The unified sensor inventory's zone bindings and flow meters;
    /// None in demo mode.
    pub inventory: Option<sensors::InventoryState>,
    /// Tuning report generation; None without a history database.
    pub tuning: Option<Arc<crate::tuning::TuningHandles>>,
    /// This start, which `/info` names.
    pub started: health::Started,
}

pub fn router(st: ApiState) -> Router {
    let ApiState {
        tempest,
        irrigation,
        forecast: forecast_store,
        advisor,
        history,
        source,
        devices,
        sprinkler_prefix,
        cfg_store,
        watering_policy,
        dispatch,
        inventory,
        tuning,
        started,
    } = st;
    let tempest_routes = Router::new()
        .route("/snapshot", get(snapshot))
        .route("/stream", get(stream))
        .with_state(LiveState {
            store: tempest,
            forecast: forecast_store.clone(),
        });

    // Manifest needs the live irrigation snapshot to enumerate per-zone
    // entities, so it borrows the IrrigationStore Arc before we hand it
    // off to the irrigation routes' nested router.
    let manifest_router = manifest::router(irrigation.clone(), cfg_store.clone());
    let answering = irrigation.clone();
    // The devices list and the per-source readings hide retired pre-1.1.0
    // zone soil channels, which takes the config.
    let readings_cfg = cfg_store.clone();

    let mut router = tempest_routes
        .nest(
            "/irrigation",
            irrigation::router(
                irrigation,
                advisor,
                history.clone(),
                source,
                sprinkler_prefix,
                cfg_store,
                watering_policy,
                dispatch,
                tuning,
            ),
        )
        .nest(
            "/forecast",
            forecast::router(forecast_store, history.clone()),
        )
        .nest(
            "/devices",
            devices::router(
                devices,
                history.clone(),
                Some(readings_cfg.clone()),
                answering,
            ),
        )
        .merge(info::router(started))
        .merge(describe::router())
        .merge(sources::router())
        .merge(manifest_router);

    // Observed-weather history (sparklines), only when persistence is mounted.
    if let Some(h) = history {
        router = router
            .nest("/weather", weather::router(h.clone(), Some(readings_cfg)))
            .nest("/sensors", sensors::router(h, inventory));
    }
    router
}

/// The live snapshot is served with its sky judged at serving time, from the
/// store's fresh readings and the forecast hour.
#[derive(Clone)]
struct LiveState {
    store: Arc<TempestStore>,
    forecast: Arc<ForecastStore>,
}

/// How an unknown reading is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Unknowns {
    /// The contract since API 2.8.0.
    Null,
    /// The unversioned alias. Pages opened before 2.8.0 listen there and drop
    /// an update that has a null where they expect a number, so a wall tablet
    /// left open across the update would go on showing its last values.
    Zero,
}

impl Unknowns {
    fn at(uri: &axum::http::Uri) -> Self {
        if uri.path().starts_with("/api/v1/") {
            Self::Null
        } else {
            Self::Zero
        }
    }
}

impl LiveState {
    fn served(&self, unknowns: Unknowns) -> crate::tempest::state::Snapshot {
        let now = chrono::Utc::now().timestamp();
        let mut served = crate::live_weather::sky::served(&self.store, &self.forecast, now);
        if unknowns == Unknowns::Zero {
            served.zero_unknowns();
        }
        served
    }
}

async fn snapshot(
    State(live): State<LiveState>,
    OriginalUri(uri): OriginalUri,
) -> Json<crate::tempest::state::Snapshot> {
    Json(live.served(Unknowns::at(&uri)))
}

async fn stream(
    State(live): State<LiveState>,
    OriginalUri(uri): OriginalUri,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let s = live_sky_stream(live, Unknowns::at(&uri), Duration::from_secs(30));
    Sse::new(s).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

fn live_sky_stream(
    live: LiveState,
    unknowns: Unknowns,
    refresh: Duration,
) -> impl Stream<Item = Result<Event, Infallible>> {
    let mut weather = live.store.subscribe();
    let mut forecast = live.forecast.subscribe();
    async_stream::stream! {
        let mut clock = tokio::time::interval_at(tokio::time::Instant::now() + refresh, refresh);
        clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // The sun and freshness change even if every sensor has stopped.
            // No lock/watch guard survives a yield or network backpressure.
            let payload = serde_json::to_string(&live.served(unknowns)).unwrap_or_else(|_| "{}".into());
            yield Ok(Event::default().event("snapshot").data(payload));
            tokio::select! {
                changed = weather.changed() => { if changed.is_err() { break; } }
                changed = forecast.changed() => { if changed.is_err() { break; } }
                _ = clock.tick() => {}
            }
        }
    }
}

#[cfg(test)]
mod live_sky_tests {
    use super::*;
    use futures::{pin_mut, StreamExt};

    /// Both addresses are one router mounted twice, so the address a request
    /// came in on is what tells an older page from everybody else.
    #[tokio::test]
    async fn an_unknown_reading_is_null_except_at_the_address_older_pages_use() {
        use tower::ServiceExt;
        let live = LiveState {
            store: Arc::new(TempestStore::new()),
            forecast: Arc::new(ForecastStore::new()),
        };
        let routes = Router::new()
            .route("/snapshot", get(snapshot))
            .route("/stream", get(stream))
            .with_state(live);
        let app = Router::new()
            .nest("/api", routes.clone())
            .nest("/api/v1", routes);
        for (base, unknown) in [
            ("/api/v1", serde_json::Value::Null),
            ("/api", serde_json::json!(0.0)),
        ] {
            let get = |path: &str| {
                axum::http::Request::builder()
                    .uri(format!("{base}{path}"))
                    .body(axum::body::Body::empty())
                    .unwrap()
            };
            let resp = app.clone().oneshot(get("/snapshot")).await.unwrap();
            let body = axum::body::to_bytes(resp.into_body(), 1 << 20)
                .await
                .unwrap();
            let sent: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(sent["air_temp_f"], unknown, "{base}/snapshot");

            let resp = app.clone().oneshot(get("/stream")).await.unwrap();
            let events = resp.into_body().into_data_stream();
            pin_mut!(events);
            let first = events.next().await.unwrap().unwrap();
            let text = std::str::from_utf8(&first).unwrap();
            let data = text.lines().find_map(|l| l.strip_prefix("data: ")).unwrap();
            let sent: serde_json::Value = serde_json::from_str(data).unwrap();
            assert_eq!(sent["air_temp_f"], unknown, "{base}/stream");
        }
    }

    #[tokio::test]
    async fn quiet_sensors_still_refresh_sky_and_forecast_updates_are_immediate() {
        let forecast = Arc::new(ForecastStore::new());
        let live = LiveState {
            store: Arc::new(TempestStore::new()),
            forecast: forecast.clone(),
        };
        let stream = live_sky_stream(live.clone(), Unknowns::Null, Duration::from_millis(20));
        pin_mut!(stream);
        assert!(stream.next().await.is_some());
        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .is_some());
        let stream = live_sky_stream(live, Unknowns::Null, Duration::from_secs(3600));
        pin_mut!(stream);
        assert!(stream.next().await.is_some());
        forecast.store(crate::forecast::snapshot::ForecastSnapshot {
            hourly: vec![Default::default()],
            ..Default::default()
        });
        assert!(tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .unwrap()
            .is_some());
    }
}
