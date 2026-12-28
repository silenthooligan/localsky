// Rachio cloud controller, Gen 2 / Gen 3.
//
// Talks to the Rachio public v1 API (default https://api.rach.io/1/public)
// via Bearer-token auth. Each LocalSky zone slug maps to a Rachio zone UUID;
// the map is filled by the editor's "Scan zones" merge, by wizard-imported
// zone entries (overlaid in runtime::build_controllers), or by hand.
//
// Endpoints used (public v1):
//   PUT /zone/start                      body {id, duration}   run one zone
//   PUT /device/stop_water               body {id}             stop the DEVICE
//   GET /device/{deviceId}                                     device + zones
//   GET /device/{deviceId}/current_schedule                    live running state
//   GET /device/{deviceId}/event?startTime=..&endTime=..       what it did
//   GET /person/info -> GET /person/{id}                       device discovery
//
// Caveats:
//   - NO per-zone stop in the public API. The only stop operation is
//     device-wide `stop_water`, so `stop_zone` stops every running zone on
//     the device; caps advertise `per_zone_stop: false` and consumers
//     (reaper, manual Stop) say so.
//   - Rate limit: roughly 1700 requests/day per token. `status()` throttles
//     itself to `poll_interval_s` (default 120s, floor 60s) and serves the
//     cached snapshot inside that window, so the refresher's fast tick does
//     not translate 1:1 into cloud calls. Each live poll costs two calls
//     (device + current_schedule).
//   - A single zone start is capped at 3 hours (10800s); longer requests
//     are clamped with a warning.
//   - Run history comes from the event list, whose events name a zone only
//     in a sentence and carry no length. See "Run history" below.
//   - Auth failures (401/403) map to ControllerError::AuthFailed; 429 maps
//     to RateLimited with no retry (the status throttle prevents a storm).
//   - Every parse here is fixture-driven and defensive: the shapes were
//     written against Rachio's documented v1 responses, not verified live.
//     A current_schedule shape surprise degrades to running-unknown
//     (`running_known: false`, previous running values carried forward),
//     never a panic and never a fabricated idle.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;
use tracing::{debug, warn};

use crate::config::schema::RachioConfig;
use crate::controllers::zone_map::ZoneMap;
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, IrrigationController,
    RunHandle, RunRecord, ZoneRuntimeStatus,
};

const DEFAULT_API_BASE: &str = "https://api.rach.io/1/public";

/// Default and floor for the status-poll throttle (seconds). 120s spends
/// about 1440 of the ~1700 daily requests on polling (two calls per poll),
/// leaving headroom for dispatch; 60s is the floor because anything faster
/// exhausts the budget before the day ends.
const DEFAULT_POLL_INTERVAL_S: u32 = 120;
const MIN_POLL_INTERVAL_S: u32 = 60;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Live running state parsed from GET /device/{id}/current_schedule.
#[derive(Debug, Clone, PartialEq)]
enum CurrentSchedule {
    /// Nothing running (empty body or empty object).
    Idle,
    /// A zone is running. `remaining_s` is start + duration - now when the
    /// response carried both; None when it ran a zone but the timing fields
    /// were absent.
    Running {
        zone_uuid: String,
        remaining_s: Option<u32>,
    },
    /// The response had content but not a shape we recognize. Callers must
    /// treat running state as UNKNOWN: carry the last known values forward
    /// with `running_known: false`, never fabricate idle.
    Unknown,
}

/// Parse the current_schedule response. `body` is None when the endpoint
/// answered with an empty body (Rachio's idle signal alongside `{}`).
fn parse_current_schedule(body: Option<&Value>, now_epoch: i64) -> CurrentSchedule {
    let Some(v) = body else {
        return CurrentSchedule::Idle;
    };
    match v {
        Value::Null => CurrentSchedule::Idle,
        Value::Object(m) if m.is_empty() => CurrentSchedule::Idle,
        Value::Object(m) => {
            let Some(zone_uuid) = m.get("zoneId").and_then(|z| z.as_str()) else {
                // Content without a zoneId is a shape we do not recognize.
                return CurrentSchedule::Unknown;
            };
            let start_ms = m
                .get("zoneStartDate")
                .and_then(|s| s.as_i64().or_else(|| s.as_f64().map(|f| f as i64)));
            let duration_s = m
                .get("zoneDuration")
                .and_then(|d| d.as_i64().or_else(|| d.as_f64().map(|f| f as i64)));
            let remaining_s = match (start_ms, duration_s) {
                (Some(start_ms), Some(dur_s)) => {
                    let end_epoch = start_ms / 1000 + dur_s;
                    Some((end_epoch - now_epoch).max(0) as u32)
                }
                _ => None,
            };
            CurrentSchedule::Running {
                zone_uuid: zone_uuid.to_string(),
                remaining_s,
            }
        }
        _ => CurrentSchedule::Unknown,
    }
}

/// Enabled zones from a GET /device/{id} response, in DiscoveredZone form
/// (uuid as station_id; name falls back to "Zone N" from zoneNumber).
fn discovered_from_device(
    device: &Value,
) -> Vec<crate::ports::irrigation_controller::DiscoveredZone> {
    use crate::ports::irrigation_controller::DiscoveredZone;
    let zones = device
        .get("zones")
        .and_then(|z| z.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for z in &zones {
        let Some(uuid) = z.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        // Skip disabled zones, they can't be watered.
        if z.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let name = z
            .get("name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                let n = z.get("zoneNumber").and_then(|v| v.as_u64()).unwrap_or(0);
                format!("Zone {n}")
            });
        out.push(DiscoveredZone {
            station_id: uuid.to_string(),
            name,
        });
    }
    out
}

/// GET /person/info response: the authenticated account's person id.
#[derive(Debug, Deserialize)]
struct RachioPersonInfo {
    id: String,
}

/// Result of resolving a device from just the API token (the wizard's
/// device auto-discovery). `device_count` lets the caller say when the
/// account has more than one device and the first was picked.
#[derive(Debug, Clone)]
pub struct RachioDeviceSummary {
    pub device_id: String,
    pub name: Option<String>,
    pub device_count: usize,
}

// ---- Run history ----
//
// Rachio documents the event list with two sample events and no field list:
// https://rachio.readme.io/reference/publicdeviceideventstarttimestarttimeendtimeendtim
// (read 26 December 2026; startTime and endTime are both required, in
// milliseconds, and no longest range is given). An event has a type, a time and
// a sentence for people; there is no zone id and no run length in it. People who
// read the list report a `subType` too, with the names Rachio documents for its
// webhooks (https://rachio.readme.io/reference/sample-webhook-json), and zone
// names cut to 19 characters in some sentences
// (https://community.rachio.com/t/event-decoding-frustration/41889).
//
// So a run is a start and the end that follows it for the same zone, and its
// length is the time between the two: that is right for a run stopped early,
// where a planned length would not be. When the sentence of the end gives a
// shorter length, that one is taken, because water that was not given must not
// count as given. What cannot be read that way is counted and left out.

/// How far back one request asks. Rachio gives no longest range; LocalSky
/// never looks back further than this.
const HISTORY_MAX_S: i64 = 7 * 86_400;

/// The longest a zone runs in one go (the documented range of `/zone/start`,
/// see `run_zone`), with a minute for events that are written late. A start
/// and an end further apart are not one run: an event between them is missing.
const LONGEST_RUN_S: i64 = 10_800 + 60;

/// How much longer than its sentence says a run can be: a minute, because the
/// sentence has whole minutes ("1 minutes" for 90 seconds), and a minute for
/// events that are written late, as above.
const LENGTH_SLACK_S: i64 = 120;

/// Where some sentences cut a zone's name, in characters.
const SUMMARY_NAME_CHARS: usize = 19;

/// What one ZONE_STATUS event says about its zone.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ZoneEdge {
    Started,
    /// Ran to its end. With a length where the sentence gives one, for a list
    /// that does not hold the start, or holds another run's.
    Completed(Option<i64>),
    Stopped,
    /// Water off, but the run is not over: a soak between two cycles, a pause.
    Interrupted,
}

/// The id and name of every zone of the device, disabled ones too: a name that
/// two zones share names neither.
fn zone_names(device: &Value) -> Vec<(String, String)> {
    let zones = device.get("zones").and_then(|z| z.as_array());
    zones
        .into_iter()
        .flatten()
        .filter_map(|z| {
            let id = z.get("id")?.as_str()?.to_string();
            let name = match z.get("name").and_then(|n| n.as_str()) {
                Some(n) => n.trim().to_string(),
                None => format!("Zone {}", z.get("zoneNumber")?.as_u64()?),
            };
            (!name.is_empty()).then_some((id, name))
        })
        .collect()
}

/// The zone a sentence begins with, and what the sentence says after its name.
/// None when no zone fits, or more than one.
fn zone_in_summary<'a>(
    summary: &'a str,
    names: &'a [(String, String)],
) -> Option<(&'a str, &'a str)> {
    // The word after the name has to be a verb, so that "Front" is not found
    // in "Front Bed completed watering".
    const VERBS: [&str; 10] = [
        "began",
        "started",
        "completed",
        "stopped",
        "finished",
        "was",
        "is",
        "cycling",
        "paused",
        "resumed",
    ];
    let after = |name: &str| {
        let rest = summary.strip_prefix(name)?.strip_prefix(' ')?;
        let verb = rest.split_whitespace().next()?;
        VERBS.contains(&verb).then_some(rest)
    };
    let mut found = None;
    for (id, name) in names {
        let cut: String = name.chars().take(SUMMARY_NAME_CHARS).collect();
        let Some(rest) = after(name).or_else(|| after(cut.trim_end())) else {
            continue;
        };
        if found.is_some() {
            return None;
        }
        found = Some((id.as_str(), rest));
    }
    found
}

/// "completed with a duration of 6 minutes" and "completed watering at 07:20 PM
/// (MDT) for 1 minutes." in seconds.
fn duration_in_words(text: &str) -> Option<i64> {
    let (_, tail) = text
        .rsplit_once(" duration of ")
        .or_else(|| text.rsplit_once(" for "))?;
    let mut words = tail.split_whitespace();
    let mut total = 0;
    while let Some(word) = words.next() {
        let Ok(n) = word.parse::<u16>() else {
            continue;
        };
        let unit = words.next()?;
        total += i64::from(n)
            * match unit {
                u if u.starts_with("hour") => 3600,
                u if u.starts_with("min") => 60,
                u if u.starts_with("sec") => 1,
                _ => return None,
            };
    }
    (total > 0).then_some(total)
}

/// One ZONE_STATUS event: when, which zone, what. None when it does not say.
fn read_zone_event<'a>(
    event: &'a Value,
    names: &'a [(String, String)],
) -> Option<(i64, &'a str, ZoneEdge)> {
    let at_ms = event.get("eventDate")?;
    let at_ms = at_ms
        .as_i64()
        .or_else(|| at_ms.as_f64().map(|f| f as i64))?;
    let (zone, said) = zone_in_summary(event.get("summary")?.as_str()?, names)?;
    let edge = match event.get("subType").and_then(|s| s.as_str()) {
        Some("ZONE_STARTED") => ZoneEdge::Started,
        Some("ZONE_COMPLETED") => ZoneEdge::Completed(duration_in_words(said)),
        Some("ZONE_STOPPED") => ZoneEdge::Stopped,
        Some(_) => ZoneEdge::Interrupted,
        // The documented sample has no subType: the verb says it.
        None => match said.split_whitespace().next()? {
            "began" | "started" => ZoneEdge::Started,
            "completed" | "finished" => ZoneEdge::Completed(duration_in_words(said)),
            "stopped" => ZoneEdge::Stopped,
            _ => return None,
        },
    };
    Some((at_ms.div_euclid(1000), zone, edge))
}

/// The finished runs in an event list as (zone id, start, end), and how many
/// zone events could not be made into one. A zone that started and has not
/// ended is still running and is neither.
fn runs_from_events(
    events: &[Value],
    names: &[(String, String)],
) -> (Vec<(String, i64, i64)>, usize) {
    let mut unread = 0;
    let mut edges = Vec::new();
    for event in events {
        match event.get("type").and_then(|t| t.as_str()) {
            Some("ZONE_STATUS") => {}
            Some(_) => continue,
            None => {
                unread += 1;
                continue;
            }
        }
        match read_zone_event(event, names) {
            Some(edge) => edges.push(edge),
            None => unread += 1,
        }
    }
    edges.sort_by_key(|(at, _, _)| *at);

    let mut runs = Vec::new();
    // Per zone: when it started, and whether its run was interrupted since.
    let mut open: HashMap<&str, (Option<i64>, bool)> = HashMap::new();
    for (at, zone, edge) in edges {
        let (started, interrupted) = open.entry(zone).or_default();
        let from = match edge {
            ZoneEdge::Started => {
                // The end of the run before this one is missing.
                unread += usize::from(started.replace(at).is_some());
                *interrupted = false;
                continue;
            }
            ZoneEdge::Interrupted => {
                *interrupted = true;
                match started.take() {
                    Some(from) => Some(from),
                    None => continue,
                }
            }
            ZoneEdge::Stopped => {
                *interrupted = false;
                started.take()
            }
            ZoneEdge::Completed(length) => {
                // The length in words of an interrupted run can hold its pauses.
                let length = length.filter(|_| !*interrupted);
                *interrupted = false;
                match (started.take(), length) {
                    // The list does not show a soak in between, or this start
                    // is another run's, whose end is missing. The start is
                    // left out; the water that is certain is the sentence's.
                    (Some(from), Some(length)) if at - from > length + LENGTH_SLACK_S => {
                        unread += 1;
                        Some(at - length)
                    }
                    (Some(from), _) => Some(from),
                    (None, length) => length.map(|s| at - s),
                }
            }
        };
        match from.filter(|from| (1..=LONGEST_RUN_S).contains(&(at - from))) {
            Some(from) => runs.push((zone.to_string(), from, at)),
            None => unread += 1,
        }
    }
    (runs, unread)
}

pub struct Rachio {
    id: String,
    config: RachioConfig,
    client: Client,
    /// Zone slug <-> Rachio zone uuid, from `config.zone_uuid_map`.
    /// Dispatch looks up the uuid for a slug; status() walks the other
    /// way because Rachio returns zones by uuid.
    zones: ZoneMap<String>,
    /// Last successful status snapshot. Serves three jobs: the throttled
    /// answer inside the poll window, the stale fallback when the API is
    /// flaky (reachable=false), and the carry-forward source when running
    /// state is unknowable.
    last_status: Arc<Mutex<Option<ControllerStatus>>>,
    /// When the last LIVE fetch was attempted (success or failure). Gates
    /// re-fetches so a failing API does not turn the 10s refresher tick
    /// into a call storm against the daily budget.
    last_attempt: Arc<Mutex<Option<Instant>>>,
    /// Most recent X-RateLimit-Remaining header the cloud sent, surfaced in
    /// the controller test result. std Mutex: never held across an await.
    rate_limit_remaining: std::sync::Mutex<Option<String>>,
    /// Epoch since which the live running state has been UNKNOWABLE
    /// (current_schedule failing or answering an unrecognized shape).
    /// None while state reads normally. Bounds the carry-forward: see
    /// `carry_forward_expired`.
    unknown_since: Arc<Mutex<Option<i64>>>,
    /// Planned end (+ grace) of the most recent run_zone dispatch. Keeps
    /// the carry-forward alive across an outage for as long as a
    /// dispatched run could legitimately still be watering.
    last_dispatch_deadline: Arc<Mutex<Option<i64>>>,
    /// The device's zones by id and name, from the last status read: the event
    /// list names its zones, and reading the device again would cost a request.
    zone_names: Mutex<Vec<(String, String)>>,
}

/// Whether carried-forward running flags have outlived their credibility:
/// past max(unknown_since + 2 poll intervals, the last dispatched run's
/// planned end + grace) the adapter degrades carried running to
/// not-running (still running_known=false) so a permanent shape break
/// cannot pin zones "watering" forever in the UI and downstream state.
fn carry_forward_expired(
    now_epoch: i64,
    unknown_since_epoch: i64,
    poll_interval_s: i64,
    last_dispatch_deadline: Option<i64>,
) -> bool {
    let ttl_edge =
        (unknown_since_epoch + 2 * poll_interval_s).max(last_dispatch_deadline.unwrap_or(i64::MIN));
    now_epoch > ttl_edge
}

impl Rachio {
    /// Construction cannot fail today (`net::client` falls back to reqwest
    /// defaults rather than erroring); the `Result` stays because the
    /// wizard and runtime builders match on it.
    pub fn new(id: impl Into<String>, config: RachioConfig) -> Result<Self, ControllerError> {
        let client = crate::net::command_client(REQUEST_TIMEOUT);
        let zones = ZoneMap::new(
            config
                .zone_uuid_map
                .iter()
                .map(|(slug, uuid)| (slug.clone(), uuid.clone()))
                .collect::<HashMap<_, _>>(),
        );
        Ok(Self {
            id: id.into(),
            config,
            client,
            zones,
            last_status: Arc::new(Mutex::new(None)),
            last_attempt: Arc::new(Mutex::new(None)),
            rate_limit_remaining: std::sync::Mutex::new(None),
            unknown_since: Arc::new(Mutex::new(None)),
            last_dispatch_deadline: Arc::new(Mutex::new(None)),
            zone_names: Mutex::new(Vec::new()),
        })
    }

    /// Base every request path is appended to, as `{base}{path}`.
    ///
    /// The trailing-slash guard used to sit INSIDE the map over the
    /// configured `base_url`, so it structurally could not cover
    /// `DEFAULT_API_BASE` (harmless only because that literal happens to
    /// have no trailing slash). Both branches normalize now. A `base_url`
    /// that is only whitespace or slashes normalizes to empty and falls
    /// back to the default rather than producing a relative request URL.
    fn api_base(&self) -> &str {
        self.config
            .base_url
            .as_deref()
            .map(|s| s.trim().trim_end_matches('/'))
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_API_BASE)
            // Applied to the RESULT, so the guard covers the default too.
            // Idempotent for the configured branch, which trimmed above.
            .trim_end_matches('/')
    }

    /// The client for one request. The vendor's own address needs no check.
    /// A `base_url` does: the setup test sends a request to whatever address
    /// its caller names. So it follows the rule of the other probes (address
    /// checked and pinned, no redirect), with loopback allowed, where the
    /// override's test server is.
    async fn client_for(&self, url: &str) -> Result<Client, ControllerError> {
        if self.api_base() == DEFAULT_API_BASE {
            return Ok(self.client.clone());
        }
        crate::net::build_llm_probe_client(url, REQUEST_TIMEOUT)
            .await
            .map(|(client, _)| client)
            .map_err(|e| {
                ControllerError::init(crate::net::source_failure::from_safe(
                    &e,
                    "Rachio initialize request",
                ))
            })
    }

    /// Effective status-poll throttle: configured value clamped to the
    /// floor, default 120s.
    fn poll_interval(&self) -> Duration {
        let s = self
            .config
            .poll_interval_s
            .unwrap_or(DEFAULT_POLL_INTERVAL_S)
            .max(MIN_POLL_INTERVAL_S);
        Duration::from_secs(s as u64)
    }

    fn note_rate_limit(&self, resp: &reqwest::Response) {
        let seen = resp
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|h| h.to_str().ok())
            .map(|v| v.to_string());
        if let Ok(mut slot) = self.rate_limit_remaining.lock() {
            // Stamp the slot with the response it came from, absent
            // included. Keeping the last value ever SEEN let a 429 that
            // carries no header answer with an earlier call's allowance,
            // so a spent budget could read as "540 requests left" on the
            // very screen diagnosing why the zone would not start. Absent
            // stays absent (never a zero sentinel) and the caller falls
            // back to its no-number wording.
            *slot = seen;
        }
    }

    /// What the most recent response reported for X-RateLimit-Remaining,
    /// None when that response reported none. Read by the wizard's
    /// controller test and by the action endpoint's rate-limit body, so
    /// the operator can watch the daily budget.
    pub fn last_rate_limit_remaining(&self) -> Option<String> {
        self.rate_limit_remaining
            .lock()
            .ok()
            .and_then(|s| s.clone())
    }

    /// Map non-2xx to ControllerError; notes the rate-limit header first.
    fn check_response(&self, resp: &reqwest::Response) -> Result<(), ControllerError> {
        self.note_rate_limit(resp);
        let status = resp.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "Rachio authentication",
            ));
        }
        if status.as_u16() == 429 {
            return Err(ControllerError::http(429, None, "Rachio request"));
        }
        Ok(())
    }

    async fn put_json(
        &self,
        path: &str,
        body: Value,
    ) -> Result<reqwest::Response, ControllerError> {
        let url = format!("{}{}", self.api_base(), path);
        let resp = self
            .client_for(&url)
            .await?
            .put(&url)
            .bearer_auth(&self.config.api_token)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                ControllerError::transport(crate::net::source_failure::from_reqwest(
                    &e,
                    "Rachio request",
                ))
            })?;
        self.check_response(&resp)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "Rachio response",
            ));
        }
        Ok(resp)
    }

    async fn get_json(&self, path: &str) -> Result<Value, ControllerError> {
        match self.get_json_opt(path).await? {
            Some(v) => Ok(v),
            None => Err(ControllerError::remote(
                crate::failure::Failure::new(
                    crate::failure::FailureCode::MissingField,
                    "Rachio decode response",
                )
                .with_field("body"),
            )),
        }
    }

    /// GET returning Ok(None) for an EMPTY body. current_schedule answers
    /// with nothing at all when the device is idle, which a plain .json()
    /// would reject as invalid JSON.
    async fn get_json_opt(&self, path: &str) -> Result<Option<Value>, ControllerError> {
        let url = format!("{}{}", self.api_base(), path);
        let resp = self
            .client_for(&url)
            .await?
            .get(&url)
            .bearer_auth(&self.config.api_token)
            .send()
            .await
            .map_err(|e| {
                ControllerError::transport(crate::net::source_failure::from_reqwest(
                    &e,
                    "Rachio request",
                ))
            })?;
        self.check_response(&resp)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "Rachio response",
            ));
        }
        let text = resp.text().await.map_err(|e| {
            ControllerError::transport(crate::net::source_failure::from_reqwest(
                &e,
                "Rachio read response",
            ))
        })?;
        if text.trim().is_empty() {
            return Ok(None);
        }
        serde_json::from_str(&text).map(Some).map_err(|e| {
            ControllerError::remote(crate::net::source_failure::from_json(
                &e,
                "Rachio decode JSON",
            ))
        })
    }

    /// Resolve the account's device from just the api_token:
    /// GET /person/info -> person id, GET /person/{id} -> first device.
    /// Backs the wizard's device auto-discovery; the caller reports the
    /// result, it is never written into config silently.
    pub async fn resolve_device_id(&self) -> Result<RachioDeviceSummary, ControllerError> {
        let info = self.get_json("/person/info").await?;
        let person: RachioPersonInfo = serde_json::from_value(info).map_err(|e| {
            ControllerError::remote(
                crate::net::source_failure::from_json(&e, "Rachio resolve person").with_field("id"),
            )
        })?;
        let full = self.get_json(&format!("/person/{}", person.id)).await?;
        let devices = full
            .get("devices")
            .and_then(|d| d.as_array())
            .cloned()
            .unwrap_or_default();
        let Some(first) = devices.first() else {
            return Err(ControllerError::remote(crate::failure::Failure::new(
                crate::failure::FailureCode::DeviceMissing,
                "Rachio resolve device",
            )));
        };
        let device_id = first.get("id").and_then(|v| v.as_str()).ok_or_else(|| {
            ControllerError::remote(
                crate::failure::Failure::new(
                    crate::failure::FailureCode::MissingField,
                    "Rachio resolve device",
                )
                .with_field("devices[].id"),
            )
        })?;
        Ok(RachioDeviceSummary {
            device_id: device_id.to_string(),
            name: first
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            device_count: devices.len(),
        })
    }

    /// Build zone_states from the device payload + the live schedule.
    /// `schedule = Unknown` carries the previous poll's running flags
    /// forward with running_known=false (never fabricated idle).
    /// `carry_expired = true` bounds that carry: the unknown state has
    /// outlived any run that could still be watering, so carried running
    /// degrades to not-running (still marked unknown).
    fn zone_states_from(
        &self,
        device: &Value,
        schedule: &CurrentSchedule,
        previous: Option<&ControllerStatus>,
        carry_expired: bool,
    ) -> Vec<ZoneRuntimeStatus> {
        let zones_arr = device
            .get("zones")
            .and_then(|z| z.as_array())
            .cloned()
            .unwrap_or_default();
        let mut zone_states = Vec::new();
        for z in &zones_arr {
            let uuid = match z.get("id").and_then(|v| v.as_str()) {
                Some(u) => u.to_string(),
                None => continue,
            };
            let slug = match self.zones.slug_for(&uuid) {
                Some(s) => s.to_string(),
                None => continue, // zone not mapped, ignore
            };
            let last_run_epoch = z
                .get("lastWateredDate")
                .and_then(|v| v.as_i64())
                // Rachio returns ms, convert.
                .map(|ms| ms / 1000);
            let (running, remaining_s, running_known) = match schedule {
                CurrentSchedule::Idle => (false, None, true),
                CurrentSchedule::Running {
                    zone_uuid,
                    remaining_s,
                } => {
                    let is_this = zone_uuid == &uuid;
                    (is_this, remaining_s.filter(|_| is_this), true)
                }
                CurrentSchedule::Unknown => {
                    // Carry the last KNOWN running value forward so a shape
                    // surprise never fabricates an idle edge for the run
                    // observer; mark it unknown. Once the carry has
                    // outlived any legitimately-still-watering run
                    // (carry_expired), degrade to not-running so a
                    // permanent break cannot show "watering" forever.
                    let prev_running = !carry_expired
                        && previous
                            .and_then(|p| p.zone_states.iter().find(|s| s.slug == slug))
                            .map(|s| s.running)
                            .unwrap_or(false);
                    (prev_running, None, false)
                }
            };
            zone_states.push(ZoneRuntimeStatus {
                slug,
                running,
                remaining_s,
                last_run_epoch,
                running_known,
            });
        }
        zone_states
    }
}

#[async_trait]
impl IrrigationController for Rachio {
    fn id(&self) -> &str {
        &self.id
    }

    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            // The public v1 API exposes no live flow reading; advertising a
            // meter published a phantom capability. Same for the rain
            // sensor: its state only arrives via webhooks, which are not
            // wired.
            flow_meter: false,
            rain_sensor: false,
            master_valve: true,
            // Rachio waters one zone at a time.
            multi_zone_parallel: false,
            history_query: true,
            remote_program_upload: false,
            water_level: false,
            // The public API's only stop is device-wide stop_water.
            per_zone_stop: false,
            duration_quantum_s: 1,
        }
    }

    fn rate_limit_remaining(&self) -> Option<String> {
        self.last_rate_limit_remaining()
    }

    fn mapped_zone_slugs(&self) -> Vec<String> {
        self.zones.slugs()
    }

    /// Rachio's status is throttled to the poll interval (120s default,
    /// 60s floor) to stay inside the daily request budget, so a dispatch
    /// can be accepted and still not read back as running for that long.
    fn status_poll_interval_s(&self) -> Option<u32> {
        Some(self.poll_interval().as_secs() as u32)
    }

    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        let zone_uuid = self.zones.station_for(slug)?;
        // Rachio API caps a single zone start at 3 hours (10800s).
        let clamped = duration_s.clamp(1, 10_800);
        if clamped != duration_s {
            warn!(
                slug = %slug,
                requested = duration_s,
                clamped = clamped,
                "Rachio caps zone duration at 10800s; clamping"
            );
        }
        self.put_json(
            "/zone/start",
            json!({ "id": zone_uuid, "duration": clamped }),
        )
        .await?;
        // Remember how long a dispatched run could legitimately water, so
        // an unknown-state outage keeps carrying "running" at least that
        // long (see carry_forward_expired).
        *self.last_dispatch_deadline.lock().await = Some(
            chrono::Utc::now().timestamp()
                + clamped as i64
                + crate::controllers::reaper::CLOUD_DEVICE_STOP_GRACE_S,
        );
        // Reopen the throttle window: the next status() must poll LIVE so
        // the run-edge observer sees the rising edge within one refresher
        // tick instead of up to a full poll interval later (a short
        // cycle-soak segment could otherwise start and finish entirely
        // inside the cached window and never be recorded). One extra cloud
        // read per dispatch, negligible against the daily budget.
        *self.last_attempt.lock().await = None;
        Ok(RunHandle {
            controller_id: self.id.clone(),
            zone_slug: slug.to_string(),
            started_epoch: chrono::Utc::now().timestamp(),
            planned_duration_s: clamped,
            provider_ref: Some(zone_uuid),
        })
    }

    async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
        // No per-zone stop in the public API (caps.per_zone_stop = false):
        // the only stop is device-wide stop_water, so THIS STOPS EVERY
        // RUNNING ZONE on the device. Consumers surface that scope.
        warn!(
            slug = %slug,
            "Rachio has no per-zone stop; issuing device-wide stop_water (all running zones on this device stop)"
        );
        // Validate slug is mapped, fail fast on typos rather than
        // surprise-stop the whole controller for an unknown zone.
        self.zones.station_for(slug)?;
        self.put_json("/device/stop_water", json!({ "id": self.config.device_id }))
            .await?;
        // Reopen the throttle window so the next status() polls live and
        // the UI drops the running banner promptly instead of serving the
        // stale "running" snapshot for up to a poll interval.
        *self.last_attempt.lock().await = None;
        Ok(())
    }

    async fn stop_all(&self) -> ControllerResult<()> {
        self.put_json("/device/stop_water", json!({ "id": self.config.device_id }))
            .await?;
        *self.last_attempt.lock().await = None;
        Ok(())
    }

    /// Past the throttle, for the two device-stop decisions that must not
    /// act on a snapshot. Reopening the window is what the adapter already
    /// does after every command (`last_attempt = None`), so this reuses
    /// the mechanism rather than adding one. The daily request budget is
    /// unaffected in practice: both callers take one reading per pass.
    async fn status_fresh(&self) -> ControllerResult<ControllerStatus> {
        *self.last_attempt.lock().await = None;
        self.status().await
    }

    async fn status(&self) -> ControllerResult<ControllerStatus> {
        let interval = self.poll_interval();

        // Throttle: inside the poll window, serve the cache (or admit we
        // have nothing yet) WITHOUT touching the cloud. The refresher ticks
        // every 10s; without this gate that is ~8640 device reads/day
        // against a ~1700/day budget.
        {
            let attempt = self.last_attempt.lock().await;
            if let Some(at) = *attempt {
                if at.elapsed() < interval {
                    let cache = self.last_status.lock().await;
                    if let Some(c) = cache.as_ref() {
                        return Ok(c.clone());
                    }
                    // Last attempt failed and nothing is cached; stay quiet
                    // until the window passes rather than hammering the API.
                    return Err(ControllerError::Offline);
                }
            }
        }
        *self.last_attempt.lock().await = Some(Instant::now());

        let path = format!("/device/{}", self.config.device_id);
        let device = match self.get_json(&path).await {
            Ok(v) => v,
            Err(e) => {
                // Fall back to last known-good snapshot if the API is
                // momentarily unreachable. Mark reachable=false so the
                // dashboard surfaces the degraded state.
                debug!("rachio status fetch failed, falling back to last_status: {e}");
                // The attempt gate above already covers the failure path
                // (each failed poll was still a cloud call), so serving the
                // stale snapshot needs no bookkeeping beyond the flag.
                let cache = self.last_status.lock().await;
                if let Some(c) = cache.as_ref() {
                    let mut stale = c.clone();
                    stale.reachable = false;
                    return Ok(stale);
                }
                return Err(e);
            }
        };
        *self.zone_names.lock().await = zone_names(&device);

        // Live running state comes from current_schedule, not the device
        // payload (which carries no live running marker). A failure or an
        // unrecognized shape here must NOT read as idle: degrade to
        // running-unknown and carry the previous flags forward.
        let schedule = match self
            .get_json_opt(&format!(
                "/device/{}/current_schedule",
                self.config.device_id
            ))
            .await
        {
            Ok(body) => parse_current_schedule(body.as_ref(), chrono::Utc::now().timestamp()),
            Err(e) => {
                debug!("rachio current_schedule fetch failed; running state unknown: {e}");
                CurrentSchedule::Unknown
            }
        };
        // Carry-forward bookkeeping: track how long running state has been
        // unknowable and degrade the carried flags once that outlives any
        // run that could still be watering.
        let carry_expired = if schedule == CurrentSchedule::Unknown {
            let now_epoch = chrono::Utc::now().timestamp();
            let mut unknown_since = self.unknown_since.lock().await;
            let since = *unknown_since.get_or_insert(now_epoch);
            let expired = carry_forward_expired(
                now_epoch,
                since,
                self.poll_interval().as_secs() as i64,
                *self.last_dispatch_deadline.lock().await,
            );
            warn!(
                controller = %self.id,
                carry_expired = expired,
                "rachio running state unknowable; keeping last known running flags (running_known=false)"
            );
            expired
        } else {
            *self.unknown_since.lock().await = None;
            false
        };

        let previous = {
            let cache = self.last_status.lock().await;
            cache.clone()
        };
        let zone_states =
            self.zone_states_from(&device, &schedule, previous.as_ref(), carry_expired);

        let status = ControllerStatus {
            observed_epoch: Some(chrono::Utc::now().timestamp()),
            reachable: true,
            master_enabled: device
                .get("status")
                .and_then(|v| v.as_str())
                .map(|s| s == "ONLINE"),
            water_level_pct: None, // Rachio doesn't expose this directly
            // Only webhooks carry rain-sensor state; polling has no live
            // source, so None (unknown), never a fabricated reading.
            rain_sensor_tripped: None,
            // The device payload names configured schedules, not what is
            // running now; naming one here misrepresented it as live state.
            current_program: None,
            zone_states,
            flow_gpm: None,
            flow_connected: false,
            firmware: device
                .get("firmwareVersion")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
        };

        let mut cache = self.last_status.lock().await;
        *cache = Some(status.clone());
        Ok(status)
    }

    /// The finished runs since `since_epoch`, never further back than
    /// `HISTORY_MAX_S`, in one request. See "Run history" above.
    async fn run_history(&self, since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        let now = chrono::Utc::now().timestamp();
        let from = since_epoch.max(now - HISTORY_MAX_S);
        let path = format!(
            "/device/{}/event?startTime={}&endTime={}",
            self.config.device_id,
            from * 1000,
            now * 1000
        );
        let events = match self.get_json_opt(&path).await? {
            Some(Value::Array(events)) if !events.is_empty() => events,
            Some(Value::Array(_)) | None => return Ok(Vec::new()),
            Some(_) => {
                return Err(ControllerError::remote(crate::failure::Failure::new(
                    crate::failure::FailureCode::JsonShape,
                    "Rachio read event list",
                )))
            }
        };
        let mut names = self.zone_names.lock().await.clone();
        if names.is_empty() {
            let device = self
                .get_json(&format!("/device/{}", self.config.device_id))
                .await?;
            names = zone_names(&device);
        }
        let (runs, unread) = runs_from_events(&events, &names);
        let found = runs.len();
        let records: Vec<RunRecord> = runs
            .into_iter()
            .filter_map(|(uuid, start, end)| {
                Some(RunRecord {
                    zone_slug: self.zones.slug_for(&uuid)?.to_string(),
                    start_epoch: start,
                    end_epoch: Some(end),
                    duration_s: u32::try_from(end - start).ok(),
                    source: "Rachio".to_string(),
                })
            })
            .collect();
        if unread > 0 || records.len() < found {
            warn!(
                controller = %self.id,
                events = events.len(),
                unread,
                runs_of_other_zones = found - records.len(),
                "Rachio's event list holds zone events LocalSky cannot use; the other runs are read"
            );
        }
        Ok(records)
    }

    async fn discover_zones(
        &self,
    ) -> ControllerResult<Vec<crate::ports::irrigation_controller::DiscoveredZone>> {
        let device = self
            .get_json(&format!("/device/{}", self.config.device_id))
            .await?;
        Ok(discovered_from_device(&device))
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    // Example ids only; nothing here is a live credential or a real device.
    const TOKEN: &str = "example-api-token";
    const DEVICE: &str = "device-0001";
    const UUID_FRONT: &str = "1f00aa00-0000-4000-8000-000000000001";
    const UUID_BACK: &str = "1f00aa00-0000-4000-8000-000000000002";

    fn cfg() -> RachioConfig {
        RachioConfig {
            api_token: TOKEN.into(),
            device_id: DEVICE.into(),
            zone_uuid_map: {
                let mut m = BTreeMap::new();
                m.insert("front".into(), UUID_FRONT.into());
                m.insert("back".into(), UUID_BACK.into());
                m
            },
            poll_interval_s: None,
            base_url: None,
        }
    }

    fn cfg_at(base_url: &str) -> RachioConfig {
        RachioConfig {
            base_url: Some(base_url.to_string()),
            ..cfg()
        }
    }

    /// SECURITY: the setup test can name the address, so a metadata address
    /// is refused, and an answer cannot send the request on.
    #[tokio::test]
    async fn a_named_address_is_checked_and_no_redirect_is_followed() {
        let refused = Rachio::new("r", cfg_at("http://169.254.169.254")).unwrap();
        let error = refused.resolve_device_id().await.unwrap_err();
        assert_eq!(
            error.diagnostic().code,
            crate::failure::FailureCode::BlockedTarget
        );

        let elsewhere = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&elsewhere)
            .await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(302).insert_header("Location", elsewhere.uri().as_str()),
            )
            .expect(1)
            .mount(&server)
            .await;
        let sent_on = Rachio::new("r", cfg_at(&server.uri())).unwrap();
        assert!(sent_on.resolve_device_id().await.is_err());
        server.verify().await;
        elsewhere.verify().await;
    }

    /// Recorded-fixture device payload (documented v1 shape; unverified
    /// against live hardware, see the module header).
    fn device_fixture() -> Value {
        json!({
            "id": DEVICE,
            "status": "ONLINE",
            "firmwareVersion": "iro3-firmware-example",
            "zones": [
                {
                    "id": UUID_FRONT,
                    "zoneNumber": 1,
                    "name": "Front",
                    "enabled": true,
                    "lastWateredDate": 1756300000000i64,
                },
                {
                    "id": UUID_BACK,
                    "zoneNumber": 2,
                    "name": "Back",
                    "enabled": true,
                },
                {
                    "id": "1f00aa00-0000-4000-8000-000000000003",
                    "zoneNumber": 3,
                    "name": "Disabled Bed",
                    "enabled": false,
                },
                {
                    "id": "1f00aa00-0000-4000-8000-000000000004",
                    "zoneNumber": 4,
                    "enabled": true,
                },
            ],
        })
    }

    // ---- the endpoint base, which no test used to touch ----

    /// Every wiremock case injects a `base_url`, so `DEFAULT_API_BASE` was
    /// never exercised: a wrong or dropped `/1/public` prefix would have
    /// shipped with the whole suite green. Pin the literal and the
    /// normalization directly.
    #[test]
    fn default_api_base_is_the_public_v1_endpoint() {
        let r = Rachio::new("rachio", cfg()).unwrap();
        assert_eq!(r.api_base(), "https://api.rach.io/1/public");
        assert_eq!(DEFAULT_API_BASE, "https://api.rach.io/1/public");
    }

    #[test]
    fn api_base_normalizes_both_branches() {
        // A configured base keeps its own path segment, minus trailing
        // slashes and surrounding whitespace.
        let r = Rachio::new("rachio", cfg_at("https://proxy.example/1/public/")).unwrap();
        assert_eq!(r.api_base(), "https://proxy.example/1/public");
        let r = Rachio::new("rachio", cfg_at("  https://proxy.example/1/public  ")).unwrap();
        assert_eq!(r.api_base(), "https://proxy.example/1/public");
        // A base_url that normalizes to nothing falls back to the default
        // rather than building a relative request URL.
        for empty in ["", "   ", "/", "///"] {
            let r = Rachio::new("rachio", cfg_at(empty)).unwrap();
            assert_eq!(
                r.api_base(),
                DEFAULT_API_BASE,
                "base_url {empty:?} must fall back to the default"
            );
        }
    }

    /// The joining rule, `format!("{base}{path}")`, was only ever exercised
    /// with a path-less mock base, so a doubled or dropped prefix was
    /// untestable. Mount the FULL path behind a base that carries its own
    /// segment, the shape production actually uses.
    #[tokio::test]
    async fn upstream_failure_preserves_status_without_reflecting_secret_body() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/zone/start"))
            .respond_with(ResponseTemplate::new(503).set_body_string("private upstream credential"))
            .expect(1)
            .mount(&server)
            .await;
        let controller = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let error = controller.run_zone("front", 60).await.unwrap_err();
        let failure = error.diagnostic();
        assert_eq!(failure.http_status, Some(503));
        assert_eq!(failure.code, crate::failure::FailureCode::HttpServer);
        assert!(!error.to_string().contains("private upstream credential"));
        assert!(!serde_json::to_string(&failure)
            .unwrap()
            .contains(&server.uri()));
    }

    #[tokio::test]
    async fn requests_join_onto_a_base_that_carries_a_path_segment() {
        let server = MockServer::start().await;
        let base = format!("{}/1/public", server.uri());
        Mock::given(method("PUT"))
            .and(path("/1/public/zone/start"))
            .and(body_partial_json(json!({ "id": UUID_FRONT })))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/1/public/device/{DEVICE}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(device_fixture()))
            .expect(1)
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&base)).unwrap();
        r.run_zone("front", 300).await.expect("zone start");
        r.discover_zones().await.expect("device read");
        server.verify().await;
    }

    // ---- pure parse tests (fixture-driven) ----

    #[test]
    fn current_schedule_running_shape() {
        let now = 1_756_300_600i64;
        let body = json!({
            "zoneId": UUID_FRONT,
            "zoneStartDate": 1_756_300_000_000i64, // ms
            "zoneDuration": 900,                    // seconds
        });
        let parsed = parse_current_schedule(Some(&body), now);
        assert_eq!(
            parsed,
            CurrentSchedule::Running {
                zone_uuid: UUID_FRONT.into(),
                // start 1_756_300_000 + 900 - now 1_756_300_600 = 300
                remaining_s: Some(300),
            }
        );
    }

    #[test]
    fn current_schedule_remaining_clamps_at_zero() {
        let body = json!({
            "zoneId": UUID_FRONT,
            "zoneStartDate": 1_756_300_000_000i64,
            "zoneDuration": 60,
        });
        match parse_current_schedule(Some(&body), 1_756_399_999) {
            CurrentSchedule::Running { remaining_s, .. } => assert_eq!(remaining_s, Some(0)),
            other => panic!("expected Running, got {other:?}"),
        }
    }

    #[test]
    fn current_schedule_idle_shapes() {
        // Empty body and empty object both mean idle.
        assert_eq!(parse_current_schedule(None, 0), CurrentSchedule::Idle);
        assert_eq!(
            parse_current_schedule(Some(&json!({})), 0),
            CurrentSchedule::Idle
        );
        assert_eq!(
            parse_current_schedule(Some(&Value::Null), 0),
            CurrentSchedule::Idle
        );
    }

    #[test]
    fn current_schedule_shape_surprise_is_unknown_not_idle() {
        // Content without a zoneId string is a shape we do not recognize;
        // fabricating idle here is exactly the defect this parse replaces.
        for surprise in [
            json!({ "scheduleId": "s-1", "status": "PROCESSING" }),
            json!([1, 2, 3]),
            json!("running"),
            json!({ "zoneId": 42 }),
        ] {
            assert_eq!(
                parse_current_schedule(Some(&surprise), 0),
                CurrentSchedule::Unknown,
                "shape {surprise} must be Unknown"
            );
        }
    }

    #[test]
    fn current_schedule_running_without_timing_has_no_remaining() {
        let body = json!({ "zoneId": UUID_BACK });
        assert_eq!(
            parse_current_schedule(Some(&body), 0),
            CurrentSchedule::Running {
                zone_uuid: UUID_BACK.into(),
                remaining_s: None,
            }
        );
    }

    #[test]
    fn discover_skips_disabled_zones_and_falls_back_to_zone_number_names() {
        let zones = discovered_from_device(&device_fixture());
        let names: Vec<&str> = zones.iter().map(|z| z.name.as_str()).collect();
        assert_eq!(names, vec!["Front", "Back", "Zone 4"]);
        assert_eq!(zones[0].station_id, UUID_FRONT);
        assert!(
            !zones.iter().any(|z| z.name == "Disabled Bed"),
            "disabled zones cannot be watered and must not be offered"
        );
    }

    // ---- construction / mapping ----

    #[test]
    fn zone_map_known_and_unknown_slug() {
        let r = Rachio::new("rachio", cfg()).unwrap();
        assert_eq!(r.zones.station_for("front").unwrap(), UUID_FRONT);
        assert!(matches!(
            r.zones.station_for("side"),
            Err(ControllerError::ZoneUnknown(_))
        ));
    }

    #[test]
    fn reverse_map_populated() {
        let r = Rachio::new("rachio", cfg()).unwrap();
        assert_eq!(r.zones.slug_for(&UUID_FRONT.to_string()), Some("front"));
        assert_eq!(r.zones.slug_for(&UUID_BACK.to_string()), Some("back"));
        // The unknown-zone 400 body lists the bound slugs, sorted.
        assert_eq!(r.mapped_zone_slugs(), vec!["back", "front"]);
    }

    #[test]
    fn caps_are_honest() {
        let r = Rachio::new("rachio", cfg()).unwrap();
        let caps = r.supports();
        // No live flow and no polled rain sensor: the caps must not
        // advertise what status() cannot deliver.
        assert!(!caps.flow_meter);
        assert!(!caps.rain_sensor);
        assert!(caps.history_query);
        // The only stop is device-wide stop_water.
        assert!(!caps.per_zone_stop);
        // Rachio runs zones sequentially, not in parallel.
        assert!(!caps.multi_zone_parallel);
        assert!(caps.master_valve);
    }

    #[test]
    fn poll_interval_default_and_floor() {
        let r = Rachio::new("rachio", cfg()).unwrap();
        assert_eq!(r.poll_interval(), Duration::from_secs(120));
        let r = Rachio::new(
            "rachio",
            RachioConfig {
                poll_interval_s: Some(10),
                ..cfg()
            },
        )
        .unwrap();
        assert_eq!(r.poll_interval(), Duration::from_secs(60), "floor is 60s");
        let r = Rachio::new(
            "rachio",
            RachioConfig {
                poll_interval_s: Some(300),
                ..cfg()
            },
        )
        .unwrap();
        assert_eq!(r.poll_interval(), Duration::from_secs(300));
    }

    // ---- run history ----

    /// The sample answer of the event list, as its page prints it:
    /// https://rachio.readme.io/reference/publicdeviceideventstarttimestarttimeendtimeendtim
    /// (read 26 December 2026).
    const EVENT_LIST_SAMPLE: &str = r#"
 [
 {
   "id": "79af85a5-f040-4f59-9f7e-a6f06a7bb251",
   "deviceId": "2a5e7d3c-c140-4e2e-91a1-a212a518adc5",
   "category": "SCHEDULE",
   "type": "SCHEDULE_STATUS",
   "eventDate": 1415677805635,
   "iconUrl": "https://s3-us-west-2.amazonaws.com/rachio-api-icons/generic-schedule-event.png",
   "summary": "Every 3 Days at 5:00 AM with a duration of 6 minutes completed"
 },
 {
   "id": "0082c2d6-cb2d-4509-9c18-52fa6f6225d8",
   "deviceId": "2a5e7d3c-c140-4e2e-91a1-a212a518adc5",
   "category": "SCHEDULE",
   "type": "ZONE_STATUS",
   "eventDate": 1415677800664,
   "iconUrl": "https://s3-us-west-2.amazonaws.com/rachio-api-icons/watering-stopped.png",
   "summary": "Zone 1 ya completed with a duration of 6 minutes"
 }
 ]
"#;

    fn names(zones: &[(&str, &str)]) -> Vec<(String, String)> {
        zones
            .iter()
            .map(|(id, name)| (id.to_string(), name.to_string()))
            .collect()
    }

    /// An event of the list with the `subType` its readers report. The
    /// sentences for a start and a full run are those of Rachio's samples
    /// (https://rachio.readme.io/reference/sample-webhook-json); Rachio
    /// documents none for a stop, so that wording is an assumption.
    fn zone_event(at: i64, sub_type: &str, summary: &str) -> Value {
        json!({
            "id": format!("event-{at}-{sub_type}"),
            "deviceId": DEVICE,
            "category": "DEVICE",
            "type": "ZONE_STATUS",
            "subType": sub_type,
            "eventDate": at * 1000 + 471,
            "hidden": false,
            "summary": summary,
        })
    }

    #[test]
    fn the_documented_event_list_gives_its_run() {
        let events: Vec<Value> = serde_json::from_str(EVENT_LIST_SAMPLE).unwrap();
        let (runs, unread) = runs_from_events(&events, &names(&[("z1", "Zone 1 ya")]));
        let end = 1_415_677_800;
        assert_eq!(runs, vec![("z1".to_string(), end - 360, end)]);
        assert_eq!(unread, 0, "the schedule's own event is no zone event");
    }

    #[test]
    fn a_run_stopped_early_has_the_length_it_had() {
        let events = [
            // Newest first: the order of the list is not documented.
            zone_event(
                1_240,
                "ZONE_STOPPED",
                "Front stopped watering at 05:04 AM (EDT).",
            ),
            zone_event(
                1_000,
                "ZONE_STARTED",
                "Front began watering at 05:00 AM (EDT).",
            ),
            // The words round to minutes; the times of the events do not.
            zone_event(
                2_000,
                "ZONE_STARTED",
                "Back began watering at 05:17 AM (EDT).",
            ),
            zone_event(
                2_090,
                "ZONE_COMPLETED",
                "Back completed watering at 05:18 AM (EDT) for 1 minutes.",
            ),
        ];
        let (runs, unread) = runs_from_events(&events, &names(&[("f", "Front"), ("b", "Back")]));
        assert_eq!(
            runs,
            vec![("f".into(), 1_000, 1_240), ("b".into(), 2_000, 2_090)]
        );
        assert_eq!(unread, 0);
    }

    #[test]
    fn an_event_that_cannot_be_read_is_left_out_and_the_rest_arrive() {
        let zones = names(&[
            ("f", "Front"),
            ("bed", "Front Bed"),
            ("s1", "Side"),
            ("s2", "Side"),
        ]);
        let mut no_time = zone_event(5_000, "ZONE_STARTED", "Front began watering.");
        no_time.as_object_mut().unwrap().remove("eventDate");
        let events = [
            json!("not an event"),
            no_time,
            // A zone nobody knows, and a name that two zones have.
            zone_event(100, "ZONE_STARTED", "Old name began watering."),
            zone_event(200, "ZONE_STARTED", "Side began watering."),
            // A stop without its start: no length, so no run.
            zone_event(300, "ZONE_STOPPED", "Front stopped watering."),
            // Start and end too far apart to be one run.
            zone_event(400, "ZONE_STARTED", "Front began watering."),
            zone_event(50_000, "ZONE_COMPLETED", "Front completed watering."),
            zone_event(60_000, "ZONE_STARTED", "Front Bed began watering."),
            zone_event(60_300, "ZONE_COMPLETED", "Front Bed completed watering."),
            // Still running.
            zone_event(61_000, "ZONE_STARTED", "Front began watering."),
        ];
        let (runs, unread) = runs_from_events(&events, &zones);
        assert_eq!(runs, vec![("bed".to_string(), 60_000, 60_300)]);
        assert_eq!(unread, 6);
    }

    #[test]
    fn soaking_between_two_cycles_is_not_watering() {
        let zones = names(&[("f", "Front")]);
        let start = |at| zone_event(at, "ZONE_STARTED", "Front began watering.");
        let soak = |at| zone_event(at, "ZONE_CYCLING", "Front is cycling.");
        let done = |at| {
            zone_event(
                at,
                "ZONE_COMPLETED",
                "Front completed watering at 05:40 AM (EDT) for 40 minutes.",
            )
        };
        let (runs, unread) = runs_from_events(
            &[start(1_000), soak(1_600), start(2_800), done(3_400)],
            &zones,
        );
        assert_eq!(
            runs,
            vec![("f".into(), 1_000, 1_600), ("f".into(), 2_800, 3_400)]
        );
        assert_eq!(unread, 0);
        // No event says when the second cycle began: only the first counts.
        let (runs, unread) = runs_from_events(&[start(1_000), soak(1_600), done(3_400)], &zones);
        assert_eq!(runs, vec![("f".into(), 1_000, 1_600)]);
        assert_eq!(unread, 1);
    }

    /// A list with a start and a "completed ... for so many minutes": the start
    /// and end of the one run in it, and how many events are left out.
    fn read_start_and_end(start: i64, end: i64, minutes: i64) -> (i64, i64, usize) {
        let done = format!("Front completed watering at 05:40 AM (EDT) for {minutes} minutes.");
        let events = [
            zone_event(start, "ZONE_STARTED", "Front began watering."),
            zone_event(end, "ZONE_COMPLETED", &done),
        ];
        let (runs, unread) = runs_from_events(&events, &names(&[("f", "Front")]));
        assert_eq!(runs.len(), 1, "{runs:?}");
        (runs[0].1, runs[0].2, unread)
    }

    #[test]
    fn a_soak_the_list_does_not_show_is_not_watering() {
        // 40 minutes with 20 minutes of water.
        assert_eq!(read_start_and_end(1_000, 3_400, 20), (2_200, 3_400, 1));
        // The last of two cycles, with the length of both.
        assert_eq!(read_start_and_end(2_800, 3_400, 20), (2_800, 3_400, 0));
        // No soak: whole minutes in the sentence, the exact times in the list.
        assert_eq!(read_start_and_end(1_000, 1_419, 6), (1_000, 1_419, 0));
        assert_eq!(read_start_and_end(1_000, 1_480, 6), (1_000, 1_480, 0));
        assert_eq!(read_start_and_end(1_000, 1_481, 6), (1_121, 1_481, 1));
    }

    #[test]
    fn a_start_without_its_end_is_not_closed_by_another_run() {
        // The end belongs to a run of 5 minutes, hours after that start.
        assert_eq!(read_start_and_end(1_000, 9_900, 5), (9_600, 9_900, 1));
        assert_eq!(read_start_and_end(1_000, 50_000, 5), (49_700, 50_000, 1));
    }

    #[test]
    fn a_zone_name_is_found_where_a_sentence_cuts_it() {
        let gate = [zone_event(
            100,
            "ZONE_STOPPED",
            "Lawn by the garden stopped watering.",
        )];
        let long = names(&[("g", "Lawn by the garden gate")]);
        assert_eq!(
            zone_in_summary(gate[0]["summary"].as_str().unwrap(), &long),
            Some(("g", "stopped watering."))
        );
        // Two names with the same first 19 characters: it could be either.
        let two = names(&[
            ("g", "Lawn by the garden gate"),
            ("w", "Lawn by the garden wall"),
        ]);
        assert_eq!(
            zone_in_summary(gate[0]["summary"].as_str().unwrap(), &two),
            None
        );
    }

    #[test]
    fn a_length_in_words_is_read_or_left() {
        for (text, seconds) in [
            ("completed with a duration of 6 minutes", Some(360)),
            (
                "completed watering at 07:20 PM (MDT) for 1 minutes.",
                Some(60),
            ),
            ("completed watering for 1 hour and 5 minutes.", Some(3_900)),
            ("completed watering for 2 minutes 30 seconds", Some(150)),
            ("completed watering at 07:20 PM (MDT)", None),
            ("completed watering for 6", None),
            ("completed watering for 6 gallons", None),
        ] {
            assert_eq!(duration_in_words(text), seconds, "{text}");
        }
    }

    // ---- wire tests (wiremock; native-only dev-dependency) ----

    async fn mock_device(server: &MockServer, expect: u64) {
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}")))
            .and(header("authorization", format!("Bearer {TOKEN}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(device_fixture()))
            .expect(expect)
            .mount(server)
            .await;
    }

    async fn mock_events(server: &MockServer, answer: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/event")))
            .and(header("authorization", format!("Bearer {TOKEN}")))
            .respond_with(answer)
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn run_history_asks_once_and_never_further_back_than_seven_days() {
        let server = MockServer::start().await;
        // Once for both reads: the names are kept after the first.
        mock_device(&server, 1).await;
        let at = chrono::Utc::now().timestamp() - 3_600;
        let mut events: Vec<Value> = serde_json::from_str(EVENT_LIST_SAMPLE).unwrap();
        events.extend([
            zone_event(
                at,
                "ZONE_STARTED",
                "Front began watering at 05:00 AM (EDT).",
            ),
            zone_event(
                at + 240,
                "ZONE_STOPPED",
                "Front stopped watering at 05:04 AM (EDT).",
            ),
            // A zone of the device that LocalSky does not have.
            zone_event(at + 300, "ZONE_STARTED", "Disabled Bed began watering."),
            zone_event(
                at + 600,
                "ZONE_COMPLETED",
                "Disabled Bed completed watering.",
            ),
        ]);
        mock_events(&server, ResponseTemplate::new(200).set_body_json(events)).await;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;

        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        assert!(r.supports().history_query);
        r.status().await.unwrap();
        let before = chrono::Utc::now().timestamp();
        let runs = r.run_history(0).await.unwrap();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0].zone_slug, "front");
        assert_eq!(runs[0].start_epoch, at);
        assert_eq!(runs[0].end_epoch, Some(at + 240));
        assert_eq!(runs[0].duration_s, Some(240));

        let asked = server.received_requests().await.unwrap();
        let query: HashMap<String, String> = asked
            .iter()
            .find(|r| r.url.path().ends_with("/event"))
            .unwrap()
            .url
            .query_pairs()
            .into_owned()
            .collect();
        let ms = |key: &str| query[key].parse::<i64>().unwrap();
        assert_eq!(ms("endTime") - ms("startTime"), 7 * 86_400 * 1000);
        assert!((before * 1000..=before * 1000 + 60_000).contains(&ms("endTime")));
    }

    #[tokio::test]
    async fn run_history_reports_a_refusal_instead_of_an_empty_list() {
        for answer in [
            ResponseTemplate::new(429),
            // Rachio's error body, as its forum shows it.
            ResponseTemplate::new(200)
                .set_body_json(json!({ "error": "endTime can not be null.", "code": "301" })),
        ] {
            let server = MockServer::start().await;
            mock_events(&server, answer).await;
            let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
            assert!(r.run_history(0).await.is_err());
        }
    }

    #[tokio::test]
    async fn run_zone_puts_zone_start_with_uuid_and_clamped_duration() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/zone/start"))
            .and(body_partial_json(
                json!({ "id": UUID_FRONT, "duration": 10_800 }),
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        // 4 hours clamps to the API's 3 hour cap.
        let h = r.run_zone("front", 14_400).await.unwrap();
        assert_eq!(h.planned_duration_s, 10_800);
        assert_eq!(h.provider_ref.as_deref(), Some(UUID_FRONT));
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_says_whether_it_was_sent() {
        let at = |base: String| async move { Rachio::new("rachio", cfg_at(&base)).unwrap() };
        crate::controllers::conformance::assert_a_run_says_whether_it_was_sent(at, "front").await;
    }

    #[tokio::test]
    async fn run_zone_429_surfaces_rate_limited_without_retry() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/zone/start"))
            .respond_with(ResponseTemplate::new(429).insert_header("x-ratelimit-remaining", "0"))
            .expect(1) // exactly one attempt: no retry storm
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        assert!(matches!(
            r.run_zone("front", 300).await,
            Err(ControllerError::RateLimited(_))
        ));
        assert_eq!(r.last_rate_limit_remaining().as_deref(), Some("0"));
    }

    /// A refusal that carries no allowance header must not answer with an
    /// earlier call's number. Keeping the last value ever seen meant a
    /// spent budget could report "540 requests left" on the same response
    /// that just refused the request.
    #[tokio::test]
    async fn a_headerless_429_does_not_report_an_earlier_allowance() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-ratelimit-remaining", "540")
                    .set_body_json(device_fixture()),
            )
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/zone/start"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        r.discover_zones().await.expect("device read");
        assert_eq!(r.last_rate_limit_remaining().as_deref(), Some("540"));
        assert!(matches!(
            r.run_zone("front", 300).await,
            Err(ControllerError::RateLimited(_))
        ));
        assert_eq!(
            r.last_rate_limit_remaining(),
            None,
            "a refusal with no header must clear the stale allowance, not keep 540"
        );
    }

    #[tokio::test]
    async fn auth_failure_maps_to_auth_failed() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}")))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        assert!(matches!(
            r.discover_zones().await,
            Err(ControllerError::AuthFailed(_))
        ));
    }

    #[tokio::test]
    async fn status_reads_running_state_from_current_schedule() {
        let server = MockServer::start().await;
        mock_device(&server, 1).await;
        let start_ms = (chrono::Utc::now().timestamp() - 60) * 1000;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "zoneId": UUID_FRONT,
                "zoneStartDate": start_ms,
                "zoneDuration": 600,
            })))
            .expect(1)
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let st = r.status().await.unwrap();
        assert!(st.reachable);
        let front = st.zone_states.iter().find(|z| z.slug == "front").unwrap();
        assert!(front.running, "current_schedule zone must report running");
        assert!(front.running_known);
        let rem = front
            .remaining_s
            .expect("remaining derives from start+duration");
        assert!(
            (500..=540).contains(&rem),
            "about 9 minutes left, got {rem}"
        );
        let back = st.zone_states.iter().find(|z| z.slug == "back").unwrap();
        assert!(!back.running);
        // lastWateredDate is ms on the wire, seconds internally.
        assert_eq!(front.last_run_epoch, Some(1_756_300_000));
        assert_eq!(st.firmware.as_deref(), Some("iro3-firmware-example"));
        assert_eq!(st.master_enabled, Some(true));
    }

    #[tokio::test]
    async fn status_empty_current_schedule_is_idle() {
        let server = MockServer::start().await;
        mock_device(&server, 1).await;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_string(""))
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let st = r.status().await.unwrap();
        assert!(st.zone_states.iter().all(|z| !z.running && z.running_known));
    }

    #[tokio::test]
    async fn status_schedule_shape_surprise_degrades_to_running_unknown() {
        // Poll 1: front is running (recognized shape). Poll 2: the schedule
        // endpoint answers something unrecognized. The adapter must NOT
        // fabricate idle: it carries the running flag forward and marks
        // running_known=false.
        let server = MockServer::start().await;
        mock_device(&server, 2).await;
        let start_ms = (chrono::Utc::now().timestamp() - 60) * 1000;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "zoneId": UUID_FRONT,
                "zoneStartDate": start_ms,
                "zoneDuration": 600,
            })))
            .expect(1)
            .up_to_n_times(1)
            .mount(&server)
            .await;
        // A 1s poll floor cannot be configured (floor is 60s), so drive the
        // second live poll by clearing the attempt gate directly.
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let st1 = r.status().await.unwrap();
        assert!(st1
            .zone_states
            .iter()
            .any(|z| z.slug == "front" && z.running));

        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "scheduleId": "s-1", "status": "PROCESSING" })),
            )
            .mount(&server)
            .await;
        *r.last_attempt.lock().await = None; // reopen the throttle window
        let st2 = r.status().await.unwrap();
        let front = st2.zone_states.iter().find(|z| z.slug == "front").unwrap();
        assert!(
            front.running,
            "shape surprise must carry the last known running state forward"
        );
        assert!(!front.running_known, "and mark it unknown");
    }

    #[tokio::test]
    async fn status_throttle_serves_cache_inside_the_poll_window() {
        let server = MockServer::start().await;
        // expect(1): the second status() inside the window must NOT hit the
        // cloud. This is the rate-limit compliance contract.
        mock_device(&server, 1).await;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let st1 = r.status().await.unwrap();
        let st2 = r.status().await.unwrap();
        assert_eq!(st1.zone_states.len(), st2.zone_states.len());
        server.verify().await;
    }

    #[tokio::test]
    async fn stop_zone_issues_device_wide_stop_water() {
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path("/device/stop_water"))
            .and(body_partial_json(json!({ "id": DEVICE })))
            .respond_with(ResponseTemplate::new(204))
            .expect(2) // stop_zone + stop_all are the SAME device-wide call
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        r.stop_zone("front").await.unwrap();
        r.stop_all().await.unwrap();
        // An unmapped slug fails fast BEFORE any device-wide stop fires.
        assert!(matches!(
            r.stop_zone("ghost").await,
            Err(ControllerError::ZoneUnknown(_))
        ));
        server.verify().await;
    }

    #[tokio::test]
    async fn resolve_device_id_walks_person_info_then_person() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/person/info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "person-0001" })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/person/person-0001"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "person-0001",
                "devices": [
                    { "id": DEVICE, "name": "Yard Controller" },
                    { "id": "device-0002", "name": "Second Controller" },
                ],
            })))
            .expect(1)
            .mount(&server)
            .await;
        let r = Rachio::new(
            "rachio",
            RachioConfig {
                device_id: String::new(),
                ..cfg_at(&server.uri())
            },
        )
        .unwrap();
        let found = r.resolve_device_id().await.unwrap();
        assert_eq!(found.device_id, DEVICE);
        assert_eq!(found.name.as_deref(), Some("Yard Controller"));
        assert_eq!(found.device_count, 2);
    }

    #[tokio::test]
    async fn resolve_device_id_with_no_devices_is_a_plain_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/person/info"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "person-0001" })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/person/person-0001"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "id": "person-0001", "devices": [] })),
            )
            .mount(&server)
            .await;
        let r = Rachio::new(
            "rachio",
            RachioConfig {
                device_id: String::new(),
                ..cfg_at(&server.uri())
            },
        )
        .unwrap();
        assert!(matches!(
            r.resolve_device_id().await,
            Err(ControllerError::Remote(_))
        ));
    }

    // ---- throttle invalidation on dispatch (run edges must be seen) ----

    #[tokio::test]
    async fn run_zone_reopens_the_throttle_so_the_rising_edge_is_seen() {
        let server = MockServer::start().await;
        // TWO live polls expected: one before dispatch, one right after.
        // Without the invalidation the second status() would serve the
        // cached idle snapshot and a short segment could run unobserved.
        mock_device(&server, 2).await;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/zone/start"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let st = r.status().await.unwrap();
        assert!(st.zone_states.iter().all(|z| !z.running), "idle before");

        r.run_zone("front", 600).await.unwrap();

        // The zone is now running; the immediate next status() must poll
        // LIVE and see it.
        let start_ms = chrono::Utc::now().timestamp() * 1000;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "zoneId": UUID_FRONT,
                "zoneStartDate": start_ms,
                "zoneDuration": 600,
            })))
            .expect(1)
            .mount(&server)
            .await;
        let st = r.status().await.unwrap();
        let front = st.zone_states.iter().find(|z| z.slug == "front").unwrap();
        assert!(
            front.running,
            "post-dispatch status must be a live poll showing the rising edge"
        );
        server.verify().await;
    }

    #[tokio::test]
    async fn stop_reopens_the_throttle_so_the_banner_clears_promptly() {
        let server = MockServer::start().await;
        // status, stop, status: TWO live polls, not one poll + cache.
        mock_device(&server, 2).await;
        let start_ms = (chrono::Utc::now().timestamp() - 60) * 1000;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "zoneId": UUID_FRONT,
                "zoneStartDate": start_ms,
                "zoneDuration": 600,
            })))
            .expect(1)
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/device/stop_water"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let st = r.status().await.unwrap();
        assert!(st.zone_states.iter().any(|z| z.running), "running before");

        r.stop_zone("front").await.unwrap();

        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .expect(1)
            .mount(&server)
            .await;
        let st = r.status().await.unwrap();
        assert!(
            st.zone_states.iter().all(|z| !z.running),
            "post-stop status must be a live poll showing idle"
        );
        server.verify().await;
    }

    // ---- carry-forward TTL (the eternal-phantom-run bound) ----

    #[test]
    fn carry_forward_ttl_math() {
        // Within two poll intervals of the outage start: keep carrying.
        assert!(!carry_forward_expired(1000 + 239, 1000, 120, None));
        // Beyond it with no dispatched run: degrade.
        assert!(carry_forward_expired(1000 + 241, 1000, 120, None));
        // A dispatched run keeps the carry alive until its planned end +
        // grace, even past the poll-interval bound.
        assert!(!carry_forward_expired(
            1000 + 500,
            1000,
            120,
            Some(1000 + 700)
        ));
        // Past both bounds: degrade.
        assert!(carry_forward_expired(
            1000 + 701,
            1000,
            120,
            Some(1000 + 700)
        ));
    }

    #[tokio::test]
    async fn expired_carry_forward_degrades_to_not_running_still_unknown() {
        // Poll 1: front running (recognized). Then the schedule endpoint
        // breaks permanently; once the outage outlives the TTL the carried
        // "running" must degrade to not-running while staying UNKNOWN.
        let server = MockServer::start().await;
        mock_device(&server, 2).await;
        let start_ms = (chrono::Utc::now().timestamp() - 60) * 1000;
        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "zoneId": UUID_FRONT,
                "zoneStartDate": start_ms,
                "zoneDuration": 600,
            })))
            .expect(1)
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let r = Rachio::new("rachio", cfg_at(&server.uri())).unwrap();
        let st1 = r.status().await.unwrap();
        assert!(st1
            .zone_states
            .iter()
            .any(|z| z.slug == "front" && z.running));

        Mock::given(method("GET"))
            .and(path(format!("/device/{DEVICE}/current_schedule")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "scheduleId": "s-1", "status": "PROCESSING" })),
            )
            .mount(&server)
            .await;
        // Simulate an outage that started long ago (past 2x poll interval,
        // no dispatched run keeping it alive), then force a live poll.
        *r.unknown_since.lock().await = Some(chrono::Utc::now().timestamp() - 10_000);
        *r.last_attempt.lock().await = None;
        let st2 = r.status().await.unwrap();
        let front = st2.zone_states.iter().find(|z| z.slug == "front").unwrap();
        assert!(
            !front.running,
            "expired carry-forward must not keep reporting watering"
        );
        assert!(!front.running_known, "and the state stays marked unknown");
    }
}
