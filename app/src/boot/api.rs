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
use crate::config_files::wizard::WizardStore;
use crate::first_frame::{FirstFrame, PageConfig, RadarTilesAvailable};
use crate::page_data::{with_rows, PageStores, RowStores, ROWS_LIMIT};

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
        crate::devices::ha_import::spawn(&stores.tasks, device_registry.clone(), 120);
    }

    // Built-in auth. The identity store shares the history SQLite; the
    // policy is hot-read from the config file every 10s, and an existing
    // config without an [auth] block deserializes to mode=disabled.
    let auth_rt = history.clone().map(|hc| {
        let store = crate::auth::AuthStore::new(hc);
        let rt = Arc::new(crate::auth::AuthRuntime::new(store));
        rt.spawn_refresh(&stores.tasks, cfg_store.clone());
        rt
    });

    // The backups LocalSky makes by itself: the same file as GET
    // /api/v1/backup, once a night unless the settings or the environment say
    // otherwise.
    let backups = crate::scheduler::backup::Backups::new(
        cfg_store.clone(),
        history.clone(),
        storage.history_path.clone().into(),
        config.retention.clone(),
        storage.demo_mode,
    );
    backups.spawn(&stores.tasks);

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
        running: crate::runtime::Running::of(cfg)
            .with_sources(sources.runner.clone())
            .with_controllers(control.controllers.clone())
            .with_scripts(control.scripts.clone()),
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
        tasks: Some(stores.tasks.clone()),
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
    let updates = crate::updates::Updates::new();
    let rows = RowStores {
        irrigation: stores.irrigation.clone(),
        history: storage.history.clone(),
        devices: device_registry.clone(),
        config: cfg_store.clone(),
        tuning: control.tuning.clone(),
        health: health.clone(),
        updates: updates.clone(),
        wait: ROWS_LIMIT,
    };
    let core = api::router(api::ApiState {
        tempest: stores.tempest.clone(),
        irrigation: stores.irrigation.clone(),
        forecast: stores.forecast.clone(),
        advisor,
        history: storage.history.clone(),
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

    if cfg.map(|c| c.updates.check_enabled).unwrap_or(false) {
        crate::updates::spawn(&stores.tasks, &updates, storage.upstream_cache());
    }

    // Radar tiles kept for every device of the install. Never on the demo:
    // the providers' terms allow a cache for one's own use, not a service.
    let radar_tiles = if storage.demo_mode {
        api::radar_tiles::RadarTiles::off()
    } else {
        api::radar_tiles::RadarTiles::open(&storage.data_dir, cfg_store.clone())
    };
    radar_tiles.spawn_tidy(&stores.tasks);

    // What pages are drawn from, and what their live stream goes on with.
    let pages = PageStores {
        weather: stores.tempest.clone(),
        irrigation: stores.irrigation.clone(),
        forecast: stores.forecast.clone(),
    };
    let live = api::live::router(pages.clone());

    let tiles = RadarTilesAvailable(radar_tiles.available());
    let app = page_router(leptos_options, pages, rows, tiles)
        .route("/metrics", metrics_route(stores.tasks.clone()))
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
        receivers: sources.runner.receivers(),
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
            })
            .merge(api::backup::automatic_router(backups)),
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
            gate.spawn_refresh(&stores.tasks, cfg_store.clone());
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
    let announcement = (mdns_enabled && !storage.demo_mode)
        .then(|| crate::mdns::Announcement::new(auth_rt, stores.tasks.clone()));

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
    tiles: RadarTilesAvailable,
) -> Router {
    let cfg_store = rows.config.clone();
    let start = {
        let cfg = cfg_store.clone();
        move || {
            // A file of the app comes by the fallback without them.
            let Some(parts) = use_context::<Parts>() else {
                return;
            };
            let cfg = cfg.load_blocking().map(Arc::new);
            provide_context(tiles);
            provide_context(crate::install_facts::InstallFacts::read(cfg.as_deref()));
            provide_context(first_frame(&pages, &parts, cfg.as_deref()));
            provide_context(PageConfig(cfg));
        }
    };
    Router::new()
        .leptos_routes_with_context(&options, generate_route_list(App), start.clone(), {
            let options = options.clone();
            move || shell(options.clone())
        })
        // The page for an address nobody has starts like any other.
        .fallback(leptos_axum::file_and_error_handler_with_context(
            start, shell,
        ))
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
    let center = crate::radar_catalog::center::resolve_map_center(place);
    let frame = pages.frame(parts, center.located.then_some((center.lat, center.lon)));
    if frame.live.is_some() {
        if let Some(response) = use_context::<leptos_axum::ResponseOptions>() {
            response.insert_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
    }
    frame
}

fn metrics_route(tasks: crate::tasks::Tasks) -> axum::routing::MethodRouter {
    get(metrics_handler).with_state(tasks)
}

/// Prometheus exposition. Anybody may read it; the background tasks have their
/// names only for a caller who sees the full health detail.
async fn metrics_handler(
    axum::extract::State(tasks): axum::extract::State<crate::tasks::Tasks>,
    req: axum::extract::Request,
) -> impl axum::response::IntoResponse {
    let tasks = tasks.report();
    let tasks = if api::health::sees_detail(req.extensions()) {
        crate::metrics::render_tasks(&tasks)
    } else {
        crate::metrics::render_task_totals(&tasks)
    };
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        crate::metrics::render() + tasks.as_str(),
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
    // Only a file that is there keeps for a year. A name this build no longer
    // has is a miss today and may be a file after the next update.
    let v = if immutable && res.status().is_success() {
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

    /// `/metrics` behind the sign-in check, as the app mounts it.
    #[tokio::test]
    async fn metrics_names_the_tasks_only_to_who_may_see_them() {
        use crate::auth::middleware::{enforce, AuthPolicy};
        async fn scrape(app: &Router, token: Option<&str>) -> String {
            let mut req = axum::http::Request::get("/metrics");
            if let Some(token) = token {
                req = req.header(header::AUTHORIZATION, format!("Bearer {token}"));
            }
            let req = req.body(axum::body::Body::empty()).unwrap();
            let answer = app.clone().oneshot(req).await.unwrap();
            assert_eq!(answer.status(), 200);
            let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
            String::from_utf8(body.unwrap().to_vec()).unwrap()
        }
        let tasks = crate::tasks::Tasks::new();
        let _beats = ["valve_reaper", "source:back_porch"]
            .map(|name| tasks.watch(name, crate::tasks::STALE_AFTER));
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut conn).unwrap();
        let store = crate::auth::AuthStore::new(Arc::new(tokio::sync::Mutex::new(conn)));
        let owner = store.create_user("owner", "a long password").await.unwrap();
        let token = store.create_api_token(owner, "scraper").await.unwrap();
        let auth = Arc::new(crate::auth::AuthRuntime::new(store));
        let app = Router::new()
            .route("/metrics", metrics_route(tasks))
            .layer(axum::middleware::from_fn_with_state(auth.clone(), enforce));
        // The age of a heartbeat is any number of seconds here.
        let has = |text: &str, line: &str| text.lines().any(|l| l.starts_with(line));
        let named = [
            "localsky_task_heartbeat_age_seconds{task=\"valve_reaper\"} ",
            "localsky_task_restarts_total{task=\"source:back_porch\"} 0",
        ];

        // Without a sign-in nothing is held back.
        let open = scrape(&app, None).await;
        assert!(named.iter().all(|line| has(&open, line)), "{open}");

        let required = AuthPolicy {
            required: true,
            session_ttl_days: 30,
            ..Default::default()
        };
        auth.policy.store(Arc::new(required));
        for token in [None, Some("lsk_wrong")] {
            let stranger = scrape(&app, token).await;
            for line in [
                "localsky_tasks{status=\"ok\"} 2",
                "localsky_tasks{status=\"restarting\"} 0",
                "localsky_tasks{status=\"stale\"} 0",
                "localsky_task_restarts_total 0",
            ] {
                assert!(has(&stranger, line), "{line} in {stranger}");
            }
            for name in ["valve_reaper", "back_porch", "heartbeat"] {
                assert!(!stranger.contains(name), "{name} in {stranger}");
            }
            assert!(has(&stranger, "# TYPE localsky_refresh_total counter"));
        }
        let signed_in = scrape(&app, Some(&token)).await;
        assert!(
            named.iter().all(|line| has(&signed_in, line)),
            "{signed_in}"
        );
        assert!(!signed_in.contains("localsky_tasks{"), "{signed_in}");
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

    #[tokio::test]
    async fn a_program_file_that_is_not_there_is_asked_for_again() {
        let app = Router::new()
            .fallback(|| async { axum::http::StatusCode::NOT_FOUND })
            .layer(axum::middleware::from_fn(cache_policy));
        let req = axum::http::Request::get("/pkg/split_other_page.abc123.wasm")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.headers()[header::CACHE_CONTROL], "no-cache");
    }

    mod page_rows {
        use super::*;
        use crate::auth::middleware::{AuthRequired, RequestIdentity};
        use crate::history::types::{DailyDecision, DailyZoneDecision};
        use crate::persistence::runs::{NewRun, RunsStore};
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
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
        /// Today's outcome, once the record of today is there.
        const TODAY: &str = "No watering yet";
        const RULE: &str = "Hold off in the wind";
        const DECIDED: &str = "The pump house is being painted";
        /// The sources its config has switched on.
        const SOURCES: &str = "5 sources";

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
            let rule = format!(
                r#"rules = [{{ id = "windy", name = "{RULE}", action = "skip", condition = {{ compare = {{ metric = "wind_now_mph", op = "gt", value = 12.0 }} }} }}]"#
            );
            let text = text
                .replace("REDACTED", "LEAK-device")
                .replace("[conditions]\nrules = []", &format!("[conditions]\n{rule}"));
            assert!(text.contains(RULE), "the config has a rule");
            std::fs::write(&config, text).unwrap();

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
                ..Default::default()
            };
            runs.daily().record(morning).await.unwrap();
            let decided = crate::persistence::verdict_history::NewVerdict {
                epoch: began,
                date_local: crate::timefmt::day_key_in_tz(began, "America/Chicago"),
                verdict: "skip".into(),
                reason: DECIDED.into(),
                inputs_json: "{}".into(),
            };
            crate::persistence::VerdictHistoryStore::new(db.clone())
                .insert(decided)
                .await
                .unwrap();

            let pages = PageStores::sample();
            let config = Arc::new(crate::config_files::FileConfigStore::new(config));
            let rows = RowStores {
                irrigation: pages.irrigation.clone(),
                history: Some(db.clone().into()),
                devices: crate::devices::DeviceRegistry::new(),
                config: config.clone(),
                tuning: None,
                health: api::health::HealthState {
                    started: api::health::Started::now(),
                    config_store: Some(config),
                    sensor_history: None,
                    tempest_store: None,
                    forecast_store: None,
                    irrigation_store: None,
                    source_last_seen: None,
                    source_reachable: None,
                    active_runs: None,
                    tasks: None,
                },
                updates: crate::updates::Updates::new(),
                wait,
            };
            let options = LeptosOptions::builder().output_name("localsky").build();
            let tiles = RadarTilesAvailable(false);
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
                self.answer(address, 200).await
            }

            async fn answer(&self, address: &str, status: u16) -> String {
                let request = axum::http::Request::get(address)
                    .body(axum::body::Body::empty())
                    .unwrap();
                let answer = self.app.clone().oneshot(request).await.unwrap();
                assert_eq!(answer.status(), status, "{address}");
                let body = axum::body::to_bytes(answer.into_body(), usize::MAX);
                String::from_utf8(body.await.unwrap().to_vec()).unwrap()
            }
        }

        /// Room on the stack: without optimization the whole tree of a page is
        /// drawn in large frames.
        const STACK: usize = 32 * 1024 * 1024;

        fn server() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_stack_size(STACK)
                .enable_all()
                .build()
                .unwrap()
        }

        fn on_a_server<F: Future<Output = ()> + Send + 'static>(work: F) {
            server().block_on(async { tokio::spawn(work).await.unwrap() });
        }

        /// What each address opens with, as the reader sees it.
        const PAGES: [(&str, &str); 7] = [
            ("/history", RUN),
            // A view History does not have is the run log.
            ("/history?view=decisions", RUN),
            ("/history?view=daily", REASON),
            ("/settings/devices", GATEWAY),
            ("/settings?section=devices", GATEWAY),
            ("/irrigation", TODAY),
            ("/rules?tab=decisions", DECIDED),
        ];

        /// The pages that need no database for it.
        const FROM_THE_CONFIG: [(&str, &str); 2] = [("/rules", RULE), ("/about", SOURCES)];

        /// A row in the drawn page, not in the values sent along with it.
        fn drawn(page: &str, text: &str) -> bool {
            [
                format!("runlog-row__zone\">{text}<"),
                format!("<p>{text}</p>"),
                format!("device-row__name\">{text}<"),
                format!("next-run-headline\">{text}<"),
                format!("rulelab-history__reason\">{text}<"),
                format!("cond-row__name\">{text}<"),
                format!("<dd>{text}<"),
            ]
            .iter()
            .any(|row| page.contains(row))
        }

        #[test]
        fn a_page_that_lists_rows_arrives_with_them() {
            on_a_server(async {
                let yard = yard("open", false, RequestIdentity::Anonymous).await;
                for (address, row) in PAGES.into_iter().chain(FROM_THE_CONFIG) {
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
        fn a_page_that_is_not_there_starts_like_any_other() {
            on_a_server(async {
                let yard = yard("lost", false, RequestIdentity::Anonymous).await;
                // Without a route; a zone and a step that are not there; the page
                // of the shared parts, which this build has.
                for address in ["/no-such-page", "/zones/nowhere", "/setup/nowhere"] {
                    let page = yard.answer(address, 404).await;
                    assert!(page.contains("Page not found"), "{address}");
                    assert!(page.contains("America/Chicago"), "it has the readings");
                }
                for address in ["/zones/beds", "/setup/zones", "/parts"] {
                    assert!(!yard.page(address).await.contains("Page not found"));
                }
            });
        }

        /// After every pause the server may go on with a page on another thread,
        /// where the page's values are not at hand by themselves.
        #[test]
        fn a_page_may_change_its_thread_at_every_step() {
            let server = server();
            let yard = yard("moved", false, RequestIdentity::Anonymous);
            let yard = server.block_on(async { tokio::spawn(yard).await.unwrap() });
            let yard = Arc::new(yard);
            let pages = PAGES.map(|(address, _)| address);
            let others = [
                "/",
                "/zones",
                "/zones/beds",
                "/rules",
                "/about",
                "/setup/zones",
            ];
            for address in pages.into_iter().chain(others) {
                let yard = yard.clone();
                let page = step_by_step(&server, async move { yard.page(address).await });
                assert!(page.contains("</html>"), "{address} is whole");
                if address == "/zones/beds" {
                    assert!(page.contains("<title>Beds · Zones · LocalSky</title>"));
                }
            }
        }

        /// Runs `work`, each step of it on a thread that has done nothing before.
        fn step_by_step<T: Send + 'static>(
            server: &tokio::runtime::Runtime,
            work: impl Future<Output = T> + Send + 'static,
        ) -> T {
            let mut work = Box::pin(work);
            loop {
                let server = server.handle().clone();
                let step = std::thread::Builder::new()
                    .stack_size(STACK)
                    .spawn(move || {
                        let _inside = server.enter();
                        let step = work.as_mut().poll(&mut Context::from_waker(Waker::noop()));
                        (work, step)
                    })
                    .unwrap();
                let (rest, step) = step.join().unwrap();
                if let Poll::Ready(done) = step {
                    return done;
                }
                work = rest;
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        #[test]
        fn a_visitor_who_has_to_sign_in_gets_no_row() {
            on_a_server(async {
                let yard = yard("signed-out", true, RequestIdentity::Anonymous).await;
                for (address, _) in PAGES.into_iter().chain(FROM_THE_CONFIG) {
                    let page = yard.page(address).await;
                    for text in [
                        RUN,
                        "kitchen_garden",
                        REASON,
                        GATEWAY,
                        "ecowitt_gw",
                        RULE,
                        DECIDED,
                        SOURCES,
                    ] {
                        assert!(!page.contains(text), "{address} has {text}");
                    }
                }
                // Nor whether a zone is there.
                let nowhere = yard.page("/zones/nowhere").await;
                assert!(!nowhere.contains("Page not found"));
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
                // The verdicts of an older version stand in for daily records.
                yard.forget("daily_irrigation").await;
                yard.forget("verdict_history").await;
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
