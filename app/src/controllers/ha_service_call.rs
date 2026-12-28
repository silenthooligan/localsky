// HA service-call controller. Wraps Home Assistant's REST `/api/services`
// endpoint to dispatch zone runs through any HA-side irrigation
// integration (OpenSprinkler component, Irrigation Unlimited, Rachio
// HACS, etc.).
//
// This is the legacy continuity path: v0.1 LocalSky deployments that
// already drive irrigation through HA can keep working under v2 by
// configuring this controller, with no other plumbing changes.
//
// The adapter reads `config.start_service` + `config.stop_service` for
// the HA service names; per-zone mapping flows through
// config.zone_entity_map (slug -> HA entity_id / station identifier).

use std::collections::BTreeSet;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::config::schema::HaServiceCallConfig;
use crate::model::ValveUnread;
use crate::ports::irrigation_controller::{
    ControllerCaps, ControllerError, ControllerResult, ControllerStatus, IrrigationController,
    RunHandle, RunRecord,
};

/// Per-request budget for HA REST calls. Matches the previous persistent
/// client's timeout; each call now builds an SSRF-hardened client.
const HA_TIMEOUT: Duration = Duration::from_secs(15);

pub struct HaServiceCall {
    id: String,
    config: HaServiceCallConfig,
    /// The test's own Home Assistant. The guarded client refuses its
    /// loopback address.
    #[cfg(test)]
    fake: bool,
}

impl HaServiceCall {
    pub fn new(
        id: impl Into<String>,
        config: HaServiceCallConfig,
    ) -> Result<Self, ControllerError> {
        Ok(Self {
            id: id.into(),
            config,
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
            // Short, so a test can wait for an entity that never answers.
            let client = reqwest::Client::builder().timeout(Duration::from_secs(1));
            return Ok((client.build().unwrap(), url.parse().unwrap()));
        }
        crate::net::safe_fetch::build_safe_client(url, HA_TIMEOUT).await
    }

    async fn stop_entity(&self, entity: &str) -> Result<(), ControllerError> {
        self.call_service(&self.config.stop_service, json!({ "entity_id": entity }))
            .await
            .inspect_err(|e| {
                tracing::warn!(
                    controller = %self.id, entity, error = %e,
                    "HA controller: stop service failed for entity"
                )
            })
    }

    fn entity_for(&self, slug: &str) -> Result<String, ControllerError> {
        self.config
            .zone_entity_map
            .get(slug)
            .cloned()
            .ok_or_else(|| ControllerError::ZoneUnknown(slug.to_string()))
    }

    async fn call_service(&self, service_dotted: &str, data: Value) -> Result<(), ControllerError> {
        let (domain, service) = service_dotted.split_once('.').ok_or_else(|| {
            ControllerError::init(
                crate::failure::Failure::new(
                    crate::failure::FailureCode::ConfigField,
                    "HA controller parse service",
                )
                .with_field("domain.action"),
            )
        })?;
        let url = format!(
            "{}/api/services/{}/{}",
            self.config.base_url.trim_end_matches('/'),
            domain,
            service
        );
        // SSRF-hardened client built per call. base_url is config-supplied and
        // these calls fire from the always-on scheduler/engine, so route
        // outbound through net::safe_fetch: forbidden-target filter, resolved-IP
        // pin (anti DNS-rebinding), no redirects. RFC1918/ULA stays allowed (HA
        // lives on the LAN). A blocked target never made the call -> Init-class.
        let (client, safe_url) = self.client(&url).await.map_err(|e| {
            ControllerError::init(crate::net::source_failure::from_safe(
                &e,
                "HA controller initialize request",
            ))
        })?;
        let resp = client
            .post(safe_url)
            .bearer_auth(&self.config.bearer_token)
            .json(&data)
            .send()
            .await
            .map_err(|e| {
                ControllerError::transport(crate::net::source_failure::from_reqwest(
                    &e,
                    "HA controller request",
                ))
            })?;
        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "HA controller authentication",
            ));
        }
        if !status.is_success() {
            // Status only: do NOT reflect the upstream body. The base_url is
            // operator-supplied, so echoing the target's response would leak it
            // (SSRF exfil channel), matching the other adapters' body-trim.
            return Err(ControllerError::http(
                status.as_u16(),
                None,
                "HA controller response",
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl IrrigationController for HaServiceCall {
    fn id(&self) -> &str {
        &self.id
    }

    fn supports(&self) -> ControllerCaps {
        ControllerCaps {
            // We can't know what's behind HA's service call, so report
            // conservative caps. Operators with stronger backends can
            // surface flow / rain via separate HA sensors.
            flow_meter: false,
            rain_sensor: false,
            master_valve: false,
            multi_zone_parallel: false,
            history_query: false,
            remote_program_upload: false,
            water_level: false,
            per_zone_stop: true,
            duration_quantum_s: 1,
        }
    }

    /// The zone slugs this controller can dispatch. Since 1.24.0 the map
    /// this reads is the config map with each zone entry's
    /// `controller_station` overlaid on top (runtime::build_controllers), so
    /// it reports the binding a user can actually see and edit, and the
    /// unknown-zone 400 body lists the same set the editor shows.
    fn mapped_zone_slugs(&self) -> Vec<String> {
        self.config.zone_entity_map.keys().cloned().collect()
    }

    async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
        let entity = self.entity_for(slug)?;
        // The dispatch shape follows the most common HA irrigation
        // service: `entity_id` + minutes. Operators who use a different
        // service (e.g. opensprinkler.run_station expects sid + seconds)
        // can override `start_service` and the wrapper passes a normalized
        // payload that the receiving automation can transform.
        let payload = json!({
            "entity_id": entity,
            "duration_s": duration_s,
            // Provide both unit formats; the receiver picks the one it
            // understands (HA service template can switch on which is
            // present).
            "minutes": (duration_s as f64 / 60.0),
        });
        self.call_service(&self.config.start_service, payload)
            .await?;
        Ok(RunHandle {
            controller_id: self.id.clone(),
            zone_slug: slug.to_string(),
            started_epoch: now_epoch(),
            planned_duration_s: duration_s,
            provider_ref: Some(entity),
        })
    }

    async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
        self.stop_entity(&self.entity_for(slug)?).await
    }

    async fn stop_all(&self) -> ControllerResult<()> {
        // Home Assistant refuses an entity service without a target, so
        // every mapped entity is stopped by name. One after another: the stop
        // service may be a script, and a script in its default mode drops a
        // call that arrives while it runs, yet answers 200.
        let entities: BTreeSet<&str> = self
            .config
            .zone_entity_map
            .values()
            .map(String::as_str)
            .collect();
        let mut failed: Vec<ControllerError> = Vec::new();
        let mut waiting = entities.iter().copied();
        for entity in waiting.by_ref() {
            if let Err(e) = self.stop_entity(entity).await {
                let no_answer = matches!(e, ControllerError::Transport(_));
                failed.push(e);
                if no_answer {
                    break;
                }
            }
        }
        // One call got no answer. The rest is still tried, at once, so a dead
        // host costs two timeouts instead of one per zone.
        let mut rest = Vec::new();
        for entity in waiting {
            rest.push(self.stop_entity(entity));
        }
        let rest = futures::future::join_all(rest).await;
        failed.extend(rest.into_iter().filter_map(Result::err));
        if failed.is_empty() {
            return Ok(());
        }
        // One answer is enough to know that Home Assistant is there. An entity
        // that hangs is that entity's failure, not a silent controller: calling
        // it one would keep every other zone from being watered.
        let unreachable = failed.len() == entities.len()
            && failed
                .iter()
                .all(|e| matches!(e, ControllerError::Transport(_)));
        let count = format!("{}_of_{}_zones_failed", failed.len(), entities.len());
        let failure = crate::failure::Failure::batch(
            "HA controller stop all",
            failed.iter().map(ControllerError::diagnostic).collect(),
            failed.len() < entities.len(),
        )
        .with_resource(&count);
        Err(if unreachable {
            ControllerError::transport(failure)
        } else {
            ControllerError::remote(failure)
        })
    }

    async fn status(&self) -> ControllerResult<ControllerStatus> {
        // We can't enumerate zone state through service calls alone.
        // The reachable flag flips by hitting /api/ with a HEAD request.
        let url = format!("{}/api/", self.config.base_url.trim_end_matches('/'));
        // SSRF-hardened client (same rationale as call_service). A blocked or
        // unbuildable target simply reports unreachable rather than erroring the
        // status read.
        let reachable = match self.client(&url).await {
            Ok((client, safe_url)) => client
                .get(safe_url)
                .bearer_auth(&self.config.bearer_token)
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false),
            Err(_) => false,
        };
        Ok(ControllerStatus {
            observed_epoch: None,
            reachable,
            master_enabled: None,
            water_level_pct: None,
            rain_sensor_tripped: None,
            current_program: None,
            zone_states: Vec::new(),
            flow_gpm: None,
            flow_connected: false,
            firmware: None,
        })
    }

    /// Every zone: a service call has no answer about the valve.
    async fn unread_valves(&self, _answer: &ControllerStatus) -> Vec<(String, ValveUnread)> {
        let zones = self.mapped_zone_slugs().into_iter();
        zones.map(|z| (z, ValveUnread::NotReported)).collect()
    }

    async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
        // HA service calls don't expose history; the scheduler relies on
        // its own runs table. Return empty so backfill is a no-op.
        Ok(Vec::new())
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
    use std::sync::{Arc, Mutex};

    fn cfg() -> HaServiceCallConfig {
        let mut map = std::collections::BTreeMap::new();
        map.insert("back_yard".to_string(), "switch.back_yard_zone".to_string());
        HaServiceCallConfig {
            base_url: "http://example.invalid:8123".into(),
            bearer_token: "tok".into(),
            start_service: "script.os_zone_toggle".into(),
            stop_service: "opensprinkler.stop".into(),
            zone_entity_map: map,
        }
    }

    #[test]
    fn entity_resolves_for_mapped_zone() {
        let c = HaServiceCall::new("ha1", cfg()).unwrap();
        assert_eq!(
            c.entity_for("back_yard").unwrap(),
            "switch.back_yard_zone".to_string()
        );
    }

    #[test]
    fn entity_unknown_zone_errors() {
        let c = HaServiceCall::new("ha1", cfg()).unwrap();
        assert!(matches!(
            c.entity_for("nonexistent"),
            Err(ControllerError::ZoneUnknown(_))
        ));
    }

    /// A Home Assistant that answers an entity service the way the real one
    /// does: 400 without `entity_id`, 500 for an entity whose stop fails.
    /// Nothing comes back for the `silent` ones. Runs are taken as asked.
    async fn fake_ha(
        broken: &'static str,
        silent: &'static [&'static str],
    ) -> (String, Arc<Mutex<Vec<String>>>) {
        let stopped = Arc::new(Mutex::new(Vec::new()));
        let seen = stopped.clone();
        let app = axum::Router::new()
            .route(
                "/api/services/script/os_zone_toggle",
                axum::routing::post(|| async { axum::http::StatusCode::OK }),
            )
            .route(
                "/api/services/opensprinkler/stop",
                axum::routing::post(move |axum::Json(body): axum::Json<Value>| async move {
                    let Some(entity) = body.get("entity_id").and_then(Value::as_str) else {
                        return axum::http::StatusCode::BAD_REQUEST;
                    };
                    seen.lock().unwrap().push(entity.to_string());
                    if silent.contains(&entity) {
                        std::future::pending::<()>().await;
                    }
                    if entity == broken {
                        axum::http::StatusCode::INTERNAL_SERVER_ERROR
                    } else {
                        axum::http::StatusCode::OK
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, stopped)
    }

    async fn with_fake_ha(broken: &'static str) -> (HaServiceCall, Arc<Mutex<Vec<String>>>) {
        with_silent_entities(broken, &[]).await
    }

    async fn with_silent_entities(
        broken: &'static str,
        silent: &'static [&'static str],
    ) -> (HaServiceCall, Arc<Mutex<Vec<String>>>) {
        let (base, stopped) = fake_ha(broken, silent).await;
        let mut config = cfg();
        config.base_url = base;
        for zone in ["front", "side"] {
            config
                .zone_entity_map
                .insert(zone.into(), format!("switch.{zone}"));
        }
        let mut c = HaServiceCall::new("ha1", config).unwrap();
        c.fake = true;
        (c, stopped)
    }

    #[tokio::test]
    async fn stop_all_names_every_mapped_entity() {
        let (c, stopped) = with_fake_ha("").await;
        c.stop_all().await.expect("Home Assistant takes every stop");
        assert_eq!(
            *stopped.lock().unwrap(),
            ["switch.back_yard_zone", "switch.front", "switch.side"]
        );
    }

    #[tokio::test]
    async fn stop_all_goes_on_after_a_failure_and_says_how_many_failed() {
        let (c, stopped) = with_fake_ha("switch.back_yard_zone").await;
        let error = c.stop_all().await.unwrap_err().to_string();
        assert_eq!(stopped.lock().unwrap().len(), 3, "all are attempted");
        assert!(error.contains("1_of_3_zones_failed"), "{error}");
        assert!(error.contains("HTTP 500"), "{error}");
    }

    #[tokio::test]
    async fn stop_all_against_a_dead_home_assistant_counts_every_zone() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut config = cfg();
        config.base_url = format!("http://{}", listener.local_addr().unwrap());
        config
            .zone_entity_map
            .insert("front".into(), "switch.front".into());
        drop(listener);
        let mut c = HaServiceCall::new("ha1", config).unwrap();
        c.fake = true;
        let error = c.stop_all().await.unwrap_err();
        assert!(matches!(error, ControllerError::Transport(_)), "{error:?}");
        assert!(error.to_string().contains("2_of_2_zones_failed"));
    }

    /// A run on this controller while it owes the stop from startup.
    async fn run_with_a_stop_owed(c: HaServiceCall) -> crate::controllers::dispatch::RunOutcome {
        use crate::controllers::dispatch::{Arm, Dispatcher, RunRequest, Source};
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut db).unwrap();
        let ledger =
            crate::persistence::ActiveRunsStore::new(Arc::new(tokio::sync::Mutex::new(db)));
        ledger.owe_stop("ha1", 900);
        let controller: Arc<dyn IrrigationController> = Arc::new(c);
        Dispatcher::new(Default::default(), None, Some(&ledger))
            .run(RunRequest {
                session_id: "one".into(),
                zone: "side",
                zone_name: "Side",
                controller: &controller,
                seconds: 60,
                source: Source::Manual,
                ceiling_s: None,
                arm: Arm::ThisRun,
                record_row: false,
                cycle: None,
                push: None,
                now_epoch: 1_000,
            })
            .await
    }

    /// One valve entity that hangs is not a silent Home Assistant: the other
    /// zones are watered.
    #[tokio::test]
    async fn one_entity_without_an_answer_keeps_no_other_zone_from_running() {
        use crate::controllers::dispatch::RunOutcome;
        let (c, stopped) = with_silent_entities("", &["switch.front"]).await;
        let error = c.stop_all().await.unwrap_err();
        assert!(matches!(error, ControllerError::Remote(_)), "{error:?}");
        assert!(error.to_string().contains("1_of_3_zones_failed"));
        assert_eq!(stopped.lock().unwrap().len(), 3, "all are attempted");

        let out = run_with_a_stop_owed(c).await;
        assert!(matches!(out, RunOutcome::Dispatched { .. }), "{out:?}");
    }

    /// No answer for any entity is a silent controller, and nothing opens.
    #[tokio::test]
    async fn no_answer_for_any_entity_is_a_silent_controller() {
        use crate::controllers::dispatch::RunOutcome;
        let all = &["switch.back_yard_zone", "switch.front", "switch.side"];
        let (c, stopped) = with_silent_entities("", all).await;
        let error = c.stop_all().await.unwrap_err();
        assert!(matches!(error, ControllerError::Transport(_)), "{error:?}");
        assert_eq!(stopped.lock().unwrap().len(), 3, "all are attempted");

        let out = run_with_a_stop_owed(c).await;
        assert!(
            matches!(
                out,
                RunOutcome::Failed {
                    error: ControllerError::Transport(_),
                    ..
                }
            ),
            "{out:?}"
        );
    }

    #[test]
    fn caps_are_conservative() {
        let c = HaServiceCall::new("ha1", cfg()).unwrap();
        let caps = c.supports();
        assert!(!caps.flow_meter);
        assert!(!caps.history_query);
    }
}
