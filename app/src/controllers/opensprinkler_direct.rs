// OpenSprinkler HTTP-API controller. Talks directly to an OS controller
// on the LAN (firmware 2.1.9+). No HA dependency.
//
// Protocol reference: https://openthings.freshdesk.com/support/solutions/articles/5000716363
//
//   GET /jc?pw=<md5>             controller status (zone states, water_level, rain_sensor)
//   GET /jn?pw=<md5>             station names + attributes
//   GET /cm?pw=<md5>&sid=N&en=1&t=S  start station N for S seconds
//   GET /cm?pw=<md5>&sid=N&en=0      stop station N
//   GET /cv?pw=<md5>&rsn=1            stop all
//   GET /jl?pw=<md5>&hist=N           the board's log, N days back (not read)
//
// The password is sent as its md5, in lower case. The config may hold either.
// Zone -> station mapping comes from config.zones[*].controller_station
// (we accept any string for portability; OS uses 1-based integers).

use std::collections::HashMap;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::config::schema::OpenSprinklerDirectConfig;
use crate::controllers::zone_map::ZoneMap;
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, IrrigationController,
    RunHandle, RunRecord, ZoneRuntimeStatus,
};

pub struct OpenSprinklerDirect {
    id: String,
    config: OpenSprinklerDirectConfig,
    /// Zone slug -> station number (1-based). Populated from
    /// config.zones[*].controller_station before adapter construction.
    /// Commands look up the station for a slug; status() walks it the
    /// other way (station -> slug).
    zones: ZoneMap<u32>,
}

/// Per-request HTTP timeout for OS calls. Matches the old persistent
/// client's budget; each request now builds an SSRF-hardened client (host
/// resolved + IP-pinned, no redirects) via net::safe_fetch.
const OS_TIMEOUT: Duration = Duration::from_secs(10);

/// What the board wants for a stored password: its md5. The config holds the
/// password as it was typed, or the hash itself from before that was possible.
fn password_hash(stored: &str) -> String {
    use md5::{Digest, Md5};
    let hashed = stored.len() == 32 && stored.bytes().all(|b| b.is_ascii_hexdigit());
    match stored {
        "" => String::new(),
        hash if hashed => hash.to_ascii_lowercase(),
        typed => hex::encode(Md5::digest(typed)),
    }
}

impl OpenSprinklerDirect {
    pub fn new(
        id: impl Into<String>,
        config: OpenSprinklerDirectConfig,
        zone_to_station: HashMap<String, u32>,
    ) -> Result<Self, ControllerError> {
        Ok(Self {
            id: id.into(),
            config,
            zones: ZoneMap::new(zone_to_station),
        })
    }

    fn base_url(&self) -> String {
        format!("http://{}:{}", self.config.host, self.config.port)
    }

    /// The zone bound to a station, or the `station_N` placeholder for a
    /// station the config never bound (status() reports every station the
    /// board knows, not only the mapped ones).
    fn slug_for_station(&self, station: u32) -> String {
        self.zones
            .slug_for(&station)
            .map(str::to_string)
            .unwrap_or_else(|| format!("station_{station}"))
    }

    /// Does the board itself say this station is closed right now?
    ///
    /// Require a closed output AND an empty program queue. Missing or
    /// inconsistent telemetry must leave the shutoff deadline armed.
    async fn station_is_idle(&self, station: u32) -> ControllerResult<bool> {
        let r: JcResponse = self.get_json("/jc", &[]).await?;
        Ok(r.station_running(station) == Some(false))
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        extra_query: &[(&str, String)],
    ) -> Result<T, ControllerError> {
        // Build the URL manually so we don't depend on reqwest's query()
        // helper being available across feature flag combinations.
        let mut url = format!(
            "{}{}?pw={}",
            self.base_url(),
            path,
            password_hash(&self.config.password_md5)
        );
        for (k, v) in extra_query {
            url.push('&');
            url.push_str(k);
            url.push('=');
            url.push_str(v);
        }
        // SSRF-hardened, IP-pinned client built per request. Allows
        // private LAN (the controller lives there) but rejects
        // loopback/metadata/link-local/multicast, and follows no
        // redirects. A bad/blocked target is an Init-class failure (we
        // never made the call) rather than a Transport one.
        let (client, safe_url) = crate::net::safe_fetch::build_safe_client(&url, OS_TIMEOUT)
            .await
            .map_err(|e| {
                ControllerError::init(crate::net::source_failure::from_safe(
                    &e,
                    "OpenSprinkler initialize request",
                ))
            })?;
        let resp = client.get(safe_url).send().await.map_err(|e| {
            ControllerError::transport(crate::net::source_failure::from_reqwest(
                &e,
                "OpenSprinkler request",
            ))
        })?;
        let status = resp.status();
        let body = crate::net::safe_fetch::read_body_capped(resp)
            .await
            .map_err(|e| {
                ControllerError::transport(crate::net::source_failure::from_safe(
                    &e,
                    "OpenSprinkler read response",
                ))
            })?;
        if !status.is_success() {
            // Do NOT reflect the raw upstream body: against a forced SSRF
            // target it would leak that target's response. Status only.
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "OpenSprinkler response",
            ));
        }
        let value: serde_json::Value = serde_json::from_slice(&body).map_err(|e| {
            ControllerError::remote(crate::net::source_failure::from_json(
                &e,
                "OpenSprinkler decode JSON",
            ))
        })?;
        // OS replies HTTP 200 even on errors and signals them via a
        // {"result":N} envelope (firmware always uses 200 + result
        // codes). Without this check a wrong password "passes" the /jc
        // probe (the wizard's controller test) because {"result":2}
        // deserializes into an all-default struct, and stop commands
        // are never actually verified.
        check_result_envelope(&value)?;
        // Typed-shape mismatch: report the kind of failure, not the raw
        // body (would leak a forced-SSRF target's response).
        serde_json::from_value(value).map_err(|e| {
            ControllerError::remote(crate::net::source_failure::from_json(
                &e,
                "OpenSprinkler decode response",
            ))
        })
    }
}

/// Inspect an OpenSprinkler response for the {"result":N} error
/// envelope. Status endpoints (/jc, /jn, /jl) return their data object
/// directly on success and never include "result"; command endpoints
/// (/cm, /cv) return {"result":1} on success. Anything else is an
/// error: 2 = unauthorized (wrong password), the rest per the firmware
/// API reference.
fn check_result_envelope(v: &serde_json::Value) -> Result<(), ControllerError> {
    let Some(code) = v.get("result").and_then(|r| r.as_i64()) else {
        return Ok(());
    };
    let failure = crate::failure::Failure::new(
        crate::failure::FailureCode::ProviderRejected,
        "OpenSprinkler result envelope",
    )
    .with_field("result")
    .with_provider_code(Some(code));
    match code {
        1 => Ok(()),
        2 => Err(ControllerError::auth(failure)),
        _ => Err(ControllerError::remote(failure)),
    }
}

#[derive(Debug, Deserialize)]
struct JcResponse {
    /// Master enable bit (0/1).
    #[serde(default)]
    en: u8,
    /// Water level percent (0..=250).
    #[serde(default)]
    wl: u32,
    /// Rain sensor tripped (0/1). Field name varies; OS may use "rs".
    #[serde(default)]
    rs: u8,
    /// Program queue: [pid, remaining seconds, start epoch, optional group].
    #[serde(default)]
    ps: Vec<Vec<i64>>,
    /// Actual station output bits, eight stations per byte, least bit first.
    #[serde(default)]
    sbits: Vec<u8>,
    /// Firmware version string.
    #[serde(default)]
    fwv: Option<u32>,
    /// Live flow click rate (clicks/min) from a flow sensor wired to the
    /// FLOW input. Convert to GPM via the configured K-factor (fpr0/fpr1
    /// from /jo). Present only when flow sensor is enabled (sn1t=2).
    #[serde(default)]
    flcrt: Option<u64>,
    /// Flow pulse rate, gallons-per-click (fpr0 in units of 0.01).
    /// OS firmware 2.1.9+ surfaces this on /jc when flow sensing is on.
    #[serde(default)]
    fpr0: Option<u64>,
    /// Same pulse rate, integer-divided part (fpr1).
    #[serde(default)]
    fpr1: Option<u64>,
}

impl JcResponse {
    /// `/jc` distinguishes output state (`sbits`) from queued programs (`ps`).
    /// A queued station is not watering yet, but cannot be safely retired by
    /// the reaper either. Keep that state unknown until it runs or is cleared.
    /// Firmware 2.1.9+ supplies both fields; missing data is never idle.
    fn station_running(&self, station: u32) -> Option<bool> {
        let index = station.checked_sub(1)? as usize;
        let ps = self.ps.get(index)?;
        let bits = self.sbits.get(index / 8)?;
        if bits & (1 << (index % 8)) != 0 {
            return Some(true);
        }
        match ps.as_slice() {
            [0, 0, 0, ..] => Some(false),
            _ => None,
        }
    }
}

/// Subset of the controller options endpoint (/jo). `sn1t` is the SENSOR TYPE
/// for sensor input 1. The OS firmware API enumerates types as: 0 = none,
/// 1 = rain, 2 = flow, 3 = soil, 240 = program switch. A value of 2 is the
/// controller's own declaration that a FLOW sensor is wired and configured,
/// i.e. the real "connected" signal (capability is type-level and hardcoded;
/// this is per device). OS firmware only permits a flow sensor on input 1
/// ("sensor2 cannot be flow sensor"), so input 2's type never indicates flow
/// and is not parsed. Defaults to 0 (no sensor) when absent.
#[derive(Debug, Deserialize)]
struct JoResponse {
    #[serde(default)]
    sn1t: u32,
}

impl JoResponse {
    /// Whether the controller's options report a flow sensor wired in. OS only
    /// allows flow on sensor input 1, so this is sensor-1-only. `flcrt` is the
    /// live click-rate from /jc, present only when the firmware is actually
    /// surfacing flow telemetry; requiring it corroborates the option so a
    /// stale/mis-saved sensor type alone doesn't fabricate a connected sensor.
    fn flow_connected(&self, flcrt: Option<u64>) -> bool {
        self.sn1t == OS_SENSOR_TYPE_FLOW && flcrt.is_some()
    }
}

/// OS sensor-type code for a flow sensor (per the firmware API: 0=none,
/// 1=rain, 2=flow, 3=soil, 240=program switch).
const OS_SENSOR_TYPE_FLOW: u32 = 2;

#[derive(Debug, Deserialize)]
struct CmResponse {
    /// OS returns "result":1 on success.
    #[serde(default)]
    result: i32,
}

#[async_trait]
impl IrrigationController for OpenSprinklerDirect {
    fn id(&self) -> &str {
        &self.id
    }

    fn mapped_zone_slugs(&self) -> Vec<String> {
        self.zones.slugs()
    }

    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            flow_meter: true,
            rain_sensor: true,
            master_valve: true,
            multi_zone_parallel: false,
            // The board keeps a log (`/jl`), but nothing here reads it yet.
            history_query: false,
            remote_program_upload: false,
            water_level: true,
            per_zone_stop: true,
            duration_quantum_s: 1,
        }
    }

    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        let sid = self.zones.station_for(slug)?;
        // OS stations are 0-indexed in /cm despite UI numbering from 1.
        let zero_indexed = sid.saturating_sub(1);
        let r: CmResponse = self
            .get_json(
                "/cm",
                &[
                    ("sid", zero_indexed.to_string()),
                    ("en", "1".to_string()),
                    ("t", duration_s.to_string()),
                ],
            )
            .await?;
        if r.result != 1 {
            return Err(ControllerError::remote(
                crate::failure::Failure::new(
                    crate::failure::FailureCode::ProviderRejected,
                    "OpenSprinkler manual start",
                )
                .with_field("result")
                .with_provider_code(Some(i64::from(r.result))),
            ));
        }
        Ok(RunHandle {
            controller_id: self.id.clone(),
            zone_slug: slug.to_string(),
            started_epoch: now_epoch(),
            planned_duration_s: duration_s,
            provider_ref: Some(sid.to_string()),
        })
    }

    async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
        let sid = self.zones.station_for(slug)?;
        let zero_indexed = sid.saturating_sub(1);
        let sent: ControllerResult<CmResponse> = self
            .get_json(
                "/cm",
                &[("sid", zero_indexed.to_string()), ("en", "0".to_string())],
            )
            .await;
        match sent {
            // get_json already rejects non-1 result envelopes; the r.result
            // arm below guards the (unexpected) case of a 200 body with no
            // result at all so a stop is never silently assumed to have
            // worked.
            Ok(r) if r.result == 1 => Ok(()),
            Ok(r) => Err(ControllerError::remote(
                crate::failure::Failure::new(
                    crate::failure::FailureCode::ProviderRejected,
                    "OpenSprinkler station stop",
                )
                .with_field("result")
                .with_provider_code(Some(i64::from(r.result))),
            )),
            Err(err) => {
                // A stop that lost the race with the station's OWN timer is
                // not a failure: the valve is shut, which is what was asked
                // for. OpenSprinkler answers `result=17` ("out of range")
                // when told to stop a station that is not running -- the
                // same envelope a genuinely malformed request gets, and it
                // does so whether or not `t` is supplied, so the reply
                // alone cannot tell the two apart.
                //
                // Left unhandled this is not a harmless log line. The reaper
                // treats an unconfirmed stop as the one state worth never
                // giving up on, so it keeps the active_runs row and retries
                // every tick, forever, against a valve that closed normally
                // hours earlier: ~13k failed calls in a single day on the
                // affected controller, four rows stuck armed.
                //
                // Ask the board instead of assuming. Only a complete /jc
                // report of a closed output with no queued program converts
                // the error into success. Anything else -- unreachable, malformed, a
                // station the board does not report, or genuinely still
                // running -- propagates, and the reaper's backstop holds.
                match self.station_is_idle(sid).await {
                    Ok(true) => {
                        tracing::debug!(
                            zone = %slug, station = sid, error = %err,
                            "opensprinkler: stop rejected but station confirmed idle; \
                             treating the valve as closed"
                        );
                        Ok(())
                    }
                    _ => Err(err),
                }
            }
        }
    }

    async fn stop_all(&self) -> ControllerResult<()> {
        let r: CmResponse = self.get_json("/cv", &[("rsn", "1".to_string())]).await?;
        if r.result != 1 {
            return Err(ControllerError::remote(
                crate::failure::Failure::new(
                    crate::failure::FailureCode::ProviderRejected,
                    "OpenSprinkler stop-all",
                )
                .with_field("result")
                .with_provider_code(Some(i64::from(r.result))),
            ));
        }
        Ok(())
    }

    async fn status(&self) -> ControllerResult<ControllerStatus> {
        let r: JcResponse = self.get_json("/jc", &[]).await?;
        // Program time alone does not prove a valve is open: it can be queued.
        // Use the same output/queue evidence that confirms an idle stop.
        let mut zone_states = Vec::new();
        for (i, ps) in r.ps.iter().enumerate() {
            let station = (i + 1) as u32;
            let slug = self.slug_for_station(station);
            let running = r.station_running(station);
            zone_states.push(ZoneRuntimeStatus {
                slug,
                running: running == Some(true),
                remaining_s: if running == Some(true) {
                    ps.get(1)
                        .and_then(|v| u32::try_from(*v).ok())
                        .filter(|v| *v > 0)
                } else {
                    None
                },
                last_run_epoch: None,
                running_known: running.is_some(),
            });
        }
        // Flow: OS reports click rate in clicks/minute; convert to GPM
        // via the K-factor stored as gallons-per-click. The K-factor on
        // /jc is encoded as (fpr1 * 100 + fpr0) hundredths of a gallon.
        // E.g. fpr1=0, fpr0=50 -> 0.50 gal/click. With flcrt clicks/min,
        // gpm = flcrt * k_gal_per_click. flcrt=0 (no flow) -> Some(0.0)
        // rather than None so the engine can distinguish "meter present,
        // zero flow" from "no meter".
        let flow_gpm = match (r.flcrt, r.fpr0, r.fpr1) {
            (Some(rate), Some(p0), Some(p1)) => {
                let k = (p1 as f64 * 100.0 + p0 as f64) / 100.0;
                Some(rate as f64 * k)
            }
            _ => None,
        };
        // Flow PRESENCE (connected) is a per-device fact, not a capability:
        // read the controller's configured sensor types from /jo and treat a
        // flow type (== 2) on sensor input 1 as "a flow sensor is wired in". OS
        // firmware only permits flow on input 1 ("sensor2 cannot be flow
        // sensor"), so input 2 is never a flow signal. Corroborate with a
        // present click-rate (flcrt is Some only when the firmware is actually
        // surfacing flow telemetry) so a stale or mis-saved option alone
        // doesn't fabricate a sensor. The /jo read is best-effort: a failure
        // here must not fail the whole status read, so a controller that won't
        // answer /jo just reports flow_connected=false.
        let flow_connected = self
            .get_json::<JoResponse>("/jo", &[])
            .await
            .map(|jo| jo.flow_connected(r.flcrt))
            .unwrap_or(false);
        Ok(ControllerStatus {
            observed_epoch: None,
            reachable: true,
            master_enabled: Some(r.en == 1),
            water_level_pct: Some(r.wl as f64),
            rain_sensor_tripped: Some(r.rs == 1),
            current_program: None,
            zone_states,
            flow_gpm,
            flow_connected,
            firmware: r.fwv.map(|v| v.to_string()),
        })
    }

    async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        // The reader that stood here was never called and did not fit the
        // firmware: `/jl` answers with a bare list of [program, station counted
        // from 0, seconds, END time], in the board's local time, with sensor
        // events between the runs.
        Ok(Vec::new())
    }

    async fn discover_zones(
        &self,
    ) -> ControllerResult<Vec<crate::ports::irrigation_controller::DiscoveredZone>> {
        use crate::ports::irrigation_controller::DiscoveredZone;
        // snames is REQUIRED: a wrong password is rejected upstream by
        // the result-envelope check (AuthFailed), and any other body
        // missing snames is a protocol error. Either way the scan
        // surfaces the failure instead of reporting "0 zones found".
        #[derive(Deserialize)]
        struct JnResponse {
            snames: Vec<String>,
        }
        let r: JnResponse = self.get_json("/jn", &[]).await?;
        let out = r
            .snames
            .into_iter()
            .enumerate()
            // Skip OpenSprinkler's default "Disabled" name for unused
            // stations so onboarding only offers real zones.
            .filter(|(_, name)| !name.trim().eq_ignore_ascii_case("disabled"))
            .map(|(i, name)| {
                let station = i + 1; // OpenSprinkler stations are 1-based.
                DiscoveredZone {
                    station_id: station.to_string(),
                    name: if name.trim().is_empty() {
                        format!("Station {station}")
                    } else {
                        name
                    },
                }
            })
            .collect();
        Ok(out)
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

    #[test]
    fn the_password_is_taken_as_typed_or_as_its_hash() {
        // The password every new board has.
        let hash = "a6d82bced638de3def1e9bbb4983225c";
        assert_eq!(password_hash("opendoor"), hash);
        assert_eq!(password_hash(hash), hash);
        assert_eq!(password_hash(&hash.to_uppercase()), hash);
        assert_eq!(password_hash(""), "");
    }

    #[test]
    fn station_resolution_succeeds_for_mapped_zones() {
        let mut map = HashMap::new();
        map.insert("back_yard".to_string(), 1);
        map.insert("front_yard".to_string(), 2);
        let c = OpenSprinklerDirect::new(
            "os1",
            OpenSprinklerDirectConfig {
                host: "127.0.0.1".into(),
                port: 80,
                password_md5: "abc".into(),
                poll_interval_s: 10,
            },
            map,
        )
        .unwrap();
        assert_eq!(c.zones.station_for("back_yard").unwrap(), 1);
        assert_eq!(c.zones.station_for("front_yard").unwrap(), 2);
        // status() resolves stations back to slugs through the same map;
        // an unbound station keeps its placeholder.
        assert_eq!(c.slug_for_station(1), "back_yard");
        assert_eq!(c.slug_for_station(2), "front_yard");
        assert_eq!(c.slug_for_station(9), "station_9");
        // The unknown-zone error body lists what IS bound, sorted.
        assert_eq!(c.mapped_zone_slugs(), vec!["back_yard", "front_yard"]);
    }

    #[test]
    fn station_resolution_fails_for_unknown_zones() {
        let c = OpenSprinklerDirect::new(
            "os1",
            OpenSprinklerDirectConfig {
                host: "127.0.0.1".into(),
                port: 80,
                password_md5: "abc".into(),
                poll_interval_s: 10,
            },
            HashMap::new(),
        )
        .unwrap();
        let err = c.zones.station_for("nope").unwrap_err();
        assert!(matches!(err, ControllerError::ZoneUnknown(_)));
        assert!(c.mapped_zone_slugs().is_empty());
        assert_eq!(c.slug_for_station(1), "station_1");
    }

    /// 2026-09-20: every zone's deadline stop answered `result=17` and the
    /// reaper, which will not give up on an unconfirmed stop, retried ~13k
    /// times in one day against valves that had closed normally hours
    /// earlier. OpenSprinkler returns 17 for "stop a station that is not
    /// running" -- verified against the live board, with and without `t` --
    /// which is the same envelope a malformed request gets. The adapter now
    /// asks /jc rather than guessing, and only a POSITIVE idle reading
    /// converts that error into success.
    #[test]
    fn an_idle_stop_requires_closed_output_and_empty_queue() {
        let r: JcResponse = serde_json::from_value(serde_json::json!({
            "ps": [[0, 0, 0], [0, 0, 0, 0]], "sbits": [0]
        }))
        .unwrap();
        assert_eq!(r.station_running(1), Some(false));
        assert_eq!(r.station_running(2), Some(false));
        assert_eq!(r.station_running(0), None);
        assert_eq!(r.station_running(3), None);
    }

    #[test]
    fn output_bits_win_over_an_empty_or_incomplete_timer() {
        let mut r: JcResponse = serde_json::from_value(serde_json::json!({
            "ps": [[0, 0, 0], []], "sbits": [3]
        }))
        .unwrap();
        assert_eq!(r.station_running(1), Some(true));
        assert_eq!(r.station_running(2), Some(true));
        r.ps = vec![vec![0, 0, 0]; 9];
        r.sbits = vec![128, 1];
        assert_eq!(r.station_running(7), Some(false));
        assert_eq!(r.station_running(8), Some(true));
        assert_eq!(r.station_running(9), Some(true));
    }

    #[test]
    fn queued_or_malformed_stations_never_confirm_an_idle_stop() {
        for ps in [
            vec![],
            vec![0],
            vec![0, 0],
            vec![0, -1, 0],
            vec![-1, 0, 0],
            vec![0, 0, -1],
            vec![99, 1200, 1_789_900_000],
            vec![99, 0, 0],
        ] {
            let r: JcResponse = serde_json::from_value(serde_json::json!({
                "ps": [ps], "sbits": [0]
            }))
            .unwrap();
            assert_eq!(r.station_running(1), None, "row: {ps:?}");
        }
    }

    #[test]
    fn missing_station_bits_or_rows_are_unknown() {
        for body in [
            serde_json::json!({}),
            serde_json::json!({"ps": [[0, 0, 0]]}),
            serde_json::json!({"sbits": [0]}),
            serde_json::json!({"ps": [[0, 0, 0]], "sbits": []}),
        ] {
            let r: JcResponse = serde_json::from_value(body).unwrap();
            assert_eq!(r.station_running(1), None);
        }
    }

    #[test]
    fn result_envelope_accepts_success_and_data_bodies() {
        // Command success: {"result":1}.
        assert!(check_result_envelope(&serde_json::json!({"result": 1})).is_ok());
        // Status bodies (/jc, /jn) have no result key on success.
        assert!(check_result_envelope(&serde_json::json!({"en": 1, "wl": 100})).is_ok());
        assert!(check_result_envelope(&serde_json::json!({"snames": ["Front", "Back"]})).is_ok());
    }

    #[test]
    fn result_envelope_maps_unauthorized_to_auth_failed() {
        // Wrong password: OS replies HTTP 200 with {"result":2}. This
        // must NOT pass the wizard's controller test.
        let err = check_result_envelope(&serde_json::json!({"result": 2})).unwrap_err();
        assert!(matches!(err, ControllerError::AuthFailed(_)));
    }

    #[test]
    fn result_envelope_surfaces_other_error_codes() {
        for code in [3, 16, 17, 18, 32, 48, 99] {
            let err = check_result_envelope(&serde_json::json!({"result": code})).unwrap_err();
            match err {
                ControllerError::Remote(msg) => {
                    assert_eq!(msg.provider_code, Some(code))
                }
                other => panic!("expected Remote, got {other:?}"),
            }
        }
    }

    #[test]
    fn flow_connected_requires_flow_on_sensor1_and_a_click_rate() {
        // sensor input 1 set to flow (2) + a live click-rate -> connected.
        let jo = JoResponse {
            sn1t: OS_SENSOR_TYPE_FLOW,
        };
        assert!(jo.flow_connected(Some(0)), "flcrt present (even 0) -> on");
        assert!(jo.flow_connected(Some(42)));
        // Same flow config but no click-rate surfaced -> not connected.
        assert!(
            !jo.flow_connected(None),
            "flcrt absent must not report connected"
        );
        // Non-flow sensor type on input 1 is never a flow sensor, even with a
        // click-rate present.
        for t in [0u32, 1, 3, 240] {
            let jo = JoResponse { sn1t: t };
            assert!(
                !jo.flow_connected(Some(42)),
                "sn1t={t} is not a flow sensor"
            );
            assert!(!jo.flow_connected(None));
        }
    }

    /// What the conformance rule asks of an adapter without the capability.
    #[tokio::test]
    async fn no_history_is_claimed_and_none_is_asked_for() {
        let c = OpenSprinklerDirect::new(
            "os1",
            OpenSprinklerDirectConfig {
                host: "192.0.2.5".into(),
                port: 80,
                password_md5: "abc".into(),
                poll_interval_s: 10,
            },
            HashMap::new(),
        )
        .unwrap();
        assert!(!c.supports().history_query);
        assert!(c.run_history(0).await.unwrap().is_empty());
    }

    #[test]
    fn base_url_format() {
        let c = OpenSprinklerDirect::new(
            "os1",
            OpenSprinklerDirectConfig {
                host: "192.0.2.5".into(),
                port: 8080,
                password_md5: "abc".into(),
                poll_interval_s: 10,
            },
            HashMap::new(),
        )
        .unwrap();
        assert_eq!(c.base_url(), "http://192.0.2.5:8080");
    }
}
