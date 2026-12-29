// Open-Meteo refresher. Fetches a 7-day daily + 48-hour hourly
// forecast every 30 minutes from the no-auth public API and pushes
// the parsed snapshot into ForecastStore.
//
// Coordinates resolve per refresh tick, in priority order:
//   1. deployment.location from the live config store (so a wizard
//      location change applies on the next tick, no restart),
//   2. the boot-config coordinates passed by main.rs,
//   3. WEATHER_APP_LAT / WEATHER_APP_LON env vars (legacy v0.1 path,
//      both must be set and parse).
// An UNLOCATED install resolves to None and fetches NOTHING: the old
// last-ditch 40.0/-75.0 default fetched a real Delaware Valley forecast
// every 30 minutes and presented it as local data (dashboard, HA
// sensors, and the Eastern wall clock via timezone=auto), the same
// impersonation the radar map fix removed. The forecast snapshot stays
// empty and the dashboard shows its no-forecast state until a location
// is configured. (0, 0) config coordinates are treated as "never set"
// so a blank config cannot point the forecast at Null Island.
// Timezone is auto-detected by Open-Meteo from the coordinates so
// daily windows match the user's local clock.

use crate::config::schema::{Config, SourceKind};
use crate::config_files::FileConfigStore;
use crate::forecast::model_catalog::DEFAULT_MODEL;
use crate::forecast::snapshot::{DailyEntry, ForecastSnapshot, HourlyEntry};
use crate::measure::{Depth, Distance, Speed, Temp};
use crate::ports::config_store::ConfigStore;
use crate::ports::weather_source::{SourceEvent, WeatherField};
use crate::tasks::Tasks;
use anyhow::{Context, Result};
use chrono::Utc;
use reqwest::Client;
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;

pub(crate) const REFRESH_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// Poll cadence while UNLOCATED. An unlocated tick makes zero network
/// calls (it only re-reads the local config file), so a short sleep costs
/// nothing upstream and bounds the wizard-saves-location -> first-forecast
/// latency to seconds instead of a full REFRESH_INTERVAL.
const UNLOCATED_POLL: Duration = Duration::from_secs(15);
/// Backoff ceiling for upstream failures. 16 doublings of the base
/// interval would overshoot the refresh cadence; cap at 30 minutes so
/// the refresher never sleeps longer than the happy-path interval.
const BACKOFF_MAX: Duration = Duration::from_secs(30 * 60);

/// Spawn the Open-Meteo refresher loop. It is now a bus FORECAST source like
/// any other: instead of writing the ForecastStore directly it emits
/// `SourceEvent::Forecast` (+ `Reachability`) on `bus`, and the `forecast_bridge`
/// arbitrates it against any other configured forecast source by priority.
/// `source_id` is the Open-Meteo source entry's id (or the default). `boot_coords`
/// is the wizard-configured deployment.location at boot (None on fresh installs);
/// `cfg_store` is the live config handle re-read each tick so location edits
/// apply without a restart.
pub fn spawn_forecast_refresher(
    tasks: &Tasks,
    bus: broadcast::Sender<SourceEvent>,
    source_id: String,
    boot_coords: Option<(f64, f64)>,
    cfg_store: Option<Arc<FileConfigStore>>,
) {
    let own = (bus, source_id, boot_coords, cfg_store);
    let stale_after = REFRESH_INTERVAL * 2;
    tasks.supervise("open_meteo", stale_after, own, |beat, own| async move {
        let (bus, source_id, boot_coords, cfg_store) = own;
        // Last successful snapshot, so a failure can re-emit it flagged
        // unreachable (preserving the old store-prev-with-source_reachable=false
        // behavior) without wiping the forecast.
        let mut last_good: Option<ForecastSnapshot> = None;
        // A separate connect budget so a dead host (like the 2026-07
        // single-IP outage) fails fast and the ladder reaches a live
        // mirror within one refresh tick instead of burning the whole
        // 10s request budget per host on TCP timeouts.
        let client = crate::net::client_opts(
            Duration::from_secs(10),
            Some(Duration::from_secs(4)),
            "localsky/forecast",
        );

        // Circuit-breaker state: count consecutive failures, double the
        // sleep on each, and emit one degraded-mode / recovered log per
        // state transition rather than per failure.
        let mut consecutive_failures: u32 = 0;
        let mut degraded: bool = false;
        // One log per unlocated stretch, not one per tick.
        let mut unlocated_logged = false;

        loop {
            beat.mark();
            let Some((lat, lon)) = resolve_coords(cfg_store.as_deref(), boot_coords).await else {
                // Unlocated install: fetch nothing, emit nothing. The empty
                // forecast snapshot keeps the UI in its honest no-forecast
                // state instead of a real city's weather.
                if !unlocated_logged {
                    tracing::info!(
                        "no location configured; forecast fetching paused until one is set"
                    );
                    unlocated_logged = true;
                }
                tokio::time::sleep(UNLOCATED_POLL).await;
                continue;
            };
            unlocated_logged = false;
            let model = resolve_model(cfg_store.as_deref()).await;
            let endpoint = resolve_endpoint(cfg_store.as_deref()).await;
            let past_days = resolve_past_days(cfg_store.as_deref()).await;
            let sleep_for = match crate::metrics::observe_fetch(
                &source_id,
                refresh_once(&client, lat, lon, &model, endpoint.as_deref(), past_days),
            )
            .await
            {
                Ok((snap, current)) => {
                    crate::sources::poll::report_diagnostic(&bus, &source_id, None);
                    let at = snap.last_refresh_epoch;
                    last_good = Some(snap.clone());
                    let _ = bus.send(SourceEvent::Forecast {
                        source_id: source_id.clone(),
                        snapshot: snap,
                        at_epoch: at,
                    });
                    // LIVE current conditions: emit the parsed `current` block as
                    // an Observation on the SAME bus. The snapshot bridge routes
                    // it to TempestStore::apply_source_fields; Open-Meteo's id is
                    // absent from the live_current map, so it fills as a
                    // forecast-derived (live_current=false) low-priority source
                    // that a LAN station outranks by default, yet a per-field
                    // override (e.g. WIND = open_meteo) can pin. Forecast path is
                    // unchanged whether or not a current block is present.
                    if let Some((fields, cur_at)) = current {
                        let _ = bus.send(SourceEvent::Observation {
                            source_id: source_id.clone(),
                            fields,
                            at_epoch: cur_at,
                        });
                    }
                    if degraded {
                        tracing::info!(consecutive_failures, "forecast source recovered");
                        let _ = bus.send(SourceEvent::Reachability {
                            source_id: source_id.clone(),
                            reachable: true,
                        });
                        degraded = false;
                    }
                    consecutive_failures = 0;
                    REFRESH_INTERVAL
                }
                Err(e) => {
                    let failure =
                        crate::diagnostics::from_anyhow(&e, "Open-Meteo forecast refresh");
                    crate::sources::poll::report_diagnostic(
                        &bus,
                        &source_id,
                        Some(failure.clone()),
                    );
                    consecutive_failures = consecutive_failures.saturating_add(1);
                    // Re-emit the last good forecast flagged unreachable so the UI
                    // shows the stale forecast + a degraded badge (the bridge
                    // accepts it as the same owner refreshing itself).
                    if let Some(prev) = last_good.clone() {
                        let at = prev.last_refresh_epoch;
                        let mut prev = prev;
                        prev.source_reachable = false;
                        let _ = bus.send(SourceEvent::Forecast {
                            source_id: source_id.clone(),
                            snapshot: prev,
                            at_epoch: at,
                        });
                    }
                    let _ = bus.send(SourceEvent::Reachability {
                        source_id: source_id.clone(),
                        reachable: false,
                    });
                    if !degraded {
                        tracing::warn!(
                            error = %failure,
                            "forecast source unreachable; entering degraded mode"
                        );
                        degraded = true;
                    } else {
                        tracing::debug!(
                            consecutive_failures,
                            error = %failure,
                            "forecast still unreachable"
                        );
                    }
                    backoff(consecutive_failures)
                }
            };
            tokio::time::sleep(sleep_for).await;
        }
    });
}

/// Resolve forecast coordinates for one refresh tick. Live config wins
/// (wizard changes apply without restart), then the boot-config coords.
/// `None` = unlocated install: the caller skips the upstream fetch
/// entirely rather than impersonating a default city. (0, 0) means
/// "location never set" and falls through. The environment is not
/// consulted: an env-described install had its config written at boot.
async fn resolve_coords(
    cfg_store: Option<&FileConfigStore>,
    boot_coords: Option<(f64, f64)>,
) -> Option<(f64, f64)> {
    if let Some(store) = cfg_store {
        if let Ok(cfg) = store.load().await {
            let (lat, lon) = (cfg.deployment.location.lat, cfg.deployment.location.lon);
            if lat != 0.0 || lon != 0.0 {
                return Some((lat, lon));
            }
        }
    }
    if let Some((lat, lon)) = boot_coords {
        if lat != 0.0 || lon != 0.0 {
            return Some((lat, lon));
        }
    }
    None
}

/// Resolve the Open-Meteo model for one refresh tick, live-config
/// first (a model change in settings applies on the next tick, no
/// restart, same contract as resolve_coords).
async fn resolve_model(cfg_store: Option<&FileConfigStore>) -> String {
    if let Some(store) = cfg_store {
        if let Ok(cfg) = store.load().await {
            return configured_open_meteo_model(&cfg);
        }
    }
    DEFAULT_MODEL.to_string()
}

/// The configured self-hosted Open-Meteo endpoint for one refresh tick
/// (None = hosted ladder only). Live config wins, same pattern as
/// resolve_model, so pointing at a self-hosted instance applies on the
/// next tick with no restart.
async fn resolve_endpoint(cfg_store: Option<&FileConfigStore>) -> Option<String> {
    if let Some(store) = cfg_store {
        if let Ok(cfg) = store.load().await {
            return configured_open_meteo_endpoint(&cfg);
        }
    }
    None
}

/// The configured Open-Meteo self-hosted base URL: the first open_meteo
/// source entry's `endpoint`. None when unset (hosted service).
pub fn configured_open_meteo_endpoint(cfg: &Config) -> Option<String> {
    cfg.sources.iter().find_map(|s| match &s.source {
        SourceKind::OpenMeteo(c) => c.endpoint.clone(),
        _ => None,
    })
}

/// The configured Open-Meteo model: the first open_meteo source entry's
/// `model`, defaulting to best_match when none is configured. Enabled
/// state is deliberately ignored: the refresher runs unconditionally
/// today regardless of the source flag, and the model should travel
/// with the entry the operator edited. Shared with the /radar/windgrid
/// handler so both fetches pin the same model.
pub fn configured_open_meteo_model(cfg: &Config) -> String {
    cfg.sources
        .iter()
        .find_map(|s| match &s.source {
            SourceKind::OpenMeteo(c) => Some(c.model.clone()),
            _ => None,
        })
        .unwrap_or_else(|| DEFAULT_MODEL.to_string())
}

/// Exponential backoff with jitter, capped at BACKOFF_MAX. base = 30s,
/// doubling each consecutive failure (60s, 120s, 240s, ...).
pub(crate) fn backoff(n: u32) -> Duration {
    let base = 30u64;
    let mult = 1u64.checked_shl(n.min(16)).unwrap_or(u64::MAX);
    let secs = base.saturating_mul(mult).min(BACKOFF_MAX.as_secs());
    // Lightweight jitter so a fleet of restarting LocalSkys doesn't
    // synchronize their retries at upstream.
    let jitter = (secs / 10).max(1);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let off = nanos % (2 * jitter + 1);
    Duration::from_secs(secs.saturating_sub(jitter).saturating_add(off))
}

/// Default number of past days to fetch alongside the 7-day forecast
/// (the model-archive rung of the observed-rain ladder + the
/// days-since-rain backstop). `OpenMeteoConfig.past_days` overrides it
/// (clamped 1..=7); the date-anchored daily split handles any count.
const DEFAULT_PAST_DAYS: u32 = 3;

/// Clamp a configured past-day count to the band the ladder supports.
fn clamp_past_days(v: u32) -> u32 {
    v.clamp(1, 7)
}

/// Resolve the configured Open-Meteo past-day count for one refresh
/// tick, live-config first (same contract as resolve_model).
async fn resolve_past_days(cfg_store: Option<&FileConfigStore>) -> u32 {
    if let Some(store) = cfg_store {
        if let Ok(cfg) = store.load().await {
            if let Some(v) = cfg.sources.iter().find_map(|s| match &s.source {
                SourceKind::OpenMeteo(c) => Some(c.past_days),
                _ => None,
            }) {
                return clamp_past_days(v);
            }
        }
    }
    DEFAULT_PAST_DAYS
}

/// Open-Meteo endpoint ladder, tried in order per refresh. The primary
/// is a SINGLE A record (verified 2026-07-03 during a >24h outage of
/// 188.40.99.226: no DNS failover exists upstream), but Open-Meteo runs
/// its other products on separate servers, and two of them serve the
/// standard /v1/forecast route with the complete production payload
/// (current block, 48h hourly incl. precipitation_probability, past +
/// future daily): the historical-forecast archive and the previous-runs
/// service, both backed by the same live model runs. Both were verified
/// byte-compatible with the primary's response shape on 2026-07-03.
/// Order matters: the primary stays first so normal operation is
/// unchanged; mirrors only serve when it is down.
const FORECAST_BASES: [&str; 3] = [
    "https://api.open-meteo.com",
    "https://historical-forecast-api.open-meteo.com",
    "https://previous-runs-api.open-meteo.com",
];

/// Build the forecast URL against one host of the ladder. `&models=` is
/// appended ONLY for a non-default model so the best_match URL stays
/// byte-identical to the pre-model-selection one (same upstream
/// behavior, same cache keys).
fn forecast_url(base: &str, lat: f64, lon: f64, model: &str, past_days: u32) -> String {
    let past_days = clamp_past_days(past_days);
    let mut url = format!(
        "{base}/v1/forecast?\
         latitude={lat}&longitude={lon}&\
         current=temperature_2m,relative_humidity_2m,dew_point_2m,apparent_temperature,wind_speed_10m,wind_gusts_10m,wind_direction_10m,surface_pressure,precipitation,precipitation_probability,weather_code,cloud_cover,shortwave_radiation,uv_index,visibility&\
         daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,precipitation_probability_max,wind_speed_10m_max,wind_gusts_10m_max,uv_index_max,et0_fao_evapotranspiration,sunrise,sunset,precipitation_hours,rain_sum,showers_sum,snowfall_sum,sunshine_duration,apparent_temperature_max,cape_max,shortwave_radiation_sum&\
         hourly=weather_code,temperature_2m,apparent_temperature,precipitation,precipitation_probability,wind_speed_10m,wind_direction_10m,relative_humidity_2m,cloud_cover,et0_fao_evapotranspiration,vapour_pressure_deficit,soil_moisture_3_to_9cm,soil_moisture_9_to_27cm,soil_temperature_6cm,wind_gusts_10m,snowfall,snow_depth,freezing_level_height,visibility,pressure_msl,wet_bulb_temperature_2m&\
         temperature_unit=fahrenheit&\
         wind_speed_unit=mph&\
         precipitation_unit=inch&\
         past_days={past_days}&\
         forecast_days=7&\
         forecast_hours=48&\
         timezone=auto&\
         timeformat=unixtime"
    );
    if model != DEFAULT_MODEL {
        url.push_str("&models=");
        url.push_str(model);
    }
    url
}

/// Fetch + parse one Open-Meteo response into the forecast snapshot AND the
/// optional LIVE current-conditions scalars (`current=` block). Both come from
/// the SAME single HTTP request, mirroring how the WeatherSource adapters
/// (NWS/OpenWeather) emit a Forecast and an Observation from one fetch.
///
/// Walks the endpoint ladder: primary first, then the verified mirrors.
/// A response served by a mirror is labeled "Open-Meteo (mirror)" so the
/// UI provenance stays honest about where the data came from. Only the
/// LAST host's error surfaces (by then every host has failed).
pub(crate) async fn refresh_once(
    client: &Client,
    lat: f64,
    lon: f64,
    model: &str,
    custom_endpoint: Option<&str>,
    past_days: u32,
) -> Result<(ForecastSnapshot, Option<(Vec<(WeatherField, f64)>, i64)>)> {
    let mut failures = Vec::new();
    // A configured self-hosted instance leads the ladder; the hosted service
    // and its mirrors stay behind it as automatic fallback, so a down
    // self-hosted box degrades to hosted instead of a dead forecast. Normalize
    // the operator value: trim() (a pasted URL may carry whitespace), strip
    // trailing slashes, and require an http(s) scheme; a malformed value is
    // dropped (with a warn) so the ladder falls straight through to the hosted
    // service instead of building a broken URL that fails every rung.
    let custom = custom_endpoint
        .map(|e| e.trim().trim_end_matches('/').to_string())
        .filter(|e| !e.is_empty());
    let custom = match custom {
        Some(e) if e.starts_with("http://") || e.starts_with("https://") => Some(e),
        Some(_) => {
            tracing::warn!("self-hosted open-meteo endpoint is not an http(s) URL; ignoring it");
            None
        }
        None => None,
    };
    let bases: Vec<(String, &'static str)> = custom
        .iter()
        .map(|e| (e.clone(), "self-hosted"))
        .chain(
            FORECAST_BASES
                .iter()
                .enumerate()
                .map(|(i, b)| (b.to_string(), if i == 0 { "primary" } else { "mirror" })),
        )
        .collect();
    for (i, (base, tier)) in bases.iter().enumerate() {
        let host = base.as_str();
        let url = forecast_url(host, lat, lon, model, past_days);
        match fetch_forecast_raw(client, tier, host, &url).await {
            Ok(resp) => {
                let current = resp.current_fields();
                let mut snap = resp.into_snapshot();
                // An endpoint that answers 200 with empty arrays (a self-hosted
                // instance whose model data has not synced, say) must NOT
                // short-circuit the ladder: treat empty as a soft failure and
                // fall through to the next rung so a working provider still wins.
                if snap.daily.is_empty() && snap.hourly.is_empty() {
                    if i + 1 < bases.len() {
                        tracing::debug!(tier, "endpoint returned an empty forecast; trying next");
                    }
                    failures.push(
                        crate::failure::Failure::new(
                            crate::failure::FailureCode::MissingField,
                            "Open-Meteo forecast response",
                        )
                        .with_field("daily/hourly")
                        .with_item(i)
                        .with_resource(tier),
                    );
                    continue;
                }
                if i > 0 {
                    tracing::info!(
                        tier,
                        recovered = true,
                        attempts = i + 1,
                        "earlier forecast endpoint down; fallback answered"
                    );
                }
                match *tier {
                    "self-hosted" => {
                        snap.source_label = "Open-Meteo (self-hosted)".to_string();
                    }
                    "mirror" => {
                        snap.source_label = "Open-Meteo (mirror)".to_string();
                    }
                    _ => {}
                }
                return Ok((snap, current));
            }
            Err(e) => {
                let failure = crate::diagnostics::from_anyhow(&e, "Open-Meteo fetch forecast")
                    .with_item(i)
                    .with_resource(tier);
                tracing::debug!(error = %failure, "forecast endpoint failed");
                failures.push(failure);
            }
        }
    }
    Err(crate::failure::Failure::attempts("Open-Meteo forecast endpoint fallback", failures).into())
}

/// Fetch + decode one forecast endpoint into `Raw`. The self-hosted rung is an
/// OPERATOR-SUPPLIED URL, so it goes through the SSRF-hardened path
/// (`net::safe_fetch`: resolve-once IP pin defeating DNS rebinding, redirects
/// disabled, loopback/link-local/metadata targets rejected, response body
/// capped) exactly like every other operator-configurable fetch in the
/// codebase (Rain Bird, REST poll, HTTP webhook). The hosted hosts are
/// hardcoded public constants, not operator-controlled, so they keep the
/// shared fast-failover client (4s connect timeout), matching the windgrid
/// fetcher, which also hits `api.open-meteo.com` with a plain client.
async fn fetch_forecast_raw(shared: &Client, tier: &str, base: &str, url: &str) -> Result<Raw> {
    if tier == "self-hosted" {
        let (client, _pinned) =
            crate::net::safe_fetch::build_safe_client(base, Duration::from_secs(10))
                .await
                .map_err(|e| {
                    crate::net::source_failure::from_safe(
                        &e,
                        "Open-Meteo initialize self-hosted request",
                    )
                })?;
        // `url` shares `base`'s host, so the resolve() pin built for `base`
        // applies to this request; the query path is our own, not attacker data.
        let resp = client
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET self-hosted open-meteo ({base})"))?
            .error_for_status()
            .with_context(|| format!("self-hosted open-meteo non-2xx ({base})"))?;
        crate::net::safe_fetch::read_json_capped::<Raw>(resp)
            .await
            .map_err(|e| {
                crate::net::source_failure::from_safe(&e, "Open-Meteo decode self-hosted response")
                    .into()
            })
    } else {
        shared
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET open-meteo forecast ({base})"))?
            .error_for_status()
            .with_context(|| format!("open-meteo non-2xx ({base})"))?
            .json::<Raw>()
            .await
            .with_context(|| format!("decode open-meteo json ({base})"))
    }
}

// Open-Meteo response shape: parallel arrays per series.

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    timezone: String,
    #[serde(default)]
    daily: RawDaily,
    #[serde(default)]
    hourly: RawHourly,
    /// LIVE current-conditions block (`current=`). Absent on older cached
    /// responses or if Open-Meteo ever drops the parameter, so it is optional:
    /// no `current` block simply means no live scalars this tick (the forecast
    /// path is unaffected).
    #[serde(default)]
    current: Option<RawCurrent>,
    /// The units Open-Meteo echoes for the `current` block. We request
    /// fahrenheit / mph / inch, but we HONOR whatever the response declares so a
    /// future unit drift can't silently feed (e.g.) Celsius into a Fahrenheit
    /// field. Absent -> assume the requested imperial units.
    #[serde(default)]
    current_units: Option<RawCurrentUnits>,
}

/// Open-Meteo `current` block: one scalar per requested variable, stamped with
/// the observation `time` (epoch, `timeformat=unixtime`). Every reading is
/// optional so a partial block still yields the fields that ARE present.
#[derive(Deserialize)]
struct RawCurrent {
    /// Observation time (epoch seconds). 0/absent -> fall back to "now" at emit.
    #[serde(default)]
    time: i64,
    /// The accumulation interval (seconds) the `current` block covers. Open-Meteo
    /// echoes this alongside `time`; `precipitation` is the total accumulated over
    /// THIS interval (typically 900s = 15 min), NOT a per-hour rate. We use it to
    /// normalize precipitation to in/hr (see current_fields). Absent/0 -> assume
    /// the legacy hourly bucket (treat the value as already in/hr).
    #[serde(default)]
    interval: i64,
    #[serde(default)]
    temperature_2m: Option<f64>,
    #[serde(default)]
    relative_humidity_2m: Option<f64>,
    /// Dew point at 2m. Requested in fahrenheit (we honor the echoed unit and
    /// convert C->F exactly like temperature_2m). Gives cloud-only deployments a
    /// real dew point so the comfort/feels-like context isn't blank when no LAN
    /// station owns DewPointF.
    #[serde(default)]
    dew_point_2m: Option<f64>,
    #[serde(default)]
    apparent_temperature: Option<f64>,
    #[serde(default)]
    wind_speed_10m: Option<f64>,
    #[serde(default)]
    wind_gusts_10m: Option<f64>,
    #[serde(default)]
    wind_direction_10m: Option<f64>,
    #[serde(default)]
    surface_pressure: Option<f64>,
    #[serde(default)]
    precipitation: Option<f64>,
    /// Current-hour precipitation probability (percent, 0-100). Open-Meteo emits
    /// this in the current block as the chance of precip for the current hour;
    /// surfaced as Pop so the picker can pin "current Pop -> Open-Meteo".
    #[serde(default)]
    precipitation_probability: Option<f64>,
    #[serde(default)]
    cloud_cover: Option<f64>,
    /// Current visibility, feet under the imperial request.
    #[serde(default)]
    visibility: Option<f64>,
    /// Shortwave (global horizontal) solar radiation, W/m². Gives cloud-only
    /// deployments a real solar reading (the hero condition + Solar panel), since
    /// no LAN station owns solar_w_m2 in that case.
    #[serde(default)]
    shortwave_radiation: Option<f64>,
    /// Current UV index (unitless). Open-Meteo supports `uv_index` in the current
    /// block; surfaced for cloud-only deployments.
    #[serde(default)]
    uv_index: Option<f64>,
}

/// The unit strings Open-Meteo echoes for the `current` block (e.g.
/// `temperature_2m: "°F"`, `wind_speed_10m: "mph"`, `surface_pressure: "hPa"`).
/// We request imperial, but reading these lets us convert if the server ever
/// hands back metric. Only the units that need a possible conversion are read.
#[derive(Deserialize)]
struct RawCurrentUnits {
    #[serde(default)]
    temperature_2m: Option<String>,
    #[serde(default)]
    dew_point_2m: Option<String>,
    #[serde(default)]
    wind_speed_10m: Option<String>,
    #[serde(default)]
    wind_gusts_10m: Option<String>,
    #[serde(default)]
    surface_pressure: Option<String>,
    #[serde(default)]
    precipitation: Option<String>,
}

#[derive(Default, Deserialize)]
struct RawDaily {
    // timeformat=unixtime: true epochs (local-day-start instants), so no
    // client-side timezone math and no DST edge cases.
    time: Vec<i64>,
    weather_code: Vec<u32>,
    #[serde(default)]
    temperature_2m_max: Vec<Option<f64>>,
    #[serde(default)]
    temperature_2m_min: Vec<Option<f64>>,
    #[serde(default)]
    precipitation_sum: Vec<Option<f64>>,
    precipitation_probability_max: Vec<Option<u32>>,
    #[serde(default)]
    wind_speed_10m_max: Vec<Option<f64>>,
    /// Daily peak gust (mph); runs well above sustained wind_speed_10m_max and
    /// is the signal the high-wind alert uses (the Tempest under-reads gusts).
    wind_gusts_10m_max: Vec<f64>,
    uv_index_max: Vec<Option<f64>>,
    /// FAO-56 reference evapotranspiration (ET0), inches/day under the requested
    /// precipitation_unit=inch. Open-Meteo computes this from its own model
    /// fields, so a cloud-only deployment gets a real daily ET0 without a LAN
    /// station owning it. The array STAYS inches (it feeds DailyEntry.et0_in,
    /// whose contract is inches); the Et0Today current scalar reads today's
    /// index and converts to mm at the emit, because that bus field's canonical
    /// unit is mm (see current_fields).
    #[serde(default)]
    et0_fao_evapotranspiration: Vec<Option<f64>>,
    /// Daily total shortwave radiation, MJ/m2.
    ///
    /// The input FAO-56 Penman-Monteith needs and never had. Without it
    /// the method-selection ladder could not reach PM at all, so it
    /// always fell through to Hargreaves-Samani, which estimates
    /// radiation from the temperature range alone. Requesting it makes
    /// the better method reachable on a cloud-only install.
    #[serde(default)]
    shortwave_radiation_sum: Vec<Option<f64>>,
    sunrise: Vec<i64>,
    sunset: Vec<i64>,
    // ---- Extended daily variables (2026-07). All defaulted + Option-element
    // so an older cached response, a mirror that trims a series, or a model
    // that lacks one (nulls) still parses. ----
    #[serde(default)]
    precipitation_hours: Vec<Option<f64>>,
    #[serde(default)]
    rain_sum: Vec<Option<f64>>,
    #[serde(default)]
    showers_sum: Vec<Option<f64>>,
    #[serde(default)]
    snowfall_sum: Vec<Option<f64>>,
    #[serde(default)]
    sunshine_duration: Vec<Option<f64>>,
    #[serde(default)]
    apparent_temperature_max: Vec<Option<f64>>,
    #[serde(default)]
    cape_max: Vec<Option<f64>>,
}

#[derive(Default, Deserialize)]
struct RawHourly {
    time: Vec<i64>,
    weather_code: Vec<u32>,
    #[serde(default)]
    temperature_2m: Vec<Option<f64>>,
    apparent_temperature: Vec<f64>,
    #[serde(default)]
    precipitation: Vec<Option<f64>>,
    precipitation_probability: Vec<Option<u32>>,
    #[serde(default)]
    wind_speed_10m: Vec<Option<f64>>,
    wind_direction_10m: Vec<u32>,
    #[serde(default)]
    relative_humidity_2m: Vec<Option<f64>>,
    #[serde(default)]
    cloud_cover: Vec<Option<u32>>,
    // ---- Extended hourly variables (2026-07), same tolerance rules. ----
    #[serde(default)]
    et0_fao_evapotranspiration: Vec<Option<f64>>,
    #[serde(default)]
    vapour_pressure_deficit: Vec<Option<f64>>,
    #[serde(default)]
    soil_moisture_3_to_9cm: Vec<Option<f64>>,
    #[serde(default)]
    soil_moisture_9_to_27cm: Vec<Option<f64>>,
    #[serde(default)]
    soil_temperature_6cm: Vec<Option<f64>>,
    #[serde(default)]
    wind_gusts_10m: Vec<Option<f64>>,
    #[serde(default)]
    snowfall: Vec<Option<f64>>,
    #[serde(default)]
    snow_depth: Vec<Option<f64>>,
    #[serde(default)]
    freezing_level_height: Vec<Option<f64>>,
    #[serde(default)]
    visibility: Vec<Option<f64>>,
    #[serde(default)]
    pressure_msl: Vec<Option<f64>>,
    #[serde(default)]
    wet_bulb_temperature_2m: Vec<Option<f64>>,
}

impl RawHourly {
    fn rain_index_for_start(&self, index: usize) -> Option<usize> {
        let end = self.time.get(index)?.checked_add(3600)?;
        let next = index.checked_add(1)?;
        (self.time.get(next).copied() == Some(end)).then_some(next)
    }
}

impl Raw {
    /// Index of "today" in the daily arrays: the day whose local-midnight
    /// (00:00 in the response timezone, per `timezone=auto`) is the most recent
    /// one at or before `now`. The hosted service (`past_days=3`) puts today at
    /// index 3, but a self-hosted or forecast-only instance that ignores
    /// `past_days` returns `[today, t+1, ...]` with today at 0. Anchoring the
    /// past/future split and the rain/ET-today fills by DATE, not by the
    /// `PAST_DAYS` constant, keeps them correct for any past-day count instead
    /// of silently filing tomorrow as "today". Clamped to a valid index (0 when
    /// the array is empty or entirely in the future).
    fn today_daily_index(&self) -> usize {
        let now = Utc::now().timestamp();
        let n = self.daily.time.len();
        if n == 0 {
            return 0;
        }
        self.daily
            .time
            .iter()
            .filter(|&&t| t <= now)
            .count()
            .saturating_sub(1)
            .min(n - 1)
    }

    fn into_snapshot(self) -> ForecastSnapshot {
        let now = Utc::now().timestamp();

        let hourly: Vec<HourlyEntry> = (0..self.hourly.time.len())
            .map(|i| HourlyEntry {
                time_epoch: self.hourly.time.get(i).copied().unwrap_or(0),
                weather_code: self.hourly.weather_code.get(i).copied().unwrap_or(u32::MAX),
                temp_f: pick(&self.hourly.temperature_2m, i).filter(|t| t.is_finite()),
                apparent_temp_f: pick(&self.hourly.apparent_temperature, i),
                // Open-Meteo stamps accumulations/probability at interval END.
                // Normalize them to the canonical row's [T,T+1h) interval.
                precip_in: self
                    .hourly
                    .rain_index_for_start(i)
                    .and_then(|j| pick(&self.hourly.precipitation, j))
                    .filter(|v| crate::forecast::precip::valid_amount(*v)),
                // A null/absent probability stays None (provider gap), never
                // a fabricated 0% that zeroes the weighted rollups.
                precip_probability: self
                    .hourly
                    .rain_index_for_start(i)
                    .and_then(|j| pick(&self.hourly.precipitation_probability, j)),
                wind_mph: pick(&self.hourly.wind_speed_10m, i)
                    .filter(|w| w.is_finite() && *w >= 0.0),
                wind_dir_deg: pick(&self.hourly.wind_direction_10m, i),
                humidity_pct: pick(&self.hourly.relative_humidity_2m, i)
                    .filter(|rh| rh.is_finite() && (0.0..=100.0).contains(rh))
                    .map(|rh| rh.round() as u32),
                cloud_cover_pct: pick(&self.hourly.cloud_cover, i),
                et0_in: self
                    .hourly
                    .rain_index_for_start(i)
                    .and_then(|j| pick(&self.hourly.et0_fao_evapotranspiration, j))
                    .unwrap_or(0.0),
                et0_reported: self
                    .hourly
                    .rain_index_for_start(i)
                    .and_then(|j| pick(&self.hourly.et0_fao_evapotranspiration, j))
                    .is_some_and(|v| v.is_finite() && v >= 0.0),
                vpd_kpa: pick(&self.hourly.vapour_pressure_deficit, i).unwrap_or(0.0),
                soil_moisture_3_9_vwc: pick(&self.hourly.soil_moisture_3_to_9cm, i).unwrap_or(0.0),
                soil_moisture_9_27_vwc: pick(&self.hourly.soil_moisture_9_to_27cm, i)
                    .unwrap_or(0.0),
                soil_temp_6cm_f: pick(&self.hourly.soil_temperature_6cm, i).unwrap_or(0.0),
                wind_gusts_mph: pick(&self.hourly.wind_gusts_10m, i).unwrap_or(0.0),
                snowfall_in: pick(&self.hourly.snowfall, i).unwrap_or(0.0),
                snow_depth_ft: pick(&self.hourly.snow_depth, i).unwrap_or(0.0),
                freezing_level_ft: pick(&self.hourly.freezing_level_height, i).unwrap_or(0.0),
                visibility_ft: pick(&self.hourly.visibility, i).unwrap_or(0.0),
                pressure_msl_hpa: pick(&self.hourly.pressure_msl, i).unwrap_or(0.0),
                wet_bulb_f: pick(&self.hourly.wet_bulb_temperature_2m, i).unwrap_or(0.0),
            })
            .collect();

        // Build every daily entry, then split: the first `PAST_DAYS`
        // are past_daily, the remainder is the future-facing daily.
        // past_days=3 means [t-3, t-2, t-1, t-0, ..., t+6].
        let all_daily: Vec<DailyEntry> = (0..self.daily.time.len())
            .map(|i| DailyEntry {
                // Open-Meteo stamps 00:00 local under timezone=auto.
                day_marker: crate::engine::clock::DayMarker::inside_local_day(
                    self.daily.time.get(i).copied().unwrap_or(0),
                ),
                weather_code: self.daily.weather_code.get(i).copied().unwrap_or(u32::MAX),
                temp_max_f: pick(&self.daily.temperature_2m_max, i).filter(|t| t.is_finite()),
                temp_min_f: pick(&self.daily.temperature_2m_min, i).filter(|t| t.is_finite()),
                // Filled below by backfill_daily_humidity from the hourly window
                // (Open-Meteo's daily rollup has no RH field).
                humidity_pct: None,
                precip_sum_in: pick(&self.daily.precipitation_sum, i)
                    .filter(|v| crate::forecast::precip::valid_amount(*v)),
                // None (not 0) when the model run carries no probability.
                precip_probability_max: pick(&self.daily.precipitation_probability_max, i),
                wind_max_mph: pick(&self.daily.wind_speed_10m_max, i)
                    .filter(|w| w.is_finite() && *w >= 0.0),
                wind_gust_max_mph: pick(&self.daily.wind_gusts_10m_max, i),
                uv_index_max: pick(&self.daily.uv_index_max, i)
                    .filter(|uv| uv.is_finite() && *uv >= 0.0),
                sunrise_epoch: self.daily.sunrise.get(i).copied().unwrap_or(0),
                sunset_epoch: self.daily.sunset.get(i).copied().unwrap_or(0),
                precip_hours: pick(&self.daily.precipitation_hours, i).unwrap_or(0.0),
                rain_sum_in: pick(&self.daily.rain_sum, i).unwrap_or(0.0),
                showers_sum_in: pick(&self.daily.showers_sum, i).unwrap_or(0.0),
                snowfall_sum_in: pick(&self.daily.snowfall_sum, i).unwrap_or(0.0),
                sunshine_s: pick(&self.daily.sunshine_duration, i).unwrap_or(0.0),
                apparent_temp_max_f: pick(&self.daily.apparent_temperature_max, i).unwrap_or(0.0),
                cape_max_jkg: pick(&self.daily.cape_max, i).unwrap_or(0.0),
                et0_in: pick(&self.daily.et0_fao_evapotranspiration, i).unwrap_or(0.0),
                et0_reported: pick(&self.daily.et0_fao_evapotranspiration, i)
                    .is_some_and(|v| v.is_finite() && v >= 0.0),
                solar_rad_mj_m2_day: pick(&self.daily.shortwave_radiation_sum, i).unwrap_or(0.0),
                wind_mean_2m_ms: None,
                humidity_mean_pct: None,
            })
            .collect();
        // Date-anchored split (not the PAST_DAYS constant), so a self-hosted or
        // forecast-only instance with a different past-day count still splits
        // past vs future at the real "today".
        let split = self.today_daily_index();
        let past_daily = all_daily[..split].to_vec();
        let daily = all_daily[split..].to_vec();

        let mut snap = ForecastSnapshot {
            last_refresh_epoch: now,
            source_reachable: true,
            source_label: "Open-Meteo".to_string(),
            // The bridge recomputes this against the live priority map on
            // every store; producers always emit "not backup".
            source_is_backup: false,
            timezone: self.timezone,
            daily,
            past_daily,
            hourly,
        };
        // Pair each day's high temp with THAT day's afternoon humidity (from the
        // hourly window) so the 3-day peak heat index is physically valid.
        snap.backfill_daily_humidity(crate::timeutil::deployment_calendar());
        snap.backfill_daily_et0_means(crate::timeutil::deployment_calendar(), 10.0);
        snap
    }
}

fn pick<T: Clone + Default>(v: &[T], i: usize) -> T {
    v.get(i).cloned().unwrap_or_default()
}

/// True when an Open-Meteo unit string denotes Celsius (so a temperature scalar
/// needs F conversion). We request fahrenheit, so the common case is `"°F"`
/// (or absent) -> no conversion; this only triggers on a server unit drift.
fn unit_is_celsius(u: Option<&str>) -> bool {
    matches!(u, Some(s) if s.contains('C') && !s.contains('F'))
}

/// An Open-Meteo speed in mph. We request mph; metric responses come back as
/// `"km/h"` or `"m/s"`. `"mph"`/absent -> no conversion.
fn speed_in_mph(speed: f64, u: Option<&str>) -> f64 {
    match u {
        Some(s) if s.contains("km/h") || s.contains("kmh") => Speed::kph(speed).as_mph(),
        Some(s) if s.contains("m/s") || s.contains("ms") => {
            Speed::meters_per_second(speed).as_mph()
        }
        // "mph" or unknown/absent: assume the requested mph (no scaling).
        _ => speed,
    }
}

/// Every WeatherField the Open-Meteo `current_fields()` emitter can produce, in
/// emit order. This is the SINGLE source of truth for "what Open-Meteo current
/// conditions are capable + selectable": `current_fields()` only ever pushes
/// fields from this list (each push is conditioned on the matching scalar being
/// present, so a partial `current`/`daily` block emits a SUBSET, never a field
/// outside this set), and `runtime.rs` source_field_names returns this exact
/// const verbatim from its OpenMeteo arm. Collapsing the two formerly
/// hand-synced lists here makes capable == emitted == selectable, so the picker
/// can never offer (or drop) a field the emitter doesn't (or does) produce.
///
/// CROSS-AGENT CONTRACT: runtime.rs source_field_names ~:417 returns this
/// path verbatim from the OpenMeteo arm. Keep the two in lockstep by referencing
/// this const, never by re-typing the list.
pub const OPEN_METEO_CURRENT_FIELDS: &[crate::ports::weather_source::WeatherField] = &[
    WeatherField::AirTempF,
    WeatherField::DewPointF,
    WeatherField::RhPct,
    WeatherField::WindMph,
    WeatherField::WindGustMph,
    WeatherField::WindBearingDeg,
    WeatherField::PressureInHg,
    WeatherField::RainIntensityInHr,
    WeatherField::RainTodayIn,
    WeatherField::Pop,
    WeatherField::SolarWm2,
    WeatherField::UvIndex,
    WeatherField::Et0Today,
    WeatherField::CloudCoverPct,
    WeatherField::VisibilityMi,
];

impl Raw {
    /// LIVE current-conditions scalars from the `current` block, mapped to the
    /// merge's `WeatherField` set, honoring the response's declared units (we
    /// request imperial, but convert if the server hands back metric). Returns
    /// the `(fields, at_epoch)` pair, or `None` when there is no usable current
    /// block (so the forecast-only path is unchanged). `surface_pressure` is
    /// always hPa from Open-Meteo (the API has no inHg option) and is converted
    /// to inHg through the canonical unit seam. `precipitation` is the last
    /// INTERVAL's accumulation (inch over `current.interval` seconds, not a
    /// per-hour rate); we normalize it to in/hr via the interval before emitting
    /// RainIntensityInHr. `shortwave_radiation`/`uv_index` give cloud-only
    /// deployments a solar/UV reading. All of these emit as live_current=false
    /// forecast fills, so they never read as live station data in the engine.
    fn current_fields(&self) -> Option<(Vec<(WeatherField, f64)>, i64)> {
        let cur = self.current.as_ref()?;
        let units = self.current_units.as_ref();
        let mut fields: Vec<(WeatherField, f64)> = Vec::new();

        // Temperature (F). Convert only if the server declared Celsius.
        if let Some(t) = cur.temperature_2m {
            let t = if unit_is_celsius(units.and_then(|u| u.temperature_2m.as_deref())) {
                Temp::celsius(t).as_f()
            } else {
                t
            };
            fields.push((WeatherField::AirTempF, t));
        }
        // Dew point (F). Converted from Celsius only on a server unit drift,
        // exactly like temperature_2m (the dew_point unit echoes alongside it).
        if let Some(dp) = cur.dew_point_2m {
            let dp = if unit_is_celsius(units.and_then(|u| u.dew_point_2m.as_deref())) {
                Temp::celsius(dp).as_f()
            } else {
                dp
            };
            fields.push((WeatherField::DewPointF, dp));
        }
        if let Some(rh) = cur.relative_humidity_2m {
            fields.push((WeatherField::RhPct, rh));
        }
        // Apparent temperature -> feels-like. The merge recomputes feels-like
        // from temp/rh/wind, so we don't have a dedicated field for it; skipping
        // it keeps the merge's derivation authoritative. (Requested for parity
        // with the forecast hourly apparent_temperature, but not merged.)
        let _ = cur.apparent_temperature;
        if let Some(w) = cur.wind_speed_10m {
            let mph = speed_in_mph(w, units.and_then(|u| u.wind_speed_10m.as_deref()));
            fields.push((WeatherField::WindMph, mph));
        }
        if let Some(g) = cur.wind_gusts_10m {
            let mph = speed_in_mph(g, units.and_then(|u| u.wind_gusts_10m.as_deref()));
            fields.push((WeatherField::WindGustMph, mph));
        }
        if let Some(d) = cur.wind_direction_10m {
            fields.push((WeatherField::WindBearingDeg, d));
        }
        if let Some(p) = cur.surface_pressure {
            // Open-Meteo surface_pressure is hPa (no inHg unit option). Route
            // through the canonical unit seam instead of a hardcoded truncated
            // factor so the conversion matches every other adapter (and full
            // precision). Absent unit -> assume hPa (the API's only output).
            let unit = units
                .and_then(|u| u.surface_pressure.as_deref())
                .unwrap_or("hPa");
            let inhg =
                crate::sources::units::to_canonical(WeatherField::PressureInHg, p, Some(unit));
            fields.push((WeatherField::PressureInHg, inhg));
        }
        if let Some(pr) = cur.precipitation {
            // Requested precipitation_unit=inch; the current bucket is the last
            // INTERVAL's accumulation (Open-Meteo's `current.interval`, typically
            // 900s = 15 min), NOT a per-hour rate. Mislabeling a 15-min accumulation
            // as in/hr under-reports the live rain rate ~4x. Normalize to in/hr via
            // the interval; absent/0 interval -> assume the legacy hourly bucket
            // (value already in/hr). Convert mm -> inch first if the server declared it.
            let inch = crate::sources::units::to_canonical(
                WeatherField::RainIntensityInHr,
                pr,
                units.and_then(|u| u.precipitation.as_deref()),
            );
            let in_hr = if cur.interval > 0 {
                inch * 3600.0 / cur.interval as f64
            } else {
                inch
            };
            // Open-Meteo current (live_current=false) emits this as a forecast
            // FILL, so it can never read as live station rain (the
            // rain_live_epoch gate); it only fills the dashboard rate when no live
            // source owns rain.
            fields.push((WeatherField::RainIntensityInHr, in_hr));
        }
        // RainTodayIn: today's accumulated precipitation, read from the DAILY
        // rollup at the today index (past_days=PAST_DAYS shifts today to index
        // PAST_DAYS in the daily arrays: [t-3, t-2, t-1, t-0, ...]). This is the
        // field LAN stations (Tempest/Ecowitt) emit natively; before this, NO
        // cloud emitted rain_today_in, so pinning "rain_today_in -> Open-Meteo"
        // in the picker was a silent no-op (fix: now Open-Meteo owns it as a
        // live_current=false fill). precipitation_unit=inch is requested, so the
        // daily sum is already inches (canonical); no conversion.
        if let Some(rain_today) = self
            .daily
            .precipitation_sum
            .get(self.today_daily_index())
            .copied()
            .flatten()
            .filter(|v| crate::forecast::precip::valid_amount(*v))
        {
            fields.push((WeatherField::RainTodayIn, rain_today));
        }
        // Pop: current-hour precipitation probability (percent) from the current
        // block. Surfaced so the picker can pin "current Pop -> Open-Meteo".
        if let Some(pop) = cur.precipitation_probability {
            fields.push((WeatherField::Pop, pop));
        }
        // Shortwave radiation (W/m²) -> SolarWm2: gives a cloud-only deployment a
        // real solar reading so the Weather home isn't a moon-at-noon / dead Solar
        // panel. Open-Meteo reports W/m² (canonical), so no conversion.
        if let Some(s) = cur.shortwave_radiation {
            fields.push((WeatherField::SolarWm2, s));
        }
        // UV index (unitless, canonical) -> UvIndex, same cloud-only motivation.
        if let Some(uv) = cur.uv_index {
            fields.push((WeatherField::UvIndex, uv));
        }
        // Et0Today: today's FAO-56 reference ET0 from the daily rollup at the
        // today index (PAST_DAYS, same shift as RainTodayIn). The current block
        // has no ET0 scalar, so we read it from daily; a cloud-only deployment
        // gets a real Et0Today fill without a native ET0 station. The value is a
        // daily Option (gaps -> the day is skipped, not zero-filled). The daily
        // array is inches/day (precipitation_unit=inch), but the bus field's
        // canonical unit is MM (the units layer passes Et0Today through as
        // already-canonical), so convert HERE: the raw-inches emit made
        // eto_today_mm read 0.18 "mm" instead of ~4.6 (issue #4).
        if let Some(Some(et0_in)) = self
            .daily
            .et0_fao_evapotranspiration
            .get(self.today_daily_index())
        {
            fields.push((WeatherField::Et0Today, Depth::inches(*et0_in).as_mm()));
        }
        // The model's current analysis of the sky. The sky judges it below an
        // observation, by this source's model nature.
        if let Some(c) = cur.cloud_cover {
            fields.push((WeatherField::CloudCoverPct, c));
        }
        if let Some(ft) = cur.visibility.filter(|v| *v > 0.0) {
            fields.push((WeatherField::VisibilityMi, Distance::feet(ft).as_miles()));
        }

        // Invariant (the list-collapse contract): every field emitted here is a
        // member of OPEN_METEO_CURRENT_FIELDS, the const runtime.rs returns as the
        // selectable set. A new push that forgets to extend the const (or a const
        // entry the emitter never produces) is the exact drift this collapse
        // removes; the debug assert catches it in tests/dev without a release cost.
        debug_assert!(
            fields
                .iter()
                .all(|(f, _)| OPEN_METEO_CURRENT_FIELDS.contains(f)),
            "current_fields emitted a field outside OPEN_METEO_CURRENT_FIELDS"
        );

        if fields.is_empty() {
            return None;
        }
        let at = if cur.time > 0 {
            cur.time
        } else {
            Utc::now().timestamp()
        };
        Some((fields, at))
    }
}

// Open-Meteo time fields are requested as `timeformat=unixtime`, so daily/hourly
// time and sunrise/sunset arrive as true epoch integers (the local-day-start
// instant under timezone=auto). No client-side timezone parsing, and no DST edge
// cases: the previous string parser appended ":00Z" to offset-less local strings
// and mis-dated every entry by the local UTC offset.

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nbm_real_response_preserves_missing_evidence_and_normalizes_rain_hours() {
        let raw: Raw =
            serde_json::from_str(include_str!("../../tests/fixtures/forecast/nbm-conus.json"))
                .unwrap();
        assert!(raw
            .hourly
            .soil_moisture_3_to_9cm
            .iter()
            .all(Option::is_none));
        assert!(raw.hourly.soil_temperature_6cm.iter().all(Option::is_none));
        let expected_rain = raw.hourly.precipitation[1];
        let snapshot = raw.into_snapshot();
        assert_eq!(snapshot.hourly.len(), 48);
        assert_eq!(snapshot.hourly[0].precip_in, expected_rain);
        assert!(snapshot.hourly[..47]
            .iter()
            .all(|h| h.precip_in.is_some() && h.precip_probability.is_some()));
        assert_eq!(snapshot.hourly[47].precip_in, None);
        // This model has no UV at all.
        assert!(snapshot.daily.iter().all(|d| d.uv_index_max.is_none()));
        assert!(snapshot
            .hourly
            .iter()
            .any(|h| h.reference_et0_mm().is_none()));
        assert_eq!(
            snapshot.soil_temp_6cm_mean_f(snapshot.hourly[0].time_epoch),
            None
        );
        // NBM supplies some ET0/VPD even though its soil series are absent.
        assert!(snapshot.has_extended_series());
    }

    #[test]
    fn nbm_outside_domain_never_produces_a_dry_forecast() {
        // The live upstream response contains lowercase nan, which is not
        // JSON. Decode failure is a soft failure in the endpoint ladder.
        assert!(serde_json::from_str::<Raw>(include_str!(
            "../../tests/fixtures/forecast/nbm-outside.txt"
        ))
        .is_err());
        // A valid no-data response is also empty and rejected by the ladder.
        let raw: Raw = serde_json::from_str(r#"{"timezone":"Europe/Berlin"}"#).unwrap();
        let snapshot = raw.into_snapshot();
        assert!(snapshot.hourly.is_empty() && snapshot.daily.is_empty());
    }
    #[test]
    fn default_model_url_is_stable_and_includes_current_block() {
        // The exact URL the best_match refresher fetches. The `current=` block
        // (added so Open-Meteo feeds LIVE current conditions into the merge) sits
        // before `daily=`; the rest is unchanged from the pre-model-selection URL.
        // Matching imperial units (fahrenheit / mph / inch) are requested so the
        // current scalars need no conversion (we still honor the response units).
        let expected = concat!(
            "https://api.open-meteo.com/v1/forecast?latitude=28.5&longitude=-81.4",
            "&current=temperature_2m,relative_humidity_2m,dew_point_2m,apparent_temperature,",
            "wind_speed_10m,wind_gusts_10m,wind_direction_10m,surface_pressure,",
            "precipitation,precipitation_probability,weather_code,cloud_cover,shortwave_radiation,uv_index,",
            "visibility",
            "&daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_sum,",
            "precipitation_probability_max,wind_speed_10m_max,wind_gusts_10m_max,uv_index_max,",
            "et0_fao_evapotranspiration,sunrise,sunset,",
            // Extended daily variables (2026-07): rain character, snow,
            // sunshine, feels-like peak, storm potential.
            "precipitation_hours,rain_sum,showers_sum,snowfall_sum,sunshine_duration,",
            "apparent_temperature_max,cape_max,shortwave_radiation_sum",
            "&hourly=weather_code,temperature_2m,apparent_temperature,precipitation,",
            "precipitation_probability,wind_speed_10m,wind_direction_10m,",
            "relative_humidity_2m,cloud_cover,",
            // Extended hourly variables (2026-07): ET curve, VPD, model soil,
            // gusts, snow.
            "et0_fao_evapotranspiration,vapour_pressure_deficit,soil_moisture_3_to_9cm,",
            "soil_moisture_9_to_27cm,soil_temperature_6cm,wind_gusts_10m,snowfall,",
            // Condition-awareness variables (2026-07): winter, fog, storm,
            // heat safety. All unit-converted by the imperial request
            // (snow_depth/freezing_level/visibility arrive in ft, wet bulb
            // in F; pressure_msl stays hPa).
            "snow_depth,freezing_level_height,visibility,pressure_msl,wet_bulb_temperature_2m",
            "&temperature_unit=fahrenheit&wind_speed_unit=mph&precipitation_unit=inch",
            "&past_days=3&forecast_days=7&forecast_hours=48&timezone=auto&timeformat=unixtime"
        );
        assert_eq!(
            forecast_url("https://api.open-meteo.com", 28.5, -81.4, "best_match", 3),
            expected
        );
    }

    /// The configured past-day count is honored (clamped 1..=7); the
    /// hardcoded 3 is only the default.
    #[test]
    fn past_days_config_is_honored_and_clamped() {
        let five = forecast_url("https://api.open-meteo.com", 28.5, -81.4, "best_match", 5);
        assert!(five.contains("&past_days=5&"), "{five}");
        let low = forecast_url("https://api.open-meteo.com", 28.5, -81.4, "best_match", 0);
        assert!(low.contains("&past_days=1&"), "clamped up: {low}");
        let high = forecast_url("https://api.open-meteo.com", 28.5, -81.4, "best_match", 30);
        assert!(high.contains("&past_days=7&"), "clamped down: {high}");
    }

    #[test]
    fn non_default_model_appends_models_param_only() {
        let base = forecast_url("https://api.open-meteo.com", 48.14, 11.58, "best_match", 3);
        let pinned = forecast_url(
            "https://api.open-meteo.com",
            48.14,
            11.58,
            "icon_seamless",
            3,
        );
        assert_eq!(pinned, format!("{base}&models=icon_seamless"));
    }

    #[test]
    fn endpoint_ladder_keeps_primary_first_and_only_swaps_host() {
        assert_eq!(FORECAST_BASES[0], "https://api.open-meteo.com");
        let primary = forecast_url(FORECAST_BASES[0], 28.5, -81.4, "best_match", 3);
        for mirror in &FORECAST_BASES[1..] {
            let url = forecast_url(mirror, 28.5, -81.4, "best_match", 3);
            // Identical query on every rung: mirrors were verified to speak
            // the exact production /v1/forecast contract, so ONLY the host
            // may differ.
            assert_eq!(
                url.replace(*mirror, FORECAST_BASES[0]),
                primary,
                "mirror {mirror} must differ from primary by host only"
            );
        }
        // A self-hosted base slots in with its own scheme + port, same query.
        let selfhosted = forecast_url("http://192.0.2.10:8080", 28.5, -81.4, "best_match", 3);
        assert!(selfhosted.starts_with("http://192.0.2.10:8080/v1/forecast?"));
        assert_eq!(
            selfhosted.replace("http://192.0.2.10:8080", FORECAST_BASES[0]),
            primary
        );
    }

    /// A representative Open-Meteo response with a `current` block in the units
    /// we request (imperial). Only the fields current_fields reads are checked.
    const CURRENT_SAMPLE: &str = r#"{
        "timezone": "America/New_York",
        "current_units": {
            "time": "unixtime",
            "temperature_2m": "°F",
            "relative_humidity_2m": "%",
            "dew_point_2m": "°F",
            "apparent_temperature": "°F",
            "wind_speed_10m": "mph",
            "wind_gusts_10m": "mph",
            "wind_direction_10m": "°",
            "surface_pressure": "hPa",
            "precipitation": "inch",
            "cloud_cover": "%"
        },
        "current": {
            "time": 1750000000,
            "interval": 900,
            "temperature_2m": 78.5,
            "relative_humidity_2m": 61.0,
            "dew_point_2m": 64.4,
            "apparent_temperature": 80.1,
            "wind_speed_10m": 9.0,
            "wind_gusts_10m": 17.0,
            "wind_direction_10m": 210.0,
            "surface_pressure": 1013.0,
            "precipitation": 0.02,
            "precipitation_probability": 40.0,
            "weather_code": 3,
            "cloud_cover": 75.0,
            "shortwave_radiation": 520.0,
            "uv_index": 6.5,
            "visibility": 52800.0
        },
        "daily": {
            "time": [1, 2, 3, 4],
            "weather_code": [0, 0, 0, 0],
            "temperature_2m_max": [80, 80, 80, 80],
            "temperature_2m_min": [60, 60, 60, 60],
            "precipitation_sum": [0.0, 0.0, 0.0, 0.31],
            "precipitation_probability_max": [0, 0, 0, 0],
            "wind_speed_10m_max": [0, 0, 0, 0],
            "wind_gusts_10m_max": [0, 0, 0, 0],
            "uv_index_max": [0, 0, 0, 0],
            "et0_fao_evapotranspiration": [0.10, 0.11, 0.12, 0.18],
            "sunrise": [0, 0, 0, 0], "sunset": [0, 0, 0, 0]
        },
        "hourly": {
            "time": [], "weather_code": [], "temperature_2m": [],
            "apparent_temperature": [], "precipitation": [],
            "precipitation_probability": [], "wind_speed_10m": [],
            "wind_direction_10m": [], "relative_humidity_2m": [], "cloud_cover": []
        }
    }"#;

    #[test]
    fn a_uv_the_model_left_out_is_unknown_and_a_dark_day_is_zero() {
        let mut raw: Raw = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        raw.daily.time = vec![i64::MAX - 10, i64::MAX - 9, i64::MAX - 8, i64::MAX - 7];
        raw.daily.uv_index_max = vec![Some(0.0), None, Some(f64::NAN)];
        let snapshot = raw.into_snapshot();
        let uv: Vec<_> = snapshot.daily.iter().map(|d| d.uv_index_max).collect();
        assert_eq!(uv, vec![Some(0.0), None, None, None]);
        let sent = serde_json::to_value(&snapshot.daily[1]).unwrap();
        assert!(sent["uv_index_max"].is_null());
    }

    #[test]
    fn daily_and_hourly_temperature_gaps_are_nullable_not_zero() {
        let mut raw: Raw = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        // Use future day labels so every row stays in the forecast array.
        raw.daily.time = vec![i64::MAX - 10, i64::MAX - 9, i64::MAX - 8, i64::MAX - 7];
        raw.daily.temperature_2m_max = vec![None, Some(0.0), Some(f64::NAN)];
        raw.daily.temperature_2m_min = vec![Some(75.0), None, Some(f64::INFINITY)];
        raw.hourly.time = vec![1, 3601, 7201, 10801];
        raw.hourly.temperature_2m = vec![None, Some(0.0), Some(f64::NEG_INFINITY)];
        let snapshot = raw.into_snapshot();
        assert_eq!(snapshot.daily[0].temp_max_f, None);
        assert_eq!(snapshot.daily[0].temp_min_f, Some(75.0));
        assert_eq!(snapshot.daily[1].temp_max_f, Some(0.0));
        for day in &snapshot.daily[2..] {
            assert_eq!(day.temp_max_f, None);
            assert_eq!(day.temp_min_f, None);
        }
        assert_eq!(
            snapshot.hourly.iter().map(|h| h.temp_f).collect::<Vec<_>>(),
            vec![None, Some(0.0), None, None]
        );

        // Nulls and completely absent arrays must parse, not reject the
        // complete forecast (rain/wind evidence remains usable).
        let mut json: serde_json::Value = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        json["daily"]["temperature_2m_max"] = serde_json::json!([null, 0.0]);
        json["daily"]
            .as_object_mut()
            .unwrap()
            .remove("temperature_2m_min");
        json["hourly"]
            .as_object_mut()
            .unwrap()
            .remove("temperature_2m");
        let raw: Raw = serde_json::from_value(json).unwrap();
        assert_eq!(raw.daily.temperature_2m_max, vec![None, Some(0.0)]);
        assert!(raw.daily.temperature_2m_min.is_empty());
        assert!(raw.hourly.temperature_2m.is_empty());
    }

    #[test]
    fn wind_and_humidity_missing_invalid_and_zero_are_distinct() {
        let mut raw: Raw = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        let start = Utc::now().timestamp() + 86400;
        raw.daily.time = (0..6).map(|i| start + i * 86400).collect();
        raw.hourly.time = raw.daily.time.clone();
        raw.daily.wind_speed_10m_max = vec![
            None,
            Some(0.0),
            Some(-1.0),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ];
        raw.hourly.wind_speed_10m = raw.daily.wind_speed_10m_max.clone();
        raw.hourly.relative_humidity_2m =
            vec![None, Some(0.0), Some(-1.0), Some(101.0), Some(f64::NAN)];
        let snapshot = raw.into_snapshot();
        let expected_wind = vec![None, Some(0.0), None, None, None, None];
        assert_eq!(
            snapshot
                .daily
                .iter()
                .map(|d| d.wind_max_mph)
                .collect::<Vec<_>>(),
            expected_wind
        );
        assert_eq!(
            snapshot
                .hourly
                .iter()
                .map(|h| h.wind_mph)
                .collect::<Vec<_>>(),
            expected_wind
        );
        assert_eq!(
            snapshot
                .hourly
                .iter()
                .map(|h| h.humidity_pct)
                .collect::<Vec<_>>(),
            vec![None, Some(0), None, None, None, None]
        );

        let mut json: serde_json::Value = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        json["daily"]["wind_speed_10m_max"] = serde_json::json!([null, 0]);
        json["hourly"]["relative_humidity_2m"] = serde_json::json!([null, 0]);
        json["hourly"]
            .as_object_mut()
            .unwrap()
            .remove("wind_speed_10m");
        let raw: Raw = serde_json::from_value(json).unwrap();
        assert_eq!(raw.daily.wind_speed_10m_max, vec![None, Some(0.0)]);
        assert_eq!(raw.hourly.relative_humidity_2m, vec![None, Some(0.0)]);
        assert!(raw.hourly.wind_speed_10m.is_empty());
    }

    #[test]
    fn current_block_maps_to_live_scalar_fields() {
        use crate::ports::weather_source::WeatherField as F;
        let raw: Raw = serde_json::from_str(CURRENT_SAMPLE).expect("sample parses");
        let (fields, at) = raw.current_fields().expect("a current block yields fields");
        let m: std::collections::HashMap<_, _> = fields.into_iter().collect();
        // Imperial units echoed -> no temp/wind conversion.
        assert_eq!(m.get(&F::AirTempF), Some(&78.5));
        assert_eq!(m.get(&F::RhPct), Some(&61.0));
        // dew_point_2m -> DewPointF (F echoed, no conversion).
        assert_eq!(m.get(&F::DewPointF), Some(&64.4));
        assert_eq!(m.get(&F::WindMph), Some(&9.0));
        assert_eq!(m.get(&F::WindGustMph), Some(&17.0));
        assert_eq!(m.get(&F::WindBearingDeg), Some(&210.0));
        // surface_pressure is always hPa from Open-Meteo -> inHg via to_canonical.
        let inhg = m.get(&F::PressureInHg).copied().unwrap();
        assert!((inhg - 29.913_89).abs() < 1e-3, "pressure inHg = {inhg}");
        // precipitation (0.02" over a 900s interval) -> normalized to in/hr:
        // 0.02 * 3600 / 900 = 0.08 in/hr (NOT mislabeled as 0.02 in/hr).
        let in_hr = m.get(&F::RainIntensityInHr).copied().unwrap();
        assert!((in_hr - 0.08).abs() < 1e-9, "rain in/hr = {in_hr}");
        // RainTodayIn: today's daily precipitation_sum at index PAST_DAYS (=3),
        // the field LAN stations emit; this is what makes the Rain->OM pin real.
        assert_eq!(m.get(&F::RainTodayIn), Some(&0.31));
        // precipitation_probability -> Pop (current-hour chance, percent).
        assert_eq!(m.get(&F::Pop), Some(&40.0));
        // shortwave_radiation -> SolarWm2 (W/m², no conversion).
        assert_eq!(m.get(&F::SolarWm2), Some(&520.0));
        // uv_index -> UvIndex (unitless).
        assert_eq!(m.get(&F::UvIndex), Some(&6.5));
        // Et0Today: today's daily et0_fao_evapotranspiration at index PAST_DAYS,
        // converted inches -> mm at the emit (the bus field is canonical mm):
        // 0.18 in/day = 4.572 mm/day, never the raw 0.18 (issue #4).
        let et0 = m.get(&F::Et0Today).copied().unwrap();
        assert!((et0 - 4.572).abs() < 1e-9, "et0 mm = {et0}");
        // Stamped with the observation time, not "now".
        assert_eq!(at, 1_750_000_000);
        // apparent_temperature / cloud_cover / weather_code are not merge fields.
        assert!(!m.contains_key(&F::ForecastDaily));
        // Every emitted field is a member of OPEN_METEO_CURRENT_FIELDS (the
        // list-collapse invariant the picker relies on).
        for f in m.keys() {
            assert!(
                OPEN_METEO_CURRENT_FIELDS.contains(f),
                "emitted {f:?} not in OPEN_METEO_CURRENT_FIELDS"
            );
        }
    }

    #[test]
    fn current_block_honors_metric_response_units() {
        // Defensive: if Open-Meteo ever ignores our imperial request and echoes
        // metric units, current_fields converts from the DECLARED units (C, km/h,
        // hPa, mm) so the merge never gets the wrong magnitude.
        use crate::ports::weather_source::WeatherField as F;
        let json = r#"{
            "timezone": "UTC",
            "current_units": {
                "temperature_2m": "°C", "dew_point_2m": "°C",
                "wind_speed_10m": "km/h",
                "wind_gusts_10m": "km/h", "surface_pressure": "hPa",
                "precipitation": "mm"
            },
            "current": {
                "time": 1750000000,
                "temperature_2m": 25.0, "relative_humidity_2m": 50.0,
                "dew_point_2m": 0.0,
                "wind_speed_10m": 16.09344, "wind_gusts_10m": 32.18688,
                "wind_direction_10m": 90.0, "surface_pressure": 1000.0,
                "precipitation": 25.4
            },
            "daily": {"time": [], "weather_code": [], "temperature_2m_max": [],
                "temperature_2m_min": [], "precipitation_sum": [],
                "precipitation_probability_max": [], "wind_speed_10m_max": [],
                "wind_gusts_10m_max": [], "uv_index_max": [], "sunrise": [], "sunset": []},
            "hourly": {"time": [], "weather_code": [], "temperature_2m": [],
                "apparent_temperature": [], "precipitation": [],
                "precipitation_probability": [], "wind_speed_10m": [],
                "wind_direction_10m": [], "relative_humidity_2m": [], "cloud_cover": []}
        }"#;
        let raw: Raw = serde_json::from_str(json).unwrap();
        let (fields, _) = raw.current_fields().unwrap();
        let m: std::collections::HashMap<_, _> = fields.into_iter().collect();
        // 25 C -> 77 F.
        assert!((m.get(&F::AirTempF).unwrap() - 77.0).abs() < 1e-6);
        // dew_point_2m 0 C -> 32 F (converted exactly like temperature_2m).
        assert!((m.get(&F::DewPointF).unwrap() - 32.0).abs() < 1e-6);
        // 16.09344 km/h -> 10 mph.
        assert!((m.get(&F::WindMph).unwrap() - 10.0).abs() < 1e-4);
        // 32.18688 km/h -> 20 mph.
        assert!((m.get(&F::WindGustMph).unwrap() - 20.0).abs() < 1e-4);
        // 25.4 mm -> 1.0 inch.
        assert!((m.get(&F::RainIntensityInHr).unwrap() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn precipitation_without_interval_is_treated_as_in_hr() {
        // Back-compat: a response with no `interval` (legacy hourly bucket) keeps
        // the value as in/hr (no 4x under-report from a missing divisor).
        use crate::ports::weather_source::WeatherField as F;
        let json = r#"{
            "timezone": "UTC",
            "current_units": {"precipitation": "inch"},
            "current": {"time": 1750000000, "precipitation": 0.10},
            "daily": {"time": [], "weather_code": [], "temperature_2m_max": [],
                "temperature_2m_min": [], "precipitation_sum": [],
                "precipitation_probability_max": [], "wind_speed_10m_max": [],
                "wind_gusts_10m_max": [], "uv_index_max": [], "sunrise": [], "sunset": []},
            "hourly": {"time": [], "weather_code": [], "temperature_2m": [],
                "apparent_temperature": [], "precipitation": [],
                "precipitation_probability": [], "wind_speed_10m": [],
                "wind_direction_10m": [], "relative_humidity_2m": [], "cloud_cover": []}
        }"#;
        let raw: Raw = serde_json::from_str(json).unwrap();
        let (fields, _) = raw.current_fields().unwrap();
        let m: std::collections::HashMap<_, _> = fields.into_iter().collect();
        assert_eq!(m.get(&F::RainIntensityInHr), Some(&0.10));
    }

    #[test]
    fn no_current_block_yields_none() {
        // A forecast-only response (no `current`) leaves the live merge untouched:
        // current_fields returns None, so the refresher emits no Observation.
        let json = r#"{
            "timezone": "UTC",
            "daily": {"time": [], "weather_code": [], "temperature_2m_max": [],
                "temperature_2m_min": [], "precipitation_sum": [],
                "precipitation_probability_max": [], "wind_speed_10m_max": [],
                "wind_gusts_10m_max": [], "uv_index_max": [], "sunrise": [], "sunset": []},
            "hourly": {"time": [], "weather_code": [], "temperature_2m": [],
                "apparent_temperature": [], "precipitation": [],
                "precipitation_probability": [], "wind_speed_10m": [],
                "wind_direction_10m": [], "relative_humidity_2m": [], "cloud_cover": []}
        }"#;
        let raw: Raw = serde_json::from_str(json).unwrap();
        assert!(raw.current_fields().is_none());
    }

    #[test]
    fn configured_model_reads_first_open_meteo_source() {
        let mut cfg = crate::config::schema::Config::default();
        assert_eq!(configured_open_meteo_model(&cfg), "best_match");
        let entry: crate::config::schema::SourceEntry = serde_json::from_value(serde_json::json!({
            "id": "open_meteo",
            "kind": "open_meteo",
            "config": { "model": "gfs_seamless" },
        }))
        .unwrap();
        cfg.sources.push(entry);
        assert_eq!(configured_open_meteo_model(&cfg), "gfs_seamless");
    }

    #[tokio::test]
    async fn resolve_coords_prefers_live_config_location() {
        let dir = std::env::temp_dir().join(format!(
            "ls-forecast-coords-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("localsky.toml");
        let store = FileConfigStore::new(&path);
        let mut cfg = crate::config::schema::Config::default();
        cfg.deployment.location.lat = 28.5;
        cfg.deployment.location.lon = -81.4;
        store.save(&cfg).await.unwrap();
        // Config beats boot coords.
        let got = resolve_coords(Some(&store), Some((40.0, -75.0)))
            .await
            .expect("configured location resolves");
        assert!((got.0 - 28.5).abs() < 1e-9);
        assert!((got.1 - (-81.4)).abs() < 1e-9);
    }

    #[tokio::test]
    async fn resolve_coords_falls_back_to_boot_coords_without_config() {
        let dir = std::env::temp_dir().join(format!(
            "ls-forecast-nocfg-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = FileConfigStore::new(dir.join("missing.toml"));
        let got = resolve_coords(Some(&store), Some((28.5, -81.4)))
            .await
            .expect("boot coords resolve");
        assert!((got.0 - 28.5).abs() < 1e-9);
    }

    #[tokio::test]
    async fn resolve_coords_treats_null_island_as_unset() {
        let dir = std::env::temp_dir().join(format!(
            "ls-forecast-zero-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("localsky.toml");
        let store = FileConfigStore::new(&path);
        let cfg = crate::config::schema::Config::default(); // lat/lon 0.0
        store.save(&cfg).await.unwrap();
        let got = resolve_coords(Some(&store), Some((28.5, -81.4)))
            .await
            .expect("boot coords resolve past null-island config");
        assert!(
            (got.0 - 28.5).abs() < 1e-9,
            "zero config coords must fall through"
        );
        // Nothing set anywhere: unlocated, so no fetch. (Test env has no
        // WEATHER_APP_LAT/LON, same assumption env_compat tests make.)
        assert_eq!(resolve_coords(Some(&store), None).await, None);
    }

    #[test]
    fn open_meteo_current_fields_const_matches_full_emit_set() {
        // The list-collapse contract: with a FULLY populated current + daily
        // block, current_fields emits exactly OPEN_METEO_CURRENT_FIELDS (same set,
        // no extras, no omissions). runtime.rs returns this same const as the
        // selectable picker set, so capable == emitted == selectable. CURRENT_SAMPLE
        // populates every var the emitter reads.
        let raw: Raw = serde_json::from_str(CURRENT_SAMPLE).expect("sample parses");
        let (fields, _) = raw.current_fields().expect("a current block yields fields");
        let emitted: std::collections::HashSet<_> = fields.iter().map(|(f, _)| *f).collect();
        let declared: std::collections::HashSet<_> =
            OPEN_METEO_CURRENT_FIELDS.iter().copied().collect();
        assert_eq!(
            emitted, declared,
            "current_fields full-block emit set must equal OPEN_METEO_CURRENT_FIELDS"
        );
    }

    #[test]
    fn open_meteo_current_fields_const_is_the_expected_set() {
        // Pin the exact const contents so a drift here (or an out-of-band edit to
        // runtime.rs's mirrored arm) is caught. RainTodayIn is load-bearing: it is
        // what makes pinning rain_today_in -> Open-Meteo a real override (no cloud
        // emitted it before), so it MUST be present.
        use crate::ports::weather_source::WeatherField as F;
        let expected = [
            F::AirTempF,
            F::DewPointF,
            F::RhPct,
            F::WindMph,
            F::WindGustMph,
            F::WindBearingDeg,
            F::PressureInHg,
            F::RainIntensityInHr,
            F::RainTodayIn,
            F::Pop,
            F::SolarWm2,
            F::UvIndex,
            F::Et0Today,
            F::CloudCoverPct,
            F::VisibilityMi,
        ];
        assert_eq!(OPEN_METEO_CURRENT_FIELDS, &expected[..]);
        assert!(OPEN_METEO_CURRENT_FIELDS.contains(&F::RainTodayIn));
    }
    #[test]
    fn rain_null_short_and_invalid_arrays_do_not_publish_dry_weather() {
        let mut raw: Raw = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        raw.daily.time = vec![i64::MAX - 10, i64::MAX - 9, i64::MAX - 8, i64::MAX - 7];
        raw.daily.precipitation_sum = vec![None, Some(0.0), Some(-1.0)];
        raw.hourly.time = vec![1, 3601, 7201, 10801];
        raw.hourly.precipitation = vec![None, Some(0.0), Some(f64::NAN)];
        let snapshot = raw.into_snapshot();
        assert_eq!(
            snapshot
                .daily
                .iter()
                .map(|d| d.precip_sum_in)
                .collect::<Vec<_>>(),
            vec![None, Some(0.0), None, None]
        );
        assert_eq!(
            snapshot
                .hourly
                .iter()
                .map(|h| h.precip_in)
                .collect::<Vec<_>>(),
            vec![Some(0.0), None, None, None]
        );
        let mut json: serde_json::Value = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        json["daily"]["precipitation_sum"] = serde_json::json!([null, 0.0]);
        json["hourly"]
            .as_object_mut()
            .unwrap()
            .remove("precipitation");
        let raw: Raw = serde_json::from_value(json).unwrap();
        assert_eq!(raw.daily.precipitation_sum, vec![None, Some(0.0)]);
        assert!(raw.hourly.precipitation.is_empty());
    }

    #[test]
    fn preceding_hour_rain_is_normalized_without_delaying_the_forecast() {
        let mut raw: Raw = serde_json::from_str(CURRENT_SAMPLE).unwrap();
        raw.hourly.time = vec![0, 3600, 7200];
        raw.hourly.precipitation = vec![Some(10.0), Some(0.4), Some(0.0)];
        raw.hourly.precipitation_probability = vec![Some(100), Some(50), Some(0)];
        raw.hourly.temperature_2m = vec![Some(70.0), Some(80.0), Some(90.0)];
        let snapshot = raw.into_snapshot();
        assert_eq!(snapshot.hourly[0].temp_f, Some(70.0));
        assert_eq!(snapshot.hourly[0].precip_in, Some(0.4));
        assert_eq!(snapshot.hourly[0].precip_probability, Some(50));
        assert_eq!(snapshot.next_n_hours_precip_in(1, 0), Some(0.4));
        assert_eq!(snapshot.next_n_hours_precip_weighted_in(1, 0), Some(0.2));
        assert_eq!(snapshot.hourly[2].precip_in, None);
    }
}
