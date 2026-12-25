// Boot phase 7: the HTTP surface.
//
// Every router is built once from typed state and mounted at both
// `/api` (legacy) and `/api/v1` (canonical) by `mount_both`; the HTTP
// state each handler reads is what the earlier phases returned. The
// layers go on outermost-last: cache policy and security headers, then
// auth (which must see pages, APIs and the static fallback alike), then
// the demo read-only gate, then compression.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::http::request::Parts;
use axum::http::{header, HeaderName, HeaderValue};
use axum::routing::get;
use axum::Router;
use leptos::prelude::*;
use leptos_axum::{generate_route_list, LeptosRoutes};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::api;
use crate::app::{shell, App};
use crate::config::wizard::WizardStore;
use crate::first_frame::{with_rows, FirstFrame, PageConfig, PageStores, RowStores, ROWS_LIMIT};

use super::config::BootConfig;
use super::control::Control;
use super::logging::Logging;
use super::sources::Sources;
use super::storage::Storage;
use super::stores::Stores;

/// The finished app and where it listens.
pub struct Served {
    pub app: Router,
    pub addr: SocketAddr,
    pub announcement: Option<crate::mdns::Announcement>,
    /// Asked by `POST /system/restart`, answered by `main`.
    pub restart: api::system::RestartSignal,
}

/// Mount one router at both API prefixes. New clients (the HACS
/// integration, third-party automations) target `/api/v1`; the bare
/// `/api/*` aliases stay until a major release cuts them so the in-app
/// radar.js and the v0.1 push subscribers keep working across upgrade.
fn mount_both(app: Router, path: &str, router: Router) -> Router {
    app.nest(&format!("/api{path}"), router.clone())
        .nest(&format!("/api/v1{path}"), router)
}

pub fn build(
    storage: &Storage,
    config: &BootConfig,
    stores: &Stores,
    control: &Control,
    sources: &Sources,
    logging: Logging,
) -> anyhow::Result<Served> {
    use anyhow::Context;
    let conf = get_configuration(None).context(
        "read Leptos configuration (check Cargo.toml [package.metadata.leptos] and LEPTOS_* env vars)",
    )?;
    let leptos_options = conf.leptos_options;
    let addr = leptos_options.site_addr;
    // The static-site root the fallback resolves against; the bundled
    // docs live under <site_root>/docs.
    let site_root = leptos_options.site_root.to_string();

    let cfg_store = config.store.clone();
    let history = storage.history_conn.clone();
    let cfg = config.cfg.as_ref();

    // Device topology, derived from the configured sources and
    // controllers; GET /devices rebuilds it from the saved config. HA's own devices are
    // imported on a background loop (a no-op when HA is not configured).
    let device_registry = crate::devices::DeviceRegistry::new();
    if let Some(cfg) = cfg {
        device_registry.set(crate::devices::build_devices(cfg));
    }
    if !storage.demo_mode {
        crate::devices::ha_import::spawn(device_registry.clone(), 120);
    }

    // Built-in auth. The identity store shares the history SQLite; the
    // policy is hot-read from the config file every 10s, and an existing
    // config without an [auth] block deserializes to mode=disabled.
    let auth_rt = history.clone().map(|hc| {
        let store = crate::auth::AuthStore::new(hc);
        let rt = Arc::new(crate::auth::AuthRuntime::new(store));
        rt.spawn_refresh(cfg_store.clone());
        rt
    });

    // Scheduled local backups: a no-op unless LOCALSKY_AUTO_BACKUP_HOURS
    // is set. The same bundle format as GET /api/backup, on an interval,
    // pruned, so a self-hoster always has a restorable artifact.
    crate::scheduler::backup::spawn(
        cfg_store.clone(),
        history.clone(),
        storage.history_path.clone(),
    );

    // Zone photos: uploads land here and are served back at /site/photos/*.
    let photos_dir = std::env::var("LOCALSKY_PHOTOS_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::path::PathBuf::from("/data/site/photos"));
    if let Err(e) = std::fs::create_dir_all(&photos_dir) {
        tracing::warn!(
            ?e,
            "could not create photos dir {}; uploads will fail until the path exists",
            photos_dir.display()
        );
    }

    // Live runtime handles for config hot-reload: a PUT /api/config, a
    // wizard apply or a rollback re-applies the engine-tunable subset to
    // the RUNNING system with no restart.
    let runtime_handles = crate::runtime::RuntimeHandles {
        dispatch_context: control.registry.zone_locks(),
        tempest_store: stores.tempest.clone(),
        forecast_priority: config.forecast_priority.clone(),
        watering_policy: config.policy.clone(),
        manual_schedules: config.manual_schedules.clone(),
        retention: config.retention.clone(),
        source_reachable: sources.reachable.clone(),
        source_last_seen: Some(sources.last_seen.clone()),
        push: Some(stores.push.clone()),
        history: history.clone().filter(|_| !storage.demo_mode),
    };
    let started = api::health::Started::now();
    // Built once and cloned into every route that answers health.
    let health = api::health::HealthState {
        started,
        config_store: Some(cfg_store.clone()),
        sensor_history: sources.sensor_history.clone(),
        tempest_store: Some(stores.tempest.clone()),
        forecast_store: Some(stores.forecast.clone()),
        irrigation_store: Some(stores.irrigation.clone()),
        source_last_seen: Some(sources.last_seen.clone()),
        source_reachable: Some(sources.reachable.clone()),
        active_runs: control.active_runs.clone(),
    };
    // The zone dispatch and inventory plumbing are absent in demo mode,
    // where the zone actions answer 503 and the inventory is soil-only.
    let (dispatch, inventory) = if storage.demo_mode {
        (None, None)
    } else {
        (
            Some(api::irrigation::DispatchState {
                registry: control.registry.clone(),
                runs: control.runs.clone(),
                active_runs: control.active_runs.clone(),
                policy: config.policy.clone(),
            }),
            Some(api::sensors::InventoryState {
                cfg_store: cfg_store.clone(),
                controllers: control.registry.clone(),
            }),
        )
    };
    // The LLM advisor, from the configured [llm] block (falling back to
    // env). Lazy: never calls upstream until an /explanation or /anomalies
    // request hits. Resolved at boot, so a change flags a restart.
    let advisor = crate::llm::AdvisorState::from_config_or_env(cfg.and_then(|c| c.llm.as_ref()));
    let rows = RowStores {
        irrigation: stores.irrigation.clone(),
        history: history.clone(),
        devices: device_registry.clone(),
        config: cfg_store.clone(),
        wait: ROWS_LIMIT,
    };
    let core = api::router(api::ApiState {
        tempest: stores.tempest.clone(),
        irrigation: stores.irrigation.clone(),
        forecast: stores.forecast.clone(),
        advisor,
        history: history.clone(),
        source: control.snapshot_source,
        devices: device_registry,
        sprinkler_prefix: cfg
            .map(|c| c.deployment.ha_sprinkler_prefix.clone())
            .unwrap_or_else(|| "opensprinkler".to_string()),
        cfg_store: cfg_store.clone(),
        watering_policy: config.policy.clone(),
        dispatch,
        inventory,
        tuning: control.tuning.clone(),
        started,
    });

    let updates = crate::updates::Updates::new();
    if cfg.map(|c| c.updates.check_enabled).unwrap_or(false) {
        crate::updates::spawn(&updates, storage.upstream_cache());
    }

    // Radar tiles kept for every device of the install. Never on the demo:
    // the providers' terms allow a cache for one's own use, not a service.
    let radar_tiles = if storage.demo_mode {
        api::radar_tiles::RadarTiles::off()
    } else {
        api::radar_tiles::RadarTiles::open(&storage.data_dir, cfg_store.clone())
    };
    radar_tiles.spawn_tidy();

    // What pages are drawn from, and what their live stream goes on with.
    let pages = PageStores {
        weather: stores.tempest.clone(),
        irrigation: stores.irrigation.clone(),
        forecast: stores.forecast.clone(),
    };
    let live = api::live::router(pages.clone());

    let tiles = api::radar_tiles::RadarTilesAvailable(radar_tiles.available());
    let app = page_router(leptos_options, pages, rows, tiles)
        .route("/metrics", get(metrics_handler))
        // The service worker lives at the origin root so its scope is the
        // whole app; the handler interpolates SW_VERSION at request time so
        // every deploy forces install -> waiting -> activate.
        .route("/sw.js", get(crate::sw::sw_js));

    let app = mount_both(app, "", core);
    let app = mount_both(
        app,
        "/push",
        crate::push::router(crate::push::api::PushState {
            history_conn: history.clone(),
        }),
    );
    let app = mount_both(
        app,
        "/notifications",
        api::notifications::router(cfg_store.clone()),
    );
    let app = mount_both(app, "/location", api::location::router(cfg_store.clone()));
    let restart = api::system::RestartSignal::default();
    let app = mount_both(
        app,
        "/system",
        api::system::router(history.clone(), restart.clone()),
    );
    let app = mount_both(
        app,
        "/config",
        api::config::router(api::config::ConfigApiState {
            store: cfg_store.clone(),
            runtime: Some(runtime_handles.clone()),
            tuning: control.tuning.clone(),
        }),
    );
    let app = mount_both(
        app,
        "/wizard",
        api::wizard::router(api::wizard::WizardApiState {
            draft_store: Arc::new(WizardStore::new(format!("{}.draft", config.path))),
            config_store: cfg_store.clone(),
            auth_rt: auth_rt.clone(),
            tempest_store: Some(stores.tempest.clone()),
            runtime: Some(runtime_handles.clone()),
            geocode_limiter: Default::default(),
        }),
    );
    let app = mount_both(
        app,
        "/health",
        Router::new()
            .route("/", get(api::health::health))
            .with_state(health.clone()),
    );
    let app = mount_both(
        app,
        "/diagnostics",
        api::diagnostics::router(api::diagnostics::DiagnosticsState {
            cfg_store: cfg_store.clone(),
            irrigation_store: Some(stores.irrigation.clone()),
            health,
            logs: logging.ring,
        }),
    );
    // The ingest receivers: /ingest (the address Ecowitt consoles and
    // webhook senders were given) and /api/v1/ingest.
    let ingest = api::ingest::router(api::ingest::IngestState {
        ecowitt: sources.ecowitt.clone(),
        webhooks: sources.webhooks.clone(),
        sensor_history: sources.sensor_history.clone(),
    });
    let app = app
        .nest("/ingest", ingest.clone())
        .nest("/api/v1/ingest", ingest);
    let app = mount_both(app, "/zones", api::photos::router(photos_dir.clone()));
    let app = app
        .nest("/api/v1/live", live)
        // Radar map data services, canonical-prefix only (both shipped
        // after the /api/v1 split, so there is no legacy alias to honor).
        .nest(
            "/api/v1/radar",
            api::windgrid::router(api::windgrid::WindGridState::new(
                Some(cfg_store.clone()),
                storage.upstream_cache(),
            ))
            .merge(api::tropical::router(api::tropical::TropicalState::new(
                storage.upstream_cache(),
            )))
            .merge(api::precip::router(api::precip::PrecipState::new(
                Some(cfg_store.clone()),
                storage.upstream_cache(),
            )))
            .merge(api::radar_tiles::router(radar_tiles)),
        )
        .nest(
            "/api/v1/backup",
            api::backup::router(api::backup::BackupApiState {
                cfg_store: cfg_store.clone(),
                db: history.clone(),
                db_path: storage.history_path.clone(),
                runtime: Some(runtime_handles.clone()),
            }),
        )
        .nest(
            "/api/v1/updates",
            Router::new()
                .route("/", get(crate::updates::updates_handler))
                .with_state(updates),
        )
        .nest_service(
            "/site/photos",
            tower_http::services::ServeDir::new(&photos_dir),
        )
        // Bundled documentation, served same-origin so in-app help is
        // version-matched to the running build and works offline. The
        // Dockerfile runs `mdbook build docs` into <site_root>/docs; this
        // router resolves extensionless /docs/<slug> -> <slug>.html.
        // Mounted ahead of the SSR fallback so /docs/* never resolves to
        // the app shell.
        .nest("/docs", crate::docs_serve::router(&site_root))
        .layer(axum::middleware::from_fn(cache_policy))
        // App-baseline security headers, limited to what cannot break a
        // deploy. if_not_present, so an upstream proxy that already sets
        // a stricter value wins. DELIBERATELY NOT SET here: HSTS (breaks
        // LAN-HTTP self-hosters; belongs at the TLS edge), X-Frame-Options
        // and frame-ancestors (the HAOS ingress iframe embeds the addon
        // cross-origin), script/style CSP (risks Leptos hydration).
        .layer(SetResponseHeaderLayer::if_not_present(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::REFERRER_POLICY,
            HeaderValue::from_static("strict-origin-when-cross-origin"),
        ))
        // geolocation=(self): the Location step's "Use my location" asks
        // the browser for the device position from LocalSky's own origin.
        // An empty allowlist denied that to the page itself; (self) keeps
        // it closed to any cross-origin frame LocalSky might embed.
        .layer(SetResponseHeaderLayer::if_not_present(
            HeaderName::from_static("permissions-policy"),
            HeaderValue::from_static("geolocation=(self), camera=(), microphone=()"),
        ));

    // The auth API plus the enforcement middleware over the complete
    // router, so it sees pages, APIs and the static fallback. With no
    // history DB there is no identity store and login is unavailable,
    // but the STRUCTURAL protections (the Origin check and the privileged
    // route gate) still layer and FAIL CLOSED: only IP-vouched callers
    // reach privileged routes.
    let app = match auth_rt.clone() {
        Some(rt) => {
            let auth = api::auth::router(api::auth::AuthApiState {
                rt: rt.clone(),
                cfg_store: cfg_store.clone(),
            });
            mount_both(app, "/auth", auth).layer(axum::middleware::from_fn_with_state(
                rt,
                crate::auth::middleware::enforce,
            ))
        }
        None => {
            tracing::warn!(
                "no history DB; built-in login unavailable (mode stays disabled), but the Origin \
                 check + privileged-route gate still layer and FAIL CLOSED for anonymous callers"
            );
            let gate = Arc::new(crate::auth::NoStoreGate::new());
            gate.spawn_refresh(cfg_store.clone());
            app.layer(axum::middleware::from_fn_with_state(
                gate,
                crate::auth::middleware::enforce_no_store,
            ))
        }
    };

    // The public-demo read-only gate, outermost so it short-circuits
    // mutations and outbound probes before auth or any handler runs.
    let app = if storage.demo_mode {
        tracing::info!(
            "LOCALSKY_DEMO=1: demo read-only gate active (mutations + probes return 403)"
        );
        app.layer(axum::middleware::from_fn(
            crate::auth::demo_guard::block_when_demo,
        ))
    } else {
        app
    };

    let app = app.layer(axum::middleware::from_fn(
        crate::api::error_boundary::envelope,
    ));

    // gzip/brotli for what is made per request: pages and JSON. The files of
    // the app are compressed once, at the best setting, when the image is
    // built (`--precompress`), and pass through here untouched.
    // DefaultPredicate skips text/event-stream, images and tiny bodies.
    let app = app.layer(tower_http::compression::CompressionLayer::new());

    // mDNS announce so the HACS zeroconf step and LAN clients find this
    // instance. Config-gated (network.mdns_enabled, default on); skipped
    // in demo mode. The returned announcement starts only after TCP binds.
    let mdns_enabled = cfg.map(|c| c.network.mdns_enabled).unwrap_or(true);
    let announcement =
        (mdns_enabled && !storage.demo_mode).then(|| crate::mdns::Announcement::new(auth_rt));

    Ok(Served {
        app,
        addr,
        announcement,
        restart,
    })
}

/// Every page of the app, drawn by the server.
fn page_router(
    options: LeptosOptions,
    pages: PageStores,
    rows: RowStores,
    tiles: api::radar_tiles::RadarTilesAvailable,
) -> Router {
    let cfg_store = rows.config.clone();
    Router::new()
        .leptos_routes_with_context(
            &options,
            generate_route_list(App),
            {
                let cfg = cfg_store.clone();
                move || {
                    let cfg = cfg.load_blocking().map(Arc::new);
                    provide_context(tiles);
                    provide_context(crate::install_facts::InstallFacts::read(cfg.as_deref()));
                    if let Some(parts) = use_context::<Parts>() {
                        provide_context(first_frame(&pages, &parts, cfg.as_deref()));
                    }
                    provide_context(PageConfig(cfg));
                }
            },
            {
                let options = options.clone();
                move || shell(options.clone())
            },
        )
        .fallback(leptos_axum::file_and_error_handler(shell))
        .with_state(options)
        .layer(axum::middleware::from_fn_with_state(rows, with_rows))
        // An unconfigured install opens on the wizard: every page 302s to
        // /setup until the config file exists. APIs, docs, assets and the
        // wizard itself pass (see setup_gate::EXEMPT_PREFIXES).
        .layer(axum::middleware::from_fn_with_state(
            cfg_store,
            crate::setup_gate::redirect_unconfigured,
        ))
}

/// The values one page starts from. A page that has some must not be kept
/// anywhere: going back to it would show old readings as current.
fn first_frame(
    pages: &PageStores,
    parts: &Parts,
    cfg: Option<&crate::config::Config>,
) -> FirstFrame {
    let place = cfg.map(|c| (c.deployment.location.lat, c.deployment.location.lon));
    let center = api::location::resolve_map_center(place);
    let frame = pages.frame(parts, center.located.then_some((center.lat, center.lon)));
    if frame.live.is_some() {
        if let Some(response) = use_context::<leptos_axum::ResponseOptions>() {
            response.insert_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
    }
    frame
}

/// Prometheus exposition. Public (auth-exempt in the middleware).
async fn metrics_handler() -> impl axum::response::IntoResponse {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        crate::metrics::render(),
    )
}

/// Cache policy, path-aware. CONTENT-HASHED /pkg assets (the
/// LEPTOS_HASH_FILES output, a basename with 3+ dot segments) are
/// immutable BY NAME: a new deploy mints new URLs, so browsers may cache
/// them forever. A radar tile's route says itself how long its picture
/// holds, because only it knows whether the frame is observed. A `no-store`
/// stays, whoever said it: a page drawn with readings does (`first_frame`).
/// EVERYTHING ELSE (hashless assets, /docs, a page without readings) is
/// no-cache, forcing revalidation on every request; without it
/// mobile Chrome applies heuristic caching and serves stale bytes from a
/// previous deploy.
async fn cache_policy(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let immutable = req
        .uri()
        .path()
        .strip_prefix("/pkg/")
        .map(|f| f.split('.').count() >= 3)
        .unwrap_or(false);
    let radar_tile = req.uri().path().starts_with("/api/v1/radar/tiles/");
    let mut res = next.run(req).await;
    let own = res.headers().get(header::CACHE_CONTROL);
    if own.is_some_and(|own| radar_tile || own == "no-store") {
        return res;
    }
    let v = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(v));
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use tower::ServiceExt;

    #[tokio::test]
    async fn a_page_with_readings_is_never_stored() {
        let app = Router::new()
            .fallback(|| async { [(header::CACHE_CONTROL, "no-store")] })
            .layer(axum::middleware::from_fn(cache_policy));
        let req = axum::http::Request::get("/irrigation")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[tokio::test]
    async fn only_a_radar_tile_keeps_the_cache_time_its_route_gave() {
        async fn answered(path: &str) -> String {
            let app = Router::new()
                .fallback(|| async { [(header::CACHE_CONTROL, "private, max-age=7200")] })
                .layer(axum::middleware::from_fn(cache_policy));
            let req = axum::http::Request::get(path)
                .body(axum::body::Body::empty())
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            res.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .to_string()
        }
        assert_eq!(
            answered("/api/v1/radar/tiles/rainviewer/v2/radar/a/512/1/0/0/2/1_1.png").await,
            "private, max-age=7200"
        );
        assert_eq!(answered("/api/v1/radar/precip").await, "no-cache");
        assert_eq!(
            answered("/pkg/localsky.abc123.js").await,
            "public, max-age=31536000, immutable"
        );
    }

    mod page_rows {
        use super::*;
        use crate::auth::middleware::{AuthRequired, RequestIdentity};
        use crate::history::types::{DailyDecision, DailyZoneDecision};
        use crate::persistence::runs::{NewRun, RunsStore};
        use std::time::{Duration, Instant};

        type Db = Arc<tokio::sync::Mutex<rusqlite::Connection>>;

        /// An install with one run, one morning's decision, a gateway and a
        /// login in its config.
        struct Yard {
            app: Router,
            db: Db,
            folder: std::path::PathBuf,
        }

        impl Drop for Yard {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.folder);
            }
        }

        const RUN: &str = "kitchen garden";
        const REASON: &str = "The beds are still wet from the storm";
        const GATEWAY: &str = "Ecowitt gateway";

        /// These tests are about what the page holds, not how fast a loaded
        /// machine reads it, so the wait is long.
        async fn yard(name: &str, sign_in: bool, who: RequestIdentity) -> Yard {
            yard_within(std::time::Duration::from_secs(30), name, sign_in, who).await
        }

        async fn yard_within(
            wait: std::time::Duration,
            name: &str,
            sign_in: bool,
            who: RequestIdentity,
        ) -> Yard {
            let folder = std::env::temp_dir()
                .join(format!("localsky-page-rows-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            let config = folder.join("localsky.toml");
            let text = include_str!("../../tests/fixtures/real_shaped_config.toml");
            std::fs::write(&config, text.replace("REDACTED", "LEAK-device")).unwrap();

            let mut conn = rusqlite::Connection::open_in_memory().unwrap();
            crate::persistence::run_migrations(&mut conn).unwrap();
            let db: Db = Arc::new(tokio::sync::Mutex::new(conn));
            let runs = RunsStore::new(db.clone());
            let began = chrono::Utc::now().timestamp() - 86_400;
            let run = NewRun {
                session_id: None,
                zone_slug: RUN.replace(' ', "_"),
                start_epoch: began,
                source: "manual".into(),
                controller_id: "opensprinkler".into(),
                planned_duration_s: 600,
                skip_reason: None,
                et0_mm: None,
                etc_mm: None,
                cycle_index: None,
                cycle_count: None,
            };
            runs.insert_completed(run, began + 600, 600, None)
                .await
                .unwrap();
            let morning = DailyDecision {
                date_local: crate::timefmt::day_key_in_tz(began, "America/Chicago"),
                epoch: began,
                kind: "scheduled".into(),
                zones: vec![DailyZoneDecision {
                    zone: "beds".into(),
                    name: "Beds".into(),
                    reason: REASON.into(),
                    ..Default::default()
                }],
            };
            runs.daily().record(morning).await.unwrap();

            let pages = PageStores::sample();
            let rows = RowStores {
                irrigation: pages.irrigation.clone(),
                history: Some(db.clone()),
                devices: crate::devices::DeviceRegistry::new(),
                config: Arc::new(crate::config::FileConfigStore::new(config)),
                wait,
            };
            let options = LeptosOptions::builder().output_name("localsky").build();
            let tiles = api::radar_tiles::RadarTilesAvailable(false);
            Yard {
                app: page_router(options, pages, rows, tiles)
                    .layer(axum::Extension(AuthRequired(sign_in)))
                    .layer(axum::Extension(who)),
                db,
                folder,
            }
        }

        impl Yard {
            async fn forget(&self, table: &str) {
                let db = self.db.lock().await;
                db.execute(&format!("DELETE FROM {table}"), []).unwrap();
            }

            async fn page(&self, address: &str) -> String {
                let request = axum::http::Request::get(address)
                    .body(axum::body::Body::empty())
                    .unwrap();
                let answer = self.app.clone().oneshot(request).await.unwrap();
                assert_eq!(answer.status(), 200, "{address}");
                let body = axum::body::to_bytes(answer.into_body(), usize::MAX);
                String::from_utf8(body.await.unwrap().to_vec()).unwrap()
            }
        }

        /// With room on the stack: without optimization the whole tree of a
        /// page is drawn in large frames.
        fn on_a_server<F: std::future::Future<Output = ()> + Send + 'static>(work: F) {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(32 * 1024 * 1024)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async { tokio::spawn(work).await.unwrap() });
        }

        /// What each address opens with, as the reader sees it.
        const PAGES: [(&str, &str); 5] = [
            ("/history", RUN),
            // A view History does not have is the run log.
            ("/history?view=decisions", RUN),
            ("/history?view=daily", REASON),
            ("/settings/devices", GATEWAY),
            ("/settings?section=devices", GATEWAY),
        ];

        /// A row in the drawn page, not in the values sent along with it.
        fn drawn(page: &str, text: &str) -> bool {
            [
                format!("runlog-row__zone\">{text}<"),
                format!("<p>{text}</p>"),
                format!("device-row__name\">{text}<"),
            ]
            .iter()
            .any(|row| page.contains(row))
        }

        #[test]
        fn a_page_that_lists_rows_arrives_with_them() {
            on_a_server(async {
                let yard = yard("open", false, RequestIdentity::Anonymous).await;
                for (address, row) in PAGES {
                    let page = yard.page(address).await;
                    assert!(drawn(&page, row), "{address} shows {row}");
                    assert!(!page.contains("LEAK"), "{address} keeps its secrets");
                }
                // The config is in the page, so the check above means something.
                let devices = yard.page("/settings/devices").await;
                assert!(devices.contains(api::config::SECRET_REDACTED_SENTINEL));
                // Another view of Devices asks for its own data.
                let services = yard.page("/settings/devices?view=services").await;
                assert!(!services.contains(GATEWAY));
            });
        }

        #[test]
        fn a_visitor_who_has_to_sign_in_gets_no_row() {
            on_a_server(async {
                let yard = yard("signed-out", true, RequestIdentity::Anonymous).await;
                for (address, _) in PAGES {
                    let page = yard.page(address).await;
                    for text in [RUN, "kitchen_garden", REASON, GATEWAY, "ecowitt_gw"] {
                        assert!(!page.contains(text), "{address} has {text}");
                    }
                }
            });
        }

        #[test]
        fn a_home_without_records_opens_with_the_words_for_it() {
            on_a_server(async {
                const NOTHING: &str = "No watering recorded yet";
                let yard = yard("nothing", false, RequestIdentity::Anonymous).await;
                // A day without a run says nothing about the others.
                let empty_day = "/history?date=2020-01-01";
                assert!(!yard.page(empty_day).await.contains(NOTHING));
                // A morning that was decided is a record, also for the run log.
                yard.forget("runs").await;
                assert!(!yard.page("/history").await.contains(NOTHING));
                yard.forget("daily_irrigation").await;
                for address in ["/history", "/history?view=daily"] {
                    assert!(yard.page(address).await.contains(NOTHING), "{address}");
                }
            });
        }

        #[test]
        fn a_read_that_hangs_does_not_hold_the_page_back() {
            on_a_server(async {
                let yard =
                    yard_within(ROWS_LIMIT, "hangs", false, RequestIdentity::Anonymous).await;
                let held = yard.db.clone().lock_owned().await;
                for (address, row) in PAGES {
                    let asked = Instant::now();
                    let page = yard.page(address).await;
                    assert!(asked.elapsed() < Duration::from_secs(3), "{address}");
                    assert!(!page.contains(row), "{address} has {row}");
                }
                drop(held);
                // A page after it has its rows again; a loaded machine may
                // need more than one to stay within the limit.
                for _ in 0..20 {
                    if drawn(&yard.page("/history").await, RUN) {
                        return;
                    }
                }
                panic!("no page after it has its rows again");
            });
        }
    }
}
