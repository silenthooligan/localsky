// Deadline reaper. Enforces the active_runs ledger's shutoff deadlines
// independent of any controller's own shutoff: for every commanded-ON zone past
// its deadline, issue stop_zone and disarm. A stop that fails is retried next tick
// (the row is kept), so we never give up enforcing a shutoff. This is the
// authoritative backstop that makes "no valve stays open past its deadline" hold
// even when an adapter's in-process shutoff timer fails or the controller was
// briefly unreachable. (Process death is covered separately by boot
// reconcile_stop_all + the refresher watchdog restart.)

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;

use crate::controllers::dispatch::Dispatcher;
use crate::controllers::registry::ControllerRegistry;
use crate::controllers::ZoneLocks;
use crate::failure::FailureCode;
use crate::persistence::runs::NewRun;
use crate::persistence::{ActiveRun, ActiveRunsStore, RunRow, RunsStore};
use crate::ports::irrigation_controller::IrrigationController;
use crate::push::PushDispatcher;
use crate::push::PushEvent;
use crate::tasks::{Ended, Heartbeat, Next, Tasks, STALE_AFTER, STARTUP_STOP, VALVE_REAPER};

/// Poll granularity: the only slack on a failed-self-shutoff valve. The
/// controller's own timer stays the precise fast-path; this is the guaranteed
/// backstop, so 10s is ample.
const REAP_INTERVAL: Duration = Duration::from_secs(10);

/// The longest pause between two attempts at a stop owed since startup. A
/// controller that is off for the winter gets one request in five minutes.
const OWED_STOP_PAUSE_MAX_S: i64 = 300;

/// How long after a deadline its shutoff can still be on its way: the next
/// pass, what the controller answers about its valves, and the stop. A row that
/// is there for longer was not closed.
pub(crate) const SHUTOFF_TAKES_S: i64 = 60;

/// The pause after an attempt at an owed stop failed: one tick, then twice the
/// last one, up to the longest. A cloud is asked no more often than its status
/// is read, whatever that interval is.
pub(crate) fn next_owed_pause(last_s: i64, poll_interval_s: Option<u32>) -> i64 {
    (last_s * 2)
        .clamp(REAP_INTERVAL.as_secs() as i64, OWED_STOP_PAUSE_MAX_S)
        .max(i64::from(poll_interval_s.unwrap_or(0)))
}

/// What a controller that owes a stop still has to close.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StillOwed {
    /// Every valve is closed, or has been since.
    Nothing,
    /// These zones, one by one. No other valve is touched.
    Zones(Vec<String>),
    /// Everything: it cannot stop one zone, or does not say what its valves do.
    Everything,
}

/// Ask a controller that owes a stop what its valves do right now. `closed` has
/// the zones that were known to be closed at some time since the stop is owed,
/// and gets those that read closed now. A zone it leaves out, or whose state it
/// does not know, may be open.
pub(crate) async fn still_owed(
    controller: &Arc<dyn IrrigationController>,
    closed: &mut BTreeSet<String>,
) -> StillOwed {
    let Ok(status) = controller.status_fresh().await else {
        return StillOwed::Everything;
    };
    if !status.reachable || status.zone_states.is_empty() {
        return StillOwed::Everything;
    }
    let reported = status.zone_states.iter();
    let idle: BTreeSet<String> = reported
        .clone()
        .filter(|z| z.running_known && !z.running)
        .map(|z| z.slug.clone())
        .collect();
    let mapped = controller.mapped_zone_slugs();
    let mut left: BTreeSet<String> = reported.map(|z| z.slug.clone()).collect();
    left.extend(mapped.iter().cloned());
    if left.is_subset(&idle) {
        return StillOwed::Nothing;
    }
    if !controller.supports().per_zone_stop {
        return StillOwed::Everything;
    }
    closed.extend(idle);
    left.retain(|zone| !closed.contains(zone));
    if left.is_empty() {
        return StillOwed::Nothing;
    }
    // A station no zone is bound to can only be closed with all the others.
    if left.iter().any(|zone| !mapped.contains(zone)) {
        return StillOwed::Everything;
    }
    StillOwed::Zones(left.into_iter().collect())
}

/// Grace added to a run's shutoff deadline before the reaper enforces a
/// shutoff. Covers controller-clock skew + the reaper's own poll granularity,
/// so a valve closing right on time is never falsely "enforced". Shared by
/// every deadline-arm site (smart morning, the manual API run, the manual
/// scheduler).
pub const ACTIVE_RUN_GRACE_S: i64 = 30;

/// Wider grace for controllers whose only stop is DEVICE-WIDE
/// (caps.per_zone_stop = false: the Rachio-class clouds). Two reasons: their
/// dispatch path rides a cloud (15s HTTP timeout plus cloud-to-controller
/// propagation makes 30s tight against an on-time self-shutoff), and a false
/// enforcement is expensive there because the reaper's stop kills every
/// sibling zone on the device. The effective grace for these controllers is
/// max(ACTIVE_RUN_GRACE_S, this); the controller's own duration timer stays
/// the primary shutoff either way.
pub const CLOUD_DEVICE_STOP_GRACE_S: i64 = 90;

/// Deadline grace for a controller: the tight default when it can stop one
/// zone precisely, the widened cloud grace when a zone-stop is device-wide.
pub fn effective_run_grace(per_zone_stop: bool) -> i64 {
    if per_zone_stop {
        ACTIVE_RUN_GRACE_S
    } else {
        ACTIVE_RUN_GRACE_S.max(CLOUD_DEVICE_STOP_GRACE_S)
    }
}

/// One reaper pass: enforce shutoff for every armed run at or past `now`. Returns
/// the number of zones successfully stopped + disarmed this pass.
#[cfg(test)]
pub async fn reap_once(store: &ActiveRunsStore, registry: &ControllerRegistry, now: i64) -> usize {
    let mut audit = ReapAudit::default();
    reap_once_audited(store, registry, now, None, None, &mut audit).await
}

/// The controllers the reaper is working on. Lives in the reaper loop. Cloning
/// shares it.
#[derive(Debug, Clone, Default)]
pub struct ReapAudit {
    /// Controllers whose part of an earlier pass is not finished.
    busy: Arc<Mutex<HashSet<String>>>,
}

impl ReapAudit {
    /// Mark a controller as being worked on, unless it already is.
    fn begin(&self, controller_id: &str) -> Option<Busy> {
        let started = self.busy.lock().unwrap().insert(controller_id.to_string());
        started.then(|| Busy {
            all: self.busy.clone(),
            controller_id: controller_id.to_string(),
        })
    }
}

/// One controller's mark in `ReapAudit::busy`, gone when its work ends,
/// however it ends.
struct Busy {
    all: Arc<Mutex<HashSet<String>>>,
    controller_id: String,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.all.lock().unwrap().remove(&self.controller_id);
    }
}

/// A whole reaper pass, waited for to its end.
#[cfg(test)]
pub async fn reap_once_audited(
    store: &ActiveRunsStore,
    registry: &ControllerRegistry,
    now: i64,
    runs: Option<&RunsStore>,
    push: Option<&PushDispatcher>,
    audit: &mut ReapAudit,
) -> usize {
    let mut enforced = 0;
    let started = start_pass(store, registry, now, runs, push, audit).await;
    for work in started.unwrap_or_default() {
        enforced += work.await.unwrap();
    }
    enforced
}

/// Start a reaper pass with its audit trail: an enforcement, a failed stop
/// and a controller nobody registered each leave a run row, and the
/// dangerous ones push. Each controller's part is a task of its own, and a
/// controller still busy with an earlier pass is left out of this one: one
/// that does not answer must delay neither the shutoff on another nor the
/// next pass. None when the ledger could not be read: that pass closes
/// nothing.
async fn start_pass(
    store: &ActiveRunsStore,
    registry: &ControllerRegistry,
    now: i64,
    runs: Option<&RunsStore>,
    push: Option<&PushDispatcher>,
    audit: &ReapAudit,
) -> Option<Vec<tokio::task::JoinHandle<usize>>> {
    let due = match store.due(now).await {
        Ok(d) => d,
        Err(e) => {
            tracing::error!(error = %e, "reaper: could not read active_runs; skipping pass");
            return None;
        }
    };
    store.forget_settled(&due);
    // This pass's work per controller, by the id a stop will really go to.
    let mut work: BTreeMap<String, (Arc<dyn IrrigationController>, Vec<ActiveRun>)> =
        BTreeMap::new();
    // A controller that still owes the stop startup asked for is worked on
    // whether or not a deadline is due: a valve without a row may be open.
    for owed in store.owed_stops() {
        let id = owed.controller_id;
        if store.owed_stop_to_retry(&id, now).is_none() {
            continue;
        }
        if let Some(c) = registry.get(&id) {
            work.insert(id, (c, Vec::new()));
        }
    }
    for run in due {
        // Resolve the controller to stop through. If the run's own controller
        // id is no longer registered, DO NOT silently disarm: that drops the
        // shutoff backstop and can strand a valve open. This id-miss happens
        // when a config hot-reload changes a controller's id while a zone is
        // armed (same physical hardware, new id) -- the MQTT/DIY path's only
        // other off is an in-process timer bound to the now-dropped instance,
        // so the ledger is the last defense. Fall back to the current default
        // controller (the same hardware in the common rename case; stopping a
        // zone that isn't running there is an idempotent no-op). With no
        // controller registered at all, keep the row and retry next tick rather
        // than abandon the backstop (boot_reconcile closes valves at next start).
        let controller = match registry.get(&run.controller_id) {
            Some(c) => c,
            None => match registry.default() {
                Some(def) => {
                    tracing::warn!(
                        zone = %run.zone_slug, controller = %run.controller_id,
                        fallback = %def.id(),
                        "reaper: run's controller no longer registered; enforcing shutoff via default controller"
                    );
                    def
                }
                None => {
                    tracing::error!(
                        zone = %run.zone_slug, controller = %run.controller_id,
                        "reaper: run's controller gone and no controller registered; keeping row for retry"
                    );
                    if store.shutoff_failed(&run) {
                        if let Some(rs) = runs {
                            record_marker(
                                rs,
                                &run,
                                now,
                                "Shutoff could not be enforced: no controller is registered; the deadline row is kept and retried",
                            )
                            .await;
                        }
                        if let Some(p) = push {
                            p.emit(PushEvent::ValveUnclosed {
                                zone_name: run.zone_slug.clone(),
                                zone_slug: run.zone_slug.clone(),
                                controller_id: run.controller_id.clone(),
                                overdue_s: now - run.off_deadline_epoch,
                            });
                        }
                    }
                    continue;
                }
            },
        };
        let id = controller.id().to_string();
        work.entry(id)
            .or_insert_with(|| (controller, Vec::new()))
            .1
            .push(run);
    }
    let mut started = Vec::new();
    for (id, (controller, mut due)) in work {
        let Some(busy) = audit.begin(&id) else {
            continue;
        };
        // One after the other, and a valve that cannot be confirmed takes its
        // time: those not tried yet do not wait for it.
        due.sort_by_key(|run| store.has_failed(run));
        let pass = Pass {
            store: store.clone(),
            registry: registry.clone(),
            now,
            runs: runs.cloned(),
            push: push.cloned(),
        };
        started.push(tokio::spawn(async move {
            let _busy = busy;
            // A panic in one adapter costs that controller one pass. The row
            // is still there for the next.
            use futures::FutureExt;
            std::panic::AssertUnwindSafe(pass.enforce(controller, due))
                .catch_unwind()
                .await
                .unwrap_or_else(|_| {
                    tracing::error!(controller = %id, "run reaper: a controller's part PANICKED; continuing on next tick");
                    0
                })
        }));
    }
    Some(started)
}

/// One controller's part of a reaper pass.
struct Pass {
    store: ActiveRunsStore,
    registry: ControllerRegistry,
    now: i64,
    runs: Option<RunsStore>,
    push: Option<PushDispatcher>,
}

impl Pass {
    /// One controller's due rows, after the stop it may still owe.
    async fn enforce(
        &self,
        controller: Arc<dyn IrrigationController>,
        due: Vec<ActiveRun>,
    ) -> usize {
        let (store, now) = (&self.store, self.now);
        let (runs, push) = (self.runs.as_ref(), self.push.as_ref());
        let locks = self.registry.zone_locks();
        let order = locks.controller_order(controller.id());
        let owed = || store.owed_stop_to_retry(controller.id(), now).is_some();
        if owed() {
            let _alone = order.write().await;
            // A run may have settled it, or opened a valve, while this waited,
            // or a save may have put another controller in its place.
            if owed() && !locks.replaced.contains(&controller) {
                Dispatcher::new(locks.clone(), runs, Some(store))
                    .retry_owed_stop(&controller, now)
                    .await;
            }
        }
        let mut enforced = 0;
        // Controllers already device-wide-stopped THIS pass: their remaining due
        // rows were cleared from the ledger below, but this pass's `due` snapshot
        // still lists them; skip rather than re-fire another device stop.
        let mut device_stopped: HashSet<String> = HashSet::new();
        for run in due {
            if device_stopped.contains(&run.controller_id) {
                continue;
            }
            // The snapshot was taken without the locks. Hold them now, then look
            // again: a run in the meantime may have extended this deadline, and
            // acting on the stale row could close that new run and erase its
            // freshly armed backstop.
            let _alone = order.write().await;
            let zone_lock = locks.lock_for(&run.zone_slug);
            let _serialize = zone_lock.lock().await;
            let still_due = match store.due(now).await {
                Ok(rows) => rows
                    .into_iter()
                    .find(|r| r.zone_slug == run.zone_slug && r.controller_id == run.controller_id),
                Err(e) => {
                    tracing::error!(error = %e, "reaper: could not read active_runs; skipping pass");
                    return enforced;
                }
            };
            let Some(run) = still_due else { continue };
            // A controller without a per-zone stop (Rachio, B-hyve, Rain Bird
            // clouds) turns this zone-stop into a DEVICE-WIDE stop: any sibling
            // zone running on the same device stops with it. Because nothing
            // disarms a row on natural completion, the routine case at a
            // deadline on these controllers is a zone that ALREADY finished on
            // its own timer while a sibling is legitimately running (a serial
            // multi-zone morning). VERIFY before enforcing: a zone the
            // controller confirms idle (known, not running) satisfies its
            // deadline with no stop at all. Only a zone reported running, a
            // zone whose state is unknown, or an unreachable controller still
            // gets the device-wide stop; that is the genuine stuck-valve case,
            // where collateral is the accepted price of closing the valve.
            let device_wide = !controller.supports().per_zone_stop;
            // Live, past the registry's status cache: a cached reading can
            // be a poll interval old, which is exactly long enough for a
            // zone that finished on its own timer to still read as running
            // and take a sibling down with it.
            //
            // Asked for EVERY controller, not just device-wide ones. On a
            // per-zone controller the deadline falls about thirty seconds
            // after a normal completion, so without this every finished run
            // filed a row claiming the controller's own timer had failed,
            // which made the row that means a real stuck valve worthless.
            // What the confirmation buys there is silence, NOT skipping the
            // stop: `stop_zone` is an idempotent no-op on a closed valve, and
            // an adapter that cannot see the valve must not be able to talk
            // the reaper out of closing it.
            let reads_running = match controller.status_fresh().await {
                // `reachable` matters: a cloud adapter degrades to its own
                // last-known state and still answers Ok, and that answer is
                // not evidence about the valve right now.
                Ok(st) if st.reachable => st
                    .zone_states
                    .iter()
                    .find(|z| z.slug == run.zone_slug && z.running_known)
                    .map(|z| z.running),
                _ => None, // unreachable or degraded: keep the fail-safe stop
            };
            let confirmed_idle = reads_running == Some(false);
            if device_wide {
                if confirmed_idle {
                    tracing::info!(
                        zone = %run.zone_slug, controller = %controller.id(),
                        deadline = run.off_deadline_epoch,
                        "reaper: zone confirmed idle at its deadline; disarmed without a device-wide stop"
                    );
                    let _ = store.disarm(&run.zone_slug).await;
                    continue;
                }
                tracing::warn!(
                    zone = %run.zone_slug, controller = %controller.id(),
                    "reaper: this controller has no per-zone stop; enforcement stops ALL watering on the device"
                );
            }
            match controller.stop_zone(&run.zone_slug).await {
                Ok(()) => {
                    // The controller's own timer did not close this valve;
                    // LocalSky did, at the deadline. That is worth a row: a
                    // water bill is explained by the runs that ran long.
                    //
                    // Only when the valve was read as open. A zone the
                    // controller confirmed idle got the stop anyway, as a
                    // no-op backstop, and one whose state it does not report
                    // gets it at the end of every run. Saying "the timer
                    // failed" about a run that ended normally is the noise
                    // this guard exists to remove. A stop that had failed
                    // before gets its last word either way.
                    let line = if reads_running == Some(true) {
                        Some("Shutoff enforced by LocalSky at the deadline; the controller's own timer did not close the valve")
                    } else if store.has_failed(&run) {
                        Some("Shutoff enforced by LocalSky after the deadline; the controller confirms it now")
                    } else {
                        None
                    };
                    if let (Some(rs), Some(line)) = (runs, line) {
                        record_marker(rs, &run, now, line).await;
                    }
                    // Routine, not an alarm: the reaper is the authoritative shutoff at
                    // the deadline. The controller's own (precise) timer is the
                    // fast-path; this guarantees closure even if that timer failed or
                    // the controller was briefly unreachable. Idempotent on an
                    // already-closed valve.
                    tracing::info!(
                        zone = %run.zone_slug, controller = %run.controller_id,
                        device_wide = device_wide,
                        deadline = run.off_deadline_epoch,
                        "reaper: backstop shutoff issued at deadline"
                    );
                    if device_wide {
                        // The one stop closed EVERY valve on this device, so all
                        // of its armed rows are satisfied; leaving them would
                        // re-fire more device-wide stops against whatever the
                        // operator restarts. Clear under both the row's id and
                        // the resolved controller's id (rename fallback). Other
                        // controllers' rows are untouched: their valves are
                        // still open and their backstop must hold.
                        match store
                            .clear_for_controllers(&[run.controller_id.as_str(), controller.id()])
                            .await
                        {
                            Ok(n) if n > 1 => tracing::info!(
                                controller = %controller.id(),
                                cleared = n,
                                "reaper: device-wide stop satisfied sibling deadlines; cleared their rows"
                            ),
                            Ok(_) => {}
                            Err(e) => tracing::warn!(
                                controller = %controller.id(), error = %e,
                                "reaper: could not clear sibling rows after device-wide stop"
                            ),
                        }
                        store.stop_confirmed(controller.id());
                        device_stopped.insert(run.controller_id.clone());
                        device_stopped.insert(controller.id().to_string());
                    } else {
                        let _ = store.disarm(&run.zone_slug).await;
                        // A stop that was in doubt made this row due early. The
                        // run ends now, not when it was planned to.
                        if let Some(rs) = runs {
                            if let Err(e) = rs.truncate_active(&run.zone_slug, now).await {
                                tracing::debug!(zone = %run.zone_slug, error = %e, "run-row truncate failed");
                            }
                        }
                    }
                    enforced += 1;
                }
                Err(e) => {
                    // Keep the row and retry next tick: an unconfirmed stop is worse
                    // than a redundant one. Say so once per episode, not on
                    // every tick: a row in History and a push, because this is
                    // the state in which water is leaving the property with
                    // nothing to stop it.
                    tracing::error!(
                        zone = %run.zone_slug, controller = %run.controller_id, error = %e,
                        "reaper: stop_zone failed; will retry next tick"
                    );
                    if store.shutoff_failed(&run) {
                        if let Some(rs) = runs {
                            record_marker(
                            rs,
                            &run,
                            now,
                            &format!(
                                "Shutoff FAILED at the deadline: {e}; LocalSky retries every tick until the controller confirms"
                            ),
                        )
                        .await;
                        }
                        if let Some(p) = push {
                            p.emit(PushEvent::ValveUnclosed {
                                zone_name: run.zone_slug.clone(),
                                zone_slug: run.zone_slug.clone(),
                                controller_id: controller.id().to_string(),
                                overdue_s: now - run.off_deadline_epoch,
                            });
                        }
                    }
                }
            }
        }
        enforced
    }
}

/// Boot reconciliation. Physically close every zone on every registered
/// controller, then clear the persisted deadline rows of the controllers that
/// CONFIRMED that stop. Run once at startup before the schedulers or API can
/// dispatch, so a valve left open by a crash/redeploy mid-run (the MQTT path's
/// shutoff is an in-process timer that dies with the process) is closed on the
/// next start instead of staying open until a human notices. A confirmed
/// controller's pre-restart deadlines are moot -- its valves are known off --
/// and must not make the reaper re-stop them. A controller that did NOT answer
/// keeps its rows: it may still have a valve open, and that row is the only
/// thing that will make the reaper try the shutoff again. Returns the ids of
/// controllers that did not confirm stop_all (unreachable at boot); best-effort,
/// never fatal. A `None` store is a no-op clear: no DB means no persisted
/// deadlines, but the valves are still physically closed regardless.
pub async fn boot_reconcile(
    registry: &ControllerRegistry,
    active_runs: Option<&ActiveRunsStore>,
) -> Vec<String> {
    boot_reconcile_audited(registry, active_runs, None, Utc::now().timestamp()).await
}

/// A reaper marker row: a skip-shaped row (no water credited) whose
/// reason says what the reaper did or could not do for this zone.
async fn record_marker(runs: &RunsStore, run: &ActiveRun, now: i64, reason: &str) {
    let row = NewRun {
        session_id: None,
        zone_slug: run.zone_slug.clone(),
        start_epoch: now,
        source: "reaper".into(),
        controller_id: run.controller_id.clone(),
        planned_duration_s: (run.off_deadline_epoch - run.started_epoch)
            .clamp(0, i64::from(u32::MAX)) as u32,
        skip_reason: None,
        et0_mm: None,
        etc_mm: None,
        cycle_index: None,
        cycle_count: None,
    };
    if let Err(e) = runs.insert_skipped(row, reason.to_string()).await {
        tracing::warn!(zone = %run.zone_slug, error = %e, "reaper: audit row insert failed");
    }
}

/// A durable per-zone hold, consumed by smart-morning catch-up. Unknown
/// applied water must neither fill the balance nor invite a second full run.
pub const RESTART_UNKNOWN_DURATION_REASON: &str =
    "Watering cannot start after restart: the previous run's watering duration could not be verified";

/// An explicit dispatched segment spanning the stop instant. The safety
/// ledger's deadline can cover several segments, soak gaps, and grace, so
/// it never supplies a watering interval. Ended observer/dispatch rows stay
/// intact; only a dispatcher's prewritten future tail needs truncation.
fn segment_interrupted_by_restart(run: &ActiveRun, row: &RunRow, now: i64) -> bool {
    row.zone_slug == run.zone_slug
        && row.controller_id == run.controller_id
        && row.start_epoch >= run.started_epoch
        && row.start_epoch <= now
        && row.end_epoch.is_some_and(|end| end > now)
        && row.status == "completed"
        && (row.source == "manual"
            || row.source.starts_with("manual:")
            || row.source == "smart_morning")
}

/// The History text for a valve the startup stop may not have closed.
fn boot_stop_failed(answer: Option<FailureCode>) -> &'static str {
    if answer.is_some_and(FailureCode::taken_not_confirmed) {
        "Boot stop not confirmed: the controller took the stop, but not every valve reported that it closed; this valve may still be open"
    } else {
        "Boot stop failed: the controller did not answer; this valve may still be open"
    }
}

/// Boot reconcile with its audit trail.
///
/// Confirmed stops shorten individually recorded active segments in place.
/// Without that evidence, a zero-water marker preserves the uncertainty and
/// holds that zone's catch-up today. A deadline alone cannot establish when
/// a valve was open. Unconfirmed controllers keep their deadlines for retry
/// and owe the stop: the reaper asks for it until they confirm once.
pub async fn boot_reconcile_audited(
    registry: &ControllerRegistry,
    active_runs: Option<&ActiveRunsStore>,
    runs: Option<&RunsStore>,
    now: i64,
) -> Vec<String> {
    let armed = match active_runs {
        Some(ar) => ar.armed().await.unwrap_or_default(),
        None => Vec::new(),
    };
    let unconfirmed = registry.reconcile_stop_all().await;
    let failed: Vec<String> = unconfirmed.iter().map(|(id, _)| id.clone()).collect();
    if let Some(ar) = active_runs {
        for id in &failed {
            ar.owe_stop(id, now);
        }
    }
    if let Some(rs) = runs {
        // Read before writing recovery records, so this pass cannot feed
        // its own markers back into the evidence.
        let earliest = armed.iter().map(|r| r.started_epoch).min();
        let history = match earliest {
            Some(from) => {
                let until = now.max(from).saturating_add(1);
                rs.window(from, until).await.unwrap_or_default()
            }
            None => Vec::new(),
        };
        for run in &armed {
            let confirmed =
                registry.get(&run.controller_id).is_some() && !failed.contains(&run.controller_id);
            let answer = unconfirmed.iter().find(|(id, _)| *id == run.controller_id);
            let still_open = boot_stop_failed(answer.and_then(|(_, code)| *code));
            let mut recorded_segment = false;
            let mut evidence_error = false;
            if confirmed {
                for row in history
                    .iter()
                    .filter(|row| segment_interrupted_by_restart(run, row, now))
                {
                    match rs.abort_dispatched_segment_at_restart(row.id, now).await {
                        Ok(changed) => recorded_segment |= changed,
                        Err(e) => {
                            evidence_error = true;
                            tracing::warn!(zone = %run.zone_slug, error = %e, "boot reconcile: segment truncation failed");
                        }
                    }
                }
            }
            if !recorded_segment || evidence_error {
                let marker = NewRun {
                    session_id: None,
                    zone_slug: run.zone_slug.clone(),
                    start_epoch: now,
                    source: "restart".into(),
                    controller_id: run.controller_id.clone(),
                    planned_duration_s: 0,
                    skip_reason: None,
                    et0_mm: None,
                    etc_mm: None,
                    cycle_index: None,
                    cycle_count: None,
                };
                // One row owns both facts: the run table is unique by zone,
                // start and controller, so a second marker at this instant
                // would silently lose the more urgent unclosed-valve warning.
                let reason = if confirmed {
                    RESTART_UNKNOWN_DURATION_REASON.into()
                } else {
                    format!("{RESTART_UNKNOWN_DURATION_REASON}. {still_open}")
                };
                if let Err(e) = rs.insert_skipped(marker, reason).await {
                    tracing::warn!(zone = %run.zone_slug, error = %e, "boot reconcile: recovery marker insert failed");
                }
            }
            if !confirmed && recorded_segment && !evidence_error {
                record_marker(rs, run, now, still_open).await;
            }
        }
    }
    if let Some(ar) = active_runs {
        // Clear ONLY the controllers that CONFIRMED the stop. A controller that
        // did not answer may still have a valve open, and its armed row is the
        // only thing that will make the reaper try the shutoff again -- a
        // wholesale `clear_all` threw away exactly the rows that matter. Rows
        // armed under an id that is no longer registered are kept for the same
        // reason (nothing here stopped them); the reaper's rename fallback
        // resolves those on its next tick. This mirrors the dispatch path,
        // which already scopes its post-stop clear with the same call.
        let owned: Vec<String> = registry
            .ids()
            .into_iter()
            .filter(|id| !failed.contains(id))
            .collect();
        let confirmed: Vec<&str> = owned.iter().map(String::as_str).collect();
        if confirmed.is_empty() && !armed.is_empty() {
            tracing::warn!(
                armed = armed.len(),
                "boot reconcile: no controller confirmed the boot stop; every deadline stays armed for the reaper"
            );
        }
        if !confirmed.is_empty() {
            match ar.clear_for_controllers(&confirmed).await {
                Ok(n) if n > 0 => tracing::info!(
                    cleared = n,
                    kept = armed.len().saturating_sub(n),
                    "boot reconcile: cleared stale deadlines for the controllers that confirmed the stop"
                ),
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "boot reconcile: could not clear active_runs"),
            }
        }
    }
    failed
}

/// Without a history database there is no ledger, no reaper and no watering,
/// but a valve may still be open from before. Each controller that did not
/// confirm the startup stop is asked again until it does, or until every zone
/// has read idle once. Each has a task of its own that is over when it is settled,
/// so a panic in one adapter starts only that one again: a controller that
/// confirmed is never asked a second time.
pub fn spawn_boot_stop_retry(tasks: &Tasks, registry: &ControllerRegistry, unconfirmed: &[String]) {
    let controllers = unconfirmed.iter().filter_map(|id| registry.get(id));
    for (n, controller) in controllers.enumerate() {
        // A number and not the id: the owner chose the id, and the name of a
        // task is in the settings summary for a public issue.
        let name = format!("{STARTUP_STOP}:{}", n + 1);
        let id = controller.id().to_string();
        let own = (controller, registry.zone_locks());
        let run = |beat: Heartbeat, own: (Arc<dyn IrrigationController>, ZoneLocks)| async move {
            let (controller, locks) = own;
            let order = locks.controller_order(controller.id());
            let dispatcher = Dispatcher::new(locks, None, None);
            let mut closed = BTreeSet::new();
            let poll = controller.status_poll_interval_s();
            let mut pause = next_owed_pause(0, poll);
            loop {
                let wait = tokio::time::sleep(Duration::from_secs(pause as u64));
                beat.while_waiting(wait).await;
                let _alone = order.write().await;
                let left = still_owed(&controller, &mut closed).await;
                let now = Utc::now().timestamp();
                let settled = dispatcher.close_owed(&controller, left, &mut closed, now);
                if settled.await.is_ok() {
                    tracing::info!(controller = %controller.id(), "the stop owed since startup is settled; all zones closed");
                    break;
                }
                pause = next_owed_pause(pause, poll);
            }
        };
        tasks.supervise_until(&name, own, run, move |ended| match ended {
            Ended::Returned(()) => Next::Done,
            Ended::Panicked => Next::Restart(format!("panicked while asking {id} to stop")),
        });
    }
}

/// Spawn the reaper loop, polling every `REAP_INTERVAL`.
pub fn spawn_run_reaper(
    tasks: &Tasks,
    store: ActiveRunsStore,
    registry: ControllerRegistry,
    runs: Option<RunsStore>,
    push: Option<PushDispatcher>,
) {
    let own = (store, registry, runs, push, ReapAudit::default());
    tasks.supervise(VALVE_REAPER, STALE_AFTER, own, |beat, own| async move {
        let (store, registry, runs, push, audit) = own;
        let mut tick = tokio::time::interval(REAP_INTERVAL);
        loop {
            tick.tick().await;
            // The reaper is the LAST line of stuck-valve defense,
            // so a panic inside one reap (a poisoned lock, an adapter bug)
            // must not kill the loop for the process lifetime. catch_unwind
            // turns it into a logged skip; the next tick retries against the
            // same persisted ledger. Mirrors the push dispatcher's supervisor.
            use futures::FutureExt;
            let outcome = std::panic::AssertUnwindSafe(start_pass(
                &store,
                &registry,
                Utc::now().timestamp(),
                runs.as_ref(),
                push.as_ref(),
                &audit,
            ))
            .catch_unwind()
            .await;
            match outcome {
                // Only a pass that knows what is due counts as alive. One that
                // could not read the ledger closes nothing.
                Ok(Some(_)) => beat.mark(),
                Ok(None) => {}
                Err(_) => {
                    tracing::error!("run reaper: reap tick PANICKED; continuing on next tick")
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::irrigation_controller::{
        ControllerCaps, ControllerError, ControllerResult, ControllerStatus, RunHandle, RunRecord,
        ZoneRuntimeStatus,
    };
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Mutex as TokioMutex;

    /// Records the zones it was asked to stop + how many times stop_all was
    /// called (the boot-reconcile path); `fail` makes BOTH stops error, so a
    /// controller that never confirms the boot stop can be exercised.
    struct StopRecorder {
        id: String,
        stopped: Arc<Mutex<Vec<String>>>,
        stop_alls: Arc<AtomicUsize>,
        fail: AtomicBool,
    }

    #[async_trait::async_trait]
    impl IrrigationController for StopRecorder {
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
        async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(ControllerError::transport(crate::failure::Failure::new(
                    crate::failure::FailureCode::Connection,
                    "simulated controller connection",
                )));
            }
            self.stopped.lock().unwrap().push(slug.to_string());
            Ok(())
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            self.stop_alls.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(ControllerError::transport(crate::failure::Failure::new(
                    crate::failure::FailureCode::Connection,
                    "simulated controller connection",
                )));
            }
            Ok(())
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

    fn mem_store() -> ActiveRunsStore {
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut c).unwrap();
        ActiveRunsStore::new(Arc::new(TokioMutex::new(c)))
    }

    fn mem_stores() -> (ActiveRunsStore, RunsStore) {
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut c).unwrap();
        let conn = Arc::new(TokioMutex::new(c));
        (ActiveRunsStore::new(conn.clone()), RunsStore::new(conn))
    }

    #[tokio::test]
    async fn reaper_reads_deadlines_after_the_pending_run_finishes_arming() {
        let store = mem_store();
        let (recorder, controller) = recorder("main", false);
        let registry = ControllerRegistry::new();
        registry.set(vec![(controller, true)]);
        store
            .arm("front".into(), "main".into(), 1000, 1100)
            .await
            .unwrap();
        // What a run on this controller holds while it is in flight.
        let commands = registry.zone_locks().controller_order("main");
        let pending_run = commands.read().await;
        let reap = reap_once(&store, &registry, 1200);
        tokio::pin!(reap);
        assert!(
            tokio::time::timeout(Duration::from_millis(30), reap.as_mut())
                .await
                .is_err()
        );
        assert!(recorder.stopped.lock().unwrap().is_empty());
        // This is the in-flight Run's new arm. The old deadline is no longer due
        // once the exclusive stop barrier admits the reaper.
        store
            .arm("front".into(), "main".into(), 1150, 2000)
            .await
            .unwrap();
        drop(pending_run);
        assert_eq!(reap.await, 0);
        assert_eq!(store.armed().await.unwrap()[0].off_deadline_epoch, 2000);
        assert!(recorder.stopped.lock().unwrap().is_empty());
    }

    fn recorder(id: &str, fail: bool) -> (Arc<StopRecorder>, Arc<dyn IrrigationController>) {
        let rec = Arc::new(StopRecorder {
            id: id.into(),
            stopped: Arc::new(Mutex::new(Vec::new())),
            stop_alls: Arc::new(AtomicUsize::new(0)),
            fail: AtomicBool::new(fail),
        });
        let ctrl: Arc<dyn IrrigationController> = rec.clone();
        (rec, ctrl)
    }

    // ---- the startup stop, and what a controller owes after it ----

    use crate::config::schema::{MqttCommandConfig, MqttZoneCommand};
    use crate::controllers::mqtt_command::fake_broker::FakeBroker;
    use crate::controllers::registry::BOOT_STOP_BOUND;

    /// An MQTT controller with one zone, on this broker port.
    fn mqtt(id: &str, broker_port: u16) -> Arc<dyn IrrigationController> {
        let zone = MqttZoneCommand {
            topic: "valves/front".into(),
            on_payload: "OPEN".into(),
            off_payload: "SHUT".into(),
            retain: false,
            state_topic: None,
            state_on_payload: None,
            state_json_path: None,
        };
        Arc::new(crate::controllers::MqttCommand::new(
            id,
            MqttCommandConfig {
                broker_host: "127.0.0.1".into(),
                broker_port,
                tls: false,
                username: None,
                password: None,
                client_id: None,
                availability_topic: None,
                payload_available: "online".into(),
                payload_not_available: "offline".into(),
                flow_topic: None,
                zone_command_map: [("front".to_string(), zone)].into_iter().collect(),
            },
            &Tasks::new(),
        ))
    }

    /// The broker answers a moment after startup began: the stop goes out as
    /// soon as the client is connected, and the crashed run's row clears.
    #[tokio::test]
    async fn the_startup_stop_waits_for_an_mqtt_client_to_connect() {
        let broker = FakeBroker::start(Duration::from_millis(300)).await;
        let registry = ControllerRegistry::new();
        registry.set(vec![(mqtt("mq", broker.port), true)]);
        let store = mem_store();
        store
            .arm("front".into(), "mq".into(), 0, 9_000)
            .await
            .unwrap();

        let failed = boot_reconcile(&registry, Some(&store)).await;
        assert!(failed.is_empty(), "{failed:?}");
        assert!(store.owed_stops().is_empty());
        assert!(store.armed().await.unwrap().is_empty());
        assert_eq!(broker.commands(), ["valves/front SHUT"]);
    }

    /// A controller whose stop never returns.
    struct Mute;

    #[async_trait::async_trait]
    impl IrrigationController for Mute {
        fn id(&self) -> &str {
            "mute"
        }
        fn supports(&self) -> ControllerCaps {
            recorder("caps", false).1.supports()
        }
        async fn run_zone(&self, _slug: &str, _duration_s: u32) -> ControllerResult<RunHandle> {
            std::future::pending().await
        }
        async fn stop_zone(&self, _slug: &str) -> ControllerResult<()> {
            std::future::pending().await
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            std::future::pending().await
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            std::future::pending().await
        }
        async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(vec![])
        }
    }

    /// A broker that never answers and a controller that never returns: the
    /// others are stopped, startup goes on within its bound, and both stay
    /// owed.
    #[tokio::test(start_paused = true)]
    async fn startup_goes_on_without_a_dead_broker_and_remembers_the_stop() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mute: Arc<dyn IrrigationController> = Arc::new(Mute);
        let (healthy, answers) = recorder("ok", false);
        let registry = ControllerRegistry::new();
        registry.set(vec![
            (mqtt("mq", listener.local_addr().unwrap().port()), true),
            (mute, false),
            (answers, false),
        ]);
        let store = mem_store();
        let began = tokio::time::Instant::now();
        // Without a bound of its own the startup would hang here, not fail.
        let failed =
            tokio::time::timeout(BOOT_STOP_BOUND * 2, boot_reconcile(&registry, Some(&store)))
                .await
                .expect("startup is bounded");
        assert!(began.elapsed() <= BOOT_STOP_BOUND + Duration::from_secs(1));
        assert_eq!(failed, ["mq", "mute"]);
        assert_eq!(healthy.stop_alls.load(Ordering::SeqCst), 1);
        let owed: Vec<String> = store
            .owed_stops()
            .into_iter()
            .map(|o| o.controller_id)
            .collect();
        assert_eq!(owed, ["mq", "mute"]);
    }

    /// The stop is owed with no row at all, is asked for on every tick until
    /// it is confirmed once, and then clears the rows it covers.
    #[tokio::test]
    async fn the_reaper_pays_an_owed_stop_once_the_controller_answers() {
        let (rec, ctrl) = recorder("late", true);
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);
        let store = mem_store();
        let asked = || rec.stop_alls.load(Ordering::SeqCst);
        boot_reconcile_audited(&registry, Some(&store), None, 1_000).await;
        assert_eq!(asked(), 1);
        reap_once(&store, &registry, 1_010).await;
        assert_eq!(asked(), 2, "no row is needed");
        assert_eq!(store.owed_stops().len(), 1);

        store
            .arm("front".into(), "late".into(), 900, 9_000)
            .await
            .unwrap();
        rec.fail.store(false, Ordering::SeqCst);
        reap_once(&store, &registry, 1_020).await;
        assert_eq!(asked(), 3);
        assert!(store.owed_stops().is_empty());
        assert!(store.armed().await.unwrap().is_empty());
        reap_once(&store, &registry, 1_030).await;
        assert_eq!(asked(), 3, "paid once, never asked again");
    }

    /// A controller whose stop always fails, Stop All after `takes`, and that
    /// reports these zones: slug, running, known.
    #[derive(Default)]
    struct Owing {
        asked: AtomicUsize,
        /// The first Stop All ends in a panic instead.
        panics_once: AtomicBool,
        takes: Duration,
        unreachable: bool,
        zones: Vec<(&'static str, bool, bool)>,
        mapped: Vec<&'static str>,
    }

    #[async_trait::async_trait]
    impl IrrigationController for Owing {
        fn id(&self) -> &str {
            "winter"
        }
        fn supports(&self) -> ControllerCaps {
            recorder("caps", false).1.supports()
        }
        fn mapped_zone_slugs(&self) -> Vec<String> {
            self.mapped.iter().map(|slug| slug.to_string()).collect()
        }
        async fn run_zone(&self, _slug: &str, _duration_s: u32) -> ControllerResult<RunHandle> {
            Err(ControllerError::Offline)
        }
        async fn stop_zone(&self, _slug: &str) -> ControllerResult<()> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Err(ControllerError::Offline)
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.panics_once.swap(false, Ordering::SeqCst) {
                panic!("a bug in the adapter");
            }
            tokio::time::sleep(self.takes).await;
            Err(ControllerError::Offline)
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            let mut status = recorder("status", false).1.status().await?;
            status.reachable = !self.unreachable;
            status.zone_states = self
                .zones
                .iter()
                .map(|(slug, running, known)| ZoneRuntimeStatus {
                    slug: slug.to_string(),
                    running: *running,
                    remaining_s: None,
                    last_run_epoch: None,
                    running_known: *known,
                })
                .collect();
            Ok(status)
        }
        async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(vec![])
        }
    }

    fn owing(controller: Owing) -> (Arc<Owing>, ControllerRegistry, ActiveRunsStore) {
        let controller = Arc::new(controller);
        let adapter: Arc<dyn IrrigationController> = controller.clone();
        let registry = ControllerRegistry::new();
        registry.set(vec![(adapter, true)]);
        let store = mem_store();
        store.owe_stop("winter", 1_000);
        (controller, registry, store)
    }

    #[test]
    fn the_pause_doubles_from_one_tick_to_five_minutes_over_a_clouds_own() {
        let pauses = |poll| {
            std::iter::successors(Some(next_owed_pause(0, poll)), move |last| {
                Some(next_owed_pause(*last, poll))
            })
            .take(7)
            .collect::<Vec<_>>()
        };
        assert_eq!(pauses(None), [10, 20, 40, 80, 160, 300, 300]);
        assert_eq!(pauses(Some(60)), [60, 120, 240, 300, 300, 300, 300]);
        assert_eq!(pauses(Some(900))[..2], [900, 900], "its own floor holds");
    }

    /// A controller that is switched off, over half an hour of ticks: ten
    /// attempts, and one warning in the log.
    #[tokio::test(start_paused = true)]
    async fn a_silent_controller_is_asked_ten_times_in_half_an_hour() {
        use tracing_subscriber::prelude::*;
        let (layer, ring) = crate::logring::layer();
        let _listening =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
        // While only one subscriber exists, a test on another thread that
        // reaches a line first settles for all that nobody listens.
        let _second = tracing::dispatcher::Dispatch::new(tracing_subscriber::registry());

        let (off, registry, store) = owing(Owing {
            takes: Duration::from_secs(10),
            ..Owing::default()
        });
        let began = tokio::time::Instant::now();
        let mut tick = tokio::time::interval(REAP_INTERVAL);
        loop {
            tick.tick().await;
            let elapsed = began.elapsed().as_secs() as i64;
            if elapsed >= 30 * 60 {
                break;
            }
            reap_once(&store, &registry, 1_000 + elapsed).await;
        }
        assert_eq!(off.asked.load(Ordering::SeqCst), 10);
        assert_eq!(store.owed_stops().len(), 1, "still owed, never given up");
        let warnings = ring
            .recent(500)
            .iter()
            .filter(|line| line.contains("WARN") && line.contains("still not confirmed"))
            .count();
        assert_eq!(warnings, 1);
    }

    /// The same without a history database, where no reaper runs.
    #[tokio::test(start_paused = true)]
    async fn the_retry_without_a_database_backs_off_too() {
        let (off, registry, _) = owing(Owing::default());
        spawn_boot_stop_retry(&Tasks::new(), &registry, &["winter".to_string()]);
        tokio::time::sleep(Duration::from_secs(30 * 60)).await;
        assert_eq!(off.asked.load(Ordering::SeqCst), 9);
    }

    /// An adapter that panics is asked again. The controller beside it had
    /// confirmed and is left alone.
    #[tokio::test(start_paused = true)]
    async fn the_retry_without_a_database_goes_on_after_a_panic() {
        let off = Arc::new(Owing {
            panics_once: AtomicBool::new(true),
            ..Owing::default()
        });
        let panics: Arc<dyn IrrigationController> = off.clone();
        let (main, confirms) = recorder("main", false);
        let registry = ControllerRegistry::new();
        registry.set(vec![(panics, true), (confirms, false)]);
        let tasks = Tasks::new();
        let unconfirmed = ["winter".to_string(), "main".to_string()];
        spawn_boot_stop_retry(&tasks, &registry, &unconfirmed);
        let asked = || {
            let main = main.stop_alls.load(Ordering::SeqCst);
            (off.asked.load(Ordering::SeqCst), main)
        };
        let told = || {
            let report = tasks.report().into_iter();
            report
                .map(|t| (t.name, t.status, t.restarts))
                .collect::<Vec<_>>()
        };

        tokio::time::sleep(Duration::from_secs(11)).await;
        assert_eq!(asked(), (1, 1));
        assert_eq!(told(), [("startup_stop:1".to_string(), "restarting", 0)]);
        tokio::time::sleep(Duration::from_secs(30 * 60)).await;
        assert_eq!(asked(), (10, 1));
        assert_eq!(told(), [("startup_stop:1".to_string(), "ok", 1)]);
    }

    /// The wait is the reaper's own. A run asks for the owed stop at once.
    #[tokio::test]
    async fn the_reapers_pause_does_not_let_a_run_skip_the_owed_stop() {
        let (off, registry, store) = owing(Owing::default());
        for now in [1_000, 1_010, 1_030] {
            reap_once(&store, &registry, now).await;
        }
        reap_once(&store, &registry, 1_040).await;
        assert_eq!(off.asked.load(Ordering::SeqCst), 3, "the reaper waits");
        assert!(store.owed_stop_due("winter", 1_040), "a run does not");
    }

    /// Every zone reads idle: nothing is open, so nothing is owed, and no
    /// Stop All cuts off what somebody starts at the controller itself.
    #[tokio::test]
    async fn an_all_idle_status_retires_the_owed_stop_without_a_stop_all() {
        let (idle, registry, store) = owing(Owing {
            zones: vec![("front", false, true), ("back", false, true)],
            mapped: vec!["front", "back"],
            ..Owing::default()
        });
        store
            .arm("front".into(), "winter".into(), 900, 9_000)
            .await
            .unwrap();
        reap_once(&store, &registry, 1_010).await;
        assert!(store.owed_stops().is_empty());
        assert_eq!(idle.asked.load(Ordering::SeqCst), 0);
        assert_eq!(store.armed().await.unwrap().len(), 1, "the deadline stands");
    }

    /// Anything less than every zone known idle, from a controller that is
    /// there, keeps the stop owed and asks for it.
    #[tokio::test]
    async fn a_status_that_leaves_a_valve_in_doubt_keeps_the_stop_owed() {
        let idle = ("front", false, true);
        for (zones, unreachable, why) in [
            (vec![idle, ("back", true, true)], false, "a zone is on"),
            (vec![idle, ("back", false, false)], false, "unknown state"),
            (vec![idle], false, "a zone is missing"),
            (vec![], false, "no zone is reported"),
            (
                vec![idle, ("back", false, true)],
                true,
                "the last known state",
            ),
        ] {
            let (c, registry, store) = owing(Owing {
                zones,
                unreachable,
                mapped: vec!["front", "back"],
                ..Owing::default()
            });
            reap_once(&store, &registry, 1_010).await;
            assert_eq!(store.owed_stops().len(), 1, "{why}");
            assert_eq!(c.asked.load(Ordering::SeqCst), 1, "{why}");
        }
    }

    /// A board that takes every stop. Its valve "stuck" never says that it has
    /// closed. The value is whether a valve is open.
    struct Stubborn {
        valves: Mutex<BTreeMap<String, bool>>,
        asked: Mutex<Vec<String>>,
    }

    impl Stubborn {
        fn with(valves: &[(&str, bool)]) -> (Arc<Self>, ControllerRegistry) {
            let valves = valves.iter().map(|(zone, open)| (zone.to_string(), *open));
            let board = Arc::new(Self {
                valves: Mutex::new(valves.collect()),
                asked: Mutex::default(),
            });
            let adapter: Arc<dyn IrrigationController> = board.clone();
            let registry = ControllerRegistry::new();
            registry.set(vec![(adapter, true)]);
            (board, registry)
        }

        /// By hand, at the board.
        fn turn(&self, zone: &str, open: bool) {
            self.valves.lock().unwrap().insert(zone.into(), open);
        }

        fn is_open(&self, zone: &str) -> bool {
            self.valves.lock().unwrap()[zone]
        }

        fn asked(&self) -> Vec<String> {
            std::mem::take(&mut *self.asked.lock().unwrap())
        }

        fn unconfirmed() -> ControllerError {
            ControllerError::remote(crate::failure::Failure::new(
                FailureCode::MqttUnconfirmed,
                "simulated stop",
            ))
        }
    }

    #[async_trait::async_trait]
    impl IrrigationController for Stubborn {
        fn id(&self) -> &str {
            "board"
        }
        fn supports(&self) -> ControllerCaps {
            recorder("caps", false).1.supports()
        }
        fn mapped_zone_slugs(&self) -> Vec<String> {
            self.valves.lock().unwrap().keys().cloned().collect()
        }
        async fn run_zone(&self, _slug: &str, _duration_s: u32) -> ControllerResult<RunHandle> {
            Err(ControllerError::Offline)
        }
        async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
            self.asked.lock().unwrap().push(slug.into());
            if slug == "stuck" && self.is_open(slug) {
                return Err(Self::unconfirmed());
            }
            self.turn(slug, false);
            Ok(())
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            self.asked.lock().unwrap().push("all".into());
            for (zone, open) in self.valves.lock().unwrap().iter_mut() {
                *open &= zone == "stuck";
            }
            Err(Self::unconfirmed())
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            let mut status = recorder("status", false).1.status().await?;
            let valves = self.valves.lock().unwrap();
            let zones = valves.iter().map(|(zone, open)| zstate(zone, *open, true));
            status.zone_states = zones.collect();
            Ok(status)
        }
        async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(vec![])
        }
    }

    /// One valve that cannot be confirmed keeps the stop owed. It is asked for
    /// that valve alone: what somebody opens at the board meanwhile stays open.
    #[tokio::test]
    async fn an_owed_stop_closes_only_what_is_not_known_to_be_closed() {
        let (board, registry) = Stubborn::with(&[("back", false), ("open", true), ("stuck", true)]);
        let store = mem_store();
        store.owe_stop("board", 1_000);
        reap_once(&store, &registry, 1_010).await;
        assert_eq!(board.asked(), ["open", "stuck"], "both read on");
        assert!(!board.is_open("open"));
        assert_eq!(store.owed_stops().len(), 1);

        board.turn("back", true);
        board.turn("open", true);
        reap_once(&store, &registry, 1_030).await;
        assert_eq!(board.asked(), ["stuck"]);
        assert!(board.is_open("back") && board.is_open("open"));

        // Closed at last: nothing is open from before, whatever else runs.
        board.turn("stuck", false);
        reap_once(&store, &registry, 1_060).await;
        assert!(store.owed_stops().is_empty());
        assert!(board.asked().is_empty());
        assert!(board.is_open("back") && board.is_open("open"));
    }

    /// The same without a history database.
    #[tokio::test(start_paused = true)]
    async fn the_retry_without_a_database_leaves_an_opened_valve_alone() {
        let (board, registry) = Stubborn::with(&[("back", false), ("stuck", true)]);
        let tasks = Tasks::new();
        spawn_boot_stop_retry(&tasks, &registry, &["board".to_string()]);
        tokio::time::sleep(Duration::from_secs(11)).await;
        assert_eq!(board.asked(), ["stuck"]);
        board.turn("back", true);
        tokio::time::sleep(Duration::from_secs(21)).await;
        assert_eq!(board.asked(), ["stuck"]);
        board.turn("stuck", false);
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(board.is_open("back"));
        assert!(board.asked().is_empty());
        assert!(tasks.report().is_empty(), "settled, so the task is over");
    }

    /// One after the other, and a valve that cannot be confirmed takes its
    /// time: one whose deadline has only now passed is closed first.
    #[tokio::test]
    async fn a_valve_that_failed_before_does_not_hold_up_the_next_one() {
        let (board, registry) = Stubborn::with(&[("back", true), ("stuck", true)]);
        let store = mem_store();
        for (zone, deadline) in [("stuck", 100), ("back", 200)] {
            let armed = store.arm(zone.into(), "board".into(), 0, deadline);
            armed.await.unwrap();
        }
        let mut audit = ReapAudit::default();
        reap_once_audited(&store, &registry, 110, None, None, &mut audit).await;
        assert_eq!(board.asked(), ["stuck"]);
        reap_once_audited(&store, &registry, 210, None, None, &mut audit).await;
        assert_eq!(board.asked(), ["back", "stuck"]);
    }

    /// A deadline that passes while another controller sits on its owed stop
    /// is enforced on the next tick, not when that controller gives up.
    #[tokio::test(start_paused = true)]
    async fn a_silent_controllers_owed_stop_does_not_hold_up_the_next_pass() {
        let mute: Arc<dyn IrrigationController> = Arc::new(Mute);
        let (healthy, answers) = recorder("ok", false);
        let registry = ControllerRegistry::new();
        registry.set(vec![(mute, true), (answers, false)]);
        let store = mem_store();
        store.owe_stop("mute", 0);
        spawn_run_reaper(&Tasks::new(), store.clone(), registry, None, None);
        tokio::time::sleep(Duration::from_secs(1)).await;
        store
            .arm("front".into(), "ok".into(), 0, 100)
            .await
            .unwrap();
        tokio::time::sleep(REAP_INTERVAL + Duration::from_secs(1)).await;
        assert_eq!(*healthy.stopped.lock().unwrap(), ["front"]);
        assert_eq!(store.owed_stops().len(), 1);
    }

    /// The heartbeat is a finished pass: it goes on while passes do.
    #[tokio::test(start_paused = true)]
    async fn a_reaper_that_works_keeps_its_heartbeat() {
        let tasks = Tasks::new();
        spawn_run_reaper(&tasks, mem_store(), ControllerRegistry::new(), None, None);
        tokio::time::sleep(STALE_AFTER * 3).await;
        assert_eq!(tasks.stale_for(VALVE_REAPER), None);
        let reaper = &tasks.report()[0];
        assert_eq!((reaper.name.as_str(), reaper.status), (VALVE_REAPER, "ok"));
        assert!(
            reaper.heartbeat_age_s <= REAP_INTERVAL.as_secs(),
            "{reaper:?}"
        );
    }

    /// A ledger that cannot be read closes no valve. When that lasts the
    /// heartbeat stops and the owner hears of it, once.
    #[tokio::test(start_paused = true)]
    async fn passes_without_the_ledger_stop_the_heartbeat_and_are_told_once() {
        use crate::refresher::shell::tell_of_stale_reaper;
        const MINUTE: Duration = Duration::from_secs(60);
        async fn rename(db: &TokioMutex<rusqlite::Connection>, from: &str, to: &str) {
            let sql = format!("ALTER TABLE {from} RENAME TO {to}");
            db.lock().await.execute(&sql, []).unwrap();
        }
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut c).unwrap();
        let db = Arc::new(TokioMutex::new(c));
        let tasks = Tasks::new();
        let store = ActiveRunsStore::new(db.clone());
        spawn_run_reaper(&tasks, store, ControllerRegistry::new(), None, None);
        let (push, mut sent) = PushDispatcher::capturing();
        let told = AtomicBool::new(false);
        tokio::time::sleep(STALE_AFTER * 2).await;
        tell_of_stale_reaper(&tasks, &push, &told);
        assert_eq!(tasks.report()[0].status, "ok");

        rename(&db, "active_runs", "out_of_reach").await;
        tokio::time::sleep(MINUTE).await;
        let reaper = &tasks.report()[0];
        assert!(reaper.heartbeat_age_s >= 50, "{reaper:?}");
        assert_eq!(reaper.status, "ok", "a busy minute is no alarm");
        // The watchdog looks once a minute.
        for _ in 0..10 {
            tokio::time::sleep(MINUTE).await;
            tell_of_stale_reaper(&tasks, &push, &told);
        }
        assert_eq!(tasks.report()[0].status, "stale");
        let event = sent.try_recv();
        assert!(
            matches!(event, Ok(PushEvent::ValveCheckStopped { silent_s }) if silent_s >= 300),
            "{event:?}"
        );
        assert!(sent.try_recv().is_err(), "once");

        rename(&db, "out_of_reach", "active_runs").await;
        tokio::time::sleep(REAP_INTERVAL * 2).await;
        assert_eq!(tasks.report()[0].status, "ok", "it reads the ledger again");
    }

    /// A pass that breaks off is no sign of life either.
    #[tokio::test(start_paused = true)]
    async fn a_pass_that_panics_leaves_the_heartbeat_alone() {
        let store = mem_store();
        store.owe_stop("winter", 0);
        // A panic while the owed stops are locked: every pass panics on them.
        let broken = std::panic::AssertUnwindSafe(|| {
            store.back_off_owed_stop("winter", 0, |_| panic!("while it holds the lock"));
        });
        assert!(std::panic::catch_unwind(broken).is_err());
        let tasks = Tasks::new();
        spawn_run_reaper(&tasks, store, ControllerRegistry::new(), None, None);
        tokio::time::sleep(STALE_AFTER + REAP_INTERVAL).await;
        let reaper = &tasks.report()[0];
        assert_eq!((reaper.status, reaper.restarts), ("stale", 0));
    }

    fn credited_seconds(rows: &[RunRow], zone: &str) -> i64 {
        use crate::history::rollup::{applied_in_window, is_watering_evidence, RunSegment};
        let segments: Vec<RunSegment> = rows
            .iter()
            .filter(|r| {
                r.zone_slug == zone
                    && is_watering_evidence(&r.source, &r.status, r.skip_reason.as_deref())
            })
            .map(|r| RunSegment {
                session_id: None,
                start_epoch: r.start_epoch,
                end_epoch: r.start_epoch + i64::from(r.duration_s.unwrap_or(0)),
            })
            .collect();
        applied_in_window(&segments, 0, 10_000).valve_open_s
    }

    fn segment_row(source: &str, start: i64, duration: u32) -> NewRun {
        NewRun {
            session_id: None,
            zone_slug: "front".into(),
            start_epoch: start,
            source: source.into(),
            controller_id: "a".into(),
            planned_duration_s: duration,
            skip_reason: None,
            et0_mm: None,
            etc_mm: None,
            cycle_index: Some(0),
            cycle_count: Some(3),
        }
    }

    /// A stop the controller refuses leaves a row in History and a push,
    /// once for the episode, not once per ten-second tick. A stop that
    /// later succeeds leaves the enforcement row.
    #[tokio::test]
    async fn a_failed_shutoff_leaves_one_row_and_one_push() {
        let (rec, ctrl) = recorder("ctrl", true);
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);
        let (store, runs) = mem_stores();
        store
            .arm("front".into(), "ctrl".into(), 1000, 2000)
            .await
            .unwrap();
        let (push, mut rx) = PushDispatcher::capturing();
        let mut audit = ReapAudit::default();
        // Three failing ticks.
        for now in [2010, 2020, 2030] {
            reap_once_audited(&store, &registry, now, Some(&runs), Some(&push), &mut audit).await;
        }
        let rows = runs.window(0, 10_000).await.unwrap();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].source, "reaper");
        assert!(
            rows[0]
                .skip_reason
                .as_deref()
                .unwrap()
                .starts_with("Shutoff FAILED"),
            "{rows:?}"
        );
        let ev = rx.try_recv().expect("one push");
        assert!(
            matches!(ev, PushEvent::ValveUnclosed { ref zone_slug, overdue_s: 10, .. } if zone_slug == "front"),
            "{ev:?}"
        );
        assert!(
            rx.try_recv().is_err(),
            "the second and third ticks push nothing"
        );
        // The controller comes back: the deadline is enforced, with its row.
        rec.fail.store(false, Ordering::SeqCst);
        reap_once_audited(
            &store,
            &registry,
            2040,
            Some(&runs),
            Some(&push),
            &mut audit,
        )
        .await;
        let rows = runs.window(0, 10_000).await.unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert!(
            rows[1]
                .skip_reason
                .as_deref()
                .unwrap()
                .starts_with("Shutoff enforced"),
            "{rows:?}"
        );
        assert!(
            store.armed().await.unwrap().is_empty(),
            "the row is disarmed once the stop confirmed"
        );
    }

    /// The failure belongs to that run. A Stop settles its row outside the
    /// reaper, and when the zone's next run cannot be closed either, that is
    /// said again.
    #[tokio::test]
    async fn the_next_run_that_cannot_be_closed_is_reported_again() {
        let (_, ctrl) = recorder("ctrl", true);
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);
        let (store, runs) = mem_stores();
        let (push, mut rx) = PushDispatcher::capturing();
        let mut audit = ReapAudit::default();
        for deadline in [2_000, 5_000] {
            let armed = store.arm("front".into(), "ctrl".into(), deadline - 600, deadline);
            armed.await.unwrap();
            for now in [deadline + 10, deadline + 20] {
                reap_once_audited(&store, &registry, now, Some(&runs), Some(&push), &mut audit)
                    .await;
            }
            assert!(rx.try_recv().is_ok(), "the run due at {deadline}");
            assert!(rx.try_recv().is_err(), "once");
            store.disarm("front").await.unwrap();
        }
        assert_eq!(runs.window(0, 10_000).await.unwrap().len(), 2);
    }

    /// Only a valve that was read as open says that the controller's own timer
    /// failed. One whose state is not reported gets its stop at the end of every
    /// run, and that is no news.
    #[tokio::test]
    async fn only_a_valve_that_read_open_was_not_closed_by_its_timer() {
        for (states, lines) in [
            (vec![zstate("front", true, true)], 1),
            (vec![zstate("front", false, false)], 0),
            (vec![zstate("front", true, false)], 0),
            (vec![], 0),
            (vec![zstate("front", false, true)], 0),
        ] {
            let cloud = CloudRecorder::new("cloud", states.clone());
            let ctl: Arc<dyn IrrigationController> = cloud;
            let registry = ControllerRegistry::new();
            registry.set(vec![(ctl, true)]);
            let (store, runs) = mem_stores();
            let armed = store.arm("front".into(), "cloud".into(), 0, 100);
            armed.await.unwrap();
            let mut audit = ReapAudit::default();
            reap_once_audited(&store, &registry, 200, Some(&runs), None, &mut audit).await;
            assert!(store.armed().await.unwrap().is_empty());
            let rows = runs.window(0, 10_000).await.unwrap();
            assert_eq!(rows.len(), lines, "{states:?}: {rows:?}");
        }
    }

    /// The controller answered at startup and one valve did not confirm: the
    /// record says so instead of that nobody answered.
    #[tokio::test]
    async fn a_startup_stop_a_valve_did_not_confirm_is_told_as_that() {
        let (_board, registry) = Stubborn::with(&[("stuck", true)]);
        let (store, runs) = mem_stores();
        let armed = store.arm("stuck".into(), "board".into(), 0, 100);
        armed.await.unwrap();
        let failed = boot_reconcile_audited(&registry, Some(&store), Some(&runs), 200).await;
        assert_eq!(failed, ["board"]);
        let rows = runs.window(0, 10_000).await.unwrap();
        let said = rows[0].skip_reason.as_deref().unwrap();
        assert!(said.starts_with(RESTART_UNKNOWN_DURATION_REASON), "{said}");
        assert!(said.contains("took the stop"), "{said}");
        assert!(!said.contains("did not answer"), "{said}");
    }

    /// An armed window without segment evidence does not establish valve
    /// time, even on the first segment. Preserve unknown and hold catch-up.
    #[tokio::test]
    async fn boot_without_segment_evidence_records_unknown_duration_hold() {
        let (_a, ctrl_a) = recorder("a", false);
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl_a, true)]);
        let (store, runs) = mem_stores();
        // Cut short: the deadline was 2000, the process is back at 1500.
        store
            .arm("front".into(), "a".into(), 1000, 2000)
            .await
            .unwrap();
        // Clock stepped back: even the recorded start lies in the future.
        store
            .arm("back".into(), "a".into(), 2400, 3000)
            .await
            .unwrap();
        let failed = boot_reconcile_audited(&registry, Some(&store), Some(&runs), 1500).await;
        assert!(failed.is_empty());
        let rows = runs.window(0, 10_000).await.unwrap();
        let front = rows
            .iter()
            .find(|r| r.zone_slug == "front")
            .expect("front row");
        assert_eq!(
            (front.start_epoch, front.end_epoch, front.duration_s),
            (1500, Some(1500), Some(0))
        );
        assert_eq!(front.status, "skipped");
        assert_eq!(
            front.skip_reason.as_deref(),
            Some(RESTART_UNKNOWN_DURATION_REASON)
        );
        assert!(
            !crate::history::rollup::is_watering_evidence(
                &front.source,
                &front.status,
                front.skip_reason.as_deref()
            ),
            "unknown duration must not be watering evidence"
        );
        let back = rows
            .iter()
            .find(|r| r.zone_slug == "back")
            .expect("back row");
        assert_eq!((back.start_epoch, back.end_epoch), (1500, Some(1500)));
        assert_eq!(credited_seconds(&rows, "front"), 0);
        assert!(
            store.armed().await.unwrap().is_empty(),
            "the ledger is cleared afterwards"
        );
    }

    /// The completed segment union survives a late restart unchanged.
    /// A continuous aborted row, even capped to planned seconds, would
    /// fill the soaks and extend the union beyond the real watering.
    #[tokio::test]
    async fn boot_does_not_credit_soak_gaps_as_water() {
        let (_rec, ctrl) = recorder("os_main", false);
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);
        let (store, runs) = mem_stores();
        store
            .arm("front".into(), "os_main".into(), 0, 4470)
            .await
            .unwrap();
        // The dispatcher's own rows for the three cycles: valve open
        // 2..882, 1782..2662 and 3562..4442, soak in between.
        for (start, idx) in [(2_i64, 0_u32), (1782, 1), (3562, 2)] {
            runs.insert_completed(
                NewRun {
                    session_id: None,
                    zone_slug: "front".into(),
                    start_epoch: start,
                    source: "smart_morning".into(),
                    controller_id: "os_main".into(),
                    planned_duration_s: 880,
                    skip_reason: None,
                    et0_mm: None,
                    etc_mm: None,
                    cycle_index: Some(idx),
                    cycle_count: Some(3),
                },
                start + 880,
                880,
                None,
            )
            .await
            .unwrap();
        }

        boot_reconcile_audited(&registry, Some(&store), Some(&runs), 6000).await;

        let rows = runs.window(0, 10_000).await.unwrap();
        let marker = rows
            .iter()
            .find(|r| r.source == "restart")
            .expect("the restart row");
        assert_eq!(
            (marker.start_epoch, marker.duration_s),
            (6000, Some(0)),
            "recovery adds a marker, never a continuous cycle interval"
        );
        assert_eq!(credited_seconds(&rows, "front"), 2640);
    }

    #[tokio::test]
    async fn boot_truncates_only_the_current_segment_and_never_duplicates_observed_water() {
        // Exercise first-segment and later-segment restart with the same
        // 300 seconds of current watering. A previous segment stays separate.
        for previous in [false, true] {
            let (_rec, ctrl) = recorder("a", false);
            let registry = ControllerRegistry::new();
            registry.set(vec![(ctrl, true)]);
            let (active, runs) = mem_stores();
            active
                .arm(
                    "front".into(),
                    "a".into(),
                    if previous { 0 } else { 1000 },
                    4000,
                )
                .await
                .unwrap();
            if previous {
                runs.insert_completed(segment_row("smart_morning", 0, 100), 100, 100, None)
                    .await
                    .unwrap();
            }
            runs.insert_completed(segment_row("manual", 1000, 600), 1600, 600, None)
                .await
                .unwrap();
            // A duplicate observed interval must not double the dispatch row.
            runs.insert_completed(segment_row("ha_refresher", 1000, 200), 1200, 200, None)
                .await
                .unwrap();
            boot_reconcile_audited(&registry, Some(&active), Some(&runs), 1300).await;
            let rows = runs.window(0, 10_000).await.unwrap();
            let interrupted = rows.iter().find(|r| r.source == "manual").unwrap();
            assert_eq!(
                (
                    interrupted.start_epoch,
                    interrupted.end_epoch,
                    interrupted.duration_s
                ),
                (1000, Some(1300), Some(300))
            );
            assert_eq!(interrupted.status, "aborted");
            assert_eq!(interrupted.note.as_deref(), Some("ended by restart"));
            assert_eq!(
                credited_seconds(&rows, "front"),
                if previous { 400 } else { 300 }
            );
            assert!(
                !rows.iter().any(|r| r.source == "restart"),
                "known segment needs no unknown-duration hold"
            );
        }
    }

    #[tokio::test]
    async fn boot_during_soak_preserves_only_the_ended_segment_and_holds_catch_up() {
        let (_rec, ctrl) = recorder("a", false);
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);
        let (active, runs) = mem_stores();
        active
            .arm("front".into(), "a".into(), 0, 4000)
            .await
            .unwrap();
        runs.insert_completed(segment_row("smart_morning", 0, 100), 100, 100, None)
            .await
            .unwrap();
        boot_reconcile_audited(&registry, Some(&active), Some(&runs), 500).await;
        let rows = runs.window(0, 10_000).await.unwrap();
        assert_eq!(credited_seconds(&rows, "front"), 100);
        let marker = rows.iter().find(|r| r.source == "restart").unwrap();
        assert_eq!(
            marker.skip_reason.as_deref(),
            Some(RESTART_UNKNOWN_DURATION_REASON)
        );
        assert_eq!(marker.duration_s, Some(0));
    }

    /// A controller that did NOT confirm the boot stop may still have a
    /// valve open, and its armed row is the only thing that will make the
    /// reaper try the shutoff again. Only the CONFIRMED controllers' rows
    /// may be cleared; the old unconditional `clear_all` deleted both and
    /// disarmed the backstop for exactly the valve that needed it.
    #[tokio::test]
    async fn boot_keeps_deadlines_of_controllers_that_did_not_confirm() {
        let (_ok, answered) = recorder("confirmed", false);
        let (_bad, silent) = recorder("offline", true); // stop_all errors
        let registry = ControllerRegistry::new();
        registry.set(vec![(answered, true), (silent, false)]);
        let (store, runs) = mem_stores();
        store
            .arm("front".into(), "confirmed".into(), 0, 100)
            .await
            .unwrap();
        store
            .arm("back".into(), "offline".into(), 0, 100)
            .await
            .unwrap();

        let failed = boot_reconcile_audited(&registry, Some(&store), Some(&runs), 200).await;
        assert_eq!(failed, vec!["offline".to_string()]);

        let still_armed = store.armed().await.unwrap();
        assert_eq!(
            still_armed
                .iter()
                .map(|r| r.zone_slug.as_str())
                .collect::<Vec<_>>(),
            vec!["back"],
            "the confirmed controller's row is cleared; the unconfirmed one stays armed"
        );
        assert_eq!(
            store.due(200).await.unwrap().len(),
            1,
            "the kept row is what the reaper picks up on its next tick"
        );
        let rows = runs.window(0, 10_000).await.unwrap();
        let marker = rows
            .iter()
            .find(|r| r.zone_slug == "back" && r.source == "restart")
            .and_then(|r| r.skip_reason.clone())
            .unwrap_or_default();
        assert!(
            marker.contains("Boot stop failed")
                && marker.starts_with(RESTART_UNKNOWN_DURATION_REASON),
            "the unconfirmed valve is called out in History too: {rows:?}"
        );
    }

    #[tokio::test]
    async fn reaper_enforces_past_deadline_and_leaves_future_alone() {
        let stopped = Arc::new(Mutex::new(Vec::new()));
        let ctrl: Arc<dyn IrrigationController> = Arc::new(StopRecorder {
            id: "ctrl".into(),
            stopped: stopped.clone(),
            stop_alls: Arc::new(AtomicUsize::new(0)),
            fail: AtomicBool::new(false),
        });
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);

        let store = mem_store();
        store
            .arm("past".into(), "ctrl".into(), 0, 100)
            .await
            .unwrap();
        store
            .arm("future".into(), "ctrl".into(), 0, 9_999)
            .await
            .unwrap();

        let enforced = reap_once(&store, &registry, 200).await;
        assert_eq!(enforced, 1, "only the past-deadline zone is enforced");
        assert_eq!(*stopped.lock().unwrap(), vec!["past".to_string()]);
        // The enforced row is disarmed; the future one remains.
        assert!(store.due(200).await.unwrap().is_empty());
        assert_eq!(store.due(10_000).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn reaper_keeps_row_and_retries_when_stop_fails() {
        let stopped = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::new(StopRecorder {
            id: "ctrl".into(),
            stopped: stopped.clone(),
            stop_alls: Arc::new(AtomicUsize::new(0)),
            fail: AtomicBool::new(true),
        });
        let ctrl: Arc<dyn IrrigationController> = recorder.clone();
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);

        let store = mem_store();
        store.arm("z".into(), "ctrl".into(), 0, 100).await.unwrap();

        // First pass: stop fails, row is kept (not disarmed), nothing recorded.
        assert_eq!(reap_once(&store, &registry, 200).await, 0);
        assert_eq!(store.due(200).await.unwrap().len(), 1, "row kept for retry");
        assert!(stopped.lock().unwrap().is_empty());

        // Controller recovers; next pass enforces + disarms.
        recorder.fail.store(false, Ordering::SeqCst);
        assert_eq!(reap_once(&store, &registry, 200).await, 1);
        assert_eq!(*stopped.lock().unwrap(), vec!["z".to_string()]);
        assert!(store.due(200).await.unwrap().is_empty());
    }

    // Regression: a config hot-reload changed the controller's id while a zone
    // was armed. The run's stored controller_id no longer resolves, but the
    // default controller (the same hardware under a new id) must still enforce
    // the shutoff -- the reaper must NOT silently disarm and strand the valve.
    #[tokio::test]
    async fn reaper_enforces_via_default_when_run_controller_id_is_gone() {
        let stopped = Arc::new(Mutex::new(Vec::new()));
        let ctrl: Arc<dyn IrrigationController> = Arc::new(StopRecorder {
            id: "new_id".into(),
            stopped: stopped.clone(),
            stop_alls: Arc::new(AtomicUsize::new(0)),
            fail: AtomicBool::new(false),
        });
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]); // "new_id" is the default

        let store = mem_store();
        // Armed under the OLD id, which is no longer in the registry.
        store
            .arm("back_yard".into(), "old_id".into(), 0, 100)
            .await
            .unwrap();

        let enforced = reap_once(&store, &registry, 200).await;
        assert_eq!(enforced, 1, "shutoff enforced via the default controller");
        assert_eq!(*stopped.lock().unwrap(), vec!["back_yard".to_string()]);
        assert!(
            store.due(200).await.unwrap().is_empty(),
            "row disarmed only after a confirmed stop"
        );
    }

    // Edge: the run's controller_id is gone AND no controller is registered at
    // all. There is nothing to stop through, so the row must be KEPT for retry
    // (not disarmed) -- abandoning it would drop the backstop entirely.
    #[tokio::test]
    async fn reaper_keeps_row_when_no_controller_registered() {
        let registry = ControllerRegistry::new(); // empty
        let store = mem_store();
        store.arm("z".into(), "gone".into(), 0, 100).await.unwrap();

        let enforced = reap_once(&store, &registry, 200).await;
        assert_eq!(enforced, 0, "nothing could be stopped");
        assert_eq!(
            store.due(200).await.unwrap().len(),
            1,
            "row kept for retry, not silently disarmed"
        );
    }

    // Boot reconciliation, end to end: a run was in progress when the process was killed (its
    // deadline is armed in the ledger and the in-process shutoff timer died with
    // it). Boot must physically close every valve AND clear the stale ledger so
    // the reaper does not later re-stop a valve already known off.
    #[tokio::test]
    async fn boot_reconcile_closes_valves_and_clears_stale_deadlines() {
        let stopped = Arc::new(Mutex::new(Vec::new()));
        let stop_alls = Arc::new(AtomicUsize::new(0));
        let ctrl: Arc<dyn IrrigationController> = Arc::new(StopRecorder {
            id: "ctrl".into(),
            stopped: stopped.clone(),
            stop_alls: stop_alls.clone(),
            fail: AtomicBool::new(false),
        });
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);

        // Simulate the crashed-mid-run state: a deadline persisted in the ledger.
        let store = mem_store();
        store
            .arm("back_yard".into(), "ctrl".into(), 0, 100)
            .await
            .unwrap();

        // Boot reconciliation.
        let failed = boot_reconcile(&registry, Some(&store)).await;
        assert!(
            failed.is_empty(),
            "a reachable controller confirms stop_all"
        );
        assert_eq!(
            stop_alls.load(Ordering::SeqCst),
            1,
            "boot emits stop_all on every controller"
        );
        assert!(
            store.due(1_000_000).await.unwrap().is_empty(),
            "stale deadlines cleared so the reaper has nothing to re-fire"
        );

        // Post-boot the reaper finds nothing due: the crashed run's deadline is
        // gone, so it issues no redundant (or worse, wrong) per-zone shutoff.
        assert_eq!(reap_once(&store, &registry, 1_000_000).await, 0);
        assert!(
            stopped.lock().unwrap().is_empty(),
            "no per-zone stop after the ledger was cleared at boot"
        );
    }

    // No persistence DB means no ActiveRunsStore, but boot must still
    // physically close every valve in case a crash left one open. The None-store
    // clear is a no-op; reconcile_stop_all is not.
    #[tokio::test]
    async fn boot_reconcile_without_persistence_still_closes_valves() {
        let stop_alls = Arc::new(AtomicUsize::new(0));
        let ctrl: Arc<dyn IrrigationController> = Arc::new(StopRecorder {
            id: "ctrl".into(),
            stopped: Arc::new(Mutex::new(Vec::new())),
            stop_alls: stop_alls.clone(),
            fail: AtomicBool::new(false),
        });
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctrl, true)]);

        let failed = boot_reconcile(&registry, None).await;
        assert!(failed.is_empty());
        assert_eq!(
            stop_alls.load(Ordering::SeqCst),
            1,
            "valves are closed at boot even without a deadline ledger"
        );
    }

    // ---- device-wide-stop (per_zone_stop=false) enforcement ----

    /// Cloud-style double: NO per-zone stop (stop_zone stops the device),
    /// configurable zone states, records every stop, can be made
    /// unreachable for status.
    struct CloudRecorder {
        id: String,
        stopped: Arc<Mutex<Vec<String>>>,
        states: Arc<Mutex<Vec<ZoneRuntimeStatus>>>,
        status_fails: AtomicBool,
    }

    impl CloudRecorder {
        fn new(id: &str, states: Vec<ZoneRuntimeStatus>) -> Arc<Self> {
            Arc::new(Self {
                id: id.into(),
                stopped: Arc::new(Mutex::new(Vec::new())),
                states: Arc::new(Mutex::new(states)),
                status_fails: AtomicBool::new(false),
            })
        }
    }

    fn zstate(slug: &str, running: bool, running_known: bool) -> ZoneRuntimeStatus {
        ZoneRuntimeStatus {
            slug: slug.into(),
            running,
            remaining_s: None,
            last_run_epoch: None,
            running_known,
        }
    }

    #[async_trait::async_trait]
    impl IrrigationController for CloudRecorder {
        fn id(&self) -> &str {
            &self.id
        }
        fn supports(&self) -> ControllerCaps {
            ControllerCaps {
                flow_meter: false,
                rain_sensor: false,
                master_valve: true,
                multi_zone_parallel: false,
                history_query: false,
                remote_program_upload: false,
                water_level: false,
                per_zone_stop: false,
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
        async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
            self.stopped.lock().unwrap().push(slug.to_string());
            Ok(())
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            Ok(())
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            if self.status_fails.load(Ordering::SeqCst) {
                return Err(ControllerError::transport(crate::failure::Failure::new(
                    crate::failure::FailureCode::Connection,
                    "simulated controller connection",
                )));
            }
            Ok(ControllerStatus {
                observed_epoch: None,
                reachable: true,
                master_enabled: Some(true),
                water_level_pct: None,
                rain_sensor_tripped: None,
                current_program: None,
                zone_states: self.states.lock().unwrap().clone(),
                flow_gpm: None,
                flow_connected: false,
                firmware: None,
            })
        }
        async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(vec![])
        }
    }

    // THE two-zone cloud morning: front finished on its own timer (status
    // confirms idle) while back is legitimately running. Front's deadline
    // must disarm QUIETLY; a device-wide stop here would kill back
    // mid-run, which is the exact multi-zone morning defect.
    #[tokio::test]
    async fn cloud_reaper_disarms_confirmed_idle_zone_without_device_stop() {
        let cloud = CloudRecorder::new(
            "rachio_main",
            vec![zstate("front", false, true), zstate("back", true, true)],
        );
        let stopped = cloud.stopped.clone();
        let ctl: Arc<dyn IrrigationController> = cloud;
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctl, true)]);

        let store = mem_store();
        // front's deadline has passed (it finished naturally); back's is
        // still in the future (it is mid-run).
        store
            .arm("front".into(), "rachio_main".into(), 0, 100)
            .await
            .unwrap();
        store
            .arm("back".into(), "rachio_main".into(), 0, 9_999)
            .await
            .unwrap();

        let enforced = reap_once(&store, &registry, 200).await;
        assert_eq!(enforced, 0, "confirmed idle needs no enforcement");
        assert!(
            stopped.lock().unwrap().is_empty(),
            "NO device-wide stop may fire while the sibling zone runs"
        );
        assert!(
            store.due(200).await.unwrap().is_empty(),
            "front's satisfied deadline is disarmed"
        );
        assert_eq!(
            store.due(10_000).await.unwrap().len(),
            1,
            "back's backstop row is untouched"
        );
    }

    // Fail-safe direction: a zone REPORTED running at its deadline is the
    // genuine stuck-valve case; the device-wide stop fires, and because it
    // stopped every valve on the device, ALL of that controller's armed
    // rows clear so no second device-wide stop can re-fire later.
    #[tokio::test]
    async fn cloud_reaper_stops_running_zone_and_clears_sibling_rows() {
        let cloud = CloudRecorder::new(
            "rachio_main",
            vec![zstate("front", true, true), zstate("back", true, true)],
        );
        let stopped = cloud.stopped.clone();
        let ctl: Arc<dyn IrrigationController> = cloud;
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctl, true)]);

        let store = mem_store();
        store
            .arm("front".into(), "rachio_main".into(), 0, 100)
            .await
            .unwrap();
        store
            .arm("back".into(), "rachio_main".into(), 0, 9_999)
            .await
            .unwrap();

        let enforced = reap_once(&store, &registry, 200).await;
        assert_eq!(enforced, 1);
        assert_eq!(*stopped.lock().unwrap(), vec!["front".to_string()]);
        assert!(
            store.due(10_000).await.unwrap().is_empty(),
            "the device-wide stop satisfied every row on this controller"
        );
    }

    // Unknown state and unreachable status keep the fail-safe stop: the
    // reaper may only skip enforcement on a CONFIRMED idle.
    #[tokio::test]
    async fn cloud_reaper_enforces_on_unknown_state_or_unreachable_status() {
        // running_known=false: carried-forward state is not confirmation.
        let cloud = CloudRecorder::new("cloud_a", vec![zstate("front", false, false)]);
        let stopped = cloud.stopped.clone();
        let ctl: Arc<dyn IrrigationController> = cloud;
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctl, true)]);
        let store = mem_store();
        store
            .arm("front".into(), "cloud_a".into(), 0, 100)
            .await
            .unwrap();
        assert_eq!(reap_once(&store, &registry, 200).await, 1);
        assert_eq!(*stopped.lock().unwrap(), vec!["front".to_string()]);

        // Status unreachable: same fail-safe.
        let cloud = CloudRecorder::new("cloud_b", vec![]);
        cloud.status_fails.store(true, Ordering::SeqCst);
        let stopped = cloud.stopped.clone();
        let ctl: Arc<dyn IrrigationController> = cloud;
        let registry = ControllerRegistry::new();
        registry.set(vec![(ctl, true)]);
        let store = mem_store();
        store
            .arm("back".into(), "cloud_b".into(), 0, 100)
            .await
            .unwrap();
        assert_eq!(reap_once(&store, &registry, 200).await, 1);
        assert_eq!(*stopped.lock().unwrap(), vec!["back".to_string()]);
    }

    // Pin the deadline-grace contract shared by every arm site: precise
    // per-zone-stop controllers keep the tight 30s; device-wide-stop clouds
    // get 90s so cloud latency never triggers an enforcement that would
    // kill sibling zones.
    #[test]
    fn run_grace_widens_for_device_wide_stop_controllers() {
        assert_eq!(effective_run_grace(true), 30);
        assert_eq!(effective_run_grace(false), 90);
    }
}
