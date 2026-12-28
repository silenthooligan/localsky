// Generic HTTP/REST controller for DIY / ESP32 irrigation boards.
//
// LocalSky drives the board over a tiny, documented REST contract. Any board
// that implements these five endpoints is a first-class controller, with full
// status readback, zone discovery, and a wizard "test connection" experience,
// unlike the fire-and-forget mqtt_command sink.
//
//   GET  {base}/status          -> { "firmware": "1.0",                  (optional)
//                                     "zones": [ { "id": "1",
//                                                  "running": true,
//                                                  "remaining_s": 120 } ],
//                                     "flow_gpm": 0.0,                    (optional)
//                                     "rain": false }                    (optional)
//                                  A zone without "running" is in an unknown
//                                  state, not a closed one.
//   GET  {base}/zones           -> { "zones": [ { "id": "1", "name": "Back Yard" } ] }
//   POST {base}/zone/{id}/run     body { "seconds": 600 }
//   POST {base}/zone/{id}/stop
//   POST {base}/stop_all
//
// Auth is an optional bearer token sent as `Authorization: Bearer <token>`.
// Success is any HTTP 2xx; 401 is mapped to AuthFailed.
//
// Zone <-> board mapping: the board identifies each zone by an `id` (the field
// it returns in /status and /zones, and the {id} segment in run/stop URLs). On
// the LocalSky side that same id is stored as the zone's `controller_station`.
// So: board `id` == LocalSky `controller_station` (any string the board uses,
// e.g. "1" or "back_yard").
//
// Every request goes through net::safe_fetch (SSRF-hardened, IP-pinned, no
// redirects) so an operator-supplied base_url can't be turned into an exfil
// channel. RFC1918/ULA stays allowed because DIY boards live on the LAN.

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use tracing::warn;

use crate::config::schema::HttpGenericConfig;
use crate::controllers::zone_map::ZoneMap;
use crate::model::ValveUnread;
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, DiscoveredZone,
    IrrigationController, RunHandle, RunRecord, ZoneRuntimeStatus,
};

/// Per-request HTTP timeout. DIY boards are on the LAN; keep it tight.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

use crate::controllers::guard::RUN_SECONDS_MAX;

pub struct HttpGeneric {
    id: String,
    config: HttpGenericConfig,
    /// Zone slug <-> board station id (the `id` the board uses in /status,
    /// /zones and the run/stop URLs). Built from config.zones before
    /// construction; the wizard test controller passes an empty map.
    zones: ZoneMap<String>,
    /// The test's own board. The guarded client refuses its loopback address.
    #[cfg(test)]
    fake: bool,
}

#[derive(Debug, Deserialize)]
struct StatusResponse {
    #[serde(default)]
    firmware: Option<String>,
    #[serde(default)]
    zones: Vec<StatusZone>,
    #[serde(default)]
    flow_gpm: Option<f64>,
    #[serde(default)]
    rain: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct StatusZone {
    id: String,
    /// Left out, the board has not said whether the valve is open.
    #[serde(default)]
    running: Option<bool>,
    #[serde(default)]
    remaining_s: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ZonesResponse {
    #[serde(default)]
    zones: Vec<ZonesEntry>,
}

#[derive(Debug, Deserialize)]
struct ZonesEntry {
    id: String,
    #[serde(default)]
    name: Option<String>,
}

impl HttpGeneric {
    pub fn new(
        id: impl Into<String>,
        config: HttpGenericConfig,
        zone_to_station: HashMap<String, String>,
    ) -> Result<Self, ControllerError> {
        Ok(Self {
            id: id.into(),
            config,
            zones: ZoneMap::new(zone_to_station),
            #[cfg(test)]
            fake: false,
        })
    }

    async fn client(
        &self,
        url: &str,
    ) -> Result<(reqwest::Client, reqwest::Url), crate::net::safe_fetch::SafeFetchError> {
        #[cfg(test)]
        if self.fake {
            return Ok((crate::net::client(HTTP_TIMEOUT), url.parse().unwrap()));
        }
        crate::net::safe_fetch::build_safe_client(url, HTTP_TIMEOUT).await
    }

    fn base(&self) -> &str {
        self.config.base_url.trim_end_matches('/')
    }

    /// Reverse-map a board station id back to a LocalSky zone slug for
    /// status readback. A station the map does not know still gets a row,
    /// under a synthetic `station_<id>` slug, so an unmapped valve the board
    /// reports as running is visible rather than dropped.
    fn slug_for_station(&self, station: &str) -> String {
        self.zones
            .slug_for(&station.to_string())
            .map(str::to_string)
            .unwrap_or_else(|| format!("station_{station}"))
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
    ) -> Result<T, ControllerError> {
        let url = format!("{}{}", self.base(), path);
        let (client, safe_url) = self.client(&url).await.map_err(|e| {
            ControllerError::init(crate::net::source_failure::from_safe(
                &e,
                "HTTP controller initialize request",
            ))
        })?;
        let mut req = client.get(safe_url);
        if let Some(token) = &self.config.bearer_token {
            req = req.bearer_auth(token);
        }
        let resp = req.send().await.map_err(|e| {
            ControllerError::transport(crate::net::source_failure::from_reqwest(
                &e,
                "HTTP controller request",
            ))
        })?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "HTTP controller authentication",
            ));
        }
        if !status.is_success() {
            // Status only: never reflect the upstream body (operator-supplied
            // base_url -> SSRF exfil channel otherwise), matching sibling adapters.
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "HTTP controller response",
            ));
        }
        let body = crate::net::safe_fetch::read_body_capped(resp)
            .await
            .map_err(|e| {
                ControllerError::transport(crate::net::source_failure::from_safe(
                    &e,
                    "HTTP controller read response",
                ))
            })?;
        serde_json::from_slice(&body).map_err(|e| {
            ControllerError::remote(crate::net::source_failure::from_json(
                &e,
                "HTTP controller decode response",
            ))
        })
    }

    async fn post(&self, path: &str, body: serde_json::Value) -> Result<(), ControllerError> {
        let url = format!("{}{}", self.base(), path);
        let (client, safe_url) = self.client(&url).await.map_err(|e| {
            ControllerError::init(crate::net::source_failure::from_safe(
                &e,
                "HTTP controller initialize request",
            ))
        })?;
        let mut req = client.post(safe_url).json(&body);
        if let Some(token) = &self.config.bearer_token {
            req = req.bearer_auth(token);
        }
        let resp = req.send().await.map_err(|e| {
            ControllerError::transport(crate::net::source_failure::from_reqwest(
                &e,
                "HTTP controller request",
            ))
        })?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "HTTP controller authentication",
            ));
        }
        if !status.is_success() {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "HTTP controller response",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl IrrigationController for HttpGeneric {
    fn id(&self) -> &str {
        &self.id
    }

    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            // The contract can carry flow + rain; whether a given board
            // actually reports them is a per-device fact surfaced in status().
            flow_meter: true,
            rain_sensor: true,
            master_valve: false,
            // Independent HTTP calls per zone; the board decides if it can run
            // zones in parallel. Assume yes (it can serialize internally).
            multi_zone_parallel: true,
            history_query: false,
            remote_program_upload: false,
            water_level: false,
            per_zone_stop: true,
            duration_quantum_s: 1,
        }
    }

    fn mapped_zone_slugs(&self) -> Vec<String> {
        self.zones.slugs()
    }

    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        let station = self.zones.station_for(slug)?;
        // Defensive cap, matching the API's RUN_SECONDS_MAX (7200s = 2h). A DIY
        // board should also enforce its own max-runtime watchdog, but never
        // trust the caller to do so: a stuck-open valve is the worst case.
        let clamped = duration_s.min(RUN_SECONDS_MAX).max(1);
        if clamped != duration_s {
            warn!(
                controller = %self.id,
                slug = %slug,
                requested = duration_s,
                clamped = clamped,
                "http_generic clamping run duration to 7200s"
            );
        }
        self.post(
            &format!("/zone/{}/run", crate::text::path_segment(&station)),
            json!({ "seconds": clamped }),
        )
        .await?;
        Ok(RunHandle {
            controller_id: self.id.clone(),
            zone_slug: slug.to_string(),
            started_epoch: now_epoch(),
            planned_duration_s: clamped,
            provider_ref: Some(station),
        })
    }

    async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
        let station = self.zones.station_for(slug)?;
        self.post(
            &format!("/zone/{}/stop", crate::text::path_segment(&station)),
            json!({}),
        )
        .await
    }

    async fn stop_all(&self) -> ControllerResult<()> {
        // Prefer the single stop_all endpoint. If the board doesn't implement it
        // (or it errors), fall back to stopping each known zone individually so a
        // missing/failing endpoint never leaves valves open (mirrors mqtt_command).
        let primary = self.post("/stop_all", json!({})).await;
        if primary.is_ok() {
            return Ok(());
        }
        // Nothing to fall back to (e.g. the wizard test controller has no zone
        // map): surface the original error rather than a false success.
        if self.zones.is_empty() {
            return primary;
        }
        let mut last_err: Option<ControllerError> = None;
        for station in self.zones.as_map().values() {
            if let Err(e) = self
                .post(
                    &format!("/zone/{}/stop", crate::text::path_segment(station)),
                    json!({}),
                )
                .await
            {
                warn!(
                    controller = %self.id,
                    station = %station,
                    error = %e,
                    "http_generic stop_all fallback: per-zone stop failed"
                );
                last_err = Some(e);
            }
        }
        match last_err {
            None => Ok(()),
            Some(e) => Err(e),
        }
    }

    async fn status(&self) -> ControllerResult<ControllerStatus> {
        let r: StatusResponse = self.get_json("/status").await?;
        let zone_states = r
            .zones
            .into_iter()
            .map(|z| ZoneRuntimeStatus {
                slug: self.slug_for_station(&z.id),
                running: z.running.unwrap_or(false),
                remaining_s: z.remaining_s.filter(|_| z.running == Some(true)),
                last_run_epoch: None,
                running_known: z.running.is_some(),
            })
            .collect();
        Ok(ControllerStatus {
            observed_epoch: None,
            reachable: true,
            master_enabled: None,
            water_level_pct: None,
            rain_sensor_tripped: r.rain,
            current_program: None,
            zone_states,
            flow_gpm: r.flow_gpm,
            // A board that reports a flow_gpm field at all is declaring a flow
            // sensor is wired in (mirrors OpenSprinkler's flow_connected).
            flow_connected: r.flow_gpm.is_some(),
            firmware: r.firmware,
        })
    }

    /// The zones this answer says nothing about: `running` is left out, or the
    /// whole zone is. Some boards send it only while it is true.
    async fn unread_valves(&self, answer: &ControllerStatus) -> Vec<(String, ValveUnread)> {
        let mut unread = self.zones.slugs();
        unread.retain(|slug| {
            let mut zones = answer.zone_states.iter();
            !zones.any(|z| z.slug == *slug && z.running_known)
        });
        unread
            .into_iter()
            .map(|slug| (slug, ValveUnread::NotReported))
            .collect()
    }

    async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        // The contract has no history endpoint; the runs store holds the
        // local log.
        Ok(Vec::new())
    }

    async fn discover_zones(&self) -> ControllerResult<Vec<DiscoveredZone>> {
        let r: ZonesResponse = self.get_json("/zones").await?;
        Ok(r.zones
            .into_iter()
            .map(|z| DiscoveredZone {
                name: z
                    .name
                    .filter(|n| !n.trim().is_empty())
                    .unwrap_or_else(|| format!("Zone {}", z.id)),
                station_id: z.id,
            })
            .collect())
    }
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> HttpGenericConfig {
        HttpGenericConfig {
            base_url: "http://192.0.2.50".into(),
            bearer_token: None,
            poll_interval_s: 10,
        }
    }

    fn ctl() -> HttpGeneric {
        let mut map = HashMap::new();
        map.insert("back_yard".to_string(), "1".to_string());
        map.insert("front_yard".to_string(), "2".to_string());
        HttpGeneric::new("diy", cfg(), map).unwrap()
    }

    #[test]
    fn base_url_trims_trailing_slash() {
        let mut c = cfg();
        c.base_url = "http://board.local:8080/".into();
        let h = HttpGeneric::new("diy", c, HashMap::new()).unwrap();
        assert_eq!(h.base(), "http://board.local:8080");
    }

    #[test]
    fn station_resolution() {
        let h = ctl();
        assert_eq!(h.zones.station_for("back_yard").unwrap(), "1");
        assert!(matches!(
            h.zones.station_for("nope").unwrap_err(),
            ControllerError::ZoneUnknown(_)
        ));
        assert_eq!(h.mapped_zone_slugs(), ["back_yard", "front_yard"]);
    }

    #[test]
    fn encode_segment_passes_unreserved_and_escapes_the_rest() {
        use crate::text::path_segment as encode_segment;
        assert_eq!(encode_segment("back_yard"), "back_yard");
        assert_eq!(encode_segment("1"), "1");
        assert_eq!(encode_segment("a.b-c~d"), "a.b-c~d");
        // Path/query-structural chars are escaped so they can't inject.
        assert_eq!(encode_segment("../run"), "..%2Frun");
        assert_eq!(encode_segment("1?x=2"), "1%3Fx%3D2");
        assert_eq!(encode_segment("a b"), "a%20b");
    }

    #[test]
    fn reverse_slug_lookup_falls_back() {
        let h = ctl();
        assert_eq!(h.slug_for_station("1"), "back_yard");
        assert_eq!(h.slug_for_station("9"), "station_9");
    }

    #[test]
    fn caps_advertise_flow_and_rain() {
        let h = ctl();
        let caps = h.supports();
        assert!(caps.flow_meter);
        assert!(caps.rain_sensor);
        assert!(!caps.master_valve);
    }

    #[test]
    fn status_response_parses_contract_shape() {
        let body = serde_json::json!({
            "firmware": "1.2.0",
            "zones": [
                {"id": "1", "running": true, "remaining_s": 120},
                {"id": "2", "running": false}
            ],
            "flow_gpm": 3.5,
            "rain": false
        });
        let r: StatusResponse = serde_json::from_value(body).unwrap();
        assert_eq!(r.firmware.as_deref(), Some("1.2.0"));
        assert_eq!(r.zones.len(), 2);
        assert_eq!(r.zones[0].running, Some(true));
        assert_eq!(r.zones[0].remaining_s, Some(120));
        assert_eq!(r.flow_gpm, Some(3.5));
        assert_eq!(r.rain, Some(false));
    }

    #[test]
    fn status_response_tolerates_minimal_body() {
        // Only zones are required; everything else is optional.
        let body = serde_json::json!({ "zones": [ {"id": "1"} ] });
        let r: StatusResponse = serde_json::from_value(body).unwrap();
        assert_eq!(r.zones.len(), 1);
        assert_eq!(r.zones[0].running, None);
        assert_eq!(r.flow_gpm, None);
        assert_eq!(r.rain, None);
    }

    /// A board that does not say whether its valve is open has not said that it
    /// is closed: the stop owed since startup stays owed until it succeeds.
    #[tokio::test]
    async fn a_status_without_running_retires_no_owed_stop() {
        use crate::controllers::dispatch::Dispatcher;
        use axum::{http::StatusCode, routing, Json, Router};
        for (second, still_owed) in [
            (json!({ "id": "2" }), true),
            (json!({ "id": "2", "running": null }), true),
            (json!({ "id": "2", "running": false }), false),
        ] {
            let status = json!({ "zones": [{ "id": "1", "running": false }, second] });
            let refuse = || async { StatusCode::SERVICE_UNAVAILABLE };
            let app = Router::new()
                .route("/status", routing::get(|| async { Json(status) }))
                .route("/stop_all", routing::post(refuse))
                .route("/zone/{id}/stop", routing::post(refuse));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut board = ctl();
            board.config.base_url = format!("http://{}", listener.local_addr().unwrap());
            board.fake = true;
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

            let answer = board.status().await.unwrap();
            // Nobody waits for a word the board does not send.
            let unread = board.unread_valves(&answer).await;
            let expected = [("front_yard".to_string(), ValveUnread::NotReported)];
            assert_eq!(unread, expected[..usize::from(still_owed)]);
            let states = answer.zone_states;
            assert_eq!(states[1].running_known, !still_owed);
            assert!(!states[1].running);
            let mut db = rusqlite::Connection::open_in_memory().unwrap();
            crate::persistence::run_migrations(&mut db).unwrap();
            let ledger = crate::persistence::ActiveRunsStore::new(std::sync::Arc::new(
                tokio::sync::Mutex::new(db),
            ));
            ledger.owe_stop("diy", 900);
            let controller: std::sync::Arc<dyn IrrigationController> = std::sync::Arc::new(board);
            Dispatcher::new(Default::default(), None, Some(&ledger))
                .retry_owed_stop(&controller, 1_000)
                .await;
            assert_eq!(!ledger.owed_stops().is_empty(), still_owed);
        }
    }

    #[test]
    fn zones_response_parses_for_discovery() {
        let body = serde_json::json!({
            "zones": [ {"id": "1", "name": "Back Yard"}, {"id": "2"} ]
        });
        let r: ZonesResponse = serde_json::from_value(body).unwrap();
        assert_eq!(r.zones.len(), 2);
        assert_eq!(r.zones[0].name.as_deref(), Some("Back Yard"));
        assert_eq!(r.zones[1].name, None);
    }
}
