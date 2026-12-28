// GET /api/v1/radar/precip?bbox=minLon,minLat,maxLon,maxLat
//
// Short-range precipitation forecast grid for the radar map. Returns a
// stack of 8 future 15-minute frames (the next 2 hours), each a flat
// row-major array of 64 mm-per-15-min values starting at the NW corner,
// plus a `max_mm` scale hint. The frontend animates these as a
// nowcast-style precipitation overlay.
//
// Built server-side from ONE batched Open-Meteo call, modeled exactly on
// windgrid: comma-separated latitude/longitude lists return one result
// object per point in request order. The grid is clamped to 8x8 = 64
// points (about 1 KB of 2-decimal coords) and responses are cached ~15
// minutes keyed on the rounded grid + model so map panning does not
// hammer upstream. An answer up to two hours old is served at once while
// a new one is fetched behind it: 16 frames are kept, so the 8 returned
// always lie ahead of the clock.
//
// Open-Meteo `minutely_15=precipitation` gives millimetres per 15 min on
// a 15-minute time axis; we keep timezone=GMT (the upstream default when
// no timezone parameter is sent) so "now" math is a simple lexical
// compare. The configured open_meteo model is honored (`&models=`
// appended for non-default, same rule as the forecast refresher); the
// two hard-regional models return HTTP 400 outside their domain, which
// surfaces here as a 502 the frontend degrades on silently.

use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use serde::Deserialize;
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

use crate::config_files::FileConfigStore;
use crate::forecast::model_catalog::DEFAULT_MODEL;
use crate::forecast_feed::open_meteo::configured_open_meteo_model;
use crate::net;
use crate::persistence::upstream_cache::{KeptAnswers, FETCHED_HEADER, PRECIP};
use crate::persistence::UpstreamCacheStore;
use crate::ports::config_store::ConfigStore;

/// Grid points per axis: 8x8 = 64 upstream locations, comfortably inside
/// both verified Open-Meteo ceilings (URL length and free-tier quota
/// burn) while dense enough for a readable precipitation field. Matches
/// windgrid so the two overlays register cell-for-cell.
const GRID_N: usize = 8;
/// Number of future 15-minute frames returned (the next 2 hours).
const FRAMES: usize = 8;
/// Frames kept from one fetch: the ones served and, for as long as an answer
/// may be used (`PRECIP.hard_s`), the ones that move up as time passes.
const KEPT_FRAMES: usize = FRAMES + (PRECIP.hard_s / (15 * 60)) as usize;
/// Where the forecast is asked for. A test points a state at its own server.
const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";

#[derive(Clone)]
pub struct PrecipState {
    client: reqwest::Client,
    cfg_store: Option<Arc<FileConfigStore>>,
    /// Answers by map view and model, in memory and across restarts; ages in
    /// `persistence::upstream_cache`.
    answers: KeptAnswers,
    forecast_url: String,
}

impl PrecipState {
    pub fn new(cfg_store: Option<Arc<FileConfigStore>>, kept: Option<UpstreamCacheStore>) -> Self {
        // Same HTTP discipline as windgrid: bounded timeout, the derived
        // per-install User-Agent (net::client). 15s because the batched
        // 64-point call is heavier than the single-point forecast.
        let client = net::client(Duration::from_secs(15));
        Self {
            client,
            cfg_store,
            answers: KeptAnswers::new(PRECIP, is_usable, kept),
            forecast_url: FORECAST_URL.to_string(),
        }
    }
}

pub fn router(state: PrecipState) -> Router {
    Router::new()
        .route("/precip", get(precip))
        .with_state(state)
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub(super) struct PrecipQuery {
    /// The corners of the map as `west,south,east,north`, in degrees.
    bbox: String,
}

/// Parsed + sanity-clamped bbox. Corners are rounded to 2 decimals
/// (about 1.1 km), which keeps the upstream URL short and makes the
/// cache key stable across sub-rounding map pans.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bbox {
    min_lon: f64,
    min_lat: f64,
    max_lon: f64,
    max_lat: f64,
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn parse_bbox(s: &str) -> Result<Bbox, String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err("bbox must be minLon,minLat,maxLon,maxLat".into());
    }
    let mut v = [0f64; 4];
    for (i, p) in parts.iter().enumerate() {
        let n: f64 = p
            .trim()
            .parse()
            .map_err(|_| format!("bbox component '{}' is not a number", p.trim()))?;
        if !n.is_finite() {
            return Err(format!("bbox component '{}' is not finite", p.trim()));
        }
        v[i] = n;
    }
    // Sanity-clamp to plausible degrees. Latitude stops at the web
    // mercator limit Leaflet itself renders to, so a fully zoomed-out map
    // still produces a valid grid instead of polar nonsense.
    let min_lon = round2(v[0].clamp(-180.0, 180.0));
    let min_lat = round2(v[1].clamp(-85.0, 85.0));
    let max_lon = round2(v[2].clamp(-180.0, 180.0));
    let max_lat = round2(v[3].clamp(-85.0, 85.0));
    // Degenerate after clamp+rounding (inverted, empty, or thinner than
    // the 2-decimal coordinate resolution) is a client error.
    if max_lon - min_lon < 0.01 || max_lat - min_lat < 0.01 {
        return Err("bbox is empty or inverted after clamping".into());
    }
    Ok(Bbox {
        min_lon,
        min_lat,
        max_lon,
        max_lat,
    })
}

/// Grid geometry: la1/lo1 = NW corner, la2/lo2 = SE corner, dx/dy =
/// positive cell size in degrees, points emitted row-major from the NW
/// corner. Identical convention to windgrid so the overlays align.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Grid {
    la1: f64,
    lo1: f64,
    la2: f64,
    lo2: f64,
    dx: f64,
    dy: f64,
}

impl Grid {
    fn from_bbox(b: &Bbox) -> Self {
        Self {
            la1: b.max_lat,
            lo1: b.min_lon,
            la2: b.min_lat,
            lo2: b.max_lon,
            dx: (b.max_lon - b.min_lon) / (GRID_N - 1) as f64,
            dy: (b.max_lat - b.min_lat) / (GRID_N - 1) as f64,
        }
    }

    /// Comma-separated latitude/longitude lists in row-major order from
    /// the NW corner: rows north to south, columns west to east. The
    /// batched Open-Meteo response preserves this order, so the per-point
    /// results map 1:1 onto the values arrays.
    fn coord_csv(&self) -> (String, String) {
        let mut lats = Vec::with_capacity(GRID_N * GRID_N);
        let mut lons = Vec::with_capacity(GRID_N * GRID_N);
        for row in 0..GRID_N {
            let lat = self.la1 - self.dy * row as f64;
            for col in 0..GRID_N {
                lats.push(format!("{:.2}", lat));
                lons.push(format!("{:.2}", self.lo1 + self.dx * col as f64));
            }
        }
        (lats.join(","), lons.join(","))
    }

    fn open_meteo_url(&self, base: &str, model: &str) -> String {
        let (lat_csv, lon_csv) = self.coord_csv();
        // Times come back in GMT (the upstream default when no timezone
        // parameter is sent), which is what the now-index math assumes.
        // forecast_minutely_15 covers ~2 hours of 15-min steps; we only
        // read the first 16 future steps but ask for a day's worth to be
        // safe across the hour boundary.
        let mut url = format!(
            "{base}?\
             latitude={lat_csv}&longitude={lon_csv}&\
             minutely_15=precipitation&\
             forecast_minutely_15=96&forecast_days=1"
        );
        if model != DEFAULT_MODEL {
            url.push_str("&models=");
            url.push_str(model);
        }
        url
    }

    /// Cache key: corners scaled to 2-decimal integers + the model, so
    /// every pan landing on the same rounded grid hits the same entry.
    /// `v2`: a body kept under the older key can hold 0 for a missing value.
    fn cache_key(&self, model: &str) -> String {
        let hundredths = |v: f64| (v * 100.0).round() as i64;
        format!(
            "v2,{},{},{},{},{model}",
            hundredths(self.la1),
            hundredths(self.lo1),
            hundredths(self.la2),
            hundredths(self.lo2),
        )
    }
}

/// Round mm to 2 decimals to keep the 512-value payload small and free
/// of 17-digit float noise.
fn round2_mm(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// First 15-minute step strictly after `now_iso` in an Open-Meteo
/// minutely_15 time array ("2026-06-12T14:15" strings, GMT). ISO strings
/// sort lexically. Returns None if the array ends at or before now.
fn first_future_index(times: &[String], now_iso: &str) -> Option<usize> {
    times.iter().position(|t| t.as_str() > now_iso)
}

// Batched Open-Meteo response: a top-level JSON array of per-location
// results (elements past the first also carry a location_id field, which
// we don't need: order matches the request lists).

#[derive(Deserialize)]
struct RawPoint {
    minutely_15: RawPrecip,
}

#[derive(Deserialize)]
struct RawPrecip {
    time: Vec<String>,
    precipitation: Vec<Option<f64>>,
}

/// One animation frame: a unix-second timestamp, a lead time in minutes,
/// and the 64 mm/15-min values in NW-row-major order (same cell order as
/// windgrid's data array). `None` (null) is a point without a value.
#[derive(Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "RainFrame"))]
struct Frame {
    time: i64,
    lead_min: u32,
    values: Vec<Option<f64>>,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "RainForecast"))]
pub(super) struct PrecipResponse {
    bounds: Bounds,
    rows: usize,
    cols: usize,
    interval_min: u32,
    max_mm: f64,
    frames: Vec<Frame>,
}

#[derive(Serialize, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "MapBounds"))]
struct Bounds {
    north: f64,
    south: f64,
    west: f64,
    east: f64,
}

/// Parse an Open-Meteo GMT minutely_15 timestamp ("2026-06-12T14:15") to
/// unix seconds. Returns None on a malformed string.
fn iso_gmt_to_unix(s: &str) -> Option<i64> {
    use chrono::{NaiveDateTime, TimeZone, Utc};
    let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M").ok()?;
    Some(Utc.from_utc_datetime(&naive).timestamp())
}

/// Lead time label of the frame at `index` steps ahead.
fn lead_min(index: usize) -> u32 {
    ((index + 1) * 15) as u32
}

/// Build the response, `frame_count` frames long, from the 64 per-point precipitation series.
/// `points` must already be length GRID_N*GRID_N in grid order. Returns
/// an error string if the upstream minutely_15 window has no future
/// steps. Pulled out of the handler so it is unit-testable.
fn build_response(
    bbox: &Bbox,
    points: &[RawPoint],
    now_iso: &str,
    frame_count: usize,
) -> Result<PrecipResponse, String> {
    let times = &points[0].minutely_15.time;
    let start = first_future_index(times, now_iso)
        .ok_or_else(|| "open-meteo minutely_15 window has no future steps".to_string())?;

    let mut max_mm = 0.0f64;
    let mut frames = Vec::with_capacity(frame_count);
    for f in 0..frame_count {
        let step = start + f;
        // The minutely_15 window should comfortably cover the future
        // steps; if it somehow runs short, stop early rather than fail.
        let Some(t) = times.get(step) else { break };
        let unix = iso_gmt_to_unix(t)
            .ok_or_else(|| format!("open-meteo minutely_15 time '{t}' is not GMT ISO"))?;
        let mut values = Vec::with_capacity(GRID_N * GRID_N);
        for p in points {
            // A null (model hole at one grid point) stays null: unknown,
            // not dry. It does not fail the whole frame.
            let mm = p
                .minutely_15
                .precipitation
                .get(step)
                .copied()
                .flatten()
                .map(|mm| round2_mm(mm.max(0.0)));
            max_mm = max_mm.max(mm.unwrap_or(0.0));
            values.push(mm);
        }
        frames.push(Frame {
            time: unix,
            lead_min: lead_min(f),
            values,
        });
    }

    Ok(PrecipResponse {
        bounds: Bounds {
            north: bbox.max_lat,
            south: bbox.min_lat,
            west: bbox.min_lon,
            east: bbox.max_lon,
        },
        rows: GRID_N,
        cols: GRID_N,
        interval_min: 15,
        max_mm: round2_mm(max_mm),
        frames,
    })
}

fn error_json(status: StatusCode, msg: String) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

async fn precip(State(st): State<PrecipState>, Query(q): Query<PrecipQuery>) -> Response {
    let bbox = match parse_bbox(&q.bbox) {
        Ok(b) => b,
        Err(msg) => return error_json(StatusCode::BAD_REQUEST, msg),
    };
    let grid = Grid::from_bbox(&bbox);

    // Honor the configured open_meteo model, same resolution rule as the
    // forecast refresher (first open_meteo source entry).
    let model = match &st.cfg_store {
        Some(cs) => match cs.load().await {
            Ok(cfg) => configured_open_meteo_model(&cfg),
            Err(_) => DEFAULT_MODEL.to_string(),
        },
        None => DEFAULT_MODEL.to_string(),
    };

    let url = grid.open_meteo_url(&st.forecast_url, &model);
    let client = st.client.clone();
    let answer = st
        .answers
        .answer(&grid.cache_key(&model), move || async move {
            fetch_steps(&client, &url, &bbox)
                .await
                .inspect_err(|msg| tracing::warn!(error = %msg, "precip upstream fetch failed"))
        })
        .await;
    let kept = match answer {
        Ok(kept) => kept,
        Err(msg) => return error_json(StatusCode::BAD_GATEWAY, msg),
    };
    match steps_ahead(&kept.body, kept.as_of) {
        Some(body) => (
            [(FETCHED_HEADER, kept.fetched_epoch.to_string())],
            Json(body),
        )
            .into_response(),
        None => error_json(
            StatusCode::BAD_GATEWAY,
            "open-meteo minutely_15 window has no future steps".into(),
        ),
    }
}

/// One upstream request, as the body that is kept: the frames served now and
/// the ones a later request will need.
async fn fetch_steps(client: &reqwest::Client, url: &str, bbox: &Bbox) -> Result<String, String> {
    let points = fetch_points(client, url).await?;
    if points.len() != GRID_N * GRID_N {
        return Err(format!(
            "open-meteo returned {} points, expected {}",
            points.len(),
            GRID_N * GRID_N
        ));
    }
    let now_iso = chrono::Utc::now().format("%Y-%m-%dT%H:%M").to_string();
    let steps = build_response(bbox, &points, &now_iso, KEPT_FRAMES)?;
    serde_json::to_string(&steps).map_err(|e| format!("precip serialize: {e}"))
}

/// What a kept body says from `now` on: the next `FRAMES` steps, with lead
/// times counted from now. A step whose time has come is not a forecast any
/// more. None when no step is ahead.
fn steps_ahead(body: &str, now: i64) -> Option<PrecipResponse> {
    let mut kept: PrecipResponse = serde_json::from_str(body).ok()?;
    kept.frames.retain(|f| f.time > now);
    kept.frames.truncate(FRAMES);
    for (i, frame) in kept.frames.iter_mut().enumerate() {
        frame.lead_min = lead_min(i);
    }
    kept.max_mm = kept
        .frames
        .iter()
        .flat_map(|f| f.values.iter().copied().flatten())
        .fold(0.0, f64::max);
    (!kept.frames.is_empty()).then_some(kept)
}

fn is_usable(body: &str, now: i64) -> bool {
    steps_ahead(body, now).is_some()
}

async fn fetch_points(client: &reqwest::Client, url: &str) -> Result<Vec<RawPoint>, String> {
    client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("GET open-meteo precip: {e}"))?
        .error_for_status()
        .map_err(|e| format!("open-meteo non-2xx: {e}"))?
        .json()
        .await
        .map_err(|e| format!("decode open-meteo precip json: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn bbox_parses_and_rounds() {
        let b = parse_bbox("-82.004,28.296,-81.3,29.0").unwrap();
        assert_eq!(
            b,
            Bbox {
                min_lon: -82.0,
                min_lat: 28.3,
                max_lon: -81.3,
                max_lat: 29.0,
            }
        );
    }

    #[test]
    fn bbox_clamps_to_plausible_degrees() {
        let b = parse_bbox("-400,-95,400,95").unwrap();
        assert_eq!(
            b,
            Bbox {
                min_lon: -180.0,
                min_lat: -85.0,
                max_lon: 180.0,
                max_lat: 85.0,
            }
        );
    }

    #[test]
    fn malformed_bboxes_are_rejected() {
        for bad in [
            "",
            "1,2,3",
            "1,2,3,4,5",
            "a,2,3,4",
            "NaN,2,3,4",
            "inf,2,3,4",
            "-81.3,28.3,-82.0,29.0",
            "-82.0,29.0,-81.3,28.3",
            "-81.4,28.5,-81.4,28.5",
            "-81.401,28.5,-81.399,29.0",
        ] {
            assert!(parse_bbox(bad).is_err(), "'{bad}' should be rejected");
        }
    }

    #[test]
    fn grid_geometry_is_consistent_with_the_bbox() {
        let b = parse_bbox("-82.0,28.3,-81.3,29.0").unwrap();
        let g = Grid::from_bbox(&b);
        assert_eq!((g.la1, g.lo1), (29.0, -82.0));
        assert_eq!((g.la2, g.lo2), (28.3, -81.3));
        assert!(close(g.dx, 0.1) && close(g.dy, 0.1), "({}, {})", g.dx, g.dy);
        assert!(close(g.la1 - g.dy * (GRID_N - 1) as f64, g.la2));
        assert!(close(g.lo1 + g.dx * (GRID_N - 1) as f64, g.lo2));
    }

    #[test]
    fn coord_csv_is_row_major_from_nw() {
        let b = parse_bbox("-82.0,28.3,-81.3,29.0").unwrap();
        let g = Grid::from_bbox(&b);
        let (lats, lons) = g.coord_csv();
        let lats: Vec<&str> = lats.split(',').collect();
        let lons: Vec<&str> = lons.split(',').collect();
        assert_eq!(lats.len(), 64);
        assert_eq!(lons.len(), 64);
        // First point NW, end of first row NE, last point SE.
        assert_eq!((lats[0], lons[0]), ("29.00", "-82.00"));
        assert_eq!((lats[7], lons[7]), ("29.00", "-81.30"));
        assert_eq!((lats[63], lons[63]), ("28.30", "-81.30"));
    }

    #[test]
    fn url_carries_minutely_15_and_models_only_when_pinned() {
        let g = Grid::from_bbox(&parse_bbox("-82.0,28.3,-81.3,29.0").unwrap());
        let plain = g.open_meteo_url(FORECAST_URL, "best_match");
        assert!(!plain.contains("models="));
        assert!(plain.contains("minutely_15=precipitation"));
        assert!(plain.contains("forecast_minutely_15=96"));
        let pinned = g.open_meteo_url(FORECAST_URL, "gfs_seamless");
        assert_eq!(pinned, format!("{plain}&models=gfs_seamless"));
    }

    #[test]
    fn first_future_index_finds_first_step_after_now() {
        // A clean 15-min ladder across the hour boundary.
        let times: Vec<String> = vec![
            "2026-06-12T14:00".into(),
            "2026-06-12T14:15".into(),
            "2026-06-12T14:30".into(),
            "2026-06-12T14:45".into(),
            "2026-06-12T15:00".into(),
        ];
        // now exactly on a step -> next step is strictly greater.
        assert_eq!(first_future_index(&times, "2026-06-12T14:15"), Some(2));
        // now between steps -> first step after.
        assert_eq!(first_future_index(&times, "2026-06-12T14:20"), Some(2));
        // now before the window -> first element.
        assert_eq!(first_future_index(&times, "2026-06-12T13:00"), Some(0));
        // now after the window -> none.
        assert_eq!(first_future_index(&times, "2026-06-12T16:00"), None);
    }

    #[test]
    fn iso_gmt_to_unix_matches_known_epoch() {
        // 2026-06-12T14:15Z = 1781273700 (verified via epoch math).
        assert_eq!(iso_gmt_to_unix("2026-06-12T14:15"), Some(1781273700));
        assert_eq!(iso_gmt_to_unix("garbage"), None);
    }

    /// Synthetic 2-point grid would not satisfy the GRID_N*GRID_N
    /// handler check, but build_response only needs points[0] for the
    /// time axis and iterates whatever points it is given, so we feed it
    /// a full 64-point grid where each point carries the same series and
    /// assert the frame assembly, lead times, and max_mm.
    #[test]
    fn build_response_assembles_eight_future_frames() {
        // A 15-min ladder of 12 steps starting at 14:00. "now" is
        // 14:07, so the first future step is index 1 (14:15) and we take
        // 8 frames: 14:15 .. 16:00.
        let times: Vec<String> = (0..12)
            .map(|i| {
                let mins = i * 15;
                let h = 14 + mins / 60;
                let m = mins % 60;
                format!("2026-06-12T{h:02}:{m:02}")
            })
            .collect();
        // precipitation: ramp 0.0, 0.1, 0.2, ... so frame f (step 1+f)
        // for every point is (1+f)*0.1 mm.
        let precip: Vec<Option<f64>> = (0..12).map(|i| Some((i as f64) * 0.1)).collect();
        let mk_point = || RawPoint {
            minutely_15: RawPrecip {
                time: times.clone(),
                precipitation: precip.clone(),
            },
        };
        let points: Vec<RawPoint> = (0..GRID_N * GRID_N).map(|_| mk_point()).collect();
        let bbox = parse_bbox("-82.0,28.3,-81.3,29.0").unwrap();

        let r = build_response(&bbox, &points, "2026-06-12T14:07", FRAMES).unwrap();
        assert_eq!(r.rows, 8);
        assert_eq!(r.cols, 8);
        assert_eq!(r.interval_min, 15);
        assert_eq!(r.frames.len(), 8);
        // bounds mirror the bbox.
        assert!(close(r.bounds.north, 29.0) && close(r.bounds.south, 28.3));
        assert!(close(r.bounds.west, -82.0) && close(r.bounds.east, -81.3));
        // lead_min ladder.
        let leads: Vec<u32> = r.frames.iter().map(|f| f.lead_min).collect();
        assert_eq!(leads, vec![15, 30, 45, 60, 75, 90, 105, 120]);
        // Each frame carries 64 values, all equal to that step's ramp
        // value: frame 0 = step 1 = 0.1 mm, frame 7 = step 8 = 0.8 mm.
        for (f, frame) in r.frames.iter().enumerate() {
            assert_eq!(frame.values.len(), 64);
            let expected = round2_mm(((f + 1) as f64) * 0.1);
            for v in &frame.values {
                let v = v.expect("every point has a value");
                assert!(close(v, expected), "frame {f}: {v} != {expected}");
            }
        }
        // First frame timestamp is 14:15Z.
        assert_eq!(
            r.frames[0].time,
            iso_gmt_to_unix("2026-06-12T14:15").unwrap()
        );
        // max_mm is the 8th step value, 0.8.
        assert!(close(r.max_mm, 0.8), "max_mm was {}", r.max_mm);
    }

    #[test]
    fn build_response_keeps_a_missing_value_null() {
        let times: Vec<String> = (0..10)
            .map(|i| {
                let mins = i * 15;
                let h = 14 + mins / 60;
                let m = mins % 60;
                format!("2026-06-12T{h:02}:{m:02}")
            })
            .collect();
        let answer = |series: &dyn Fn(usize) -> Vec<Option<f64>>| {
            let points: Vec<RawPoint> = (0..GRID_N * GRID_N)
                .map(|i| RawPoint {
                    minutely_15: RawPrecip {
                        time: times.clone(),
                        precipitation: series(i),
                    },
                })
                .collect();
            let bbox = parse_bbox("-82.0,28.3,-81.3,29.0").unwrap();
            serde_json::to_value(
                build_response(&bbox, &points, "2026-06-12T13:00", FRAMES).unwrap(),
            )
            .unwrap()
        };

        // Point 0 has no value, point 1 a series that ends early, point 2
        // a measured zero, the others rain.
        let r = answer(&|i| match i {
            0 => vec![None; 10],
            1 => vec![],
            2 => vec![Some(0.0); 10],
            _ => vec![Some(1.5); 10],
        });
        assert_eq!(r["max_mm"], json!(1.5));
        for frame in r["frames"].as_array().unwrap() {
            assert_eq!(frame["values"][0], json!(null));
            assert_eq!(frame["values"][1], json!(null));
            assert_eq!(frame["values"][2], json!(0.0));
            assert_eq!(frame["values"][3], json!(1.5));
        }

        // No point has a value: the frames are still sent, all null.
        let r = answer(&|_| vec![None; 10]);
        assert_eq!(r["max_mm"], json!(0.0));
        assert_eq!(r["frames"].as_array().unwrap().len(), FRAMES);
        for frame in r["frames"].as_array().unwrap() {
            assert_eq!(frame["values"], json!(vec![None::<f64>; GRID_N * GRID_N]));
        }
    }

    #[test]
    fn build_response_errors_when_no_future_steps() {
        let times: Vec<String> = vec!["2026-06-12T14:00".into(), "2026-06-12T14:15".into()];
        let precip: Vec<Option<f64>> = vec![Some(1.0), Some(1.0)];
        let mk_point = || RawPoint {
            minutely_15: RawPrecip {
                time: times.clone(),
                precipitation: precip.clone(),
            },
        };
        let points: Vec<RawPoint> = (0..GRID_N * GRID_N).map(|_| mk_point()).collect();
        let bbox = parse_bbox("-82.0,28.3,-81.3,29.0").unwrap();
        // "now" past the window.
        assert!(build_response(&bbox, &points, "2026-06-12T18:00", FRAMES).is_err());
    }

    #[test]
    fn cache_key_is_stable_across_subrounding_pans() {
        let a = Grid::from_bbox(&parse_bbox("-82.001,28.299,-81.302,29.004").unwrap());
        let b = Grid::from_bbox(&parse_bbox("-81.996,28.301,-81.297,28.996").unwrap());
        assert_eq!(a.cache_key("best_match"), b.cache_key("best_match"));
        assert_ne!(a.cache_key("best_match"), a.cache_key("gfs_seamless"));
    }

    // ---- kept answers, against a stand-in outside service -----------------

    use crate::persistence::upstream_cache::test_support::{
        age, answer_with, read, requests, size, store,
    };
    use wiremock::{MockServer, ResponseTemplate};

    /// A day of 15-minute steps from now, with the same amount everywhere.
    fn upstream(mm: f64) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(upstream_points(mm))
    }

    fn upstream_points(mm: f64) -> Vec<serde_json::Value> {
        let start = chrono::Utc::now().timestamp() / 900 * 900;
        let time: Vec<String> = (0..96)
            .map(|i| {
                chrono::DateTime::from_timestamp(start + i * 900, 0)
                    .unwrap()
                    .format("%Y-%m-%dT%H:%M")
                    .to_string()
            })
            .collect();
        let point = json!({"minutely_15": {"time": time, "precipitation": vec![mm; 96]}});
        vec![point; GRID_N * GRID_N]
    }

    fn value(body: &serde_json::Value) -> f64 {
        assert_eq!(body["frames"].as_array().unwrap().len(), FRAMES);
        body["max_mm"].as_f64().unwrap()
    }

    fn started(server: &MockServer, kept: &UpstreamCacheStore) -> PrecipState {
        let mut state = PrecipState::new(None, Some(kept.clone()));
        state.forecast_url = server.uri();
        state
    }

    async fn ask(state: &PrecipState, bbox: &str) -> (u16, Option<i64>, serde_json::Value) {
        let query = PrecipQuery { bbox: bbox.into() };
        read(precip(State(state.clone()), Query(query)).await).await
    }

    const VIEW: &str = "-82.0,28.3,-81.3,29.0";

    #[tokio::test]
    async fn a_restart_inside_the_fresh_time_asks_nothing() {
        let (server, kept) = (MockServer::start().await, store());
        answer_with(&server, upstream(0.1)).await;
        let first = ask(&started(&server, &kept), VIEW).await;
        assert_eq!(first.0, 200);
        assert!(first.1.is_some(), "the answer says when it was fetched");
        assert_eq!(requests(&server).await, 1);

        let restarted = started(&server, &kept);
        assert_eq!(ask(&restarted, VIEW).await, first);
        assert_eq!(ask(&restarted, VIEW).await, first);
        assert_eq!(requests(&server).await, 1);
        let (rows, bytes) = size(&kept, &PRECIP).await;
        assert_eq!(rows, 1);
        assert!(bytes < 8 * 1024, "{bytes} bytes");
    }

    #[tokio::test]
    async fn a_missing_value_stays_missing_through_the_table() {
        let (server, kept) = (MockServer::start().await, store());
        let grid = Grid::from_bbox(&parse_bbox(VIEW).unwrap());
        let key = grid.cache_key(DEFAULT_MODEL);
        let mut points = upstream_points(1.5);
        points[0]["minutely_15"]["precipitation"] = json!(vec![None::<f64>; 96]);
        points[1]["minutely_15"]["precipitation"] = json!(vec![0.0; 96]);
        answer_with(&server, ResponseTemplate::new(200).set_body_json(&points)).await;

        // What the version before this one kept, with 0 for the missing value.
        let invented = build_response(
            &parse_bbox(VIEW).unwrap(),
            &serde_json::from_value::<Vec<RawPoint>>(json!(upstream_points(0.0))).unwrap(),
            &chrono::Utc::now().format("%Y-%m-%dT%H:%M").to_string(),
            KEPT_FRAMES,
        )
        .unwrap();
        let old_key = key.strip_prefix("v2,").unwrap();
        let old_body = serde_json::to_string(&invented).unwrap();
        let now = chrono::Utc::now().timestamp();
        kept.put(&PRECIP, old_key, now, &old_body).await;

        let first = ask(&started(&server, &kept), VIEW).await;
        assert_eq!(requests(&server).await, 1, "the old row is not used");
        assert_eq!(value(&first.2), 1.5);
        for frame in first.2["frames"].as_array().unwrap() {
            assert_eq!(frame["values"][0], json!(null));
            assert_eq!(frame["values"][1], json!(0.0));
            assert_eq!(frame["values"][2], json!(1.5));
        }
        assert_eq!(ask(&started(&server, &kept), VIEW).await, first);
        assert_eq!(requests(&server).await, 1, "the second came from the table");
    }

    #[tokio::test]
    async fn past_the_fresh_time_ten_requests_get_the_kept_answer_and_one_refresh_runs() {
        let (server, kept) = (MockServer::start().await, store());
        answer_with(&server, upstream(0.1)).await;
        ask(&started(&server, &kept), VIEW).await;
        age(&kept, &PRECIP, PRECIP.fresh_s + 60).await;
        let slow = upstream(0.5).set_delay(Duration::from_millis(500));
        answer_with(&server, slow).await;

        let restarted = started(&server, &kept);
        let ten = futures::future::join_all((0..10).map(|_| ask(&restarted, VIEW))).await;
        for answer in &ten {
            assert_eq!((answer.0, value(&answer.2)), (200, 0.1), "nobody waited");
            assert_eq!(answer.1, ten[0].1);
        }
        let mut latest = ten[0].clone();
        for _ in 0..200 {
            if value(&latest.2) != 0.1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
            latest = ask(&restarted, VIEW).await;
        }
        assert_eq!(
            value(&latest.2),
            0.5,
            "the next request gets the new answer"
        );
        assert!(latest.1 > ten[0].1);
        assert_eq!(requests(&server).await, 1);
    }

    #[tokio::test]
    async fn an_outage_shows_the_kept_answer_until_the_hard_limit() {
        let (server, kept) = (MockServer::start().await, store());
        answer_with(&server, upstream(0.1)).await;
        ask(&started(&server, &kept), VIEW).await;
        answer_with(&server, ResponseTemplate::new(503)).await;

        age(&kept, &PRECIP, PRECIP.fresh_s + 60).await;
        let answer = ask(&started(&server, &kept), VIEW).await;
        assert_eq!((answer.0, value(&answer.2)), (200, 0.1));
        let elsewhere = ask(&started(&server, &kept), "-80.0,28.3,-79.3,29.0").await;
        assert_eq!(elsewhere.0, 502, "nothing kept for that view");

        age(&kept, &PRECIP, PRECIP.hard_s - PRECIP.fresh_s).await;
        assert_eq!(ask(&started(&server, &kept), VIEW).await.0, 502);
    }

    #[test]
    fn a_kept_body_serves_only_steps_still_ahead_with_their_own_lead() {
        let fetched = iso_gmt_to_unix("2026-06-12T14:15").unwrap();
        let time: Vec<String> = (0..40)
            .map(|i| {
                chrono::DateTime::from_timestamp(fetched + i * 900, 0)
                    .unwrap()
                    .format("%Y-%m-%dT%H:%M")
                    .to_string()
            })
            .collect();
        let precipitation: Vec<Option<f64>> = (0..40).map(|i| Some(f64::from(i))).collect();
        let points: Vec<RawPoint> = (0..GRID_N * GRID_N)
            .map(|_| RawPoint {
                minutely_15: RawPrecip {
                    time: time.clone(),
                    precipitation: precipitation.clone(),
                },
            })
            .collect();
        let bbox = parse_bbox(VIEW).unwrap();
        let kept = build_response(&bbox, &points, "2026-06-12T14:15", KEPT_FRAMES).unwrap();
        let body = serde_json::to_string(&kept).unwrap();

        for minutes in [0, 14, 15, 50, 119] {
            let now = fetched + minutes * 60;
            let served = steps_ahead(&body, now).unwrap();
            assert_eq!(served.frames.len(), FRAMES, "{minutes} minutes later");
            for (i, frame) in served.frames.iter().enumerate() {
                let lead_s = frame.time - now;
                let label_s = i64::from(frame.lead_min) * 60;
                assert!(lead_s > 0 && (0..900).contains(&(label_s - lead_s)));
                assert_eq!(frame.lead_min, lead_min(i));
                // The amount is the one forecast for that very step.
                assert_eq!(frame.values[0], Some(((frame.time - fetched) / 900) as f64));
            }
            assert_eq!(Some(served.max_mm), served.frames[FRAMES - 1].values[0]);
        }
        assert!(steps_ahead(&body, fetched + 5 * 3600).is_none());
        assert!(steps_ahead("{}", fetched).is_none());
    }
}
