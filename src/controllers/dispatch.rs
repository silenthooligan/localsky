// The one path a zone run or a stop takes, whoever asked for it.
//
// Three callers used to carry their own copy of the same sequence: the
// manual API (POST /action), the manual scheduler and the smart-morning
// executor each took the per-zone lock, clamped the seconds, judged the
// day's ceiling, called run_zone, wrote the run row, armed the shutoff
// deadline and (for the schedulers) pushed a failure. The copies drifted:
// one forgot the ceiling, one clamped differently, one armed before the
// dispatch and the others after. `Dispatcher::run` is that sequence once,
// with the two real differences named in `RunRequest` (`Arm`, `record_row`)
// instead of re-derived per caller. `stop` and `stop_all` own the ledger
// and history bookkeeping a stop implies, the same way.

use std::collections::BTreeSet;
use std::sync::Arc;

use crate::controllers::ceiling::{self, Admission, Usage};
use crate::controllers::guard::RUN_SECONDS_MAX;
use crate::controllers::reaper::{effective_run_grace, next_owed_pause, still_owed, StillOwed};
use crate::controllers::registry::{ControllerRegistry, StopReport, BOOT_STOP_BOUND};
use crate::controllers::ZoneLocks;
use crate::persistence::runs::{NewRun, RunsStore};
use crate::persistence::{ActiveRun, ActiveRunsError, ActiveRunsStore};
use crate::ports::irrigation_controller::{ControllerError, IrrigationController, RunHandle};
use crate::push::dispatcher::{PushDispatcher, PushEvent};

/// The stores every dispatch writes to, and the per-zone locks it takes.
/// The stores are optional: an install without the history database still
/// runs zones, it just keeps no books.
#[derive(Clone)]
pub struct Dispatcher<'a> {
    pub locks: ZoneLocks,
    pub runs: Option<&'a RunsStore>,
    pub active_runs: Option<&'a ActiveRunsStore>,
}

/// Who asked. Becomes the run row's `source`; a simulating (dry-run)
/// controller turns it into `dry_run[:id]` so pretend water never counts
/// as watering evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Manual,
    ManualSchedule(String),
    SmartMorning,
}

impl Source {
    pub fn label(&self, simulated: bool) -> String {
        match (self, simulated) {
            (Source::Manual, false) => "manual".into(),
            (Source::Manual, true) => "dry_run".into(),
            (Source::ManualSchedule(id), false) => format!("manual:{id}"),
            (Source::ManualSchedule(id), true) => format!("dry_run:{id}"),
            (Source::SmartMorning, false) => "smart_morning".into(),
            (Source::SmartMorning, true) => "dry_run".into(),
        }
    }
}

/// How the shutoff deadline (the reaper's backstop) is armed for this run.
///
/// Always BEFORE the valve is commanded. A deadline that cannot be written
/// refuses the run: whatever ends this process or this request after the
/// command, the ledger knows when the valve has to be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arm {
    /// This one run: start + seconds + the enforcement grace for this
    /// controller class, corrected once the controller has said what it
    /// will run. A failed command puts the ledger back as it was, unless
    /// the valve may have opened (`valve_may_have_opened`). The manual paths.
    ThisRun,
    /// The caller projected a whole-cycle deadline (a cycle legitimately
    /// opens and closes several times; a per-segment deadline would fire
    /// during every soak). `deadline: None` means the ledger already carries this
    /// deadline or a later one, so nothing is written. On a failed
    /// dispatch the deadline is disarmed only when `disarm_on_failure`:
    /// true while no segment of the zone has ever confirmed (no valve was
    /// commanded on, unless the failure itself leaves that open), false once one has (the deadline is then the only
    /// thing that closes a valve whose own shutoff may be what is failing).
    BeforeDispatch {
        deadline: Option<i64>,
        disarm_on_failure: bool,
    },
    /// No deadline (tests, or a caller that arms elsewhere).
    None,
}

pub struct RunRequest<'a> {
    /// One job across all of its cycle/soak segments.
    pub session_id: String,
    pub zone: &'a str,
    /// For the failure push; the slug when nothing better is known.
    pub zone_name: &'a str,
    pub controller: &'a Arc<dyn IrrigationController>,
    /// Requested seconds; clamped to [1, RUN_SECONDS_MAX] and then to the
    /// ceiling's remainder.
    pub seconds: u32,
    pub source: Source,
    /// `Some(cap_s)`: judge the request against what already ran today on
    /// this zone and refuse (with a history row) when the day is spent.
    /// `None`: the caller's plan already sized the run against the cap.
    pub ceiling_s: Option<u32>,
    pub arm: Arm,
    /// Write the pre-completed run row. False when a run-edge observer
    /// records this controller's runs from state readback (a row here too
    /// would double-count).
    pub record_row: bool,
    /// Cycle position for the row (index, count) on a split run.
    pub cycle: Option<(u32, u32)>,
    /// Emits DispatchFailed when the controller refuses. The API path
    /// passes None: the caller sees the error in the response.
    pub push: Option<&'a PushDispatcher>,
    pub now_epoch: i64,
}

#[derive(Debug)]
pub enum RunOutcome {
    Dispatched {
        handle: RunHandle,
        /// What the controller was asked for, after clamping and the ceiling.
        seconds: u32,
        /// The shutoff deadline was written this call (false when nothing
        /// asked for one, or there is no ledger).
        deadline_armed: bool,
    },
    /// The day's ceiling refused it; a `skipped` row records why.
    Refused(Usage),
    Failed {
        error: ControllerError,
        /// The run command went out. Without it nothing was watered, whatever
        /// the error says.
        sent: bool,
        /// A deadline armed before the dispatch survived the failure (an
        /// earlier segment of the zone had confirmed, or this command may
        /// have opened the valve, so it stays).
        deadline_armed: bool,
    },
}

/// The scope a manual stop really had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopScope {
    Zone,
    /// The controller has no per-zone stop: every zone on the device stopped.
    Device,
}

/// What became of a stop.
pub type StopResult = Result<StopScope, ControllerError>;

/// The day's ceiling for a zone under the live policy: the configured
/// max duration (or the default) times the ceiling factor.
pub fn ceiling_for_zone(policy: &crate::refresher::WateringPolicy, zone: &str) -> u32 {
    policy
        .zone_runtime
        .get(crate::engine::ZoneSlug::new(zone).as_str())
        .map(|r| ceiling::daily_ceiling_s(r.max_duration_s))
        .unwrap_or_else(|| {
            ceiling::daily_ceiling_s(crate::config::schema::DEFAULT_MAX_RUN_MINUTES * 60)
        })
}

/// Planned end plus the enforcement grace: the controller's own timer is
/// the precise shutoff, the deadline only backstops it. A graceless
/// deadline made the reaper fire the instant the planned end passed, which
/// on a Rachio-class controller device-stops any sibling zone started
/// meanwhile.
pub fn run_deadline(started_epoch: i64, seconds: u32, per_zone_stop: bool) -> i64 {
    started_epoch + seconds as i64 + effective_run_grace(per_zone_stop)
}

/// Whether a failed run command may still have opened the valve: the command
/// went out and no readable answer came back. An answer that says no, and a
/// command that never left this host, opened nothing.
pub(crate) fn valve_may_have_opened(error: &ControllerError) -> bool {
    use crate::failure::FailureCode as Code;
    match error {
        ControllerError::Transport(f) => !matches!(
            f.code,
            Code::Connection
                | Code::Dns
                | Code::TlsCertificate
                | Code::TlsProtocol
                | Code::InvalidUrl
                | Code::UnsupportedScheme
                | Code::BlockedTarget
                | Code::ClientBuild
                | Code::MqttDisconnected
                | Code::MqttDeviceOffline
                | Code::MqttQueue
                | Code::EsphomeDisconnected
        ),
        ControllerError::Remote(f) => matches!(
            f.code,
            Code::HttpServer
                | Code::Body
                | Code::BodyTooLarge
                | Code::Decode
                | Code::JsonSyntax
                | Code::JsonShape
                | Code::JsonTruncated
        ),
        _ => false,
    }
}

/// How long a valve gets to confirm a stop its controller has taken. A Quick
/// Run asks again within that time, and the reaper leaves the valve alone: a
/// slow one is no alarm. The same as the grace after a run.
pub const SLOW_VALVE_S: i64 = crate::controllers::reaper::ACTIVE_RUN_GRACE_S;

/// For a stop that went out without the confirmation that it closed the valve,
/// how long the valve still has. None for any other failure.
fn time_to_confirm(error: &ControllerError) -> Option<i64> {
    use crate::failure::FailureCode as Code;
    let (ControllerError::Transport(f) | ControllerError::Remote(f)) = error else {
        return None;
    };
    if f.code.taken_not_confirmed() {
        return Some(SLOW_VALVE_S);
    }
    matches!(f.code, Code::MqttUnacknowledged | Code::EsphomeUnanswered).then_some(0)
}

/// Whether a stop met silence. Only that keeps a valve from being opened: a
/// controller that answered and refused never has.
fn silence(error: &ControllerError) -> bool {
    use ControllerError as E;
    matches!(error, E::Transport(_) | E::Offline | E::Init(_))
}

/// Write the deadline, and return the row the zone had before.
async fn arm_first(
    ledger: &ActiveRunsStore,
    zone: &str,
    controller_id: &str,
    now_epoch: i64,
    deadline: i64,
) -> Result<Option<ActiveRun>, ActiveRunsError> {
    let before = ledger.armed_for(zone).await?;
    ledger
        .arm(zone.into(), controller_id.into(), now_epoch, deadline)
        .await?;
    Ok(before)
}

impl<'a> Dispatcher<'a> {
    pub fn new(
        locks: ZoneLocks,
        runs: Option<&'a RunsStore>,
        active_runs: Option<&'a ActiveRunsStore>,
    ) -> Self {
        Self {
            locks,
            runs,
            active_runs,
        }
    }

    /// Run a zone: lock, clamp, ceiling, arm, run_zone, row, deadline
    /// correction, failure push. The per-zone lock is held from the ceiling
    /// judgment through the row insert: `admit` is a plain read of the
    /// runs table, so two concurrent runs that both judged the ceiling
    /// before either wrote its row would both pass it. It is never held
    /// for the run itself (the controller owns the shutoff), so a Stop is
    /// never blocked behind a running zone and a later run on the same
    /// zone is never blocked for the length of a cycle.
    pub async fn run(&self, req: RunRequest<'a>) -> RunOutcome {
        let controller = req.controller;
        let zone = req.zone;
        let command_order = self.locks.command_order();
        let _command = command_order.read().await;
        // Picked before a save put another one in its place. Asked before
        // anything is sent, and it stays so for as long as the barrier is held.
        if self.locks.replaced.contains(controller) {
            return RunOutcome::Failed {
                error: ControllerError::Held(crate::controllers::replaced::REPLACED_REASON.into()),
                sent: false,
                deadline_armed: false,
            };
        }
        let order = self.locks.controller_order(controller.id());
        // The stop owed from startup goes first: a later retry of it would
        // cut this run short.
        if self
            .active_runs
            .is_some_and(|ar| ar.owed_stop_due(controller.id(), req.now_epoch))
        {
            let _alone = order.write().await;
            // Only silence keeps the valve shut, and a stop that could not be
            // sent is silence. After a refusal the stop stays owed.
            // Which valves it is about is asked only of a controller that can
            // close them one by one.
            let look = controller.supports().per_zone_stop;
            let settled = self.settle_owed_stop(controller, req.now_epoch, look).await;
            if let Some(error) = settled.err().filter(silence) {
                if let Some(p) = req.push {
                    p.emit(PushEvent::DispatchFailed {
                        zone_name: req.zone_name.to_string(),
                        zone_slug: zone.to_string(),
                        controller_id: controller.id().to_string(),
                        error: error.to_string(),
                    });
                }
                return RunOutcome::Failed {
                    error,
                    sent: false,
                    deadline_armed: false,
                };
            }
        }
        let _shared = order.read().await;
        let lock = self.locks.lock_for(zone);
        let _serialize = lock.lock().await;
        if let Some(reason) = self.locks.manual_session.refusal(&req.session_id) {
            return RunOutcome::Failed {
                error: ControllerError::Held(reason.into()),
                sent: false,
                deadline_armed: false,
            };
        }
        if self.locks.restart_hold().is_pending() {
            return RunOutcome::Failed {
                error: ControllerError::Held(
                    crate::controllers::restart::WATERING_HOLD_REASON.into(),
                ),
                sent: false,
                deadline_armed: false,
            };
        }
        let mut seconds = req.seconds.min(RUN_SECONDS_MAX).max(1);
        if seconds != req.seconds {
            tracing::warn!(
                zone = %zone,
                requested = req.seconds,
                clamped = seconds,
                max = RUN_SECONDS_MAX,
                "run seconds clamped"
            );
        }
        let simulated = controller.simulated();
        let source = req.source.label(simulated);

        if let Some(cap_s) = req.ceiling_s {
            match ceiling::admit(self.runs, zone, cap_s, seconds, req.now_epoch).await {
                Admission::Allow(s) => seconds = s,
                Admission::Unavailable => {
                    tracing::warn!(zone = %zone, "daily ceiling: history unavailable; holding watering");
                    if let Some(rs) = self.runs {
                        ceiling::record_unavailable(
                            rs,
                            zone,
                            controller.id(),
                            &source,
                            seconds,
                            req.now_epoch,
                        )
                        .await;
                    }
                    if let Some(p) = req.push {
                        p.emit(PushEvent::DispatchFailed {
                            zone_name: req.zone_name.to_string(),
                            zone_slug: zone.to_string(),
                            controller_id: controller.id().to_string(),
                            error: ceiling::HISTORY_UNAVAILABLE_REASON.into(),
                        });
                    }
                    return RunOutcome::Failed {
                        error: ControllerError::Held(ceiling::HISTORY_UNAVAILABLE_REASON.into()),
                        sent: false,
                        deadline_armed: false,
                    };
                }
                Admission::Refuse(usage) => {
                    tracing::warn!(
                        zone = %zone,
                        used_s = usage.used_s,
                        cap_s = usage.cap_s,
                        source = %source,
                        "daily ceiling reached; not running"
                    );
                    if let Some(rs) = self.runs {
                        ceiling::record_refusal(
                            rs,
                            zone,
                            controller.id(),
                            &source,
                            seconds,
                            usage,
                            req.now_epoch,
                        )
                        .await;
                    }
                    return RunOutcome::Refused(usage);
                }
            }
        }

        // Persist provenance before actuation. It is not watering evidence.
        let command_id = if let Some(rs) = self.runs {
            match rs
                .commands()
                .request(NewRun {
                    session_id: Some(req.session_id.clone()),
                    zone_slug: zone.to_string(),
                    start_epoch: req.now_epoch,
                    source: source.clone(),
                    controller_id: controller.id().to_string(),
                    planned_duration_s: seconds,
                    skip_reason: None,
                    et0_mm: None,
                    etc_mm: None,
                    cycle_index: req.cycle.map(|(i, _)| i),
                    cycle_count: req.cycle.map(|(_, n)| n),
                })
                .await
            {
                Ok(id) => Some(id),
                Err(e) => {
                    return RunOutcome::Failed {
                        error: ControllerError::init(crate::diagnostics::from_error(
                            &e,
                            "irrigation journal command",
                        )),
                        sent: false,
                        deadline_armed: false,
                    }
                }
            }
        } else {
            None
        };

        let per_zone_stop = controller.supports().per_zone_stop;
        let deadline = match req.arm {
            Arm::ThisRun => Some(run_deadline(req.now_epoch, seconds, per_zone_stop)),
            Arm::BeforeDispatch { deadline, .. } => deadline,
            Arm::None => None,
        };
        let mut deadline_armed = false;
        let mut unwritable = false;
        // The row to go back to when this command opens nothing.
        let mut before: Option<ActiveRun> = None;
        if let (Some(ar), Some(deadline)) = (self.active_runs, deadline) {
            match arm_first(ar, zone, controller.id(), req.now_epoch, deadline).await {
                Ok(row) => {
                    before = row;
                    deadline_armed = true;
                }
                Err(e) => {
                    unwritable = true;
                    tracing::error!(zone = %zone, error = %e, "active-run arm failed; not opening the valve");
                }
            }
        }

        // No run contacts hardware without its durable backstop. A Quick Run
        // needs one even where the caller asked for none.
        let quick_run = self.locks.manual_session.owns(&req.session_id);
        if unwritable || (quick_run && !deadline_armed) {
            if let (Some(id), Some(rs)) = (command_id, self.runs) {
                let _ = rs.commands().finish(id, None).await;
            }
            let reason = if quick_run {
                "Could not save the shutoff backstop. Quick Run was not started."
            } else {
                "Could not save when this valve must close, so it was not opened. Check the free space and the permissions of LocalSky's data folder."
            };
            if let Some(p) = req.push {
                p.emit(PushEvent::DispatchFailed {
                    zone_name: req.zone_name.to_string(),
                    zone_slug: zone.to_string(),
                    controller_id: controller.id().to_string(),
                    error: reason.into(),
                });
            }
            return RunOutcome::Failed {
                error: ControllerError::Held(reason.into()),
                sent: false,
                deadline_armed: false,
            };
        }
        // A Quick Run's cancellation can arrive while those writes are in flight.
        if let Some(reason) = self.locks.manual_session.refusal(&req.session_id) {
            if let (Some(id), Some(rs)) = (command_id, self.runs) {
                let _ = rs.commands().finish(id, None).await;
            }
            return RunOutcome::Failed {
                error: ControllerError::Held(reason.into()),
                sent: false,
                deadline_armed,
            };
        }
        // Old notification actions must never stop a newly commanded run,
        // including a sibling on a controller with device-wide Stop.
        self.locks
            .notification_runs
            .clear_controller(controller.id());
        let result = controller.run_zone(zone, seconds).await;
        if let (Some(id), Some(rs)) = (command_id, self.runs) {
            let confirmed = result
                .as_ref()
                .ok()
                .map(|h| (h.started_epoch, h.planned_duration_s.max(1)));
            if let Err(error) = rs.commands().finish(id, confirmed).await {
                tracing::warn!(zone, %error, "command outcome journal failed; attribution stays unknown");
            }
        }

        match result {
            Ok(handle) => {
                // Wait for what the controller SAID it would run, not for
                // what we asked: a cloud adapter that takes whole minutes
                // rounds 200 s up to 240 s.
                let ran_s = handle.planned_duration_s.max(1);
                if req.record_row {
                    if let Some(rs) = self.runs {
                        let row = NewRun {
                            session_id: Some(req.session_id.clone()),
                            zone_slug: zone.to_string(),
                            start_epoch: handle.started_epoch,
                            source: source.clone(),
                            controller_id: handle.controller_id.clone(),
                            planned_duration_s: ran_s,
                            skip_reason: None,
                            et0_mm: None,
                            etc_mm: None,
                            cycle_index: req.cycle.map(|(i, _)| i),
                            cycle_count: req.cycle.map(|(_, n)| n),
                        };
                        // The controller owns the shutoff timer, so end =
                        // start + duration matches what the hardware does.
                        if let Err(e) = rs
                            .insert_completed(row, handle.started_epoch + ran_s as i64, ran_s, None)
                            .await
                        {
                            tracing::warn!(zone = %zone, error = %e, "run row insert failed");
                        }
                    }
                }
                if let (Arm::ThisRun, Some(ar)) = (req.arm, self.active_runs) {
                    // The written deadline came from the request; this one
                    // from the controller's answer. An overlapping window
                    // the zone already had is never shortened.
                    let mut row = ActiveRun {
                        zone_slug: zone.to_string(),
                        controller_id: handle.controller_id.clone(),
                        started_epoch: handle.started_epoch,
                        off_deadline_epoch: run_deadline(
                            handle.started_epoch,
                            ran_s,
                            per_zone_stop,
                        ),
                    };
                    if let Some(earlier) = &before {
                        row.started_epoch = row.started_epoch.min(earlier.started_epoch);
                        row.off_deadline_epoch =
                            row.off_deadline_epoch.max(earlier.off_deadline_epoch);
                    }
                    if let Err(e) = ar.put(zone, Some(row)).await {
                        tracing::warn!(zone = %zone, error = %e, "active-run correction failed; the deadline written before the command stands");
                    }
                }
                if let Some(ar) = self.active_runs {
                    // A stop still owed waits until this run is over.
                    let over = run_deadline(handle.started_epoch, ran_s, per_zone_stop);
                    ar.postpone_owed_stop(controller.id(), over.max(deadline.unwrap_or(over)));
                }
                RunOutcome::Dispatched {
                    handle,
                    seconds: ran_s,
                    deadline_armed,
                }
            }
            Err(e) => {
                tracing::warn!(
                    controller = %controller.id(),
                    zone = %zone,
                    source = %source,
                    error = %e,
                    "controller dispatch failed"
                );
                let nothing_open = match req.arm {
                    Arm::ThisRun => true,
                    Arm::BeforeDispatch {
                        disarm_on_failure, ..
                    } => disarm_on_failure,
                    Arm::None => false,
                } && !valve_may_have_opened(&e);
                if nothing_open {
                    deadline_armed = false;
                    if let Some(ar) = self.active_runs {
                        if let Err(err) = ar.put(zone, before).await {
                            tracing::warn!(zone = %zone, error = %err, "active-run disarm after dispatch failure failed");
                        }
                    }
                }
                if let Some(p) = req.push {
                    p.emit(PushEvent::DispatchFailed {
                        zone_name: req.zone_name.to_string(),
                        zone_slug: zone.to_string(),
                        controller_id: controller.id().to_string(),
                        error: e.to_string(),
                    });
                }
                RunOutcome::Failed {
                    error: e,
                    sent: true,
                    deadline_armed,
                }
            }
        }
    }

    /// Stop one zone and keep the books honest about the scope. A
    /// controller with a real per-zone stop is zone-scoped: disarm that
    /// zone's deadline, truncate its open row. A device-wide stop halted
    /// every zone on the controller, so every armed row on it clears (a
    /// survivor would re-fire another device-wide stop at its stale
    /// deadline) and every open row on it truncates (a sibling's
    /// pre-written full-duration row would otherwise credit water that
    /// stopped falling). Other controllers are untouched either way.
    pub async fn stop(
        &self,
        controller: &Arc<dyn IrrigationController>,
        zone: &str,
        now_epoch: i64,
    ) -> Result<StopScope, ControllerError> {
        let order = self.locks.controller_order(controller.id());
        let _alone = order.write().await;
        self.stop_locked(controller, zone, now_epoch).await
    }

    /// Stop one zone wherever it may be open, and say what became of it on each
    /// controller that was asked. That is the one its run was sent to, or the
    /// one the settings name, `configured`. Settings saved since may name one
    /// that does not have the zone yet. For as long as such a change waits, the
    /// stop goes to the controller that has it, and to every other one that
    /// says the zone runs there. No other stop asks for a status first.
    /// Empty when there is no controller.
    pub async fn stop_zone(
        &self,
        registry: &ControllerRegistry,
        configured: Option<&str>,
        zone: &str,
        now_epoch: i64,
    ) -> Vec<(Arc<dyn IrrigationController>, StopResult)> {
        let mut all = Vec::new();
        if registry.restart_hold().controllers_wait() {
            all = registry.all();
        }
        let armed = match self.active_runs {
            Some(ar) => ar.armed_for(zone).await.ok().flatten(),
            None => None,
        };
        let sent_to = armed.and_then(|run| registry.get(&run.controller_id));
        let has_it = || {
            let mut all = all.iter();
            let has =
                |c: &dyn IrrigationController| c.mapped_zone_slugs().iter().any(|z| z == zone);
            all.find(|(_, c)| has(&**c)).map(|(_, c)| c.clone())
        };
        let first = sent_to.or_else(has_it);
        let Some(first) = first.or_else(|| registry.for_zone(configured)) else {
            return Vec::new();
        };
        let others = all.iter().filter(|(id, _)| id != first.id());
        let others = others.map(|(_, c)| self.stop_if_running(c, zone, now_epoch));
        let others = futures::future::join_all(others);
        let (stopped, others) = tokio::join!(self.stop(&first, zone, now_epoch), others);
        let mut answers = vec![(first, stopped)];
        answers.extend(others.into_iter().flatten());
        // One that never had the zone has nothing open there.
        if answers.iter().any(|(_, answer)| answer.is_ok()) {
            answers.retain(|(_, answer)| !matches!(answer, Err(ControllerError::ZoneUnknown(_))));
        }
        answers
    }

    /// Stop a zone that nobody has sent to this controller, if it runs there.
    /// The zone's deadline and rows are not about this valve, so they stay.
    async fn stop_if_running(
        &self,
        controller: &Arc<dyn IrrigationController>,
        zone: &str,
        now_epoch: i64,
    ) -> Option<(Arc<dyn IrrigationController>, StopResult)> {
        let status = tokio::time::timeout(BOOT_STOP_BOUND, controller.status_fresh()).await;
        let status = status.ok()?.ok().filter(|status| status.reachable)?;
        let mut zones = status.zone_states.iter();
        zones.find(|z| z.slug == zone && z.running_known && z.running)?;
        let order = self.locks.controller_order(controller.id());
        let _alone = order.write().await;
        let mut scope = StopScope::Zone;
        let stopped = controller.stop_zone(zone).await;
        if stopped.is_ok() && !controller.supports().per_zone_stop {
            scope = StopScope::Device;
            self.controller_stopped(controller.id(), now_epoch).await;
        }
        Some((controller.clone(), stopped.map(|()| scope)))
    }

    /// Caller holds this controller's lock alone, including any conditional
    /// notification identity check. Keeps validation and actuation indivisible.
    pub(crate) async fn stop_locked(
        &self,
        controller: &Arc<dyn IrrigationController>,
        zone: &str,
        now_epoch: i64,
    ) -> Result<StopScope, ControllerError> {
        let scope = if controller.supports().per_zone_stop {
            StopScope::Zone
        } else {
            tracing::warn!(
                zone = %zone, controller = %controller.id(),
                "stop: controller has no per-zone stop; stopping ALL watering on the device"
            );
            StopScope::Device
        };
        // The ledger has one row per zone, whichever controller armed it.
        let lock = self.locks.lock_for(zone);
        let _serialize = lock.lock().await;
        if let Err(e) = controller.stop_zone(zone).await {
            tracing::warn!(
                controller = %controller.id(), zone = %zone, action = "stop", error = %e,
                "controller zone action failed"
            );
            if let Some(wait) = time_to_confirm(&e) {
                self.deadlines_due_by(controller.id(), Some(zone), now_epoch + wait)
                    .await;
            }
            return Err(e);
        }
        self.stop_bookkeeping(controller.id(), zone, scope, now_epoch)
            .await;
        Ok(scope)
    }

    pub(crate) async fn stop_bookkeeping(
        &self,
        controller_id: &str,
        zone: &str,
        scope: StopScope,
        now_epoch: i64,
    ) {
        if scope == StopScope::Device {
            return self.controller_stopped(controller_id, now_epoch).await;
        }
        self.locks.notification_runs.clear_zone(zone);
        if let Some(ar) = self.active_runs {
            let _ = ar.disarm(zone).await;
        }
        if let Some(rs) = self.runs {
            if let Err(e) = rs.truncate_active(zone, now_epoch).await {
                tracing::debug!(zone = %zone, error = %e, "run-row truncate failed");
            }
        }
    }

    /// The books after a stop in doubt: the deadlines it was meant to settle are
    /// due by then at the latest. The valve counts as unclosed, and the reaper
    /// asks again then instead of at the end of a run that nobody wants anymore.
    async fn deadlines_due_by(&self, controller_id: &str, zone: Option<&str>, due_epoch: i64) {
        let Some(ar) = self.active_runs else { return };
        let rows = match ar.armed().await {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(controller = %controller_id, error = %e, "active_runs read failed; the shutoff deadlines stay as planned");
                return;
            }
        };
        for mut row in rows {
            let meant =
                row.controller_id == controller_id && zone.is_none_or(|zone| zone == row.zone_slug);
            if !meant || row.off_deadline_epoch <= due_epoch {
                continue;
            }
            row.off_deadline_epoch = due_epoch;
            let slug = row.zone_slug.clone();
            if let Err(e) = ar.put(&slug, Some(row)).await {
                tracing::warn!(zone = %slug, error = %e, "active-run correction failed; the shutoff deadline stays as planned");
            }
        }
    }

    /// The books of a zone whose morning waits with the cycles it has left. The
    /// deadline was for all of them, and what ran of them is over, so it is due
    /// after the usual grace. One that a run by hand has moved since stays.
    pub async fn cycles_wait(
        &self,
        controller: &Arc<dyn IrrigationController>,
        zone: &str,
        armed_until: i64,
        now_epoch: i64,
    ) {
        let Some(ar) = self.active_runs else { return };
        let lock = self.locks.lock_for(zone);
        let _serialize = lock.lock().await;
        if let Ok(Some(row)) = ar.armed_for(zone).await {
            if row.off_deadline_epoch == armed_until {
                let grace = effective_run_grace(controller.supports().per_zone_stop);
                self.deadlines_due_by(controller.id(), Some(zone), now_epoch + grace)
                    .await;
            }
        }
    }

    /// The books after a confirmed stop of every valve on one controller:
    /// its deadlines clear, its open rows end now, and it owes no stop.
    async fn controller_stopped(&self, controller_id: &str, now_epoch: i64) {
        self.locks.notification_runs.clear_controller(controller_id);
        if let Some(ar) = self.active_runs {
            ar.stop_confirmed(controller_id);
            if let Err(e) = ar.clear_for_controllers(&[controller_id]).await {
                tracing::warn!(controller = %controller_id, error = %e, "clearing a stopped controller's deadlines failed");
            }
        }
        if let Some(rs) = self.runs {
            if let Err(e) = rs
                .truncate_active_for_controller(controller_id, now_epoch)
                .await
            {
                tracing::debug!(controller = %controller_id, error = %e, "run-row truncate failed");
            }
        }
    }

    /// Do what an owed stop still asks for, and add to `closed` every zone that
    /// is known to be closed with it. Caller holds this controller's lock alone.
    pub(crate) async fn close_owed(
        &self,
        controller: &Arc<dyn IrrigationController>,
        left: StillOwed,
        closed: &mut BTreeSet<String>,
        now_epoch: i64,
    ) -> Result<(), ControllerError> {
        let zones = match left {
            StillOwed::Nothing => Vec::new(),
            StillOwed::Zones(zones) => zones,
            StillOwed::Everything => {
                controller.stop_all().await?;
                self.controller_stopped(controller.id(), now_epoch).await;
                return Ok(());
            }
        };
        let mut error: Option<ControllerError> = None;
        // A few at once: one that cannot be confirmed takes its time, and a
        // small board answers only so many requests together.
        for zones in zones.chunks(4) {
            let mut stops = Vec::new();
            for zone in zones {
                stops.push(async move {
                    let stopped = self.stop_locked(controller, zone, now_epoch).await;
                    (zone, stopped)
                });
            }
            for (zone, stopped) in futures::future::join_all(stops).await {
                match stopped {
                    Ok(_) => {
                        closed.insert(zone.clone());
                    }
                    // Silence is the answer that counts, whichever zone met it.
                    Err(e) if !error.as_ref().is_some_and(silence) => error = Some(e),
                    Err(_) => {}
                }
            }
        }
        error.map_or(Ok(()), Err)
    }

    /// Ask for the stop a controller still owes from startup, if it owes one
    /// that may be asked for now. With `look` it is asked first what its valves
    /// do, and only those not known to have been closed since are stopped: the
    /// others can only be open because somebody opened them. Caller holds this
    /// controller's lock alone.
    pub(crate) async fn settle_owed_stop(
        &self,
        controller: &Arc<dyn IrrigationController>,
        now_epoch: i64,
        look: bool,
    ) -> Result<(), ControllerError> {
        let id = controller.id();
        let Some(ar) = self
            .active_runs
            .filter(|ar| ar.owed_stop_due(id, now_epoch))
        else {
            return Ok(());
        };
        let owed = ar.owed_stops().into_iter().find(|o| o.controller_id == id);
        let mut closed = owed.map(|o| o.closed).unwrap_or_default();
        let left = if look {
            still_owed(controller, &mut closed).await
        } else {
            StillOwed::Everything
        };
        let settled = self
            .close_owed(controller, left, &mut closed, now_epoch)
            .await;
        ar.note_closed(id, closed);
        match settled {
            Ok(()) => {
                tracing::info!(controller = %id, "the stop owed since startup is settled; no valve is open from before");
                ar.stop_confirmed(id);
                Ok(())
            }
            Err(e) => {
                let poll = controller.status_poll_interval_s();
                if ar.back_off_owed_stop(id, now_epoch, |pause| next_owed_pause(pause, poll)) {
                    tracing::warn!(controller = %id, error = %e, "the stop owed since startup is still not confirmed; will retry");
                } else {
                    tracing::debug!(controller = %id, error = %e, "the stop owed since startup is still not confirmed; will retry");
                }
                // A cloud is asked no more often than its status is read.
                ar.postpone_owed_stop(id, now_epoch + i64::from(poll.unwrap_or(0)));
                Err(e)
            }
        }
    }

    /// The reaper's turn at an owed stop. A controller that shows every zone
    /// idle has nothing open, so it owes nothing: a Stop All now could only
    /// end what somebody starts there meanwhile. Its deadline rows stay, the
    /// reaper settles each one at its time. Caller holds this controller's
    /// lock alone.
    pub(crate) async fn retry_owed_stop(
        &self,
        controller: &Arc<dyn IrrigationController>,
        now_epoch: i64,
    ) {
        // Logged there, and tried again after a pause.
        let _ = self.settle_owed_stop(controller, now_epoch, true).await;
    }

    /// Stop every registered controller, all at once, so one that does not
    /// answer keeps no other valve open. The deadline ledger is cleared
    /// only for the controllers that confirmed, so an unreachable one keeps
    /// its backstop and the reaper keeps retrying; open rows are truncated
    /// for the confirmed ones.
    pub async fn stop_all(&self, registry: &ControllerRegistry, now_epoch: i64) -> StopReport {
        let mut stops = Vec::new();
        for (id, controller) in registry.all() {
            stops.push(self.stop_controller(id, controller, now_epoch));
        }
        let mut report = StopReport::default();
        for (id, result) in futures::future::join_all(stops).await {
            match result {
                Ok(()) => report.confirmed.push(id),
                Err(e) => {
                    tracing::warn!(
                        controller = %id, error = %e,
                        "stop all: controller did not confirm; its shutoff deadlines stay armed for reaper retry"
                    );
                    report.failed.push((id, e.to_string()));
                }
            }
        }
        report
    }

    /// Stop every valve of one controller, with the books that go with it.
    pub(crate) async fn stop_controller(
        &self,
        id: String,
        controller: Arc<dyn IrrigationController>,
        now_epoch: i64,
    ) -> (String, Result<(), ControllerError>) {
        let order = self.locks.controller_order(&id);
        let _alone = order.write().await;
        let result = self.stop_controller_locked(&id, &controller, now_epoch);
        let result = result.await;
        (id, result)
    }

    /// Caller holds this controller's lock alone.
    pub(crate) async fn stop_controller_locked(
        &self,
        id: &str,
        controller: &Arc<dyn IrrigationController>,
        now_epoch: i64,
    ) -> Result<(), ControllerError> {
        let result = controller.stop_all().await;
        match &result {
            Ok(()) => self.controller_stopped(id, now_epoch).await,
            Err(e) => {
                if let Some(wait) = time_to_confirm(e) {
                    self.deadlines_due_by(id, None, now_epoch + wait).await;
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::irrigation_controller::{
        ControllerCaps, ControllerResult, ControllerStatus, RunRecord, ZoneRuntimeStatus,
    };
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// An ESPHome device that is not connected got no command. One that was
    /// told and reported nothing may be open.
    #[test]
    fn an_esphome_command_opened_nothing_only_when_it_was_not_sent() {
        use crate::failure::{Failure, FailureCode};
        let error = |code| ControllerError::transport(Failure::new(code, "test"));
        assert!(!valve_may_have_opened(&error(
            FailureCode::EsphomeDisconnected
        )));
        for code in [
            FailureCode::EsphomeUnconfirmed,
            FailureCode::EsphomeUnanswered,
        ] {
            assert!(valve_may_have_opened(&error(code)), "{code:?}");
        }
    }

    /// A controller that records what it was asked and can be told to
    /// refuse, report per-zone stop or not, and simulate.
    struct Probe {
        id: String,
        runs: Mutex<Vec<(String, u32)>>,
        stops: Mutex<Vec<String>>,
        stop_alls: AtomicUsize,
        fail: bool,
        /// The run command fails with no answer, as after a timeout.
        no_answer: bool,
        /// Answers `stop_all` with an error of its own.
        refuse_stop_all: bool,
        /// Never answers a stop or a status read.
        silent: bool,
        per_zone_stop: bool,
        simulated: bool,
        /// Whole-minute rounding, the way a cloud adapter does it.
        round_to_minutes: bool,
        run_entered: Option<Arc<tokio::sync::Notify>>,
        run_release: Option<Arc<tokio::sync::Notify>>,
        /// The zones it has, when it says.
        zones: &'static [&'static str],
        /// The zone its status says is running. It has no status without one.
        running: Option<&'static str>,
        asked: AtomicUsize,
    }

    impl Probe {
        fn new(id: &str) -> Self {
            Self {
                id: id.into(),
                runs: Mutex::new(Vec::new()),
                stops: Mutex::new(Vec::new()),
                stop_alls: AtomicUsize::new(0),
                fail: false,
                no_answer: false,
                refuse_stop_all: false,
                silent: false,
                per_zone_stop: true,
                simulated: false,
                round_to_minutes: false,
                run_entered: None,
                run_release: None,
                zones: &[],
                running: None,
                asked: AtomicUsize::new(0),
            }
        }

        fn stopped(&self) -> Vec<String> {
            self.stops.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl IrrigationController for Probe {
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
                per_zone_stop: self.per_zone_stop,
                duration_quantum_s: 1,
            }
        }
        fn simulated(&self) -> bool {
            self.simulated
        }
        fn mapped_zone_slugs(&self) -> Vec<String> {
            self.zones.iter().map(|zone| zone.to_string()).collect()
        }
        async fn run_zone(&self, slug: &str, duration_s: u32) -> ControllerResult<RunHandle> {
            if self.fail {
                return Err(ControllerError::Offline);
            }
            if let Some(entered) = &self.run_entered {
                entered.notify_one();
            }
            if let Some(release) = &self.run_release {
                release.notified().await;
            }
            self.runs.lock().unwrap().push((slug.into(), duration_s));
            if self.no_answer {
                return Err(ControllerError::transport(crate::failure::Failure::new(
                    crate::failure::FailureCode::Timeout,
                    "simulated controller request",
                )));
            }
            let planned = if self.round_to_minutes {
                duration_s.div_ceil(60) * 60
            } else {
                duration_s
            };
            Ok(RunHandle {
                controller_id: self.id.clone(),
                zone_slug: slug.into(),
                started_epoch: 1_000,
                planned_duration_s: planned,
                provider_ref: None,
            })
        }
        async fn stop_zone(&self, slug: &str) -> ControllerResult<()> {
            if self.silent {
                std::future::pending::<()>().await;
            }
            if self.fail {
                return Err(ControllerError::Offline);
            }
            self.stops.lock().unwrap().push(slug.into());
            Ok(())
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            if self.silent {
                std::future::pending::<()>().await;
            }
            if self.fail {
                return Err(ControllerError::Offline);
            }
            self.stop_alls.fetch_add(1, Ordering::SeqCst);
            if self.refuse_stop_all {
                return Err(ControllerError::http(500, None, "simulated stop all"));
            }
            Ok(())
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if self.silent {
                std::future::pending::<()>().await;
            }
            let Some(zone) = self.running else {
                return Err(ControllerError::Unsupported("status".into()));
            };
            Ok(ControllerStatus {
                observed_epoch: None,
                reachable: true,
                master_enabled: None,
                water_level_pct: None,
                rain_sensor_tripped: None,
                current_program: None,
                zone_states: vec![ZoneRuntimeStatus {
                    slug: zone.into(),
                    running: true,
                    remaining_s: None,
                    last_run_epoch: None,
                    running_known: true,
                }],
                flow_gpm: None,
                flow_connected: false,
                firmware: None,
            })
        }
        async fn run_history(&self, _since_epoch: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(vec![])
        }
    }

    async fn stores() -> (RunsStore, ActiveRunsStore) {
        let mut c = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut c).unwrap();
        let conn = Arc::new(tokio::sync::Mutex::new(c));
        (RunsStore::new(conn.clone()), ActiveRunsStore::new(conn))
    }

    async fn rows(runs: &RunsStore) -> Vec<crate::persistence::runs::RunRow> {
        runs.window(0, i64::MAX / 2).await.unwrap()
    }

    async fn armed(ar: &ActiveRunsStore) -> Vec<crate::persistence::active_runs::ActiveRun> {
        ar.armed().await.unwrap()
    }

    fn arc(p: Probe) -> Arc<dyn IrrigationController> {
        Arc::new(p)
    }

    fn req<'a>(
        zone: &'a str,
        controller: &'a Arc<dyn IrrigationController>,
        seconds: u32,
        arm: Arm,
    ) -> RunRequest<'a> {
        RunRequest {
            session_id: crate::persistence::watering_commands::new_session_id(),
            zone,
            zone_name: zone,
            controller,
            seconds,
            source: Source::Manual,
            ceiling_s: None,
            arm,
            record_row: true,
            cycle: None,
            push: None,
            now_epoch: 1_000,
        }
    }

    /// The three callers go through `Dispatcher`; none of them talks to the
    /// controller, the run table or the deadline ledger on its own.
    #[test]
    fn every_caller_dispatches_through_this_module() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        for f in [
            "src/api/irrigation.rs",
            "src/api/quick_run.rs",
            "src/scheduler/manual.rs",
            "src/scheduler/smart_morning.rs",
        ] {
            let src = std::fs::read_to_string(root.join(f)).unwrap();
            let code = crate::engine::clock::without_tests(&src);
            for needle in [
                ".run_zone(",
                ".insert_completed(",
                ".arm(",
                ".stop_everything(",
                ".truncate_active",
                ".clear_for_controllers(",
                ".lock_for(",
            ] {
                assert!(
                    !code.contains(needle),
                    "{f} calls {needle} directly; route it through controllers::dispatch"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_manual_run_writes_the_row_and_arms_its_deadline() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        let out = d.run(req("front", &c, 600, Arm::ThisRun)).await;
        let RunOutcome::Dispatched { seconds, .. } = out else {
            panic!("dispatched")
        };
        assert_eq!(seconds, 600);
        let rows = rows(&runs).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, "manual");
        assert_eq!(rows[0].duration_s, Some(600));
        let armed = armed(&ar).await;
        assert_eq!(armed.len(), 1);
        assert_eq!(
            armed[0].off_deadline_epoch,
            1_000 + 600 + effective_run_grace(true),
            "deadline = start + seconds + the per-zone grace"
        );
    }

    #[tokio::test]
    async fn the_deadline_carries_the_device_stop_grace_on_a_cloud_controller() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let mut p = Probe::new("rachio");
        p.per_zone_stop = false;
        let c = arc(p);
        d.run(req("front", &c, 600, Arm::ThisRun)).await;
        let armed = armed(&ar).await;
        assert_eq!(
            armed[0].off_deadline_epoch,
            1_000 + 600 + effective_run_grace(false)
        );
        assert!(effective_run_grace(false) > effective_run_grace(true));
    }

    #[tokio::test]
    async fn arm_before_dispatch_writes_the_projected_deadline_and_keeps_it_on_success() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        let out = d
            .run(req(
                "front",
                &c,
                300,
                Arm::BeforeDispatch {
                    deadline: Some(5_000),
                    disarm_on_failure: true,
                },
            ))
            .await;
        assert!(matches!(out, RunOutcome::Dispatched { .. }));
        let armed = armed(&ar).await;
        assert_eq!(armed.len(), 1);
        assert_eq!(
            armed[0].off_deadline_epoch, 5_000,
            "the caller's projection, not start+seconds"
        );
    }

    #[tokio::test]
    async fn a_failed_first_segment_disarms_but_a_failed_later_one_keeps_the_backstop() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let mut p = Probe::new("os");
        p.fail = true;
        let c = arc(p);
        // Never confirmed: the deadline covers a run that never started.
        let out = d
            .run(req(
                "front",
                &c,
                300,
                Arm::BeforeDispatch {
                    deadline: Some(5_000),
                    disarm_on_failure: true,
                },
            ))
            .await;
        assert!(matches!(out, RunOutcome::Failed { .. }));
        assert!(
            armed(&ar).await.is_empty(),
            "disarmed: no valve was commanded on"
        );
        // An earlier segment confirmed: the backstop must stay.
        let out = d
            .run(req(
                "back",
                &c,
                300,
                Arm::BeforeDispatch {
                    deadline: Some(6_000),
                    disarm_on_failure: false,
                },
            ))
            .await;
        assert!(matches!(out, RunOutcome::Failed { .. }));
        let armed = armed(&ar).await;
        assert_eq!(armed.len(), 1);
        assert_eq!(armed[0].zone_slug, "back");
        assert!(
            rows(&runs).await.is_empty(),
            "no row for a run that never happened"
        );
    }

    /// Two concurrent runs on one zone: the second judges the ceiling only
    /// after the first has written its row, so it is trimmed or refused
    /// instead of both passing against an empty table.
    #[tokio::test]
    async fn concurrent_runs_on_one_zone_judge_the_ceiling_in_turn() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        let mk = || {
            let mut r = req("front", &c, 7_200, Arm::ThisRun);
            r.ceiling_s = Some(4_800);
            r
        };
        let (a, b) = tokio::join!(d.run(mk()), d.run(mk()));
        let dispatched = [&a, &b]
            .iter()
            .filter(|o| matches!(o, RunOutcome::Dispatched { .. }))
            .count();
        let refused = [&a, &b]
            .iter()
            .filter(|o| matches!(o, RunOutcome::Refused(_)))
            .count();
        assert_eq!((dispatched, refused), (1, 1), "{a:?} / {b:?}");
        let live: Vec<u32> = rows(&runs)
            .await
            .iter()
            .filter(|r| r.skip_reason.is_none())
            .filter_map(|r| r.duration_s)
            .collect();
        assert_eq!(live, vec![4_800], "one run, trimmed to the day's remainder");
    }

    /// The outcome says whether the deadline was written, so a caller
    /// that tracks its arms knows which deadline stands. A write that fails
    /// opens no valve, so there is nothing to retry.
    #[tokio::test]
    async fn the_outcome_reports_whether_the_deadline_was_armed() {
        let (runs, ar) = stores().await;
        let with = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let without = Dispatcher::new(ZoneLocks::default(), Some(&runs), None);
        let c = arc(Probe::new("os"));
        let RunOutcome::Dispatched { deadline_armed, .. } =
            with.run(req("a", &c, 60, Arm::ThisRun)).await
        else {
            panic!()
        };
        assert!(deadline_armed);
        let RunOutcome::Dispatched { deadline_armed, .. } =
            without.run(req("b", &c, 60, Arm::ThisRun)).await
        else {
            panic!()
        };
        assert!(!deadline_armed, "no ledger, nothing armed");
        let RunOutcome::Dispatched { deadline_armed, .. } = with
            .run(req(
                "c",
                &c,
                60,
                Arm::BeforeDispatch {
                    deadline: None,
                    disarm_on_failure: true,
                },
            ))
            .await
        else {
            panic!()
        };
        assert!(!deadline_armed, "nothing asked for a write");
    }

    #[tokio::test]
    async fn unavailable_history_never_opens_a_valve_or_arms_a_deadline() {
        let (_, ar) = stores().await;
        let broken = RunsStore::new(Arc::new(tokio::sync::Mutex::new(
            rusqlite::Connection::open_in_memory().unwrap(),
        )));
        let probe = Arc::new(Probe::new("os"));
        let controller: Arc<dyn IrrigationController> = probe.clone();
        for runs in [None, Some(&broken)] {
            let d = Dispatcher::new(ZoneLocks::default(), runs, Some(&ar));
            let mut request = req("front", &controller, 600, Arm::ThisRun);
            request.ceiling_s = Some(7200);
            assert!(matches!(
                d.run(request).await,
                RunOutcome::Failed {
                    error: ControllerError::Held(_),
                    sent: false,
                    deadline_armed: false,
                }
            ));
        }
        assert!(probe.runs.lock().unwrap().is_empty());
        assert!(armed(&ar).await.is_empty());
        // Emergency stop remains available even with unreadable history.
        let d = Dispatcher::new(ZoneLocks::default(), Some(&broken), Some(&ar));
        assert!(d.stop(&controller, "front", 1100).await.is_ok());
        assert_eq!(probe.stops.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn quick_run_cannot_open_a_valve_without_its_durable_deadline() {
        let (runs, _) = stores().await;
        let broken = ActiveRunsStore::new(Arc::new(tokio::sync::Mutex::new(
            rusqlite::Connection::open_in_memory().unwrap(),
        )));
        let locks = ZoneLocks::default();
        let _reservation = locks.manual_session.reserve("quick".into()).unwrap();
        let probe = Arc::new(Probe::new("os"));
        let controller: Arc<dyn IrrigationController> = probe.clone();
        let d = Dispatcher::new(locks, Some(&runs), Some(&broken));
        let mut request = req(
            "front",
            &controller,
            60,
            Arm::BeforeDispatch {
                deadline: Some(1100),
                disarm_on_failure: false,
            },
        );
        request.session_id = "quick".into();
        assert!(matches!(
            d.run(request).await,
            RunOutcome::Failed {
                deadline_armed: false,
                ..
            }
        ));
        assert!(probe.runs.lock().unwrap().is_empty());
    }

    /// Every arm mode: a ledger that takes no write means no open valve.
    #[tokio::test]
    async fn an_unwritable_ledger_refuses_the_run_before_the_valve() {
        let (runs, _) = stores().await;
        let broken = ActiveRunsStore::new(Arc::new(tokio::sync::Mutex::new(
            rusqlite::Connection::open_in_memory().unwrap(),
        )));
        let probe = Arc::new(Probe::new("os"));
        let controller: Arc<dyn IrrigationController> = probe.clone();
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&broken));
        let (push, mut sent) = PushDispatcher::capturing();
        for arm in [
            Arm::ThisRun,
            Arm::BeforeDispatch {
                deadline: Some(5_000),
                disarm_on_failure: true,
            },
        ] {
            let mut request = req("front", &controller, 600, arm);
            request.push = Some(&push);
            let out = d.run(request).await;
            let RunOutcome::Failed {
                error: ControllerError::Held(reason),
                sent: false,
                deadline_armed: false,
            } = &out
            else {
                panic!("{arm:?} opened a valve without a deadline: {out:?}")
            };
            assert!(reason.contains("was not opened"), "{reason}");
            assert!(matches!(
                sent.try_recv(),
                Ok(PushEvent::DispatchFailed { .. })
            ));
        }
        assert!(probe.runs.lock().unwrap().is_empty());
    }

    /// The deadline is on disk while the controller still has the command,
    /// so whatever ends the run here leaves the reaper something to enforce.
    #[tokio::test]
    async fn the_deadline_is_armed_before_the_controller_answers() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let entered = Arc::new(tokio::sync::Notify::new());
        let mut p = Probe::new("os");
        p.run_entered = Some(entered.clone());
        p.run_release = Some(Arc::new(tokio::sync::Notify::new()));
        let c = arc(p);
        tokio::select! {
            _ = d.run(req("front", &c, 600, Arm::ThisRun)) => panic!("never answers"),
            _ = entered.notified() => {}
        }
        let rows = armed(&ar).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].off_deadline_epoch, 1_000 + 600 + 30);
    }

    /// The row follows the controller's answer, never shortens a window the
    /// zone already had, and a refused command puts that window back.
    #[tokio::test]
    async fn the_deadline_follows_the_answer_and_a_refusal_restores_the_ledger() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let mut p = Probe::new("cloud");
        p.round_to_minutes = true;
        let rounds = arc(p);
        d.run(req("front", &rounds, 200, Arm::ThisRun)).await;
        assert_eq!(armed(&ar).await[0].off_deadline_epoch, 1_000 + 240 + 30);

        ar.arm("front".into(), "cloud".into(), 900, 9_000)
            .await
            .unwrap();
        let earlier = armed(&ar).await;
        d.run(req("front", &rounds, 60, Arm::ThisRun)).await;
        assert_eq!(armed(&ar).await, earlier, "the longer window stands");

        let mut p = Probe::new("cloud");
        p.fail = true;
        let refuses = arc(p);
        let out = d.run(req("front", &refuses, 7_200, Arm::ThisRun)).await;
        assert!(matches!(
            out,
            RunOutcome::Failed {
                deadline_armed: false,
                ..
            }
        ));
        assert_eq!(armed(&ar).await, earlier);
        d.run(req("back", &refuses, 600, Arm::ThisRun)).await;
        assert_eq!(armed(&ar).await, earlier, "no row for a valve never opened");
    }

    /// The command went out and nothing came back: the valve may be open, so
    /// the row stays for the reaper.
    #[tokio::test]
    async fn a_command_without_an_answer_keeps_its_deadline() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let mut p = Probe::new("os");
        p.no_answer = true;
        let c = arc(p);
        let out = d.run(req("front", &c, 600, Arm::ThisRun)).await;
        assert!(matches!(
            out,
            RunOutcome::Failed {
                deadline_armed: true,
                ..
            }
        ));
        assert_eq!(armed(&ar).await[0].off_deadline_epoch, 1_000 + 600 + 30);
        assert!(rows(&runs).await.is_empty(), "and no water is credited");
    }

    #[tokio::test]
    async fn the_ceiling_refuses_with_a_row_and_never_touches_the_controller() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        // 20 minutes already ran today against a 20 minute ceiling.
        d.run(req("front", &c, 1_200, Arm::ThisRun)).await;
        let mut r = req("front", &c, 600, Arm::ThisRun);
        r.ceiling_s = Some(1_200);
        r.now_epoch = 2_000;
        let out = d.run(r).await;
        let RunOutcome::Refused(usage) = out else {
            panic!("refused")
        };
        assert_eq!(usage.cap_s, 1_200);
        let rows = rows(&runs).await;
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter().any(|r| r.skip_reason.is_some()),
            "the refusal leaves a skipped row"
        );
    }

    #[tokio::test]
    async fn a_dry_run_controller_labels_its_rows_dry_run_with_the_schedule_id() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let mut p = Probe::new("dry");
        p.simulated = true;
        let c = arc(p);
        let mut r = req("front", &c, 60, Arm::None);
        r.source = Source::ManualSchedule("evening".into());
        d.run(r).await;
        assert_eq!(rows(&runs).await[0].source, "dry_run:evening");
        assert_eq!(Source::SmartMorning.label(true), "dry_run");
        assert_eq!(Source::Manual.label(false), "manual");
    }

    #[tokio::test]
    async fn the_row_and_the_wait_follow_what_the_controller_said_it_would_run() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let mut p = Probe::new("cloud");
        p.round_to_minutes = true;
        let c = arc(p);
        let out = d.run(req("front", &c, 200, Arm::ThisRun)).await;
        let RunOutcome::Dispatched { seconds, .. } = out else {
            panic!()
        };
        assert_eq!(seconds, 240);
        assert_eq!(rows(&runs).await[0].duration_s, Some(240));
    }

    #[tokio::test]
    async fn seconds_are_clamped_to_the_hard_maximum_and_a_floor_of_one() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        d.run(req("a", &c, 0, Arm::None)).await;
        d.run(req("b", &c, u32::MAX, Arm::None)).await;
        let rows = rows(&runs).await;
        let mut planned: Vec<u32> = rows.iter().filter_map(|r| r.duration_s).collect();
        planned.sort();
        assert_eq!(planned, vec![1, RUN_SECONDS_MAX]);
    }

    #[tokio::test]
    async fn no_row_when_a_run_edge_observer_records_this_controller() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        let mut r = req("front", &c, 60, Arm::None);
        r.record_row = false;
        d.run(r).await;
        assert!(rows(&runs).await.is_empty());
    }

    #[tokio::test]
    async fn a_zone_stop_disarms_and_truncates_that_zone_only() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        d.run(req("front", &c, 600, Arm::ThisRun)).await;
        d.run(req("back", &c, 600, Arm::ThisRun)).await;
        let scope = d.stop(&c, "front", 1_100).await.unwrap();
        assert_eq!(scope, StopScope::Zone);
        let armed = armed(&ar).await;
        assert_eq!(armed.len(), 1);
        assert_eq!(armed[0].zone_slug, "back");
        let rows = rows(&runs).await;
        let front = rows.iter().find(|r| r.zone_slug == "front").unwrap();
        let back = rows.iter().find(|r| r.zone_slug == "back").unwrap();
        assert_eq!(front.end_epoch, Some(1_100), "truncated to the real span");
        assert_eq!(
            back.end_epoch,
            Some(1_600),
            "the sibling keeps its planned end"
        );
    }

    #[tokio::test]
    async fn a_device_wide_stop_clears_every_row_on_that_controller_and_no_other() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let mut p = Probe::new("rachio");
        p.per_zone_stop = false;
        let cloud = arc(p);
        let os = arc(Probe::new("os"));
        d.run(req("front", &cloud, 600, Arm::ThisRun)).await;
        d.run(req("back", &cloud, 600, Arm::ThisRun)).await;
        d.run(req("garden", &os, 600, Arm::ThisRun)).await;
        let scope = d.stop(&cloud, "front", 1_100).await.unwrap();
        assert_eq!(scope, StopScope::Device);
        let armed = armed(&ar).await;
        assert_eq!(armed.len(), 1);
        assert_eq!(
            armed[0].zone_slug, "garden",
            "the other controller is untouched"
        );
        let rows = rows(&runs).await;
        for r in &rows {
            let expect = if r.zone_slug == "garden" {
                1_600
            } else {
                1_100
            };
            assert_eq!(r.end_epoch, Some(expect), "{}", r.zone_slug);
        }
    }

    fn change_waits(registry: &ControllerRegistry) {
        let change = crate::controllers::restart::Waiting {
            text: "The zones of a controller change.".into(),
            holds_watering: true,
            needs_restart: false,
        };
        registry.restart_hold().set_controllers(Some(change), 0);
    }

    fn all_of(probes: [&Arc<Probe>; 3]) -> ControllerRegistry {
        let registry = ControllerRegistry::new();
        let all = probes.map(|p| (p.clone() as Arc<dyn IrrigationController>, false));
        registry.set(all.into());
        registry
    }

    /// The zone was opened at the device itself, so no deadline says where, and
    /// the saved settings have moved it to another controller. Only while that
    /// change waits is anybody asked what runs.
    #[tokio::test]
    async fn a_stop_during_a_change_reaches_the_controller_with_the_zone_open() {
        for waits in [false, true] {
            let with = |id, running| {
                Arc::new(Probe {
                    running,
                    ..Probe::new(id)
                })
            };
            let (old, new) = (with("old", Some("front")), with("new", None));
            let other = with("other", Some("back"));
            let registry = all_of([&old, &new, &other]);
            if waits {
                change_waits(&registry);
            }
            let d = Dispatcher::new(registry.zone_locks(), None, None);
            let answers = d.stop_zone(&registry, Some("new"), "front", 1_100).await;
            assert!(answers.iter().all(|(_, answer)| answer.is_ok()));
            assert_eq!(new.stopped(), ["front"]);
            assert_eq!(old.stopped().len(), usize::from(waits));
            assert!(other.stopped().is_empty());
            for probe in [&old, &other] {
                let asked = probe.asked.load(Ordering::SeqCst);
                assert_eq!(asked, usize::from(waits));
            }
        }
    }

    /// The old one says nothing about its valves, and still has the zone. The
    /// new one is not asked for a zone it does not have.
    #[tokio::test]
    async fn a_stop_during_a_change_goes_to_the_controller_that_has_the_zone() {
        let old = Arc::new(Probe {
            zones: &["front"],
            ..Probe::new("old")
        });
        let new = Arc::new(Probe::new("new"));
        let registry = all_of([&old, &new, &Arc::new(Probe::new("other"))]);
        change_waits(&registry);
        let d = Dispatcher::new(registry.zone_locks(), None, None);
        let answers = d.stop_zone(&registry, Some("new"), "front", 1_100).await;
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].0.id(), "old");
        assert_eq!(old.stopped(), ["front"]);
        assert!(new.stopped().is_empty());
    }

    /// The controller the run was sent to does not answer. Its deadline is what
    /// closes the valve later, whatever another controller has said.
    #[tokio::test]
    async fn a_stop_on_another_controller_leaves_the_deadline_of_the_run() {
        let (runs, ar) = stores().await;
        let silent = Arc::new(Probe {
            fail: true,
            ..Probe::new("silent")
        });
        let other = Arc::new(Probe {
            running: Some("front"),
            ..Probe::new("other")
        });
        let registry = all_of([&silent, &other, &Arc::new(Probe::new("third"))]);
        change_waits(&registry);
        let row = ar.arm("front".into(), "silent".into(), 1_000, 1_630);
        row.await.unwrap();
        let d = Dispatcher::new(registry.zone_locks(), Some(&runs), Some(&ar));
        let answers = d.stop_zone(&registry, None, "front", 1_100).await;
        let ok = |(c, answer): &(Arc<dyn IrrigationController>, StopResult)| {
            (c.id().to_string(), answer.is_ok())
        };
        let answers: Vec<(String, bool)> = answers.iter().map(ok).collect();
        let expected = [("silent".into(), false), ("other".into(), true)];
        assert_eq!(answers, expected);
        assert_eq!(armed(&ar).await[0].off_deadline_epoch, 1_630);
    }

    #[tokio::test]
    async fn a_failed_stop_leaves_the_books_alone() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let c = arc(Probe::new("os"));
        d.run(req("front", &c, 600, Arm::ThisRun)).await;
        let mut p = Probe::new("os");
        p.fail = true;
        let down = arc(p);
        assert!(d.stop(&down, "front", 1_100).await.is_err());
        assert_eq!(armed(&ar).await.len(), 1, "the backstop stays armed");
        assert_eq!(rows(&runs).await[0].end_epoch, Some(1_600));
    }

    #[tokio::test]
    async fn stop_all_clears_only_the_controllers_that_confirmed() {
        let (runs, ar) = stores().await;
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        let registry = ControllerRegistry::new();
        let ok = arc(Probe::new("ok"));
        let mut p = Probe::new("down");
        p.fail = true;
        let down = arc(p);
        registry.set(vec![(ok.clone(), true), (down.clone(), false)]);
        d.run(req("a", &ok, 600, Arm::ThisRun)).await;
        ar.arm("b".into(), "down".into(), 1_000, 1_700)
            .await
            .unwrap();
        let report = d.stop_all(&registry, 1_100).await;
        assert!(report.confirmed.contains(&"ok".to_string()));
        let armed = armed(&ar).await;
        assert!(armed.iter().all(|r| r.controller_id != "ok"));
    }

    #[tokio::test]
    async fn stop_waits_for_the_inflight_command_and_its_deadline_before_closing() {
        for stop_all in [false, true] {
            let (runs, active) = stores().await;
            let entered = Arc::new(tokio::sync::Notify::new());
            let release = Arc::new(tokio::sync::Notify::new());
            let mut probe = Probe::new("controller");
            probe.run_entered = Some(entered.clone());
            probe.run_release = Some(release.clone());
            let probe = Arc::new(probe);
            let controller: Arc<dyn IrrigationController> = probe.clone();
            let registry = ControllerRegistry::new();
            registry.set(vec![(controller.clone(), true)]);
            let dispatcher = Dispatcher::new(registry.zone_locks(), Some(&runs), Some(&active));
            let stopping = async {
                entered.notified().await;
                let stop = async {
                    if stop_all {
                        dispatcher.stop_all(&registry, 1_100).await;
                    } else {
                        dispatcher.stop(&controller, "front", 1_100).await.unwrap();
                    }
                };
                tokio::pin!(stop);
                assert!(futures::poll!(stop.as_mut()).is_pending());
                assert!(
                    probe.stops.lock().unwrap().is_empty(),
                    "stop cannot overtake run acknowledgement"
                );
                assert_eq!(probe.stop_alls.load(Ordering::SeqCst), 0);
                release.notify_one();
                stop.await;
            };
            let (outcome, ()) = tokio::join!(
                dispatcher.run(req("front", &controller, 600, Arm::ThisRun)),
                stopping,
            );
            assert!(matches!(outcome, RunOutcome::Dispatched { .. }));
            assert!(
                armed(&active).await.is_empty(),
                "no delayed run may re-arm after stop"
            );
            let recorded = rows(&runs).await;
            assert_eq!(recorded[0].end_epoch, Some(1_100));
            assert!(recorded[0]
                .note
                .as_deref()
                .unwrap()
                .contains("Stopped early"));
        }
    }

    /// The rule per controller: one that never answers holds up neither a
    /// Stop on another controller, with the reaper busy on it, nor the other
    /// half of a Stop All.
    #[tokio::test]
    async fn a_silent_controller_delays_no_other_controllers_stop() {
        use std::time::Duration;
        let (runs, ar) = stores().await;
        let mut p = Probe::new("a_silent");
        p.silent = true;
        let silent = arc(p);
        let probe = Arc::new(Probe::new("b_ok"));
        let ok: Arc<dyn IrrigationController> = probe.clone();
        let registry = ControllerRegistry::new();
        registry.set(vec![(silent, true), (ok.clone(), false)]);
        let d = Dispatcher::new(registry.zone_locks(), Some(&runs), Some(&ar));
        d.run(req("lawn", &ok, 600, Arm::ThisRun)).await;
        ar.arm("beds".into(), "a_silent".into(), 0, 100)
            .await
            .unwrap();

        let stop = async {
            // Let the reaper get as far as the silent controller.
            tokio::time::sleep(Duration::from_millis(100)).await;
            tokio::time::timeout(Duration::from_secs(2), d.stop(&ok, "lawn", 1_100)).await
        };
        tokio::select! {
            _ = crate::controllers::reaper::reap_once(&ar, &registry, 200) => {
                panic!("the silent controller never answers")
            }
            stopped = stop => {
                assert_eq!(stopped.expect("not held up").unwrap(), StopScope::Zone);
            }
        }

        d.run(req("lawn", &ok, 600, Arm::ThisRun)).await;
        let lawn_closed = async {
            while probe.stop_alls.load(Ordering::SeqCst) == 0 || armed(&ar).await.len() > 1 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            _ = d.stop_all(&registry, 1_200) => panic!("the silent controller never answers"),
            closed = tokio::time::timeout(Duration::from_secs(2), lawn_closed) => {
                closed.expect("the other controller stops at once, books and all");
            }
        }
        assert_eq!(armed(&ar).await[0].zone_slug, "beds", "its backstop holds");
    }

    /// A run on a controller that owes its startup stop asks for that stop
    /// first, so no later retry can cut the run short.
    #[tokio::test]
    async fn an_owed_stop_is_paid_before_the_next_run() {
        let (runs, ar) = stores().await;
        let probe = Arc::new(Probe::new("mq"));
        let c: Arc<dyn IrrigationController> = probe.clone();
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        ar.owe_stop("mq", 900);
        let out = d.run(req("front", &c, 600, Arm::ThisRun)).await;
        assert!(matches!(out, RunOutcome::Dispatched { .. }), "{out:?}");
        assert_eq!(probe.stop_alls.load(Ordering::SeqCst), 1);
        assert!(ar.owed_stops().is_empty());
        assert_eq!(armed(&ar).await.len(), 1, "the new run keeps its row");

        // Out of reach: nothing opens, and the stop stays owed.
        let mut p = Probe::new("mq");
        p.fail = true;
        let down = arc(p);
        ar.owe_stop("mq", 1_000);
        let out = d.run(req("back", &down, 600, Arm::ThisRun)).await;
        assert!(matches!(out, RunOutcome::Failed { sent: false, .. }));
        assert_eq!(ar.owed_stops().len(), 1);
    }

    /// The deadline of a morning's cycles comes forward when the rest of them
    /// waits, and the one of a run by hand since then does not.
    #[tokio::test]
    async fn the_deadline_of_cycles_that_wait_comes_forward() {
        let (runs, ar) = stores().await;
        let c = arc(Probe::new("os"));
        let d = Dispatcher::new(ZoneLocks::default(), Some(&runs), Some(&ar));
        for zone in ["front", "back"] {
            let arm = ar.arm(zone.into(), "os".into(), 1_000, 9_000);
            arm.await.unwrap();
        }
        let by_hand = ar.arm("back".into(), "os".into(), 2_000, 9_500);
        by_hand.await.unwrap();
        for zone in ["front", "back"] {
            d.cycles_wait(&c, zone, 9_000, 2_000).await;
        }
        let until = async |zone: &str| {
            let row = ar.armed_for(zone).await.unwrap().unwrap();
            row.off_deadline_epoch
        };
        assert_eq!(until("front").await, 2_000 + effective_run_grace(true));
        assert_eq!(until("back").await, 9_500);
    }

    /// A controller that waters but refuses Stop All keeps watering, and the
    /// stop it owes does not come back in the middle of that run.
    #[tokio::test]
    async fn an_owed_stop_the_controller_refuses_waits_for_the_run_to_end() {
        let (runs, ar) = stores().await;
        let mut p = Probe::new("ha");
        p.refuse_stop_all = true;
        let probe = Arc::new(p);
        let c: Arc<dyn IrrigationController> = probe.clone();
        let registry = ControllerRegistry::new();
        registry.set(vec![(c.clone(), true)]);
        let d = Dispatcher::new(registry.zone_locks(), Some(&runs), Some(&ar));
        ar.owe_stop("ha", 900);
        let out = d.run(req("front", &c, 600, Arm::ThisRun)).await;
        assert!(matches!(out, RunOutcome::Dispatched { .. }), "{out:?}");
        assert_eq!(probe.stop_alls.load(Ordering::SeqCst), 1);
        crate::controllers::reaper::reap_once(&ar, &registry, 1_300).await;
        assert_eq!(probe.stop_alls.load(Ordering::SeqCst), 1, "mid-run");
        crate::controllers::reaper::reap_once(&ar, &registry, 1_630).await;
        assert_eq!(probe.stop_alls.load(Ordering::SeqCst), 2, "run over");
        assert_eq!(ar.owed_stops().len(), 1, "still owed");
    }

    #[tokio::test]
    async fn pending_restart_refuses_run_but_still_allows_stop() {
        let (runs, active) = stores().await;
        let locks = ZoneLocks::default();
        locks
            .restart_hold()
            .latch(vec!["controller configuration changed".into()]);
        let dispatcher = Dispatcher::new(locks, Some(&runs), Some(&active));
        let controller = arc(Probe::new("controller"));
        let result = dispatcher
            .run(req("front", &controller, 600, Arm::ThisRun))
            .await;
        assert!(matches!(
            result,
            RunOutcome::Failed {
                error: ControllerError::Held(_),
                ..
            }
        ));
        assert!(rows(&runs).await.is_empty());
        assert!(armed(&active).await.is_empty());
        assert_eq!(
            dispatcher.stop(&controller, "front", 1_100).await.unwrap(),
            StopScope::Zone
        );
    }

    /// What waits for a restart and concerns no valve holds no run.
    #[tokio::test]
    async fn a_waiting_change_that_holds_no_watering_lets_a_run_through() {
        let (runs, active) = stores().await;
        let locks = ZoneLocks::default();
        let hold = locks.restart_hold();
        let dispatcher = Dispatcher::new(locks, Some(&runs), Some(&active));
        let controller = arc(Probe::new("controller"));
        let waiting = |holds_watering| crate::controllers::restart::Waiting {
            text: "The settings for AI explanations changed.".into(),
            holds_watering,
            needs_restart: true,
        };
        hold.set_waiting(vec![waiting(false)]);
        let ran = dispatcher
            .run(req("front", &controller, 600, Arm::ThisRun))
            .await;
        assert!(matches!(ran, RunOutcome::Dispatched { .. }), "{ran:?}");
        hold.set_waiting(vec![waiting(false), waiting(true)]);
        let held = dispatcher
            .run(req("back", &controller, 600, Arm::ThisRun))
            .await;
        assert!(matches!(held, RunOutcome::Failed { .. }), "{held:?}");
        hold.set_waiting(Vec::new());
        let ran = dispatcher
            .run(req("back", &controller, 600, Arm::ThisRun))
            .await;
        assert!(matches!(ran, RunOutcome::Dispatched { .. }), "{ran:?}");
    }
}
