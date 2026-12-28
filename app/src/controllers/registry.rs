// ControllerRegistry. Holds the configured set of IrrigationController
// instances and exposes default_or_named() for dispatch. Construction
// is driven by config.controllers[]; the registry is hot-swappable so a
// PUT /api/config that changes the default controller takes effect on
// the next dispatch without restarting the runtime.
//
// IMPORTANT: the registry is only populated when BOTH a config file and
// the persistence DB are available (build_controllers needs a RunsStore).
// With no DB mounted the registry stays empty and ALL watering dispatch
// (scheduled and manual) is dead: schedulers log "no default controller"
// per attempt and POST /action answers 503. The boot logs a
// tracing::error! when controllers are configured but the DB is missing,
// so the gap is loud instead of a silent dry lawn.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;

use crate::failure::FailureCode;
use crate::ports::irrigation_controller::{
    ControllerError, ControllerResult, IrrigationController,
};

/// How long startup gives a controller that is still connecting. The MQTT
/// client retries about every two seconds.
const BOOT_CONNECT_WAIT: Duration = Duration::from_secs(5);

/// The longest startup waits for the stops, all controllers at once. Past
/// the adapters' own request timeout, so an adapter reports its own error.
pub const BOOT_STOP_BOUND: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub struct ControllerRegistry {
    inner: Arc<ArcSwap<RegistryState>>,
    /// The per-zone dispatch locks every path through this registry takes.
    locks: crate::controllers::ZoneLocks,
}

#[derive(Default)]
struct RegistryState {
    by_id: HashMap<String, Arc<dyn IrrigationController>>,
    default_id: Option<String>,
}

impl ControllerRegistry {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(ArcSwap::from_pointee(RegistryState::default())),
            locks: crate::controllers::ZoneLocks::default(),
        }
    }

    /// The per-zone dispatch locks. Cloning shares the table.
    pub fn zone_locks(&self) -> crate::controllers::ZoneLocks {
        self.locks.clone()
    }

    /// Process-lifetime configuration hold shared with every dispatcher.
    pub fn restart_hold(&self) -> crate::controllers::restart::RestartHold {
        self.locks.restart_hold()
    }

    /// Replace the registry contents atomically. Used by the hot-reload
    /// path when config.controllers changes.
    pub fn set(&self, controllers: Vec<(Arc<dyn IrrigationController>, bool /* default */)>) {
        self.locks.notification_runs.clear();
        let mut by_id = HashMap::new();
        let mut default_id = None;
        for (c, is_default) in controllers {
            if is_default {
                default_id = Some(c.id().to_string());
            }
            // Behind the run-length cap, so no path can hand hardware a
            // command longer than RUN_SECONDS_MAX whatever it computed, and
            // behind the status throttle, so a cloud adapter is polled at
            // the interval it declares rather than on every tick.
            by_id.insert(
                c.id().to_string(),
                crate::controllers::guard::Throttled::wrap(
                    crate::controllers::guard::Capped::wrap(c),
                ),
            );
        }
        // If no explicit default, pick the first one (deterministic via sort).
        if default_id.is_none() {
            let mut keys: Vec<&String> = by_id.keys().collect();
            keys.sort();
            default_id = keys.into_iter().next().cloned();
        }
        self.inner
            .store(Arc::new(RegistryState { by_id, default_id }));
    }

    /// Take controllers out and put others in, all at once. The rest stay as
    /// they are, with their connection and what they know. The caller holds the
    /// command barrier alone, so no run is on its way to one that goes. `new`
    /// comes from another registry, so it is wrapped already.
    pub fn replace(
        &self,
        out: &[String],
        new: Vec<(String, Arc<dyn IrrigationController>)>,
        default_id: Option<&str>,
    ) {
        let mut by_id = self.inner.load().by_id.clone();
        for id in out {
            self.locks.notification_runs.clear_controller(id);
            if let Some(old) = by_id.remove(id) {
                self.locks.replaced.add(&old);
            }
        }
        by_id.extend(new);
        let default_id = default_id.filter(|id| by_id.contains_key(*id));
        let default_id = default_id.or_else(|| by_id.keys().min().map(String::as_str));
        let default_id = default_id.map(str::to_string);
        self.inner
            .store(Arc::new(RegistryState { by_id, default_id }));
    }

    /// Whether a run that was not sent only has to wait: saved settings hold
    /// the yard, or have put another controller in the place of this one. It
    /// can go out again, to whatever controller the zone has then.
    pub fn held_back(&self, controller: &Arc<dyn IrrigationController>) -> bool {
        self.restart_hold().is_pending() || self.locks.replaced.contains(controller)
    }

    pub fn get(&self, id: &str) -> Option<Arc<dyn IrrigationController>> {
        self.inner.load().by_id.get(id).cloned()
    }

    pub fn default(&self) -> Option<Arc<dyn IrrigationController>> {
        let s = self.inner.load();
        s.default_id
            .as_ref()
            .and_then(|id| s.by_id.get(id).cloned())
    }

    /// Pick `id` if provided, otherwise the default. Convenience for the
    /// /api/irrigation dispatch path which accepts an optional controller
    /// override in the request payload.
    #[cfg(test)]
    pub fn default_or_named(&self, id: Option<&str>) -> Option<Arc<dyn IrrigationController>> {
        match id {
            Some(name) => self.get(name),
            None => self.default(),
        }
    }

    /// The controller a zone dispatches through: the one its config
    /// names, else the default.
    ///
    /// Every dispatch path resolved the default only, while the schema
    /// promised per-zone binding and the validator allowed more than one
    /// controller, so a zone bound to the second controller was watered
    /// by the first, on whatever station number happened to match. A
    /// named id that is not registered (a typo, or a controller disabled
    /// after the zone was bound) falls back to the default and says so:
    /// refusing to water is the worse error, and the validator already
    /// flags the binding.
    pub fn for_zone(&self, configured: Option<&str>) -> Option<Arc<dyn IrrigationController>> {
        match configured.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => match self.get(id) {
                Some(c) => Some(c),
                None => {
                    tracing::warn!(
                        controller = id,
                        "zone names a controller that is not registered; using the default"
                    );
                    self.default()
                }
            },
            None => self.default(),
        }
    }

    /// Every registered controller, sorted by id.
    pub fn all(&self) -> Vec<(String, Arc<dyn IrrigationController>)> {
        let s = self.inner.load();
        let mut v: Vec<_> = s
            .by_id
            .iter()
            .map(|(id, c)| (id.clone(), c.clone()))
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    pub fn ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.inner.load().by_id.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Boot reconciliation: close every zone on every registered
    /// controller. Called once at startup, before the first dispatch window, so a
    /// valve left open by a crash or redeploy (especially the MQTT path, whose
    /// shutoff is an in-process timer that dies with the process) is closed on the
    /// next boot. A legitimately-running cycle is re-evaluated by the scheduler;
    /// cutting a run short is the safe direction versus a stranded-open valve.
    /// Best-effort: an unreachable controller is logged and returned in the failed
    /// list, never fatal. All at once, each with a moment to connect, and never
    /// longer than `BOOT_STOP_BOUND`. Returns the ids that did not confirm,
    /// sorted, each with what the controller answered, when it did.
    pub async fn reconcile_stop_all(&self) -> Vec<(String, Option<FailureCode>)> {
        let mut stops = Vec::new();
        for (id, c) in self.all() {
            stops.push(async move {
                let answer = match tokio::time::timeout(BOOT_STOP_BOUND, stop_once_connected(&c))
                    .await
                {
                    Ok(Ok(())) => {
                        tracing::info!(controller = %id, "boot reconcile: closed all zones");
                        return None;
                    }
                    Ok(Err(e)) => {
                        tracing::warn!(controller = %id, error = %e, "boot reconcile: stop_all failed (controller unreachable?)");
                        Some(e.diagnostic().code)
                    }
                    Err(_) => {
                        tracing::warn!(controller = %id, "boot reconcile: stop_all not answered in time");
                        None
                    }
                };
                Some((id, answer))
            });
        }
        let unconfirmed = futures::future::join_all(stops).await;
        unconfirmed.into_iter().flatten().collect()
    }
}

/// `stop_all`, asked again while the client is still connecting to its broker
/// or its device.
async fn stop_once_connected(c: &Arc<dyn IrrigationController>) -> ControllerResult<()> {
    let give_up = tokio::time::Instant::now() + BOOT_CONNECT_WAIT;
    loop {
        match c.stop_all().await {
            Err(ControllerError::Transport(f))
                if matches!(
                    f.code,
                    FailureCode::MqttDisconnected | FailureCode::EsphomeDisconnected
                ) && tokio::time::Instant::now() < give_up =>
            {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            answer => return answer,
        }
    }
}

impl Default for ControllerRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// What a stop-everything pass achieved, per controller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StopReport {
    pub confirmed: Vec<String>,
    pub failed: Vec<(String, String)>,
}

impl StopReport {
    pub fn none_confirmed(&self) -> bool {
        self.confirmed.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::DryRunConfig;
    use crate::controllers::dry_run::DryRunController;

    /// Two controllers, the zone bound to the second: the second is what
    /// it dispatches through. Unbound, or bound to a name nobody
    /// registered, it takes the default.
    #[test]
    fn a_zone_dispatches_through_the_controller_it_names() {
        let r = ControllerRegistry::new();
        r.set(vec![(dry("a"), true), (dry("b"), false)]);
        assert_eq!(r.for_zone(Some("b")).unwrap().id(), "b");
        assert_eq!(r.for_zone(None).unwrap().id(), "a");
        assert_eq!(r.for_zone(Some("")).unwrap().id(), "a");
        assert_eq!(r.for_zone(Some("typo")).unwrap().id(), "a");
    }

    fn dry(id: &str) -> Arc<dyn IrrigationController> {
        Arc::new(DryRunController::new(
            id,
            DryRunConfig {
                simulate_runs: false,
            },
            None,
        ))
    }

    #[test]
    fn default_returns_marked_controller() {
        let r = ControllerRegistry::new();
        r.set(vec![(dry("a"), false), (dry("b"), true), (dry("c"), false)]);
        assert_eq!(r.default().unwrap().id(), "b");
    }

    #[test]
    fn default_falls_back_to_first_sorted_id() {
        let r = ControllerRegistry::new();
        r.set(vec![(dry("b"), false), (dry("a"), false)]);
        // No explicit default -> first sorted id wins.
        assert_eq!(r.default().unwrap().id(), "a");
    }

    #[test]
    fn default_or_named_routes_correctly() {
        let r = ControllerRegistry::new();
        r.set(vec![(dry("primary"), true), (dry("backup"), false)]);
        assert_eq!(r.default_or_named(None).unwrap().id(), "primary");
        assert_eq!(r.default_or_named(Some("backup")).unwrap().id(), "backup");
        assert!(r.default_or_named(Some("missing")).is_none());
    }

    #[test]
    fn set_replaces_atomic() {
        let r = ControllerRegistry::new();
        r.set(vec![(dry("a"), true)]);
        assert_eq!(r.default().unwrap().id(), "a");
        r.set(vec![(dry("b"), true)]);
        assert_eq!(r.default().unwrap().id(), "b");
        assert!(r.get("a").is_none());
    }

    #[test]
    fn ids_returns_sorted() {
        let r = ControllerRegistry::new();
        r.set(vec![
            (dry("z"), false),
            (dry("a"), false),
            (dry("m"), false),
        ]);
        assert_eq!(
            r.ids(),
            vec!["a".to_string(), "m".to_string(), "z".to_string()]
        );
    }

    // --- boot reconciliation -------------------------------------------
    use crate::ports::irrigation_controller::{
        ControllerCaps, ControllerStatus, RunHandle, RunRecord,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts stop_all calls; optionally fails to model an unreachable controller.
    struct Recorder {
        id: String,
        stop_all_calls: Arc<AtomicUsize>,
        fail: bool,
    }

    #[async_trait::async_trait]
    impl IrrigationController for Recorder {
        fn id(&self) -> &str {
            &self.id
        }
        fn supports(&self) -> ControllerCaps {
            ControllerCaps {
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
        async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
            Ok(RunHandle {
                controller_id: self.id.clone(),
                zone_slug: slug.to_string(),
                started_epoch: 0,
                planned_duration_s: duration_s,
                provider_ref: None,
            })
        }
        async fn stop_zone(&self, _slug: &str) -> ControllerResult<()> {
            Ok(())
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            self.stop_all_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                Err(ControllerError::transport(crate::failure::Failure::new(
                    crate::failure::FailureCode::Connection,
                    "simulated controller connection",
                )))
            } else {
                Ok(())
            }
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            Ok(ControllerStatus {
                observed_epoch: None,
                reachable: true,
                master_enabled: None,
                water_level_pct: None,
                rain_sensor_tripped: None,
                current_program: None,
                zone_states: vec![],
                flow_gpm: None,
                flow_connected: false,
                firmware: None,
            })
        }
        async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(vec![])
        }
    }

    fn rec(id: &str, calls: Arc<AtomicUsize>, fail: bool) -> Arc<dyn IrrigationController> {
        Arc::new(Recorder {
            id: id.to_string(),
            stop_all_calls: calls,
            fail,
        })
    }

    #[tokio::test]
    async fn reconcile_stop_all_closes_every_controller() {
        let calls = Arc::new(AtomicUsize::new(0));
        let r = ControllerRegistry::new();
        r.set(vec![
            (rec("a", calls.clone(), false), true),
            (rec("b", calls.clone(), false), false),
        ]);
        let failed = r.reconcile_stop_all().await;
        assert!(failed.is_empty());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "stop_all on every controller"
        );
    }

    #[tokio::test]
    async fn reconcile_stop_all_reports_unreachable_without_failing() {
        let calls = Arc::new(AtomicUsize::new(0));
        let r = ControllerRegistry::new();
        r.set(vec![
            (rec("ok", calls.clone(), false), true),
            (rec("bad", calls.clone(), true), false),
        ]);
        let failed = r.reconcile_stop_all().await;
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, "bad");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "both attempted, best-effort"
        );
    }
}
