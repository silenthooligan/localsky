// Hunter Hydrawise cloud controller, HC v3 / HPC v6 / Pro-C upgrade
// module. Talks to app.hydrawise.com via the v1.5 "RESTful" API. Auth
// is a per-account API key (Account > Settings > API in the customer
// portal, surfaced after the user pastes the key into the wizard).
//
// Endpoints:
//   GET /api/v1/setallzones.php?period_id=999&controller_id=X&api_key=K
//      Hydrawise's "set all zones" route doubles as a stop-all (period
//      999 = "stop manually-running zones"). Per-zone start/stop go
//      through setzone.php.
//   GET /api/v1/setzone.php?action=run&period_id=999&relay_id=R&custom=S&api_key=K
//      action=run + custom=<seconds> starts a relay for that duration.
//   GET /api/v1/setzone.php?action=stop&relay_id=R&api_key=K
//      Stops a single relay immediately.
//   GET /api/v1/statusschedule.php?controller_id=X&api_key=K
//      Status: per-zone running/remaining + master valve + flow meter.
//
// Caveats:
//   - The "RESTful" API is GET-only and ignores Content-Type. Every
//     command goes in the query string.
//   - Hydrawise rate-limits to 30 calls / 5 min per api_key. status()
//     declares CLOUD_STATUS_POLL_S and the registry's throttle serves
//     the cached readback inside that window, so no throttle here.
//   - relay_id values are NOT zone numbers, they're stable Hydrawise
//     relay IDs surfaced in statusschedule.php. Two paths fill the
//     binding: the controller editor's "Scan zones" merges results into
//     `zone_relay_map`, and zone entries bound to this controller
//     (controller_station = relay id, e.g. from the wizard's import)
//     overlay that map at build time (runtime::build_controllers).

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::config::schema::HydrawiseConfig;
use crate::controllers::zone_map::ZoneMap;
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, IrrigationController,
    RunHandle, RunRecord, ZoneRuntimeStatus,
};

const API_BASE: &str = "https://app.hydrawise.com/api/v1";

pub struct Hydrawise {
    id: String,
    config: HydrawiseConfig,
    /// `API_BASE`, or a test's own server.
    api_base: String,
    client: Client,
    /// Zone slug -> Hydrawise relay_id, built from `config.zone_relay_map`
    /// at construction. Commands look up the relay for a slug; status()
    /// walks it the other way (relay_id -> slug).
    zones: ZoneMap<i64>,
    last_status: Arc<Mutex<Option<ControllerStatus>>>,
}

#[derive(Debug, Deserialize)]
struct StatusScheduleResponse {
    #[serde(default)]
    relays: Vec<RelayStatus>,
    #[serde(default)]
    master: Option<i64>,
    /// Account-level live flow reading (US gallons per minute). Present
    /// only on accounts that have the HC Flow Meter accessory paired.
    #[serde(default)]
    flow_gpm: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct RelayStatus {
    relay_id: i64,
    /// Seconds until next run, OR 1 if currently running.
    time: i64,
    /// Seconds remaining of the active run.
    #[serde(default)]
    run: Option<i64>,
}

impl Hydrawise {
    /// `Result` is kept for the callers that match on it
    /// (`runtime::build_controllers`); `net::command_client` itself cannot fail.
    pub fn new(id: impl Into<String>, config: HydrawiseConfig) -> Result<Self, ControllerError> {
        let client = crate::net::command_client(Duration::from_secs(15));
        let zones = ZoneMap::new(
            config
                .zone_relay_map
                .iter()
                .map(|(slug, relay)| (slug.clone(), *relay))
                .collect(),
        );
        Ok(Self {
            id: id.into(),
            config,
            api_base: API_BASE.into(),
            client,
            zones,
            last_status: Arc::new(Mutex::new(None)),
        })
    }

    async fn get_json(&self, url: String) -> Result<Value, ControllerError> {
        let resp = self
            .client
            .get(&url)
            .send()
            .await
            // Collapse the reqwest error to a category string, NEVER the raw
            // Display: reqwest attaches the full request URL to transport errors,
            // and every Hydrawise URL embeds ?api_key=<secret>, so the raw error
            // would leak the account key into the /irrigation/action JSON error
            // body and the warn logs. (Same guard rainbird/http_generic use.)
            .map_err(|e| {
                ControllerError::transport(crate::net::source_failure::from_reqwest(
                    &e,
                    "Hydrawise request",
                ))
            })?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "Hydrawise authentication",
            ));
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return Err(ControllerError::http(429, None, "Hydrawise request"));
        }
        if !status.is_success() {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "Hydrawise response",
            ));
        }
        let v: Value = resp.json().await.map_err(|e| {
            ControllerError::transport(crate::net::source_failure::from_reqwest(
                &e,
                "Hydrawise decode response",
            ))
        })?;
        // Hydrawise returns 200 OK with {"message":"error blah"} for
        // failures. Surface those as Remote.
        if let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
            // Some success paths also include "message", only treat
            // as an error if the body lacks expected success keys.
            if v.get("relay_id").is_none()
                && v.get("relays").is_none()
                && msg.to_lowercase().contains("error")
            {
                return Err(ControllerError::remote(
                    crate::failure::Failure::new(
                        crate::failure::FailureCode::ProviderRejected,
                        "Hydrawise application response",
                    )
                    .with_field("message"),
                ));
            }
        }
        Ok(v)
    }
}

#[async_trait]
impl IrrigationController for Hydrawise {
    fn id(&self) -> &str {
        &self.id
    }

    fn mapped_zone_slugs(&self) -> Vec<String> {
        self.zones.slugs()
    }

    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            // statusschedule.php exposes flow + master if hardware
            // present. We advertise them; status() probes per call.
            flow_meter: true,
            rain_sensor: true,
            master_valve: true,
            multi_zone_parallel: false,
            history_query: false,
            remote_program_upload: false,
            water_level: false,
            per_zone_stop: true,
            duration_quantum_s: 1,
        }
    }

    /// A cloud read: the registry serves the last status inside this
    /// window and re-reads after any command.
    fn status_poll_interval_s(&self) -> Option<u32> {
        Some(crate::controllers::guard::CLOUD_STATUS_POLL_S)
    }

    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        let relay = self.zones.station_for(slug)?;
        let url = format!(
            "{base}/setzone.php?action=run&period_id=999&relay_id={relay}&custom={duration_s}&api_key={key}",
            base = self.api_base,
            key = self.config.api_key,
        );
        let _ = self.get_json(url).await?;
        debug!(controller = %self.id, zone = slug, relay, duration_s, "hydrawise run_zone OK");
        Ok(RunHandle {
            controller_id: self.id.clone(),
            zone_slug: slug.to_string(),
            started_epoch: chrono::Utc::now().timestamp(),
            planned_duration_s: duration_s,
            provider_ref: Some(relay.to_string()),
        })
    }

    async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
        let relay = self.zones.station_for(slug)?;
        let url = format!(
            "{base}/setzone.php?action=stop&relay_id={relay}&api_key={key}",
            base = self.api_base,
            key = self.config.api_key,
        );
        let _ = self.get_json(url).await?;
        Ok(())
    }

    async fn stop_all(&self) -> ControllerResult<()> {
        // period_id=999 with setallzones.php = stop manually-running.
        let url = format!(
            "{base}/setallzones.php?period_id=999&controller_id={cid}&api_key={key}",
            base = self.api_base,
            cid = self.config.controller_id,
            key = self.config.api_key,
        );
        let _ = self.get_json(url).await?;
        Ok(())
    }

    async fn status(&self) -> ControllerResult<ControllerStatus> {
        let url = format!(
            "{base}/statusschedule.php?controller_id={cid}&api_key={key}",
            base = self.api_base,
            cid = self.config.controller_id,
            key = self.config.api_key,
        );
        match self.get_json(url).await {
            Ok(v) => {
                let resp: StatusScheduleResponse =
                    serde_json::from_value(v.clone()).map_err(|e| {
                        ControllerError::remote(crate::net::source_failure::from_json(
                            &e,
                            "Hydrawise decode statusschedule",
                        ))
                    })?;
                let zone_states: Vec<ZoneRuntimeStatus> = resp
                    .relays
                    .iter()
                    .filter_map(|r| {
                        self.zones.slug_for(&r.relay_id).map(|slug| {
                            // Hydrawise convention: time=1 -> currently running.
                            let running = r.time == 1;
                            ZoneRuntimeStatus {
                                slug: slug.to_string(),
                                running,
                                remaining_s: if running {
                                    r.run.map(|v| v.max(0) as u32)
                                } else {
                                    None
                                },
                                last_run_epoch: None,
                                running_known: true,
                            }
                        })
                    })
                    .collect();
                let status = ControllerStatus {
                    observed_epoch: Some(chrono::Utc::now().timestamp()),
                    reachable: true,
                    master_enabled: resp.master.map(|m| m != 0),
                    water_level_pct: None,
                    rain_sensor_tripped: None,
                    current_program: None,
                    zone_states,
                    flow_gpm: resp.flow_gpm,
                    // Hydrawise has no explicit "sensor present" bit, but it
                    // only surfaces flow_gpm at all on accounts with the HC Flow
                    // Meter accessory paired. A present reading IS the presence
                    // signal here, so treat flow_gpm.is_some() as connected;
                    // otherwise the Sensors flow card would show the real gpm as
                    // "None connected" with a dash.
                    flow_connected: resp.flow_gpm.is_some(),
                    firmware: None,
                };
                *self.last_status.lock().await = Some(status.clone());
                Ok(status)
            }
            Err(e) => {
                warn!(controller = %self.id, error = %e, "hydrawise status failed");
                if let Some(prev) = self.last_status.lock().await.clone() {
                    return Ok(ControllerStatus {
                        reachable: false,
                        ..prev
                    });
                }
                Err(e)
            }
        }
    }

    async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        // Hydrawise exposes history via reportwatering.php but the
        // payload is heavy + paginated; runs store backfill is enough.
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn cfg() -> HydrawiseConfig {
        let mut map = BTreeMap::new();
        map.insert("back_yard".to_string(), 1234);
        map.insert("front_lawn".to_string(), 5678);
        HydrawiseConfig {
            api_key: "K".into(),
            controller_id: 100,
            zone_relay_map: map,
        }
    }

    #[test]
    fn relay_lookup() {
        let h = Hydrawise::new("hd", cfg()).unwrap();
        assert_eq!(h.zones.station_for("back_yard").unwrap(), 1234);
        assert!(matches!(
            h.zones.station_for("not_a_zone").unwrap_err(),
            ControllerError::ZoneUnknown(_)
        ));
        // status() resolves relays back to slugs through the same map.
        assert_eq!(h.zones.slug_for(&5678), Some("front_lawn"));
        assert_eq!(h.zones.slug_for(&1), None);
        assert_eq!(h.mapped_zone_slugs(), vec!["back_yard", "front_lawn"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_says_whether_it_was_sent() {
        let at = |base: String| async move {
            let mut h = Hydrawise::new("hd", cfg()).unwrap();
            h.api_base = base;
            h
        };
        crate::controllers::conformance::assert_a_run_says_whether_it_was_sent(at, "back_yard")
            .await;
    }

    #[test]
    fn caps_advertise_flow_master() {
        let h = Hydrawise::new("hd", cfg()).unwrap();
        let caps = h.supports();
        assert!(caps.flow_meter);
        assert!(caps.master_valve);
        assert!(!caps.multi_zone_parallel);
    }
}
