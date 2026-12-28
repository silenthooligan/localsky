//! What a start in the middle of a morning still owes. The saved plan says
//! which segments waited, ran and were done. The checks of the morning are
//! asked again, and what may still run takes the same walk as the rest.
//!
//! In doubt the yard gets less: a run nobody recorded counts as watered in
//! full, and nothing is carried past the hours of the morning.

use super::*;
use crate::controllers::ceiling::{admit, refusal_reason, Admission};
use crate::controllers::reaper::RESTART_UNKNOWN_DURATION_REASON;
use crate::history::rollup::{union_intervals, RunSegment};
use crate::model::{IrrigationSnapshot, ZoneState};
use crate::persistence::runs::RunRow;
use crate::run_history::read_back;

/// How long a plan waits after a start for weather and probe readings that the
/// first rounds may not have yet.
const READINGS_WAIT_S: u64 = 15 * 60;
/// How long it waits for the record of a controller that keeps its own.
const RECORD_WAIT_S: u64 = 5 * 60;
/// A shorter rest of a segment is not worth opening the valve again.
const MIN_REST_S: u32 = 60;
/// How far the recorded window of a run may lie from the commanded one: two
/// looks at the controller after it, and what a slow answer takes before it.
const LATE_S: i64 = 120;
const EARLY_S: i64 = 30;

pub(super) const HOURS_OVER: &str =
    "The morning's watering was not finished: its hours were over before the rest could run.";
const RESTARTED_HOURS_OVER: &str = "LocalSky restarted during the morning's watering, and its \
     hours were over before the rest could run.";
const RESUMED: &str =
    "LocalSky restarted during the morning's watering and went on with what was still owed.";
const NOTHING_RESUMED: &str = "LocalSky restarted during the morning's watering. The zones still \
     waiting got no more water; History says why.";
const RESUMED_AFTER_HOLD: &str = "The morning's watering waited for saved settings and then went \
     on with what was still owed.";
const NOTHING_AFTER_HOLD: &str = "The morning's watering waited for saved settings. The zones \
     still waiting got no more water; History says why.";
/// In place of the startup stop's mark that a zone cannot be watered today.
const PLAN_KNOWS: &str = "LocalSky restarted during the morning's watering. The saved plan says \
     what this zone still gets.";
const COUNTED_IN_FULL: &str =
    "LocalSky restarted while this ran. No record says for how long, so it counts as watered in full.";
const HAD_ENOUGH: &str = "This zone already had its water for this morning.";
const LONGEST_RUN: &str =
    "This zone already had as much water as its longest run or a restriction allows now.";
const TOO_SHORT: &str = "What was left for this zone is too short to open its valve again.";
const NEEDS_NONE: &str = "By the latest readings this zone needs no water.";
const NO_CONTROLLER: &str =
    "No controller is running (none is configured, or all are switched off).";

/// What a start finds of the morning.
pub(super) enum Owed {
    /// Today has no plan.
    NoPlan,
    /// It cannot be decided yet. Ask again with the next tick.
    NotYet,
    /// The rest was walked as far as it goes. These zones wait for their
    /// controller to confirm the startup stop: ask again with the next tick.
    Waits(Vec<String>),
    /// Settings were saved during the walk. The plan goes on with the first tick
    /// after they are in use.
    Held,
    /// The plan is finished or closed, or its rest was just walked.
    Settled,
}

impl Owed {
    /// After a walk that left these zones waiting for the startup stop.
    pub(super) fn after_walk(waiting: Vec<String>) -> Self {
        if waiting.is_empty() {
            Self::Settled
        } else {
            Self::Waits(waiting)
        }
    }
}

pub(super) struct Resume<'a> {
    pub snap: &'a IrrigationSnapshot,
    pub controllers: &'a ControllerRegistry,
    pub runs: &'a RunsStore,
    pub active_runs: Option<&'a ActiveRunsStore>,
    pub push: Option<&'a PushDispatcher>,
    pub zone_controller: &'a HashMap<String, String>,
    pub max_duration_s: &'a HashMap<String, u32>,
    pub today: NaiveDate,
    pub now_utc: chrono::DateTime<Utc>,
    /// For how long this process has run, and the stops it knew before.
    pub up_s: u64,
    pub stops: u64,
    /// This process walked the plan already. Only these zones are still asked
    /// for: their controller had not confirmed the startup stop.
    pub waiting: Option<&'a [String]>,
    /// The plan waited for saved settings, not for a start.
    pub after_hold: bool,
    pub clock: &'a Clock,
}

/// What a zone with waiting segments still gets.
enum Rest<'a> {
    Water {
        zone: WalkZone<'a>,
        /// The run of each waiting segment, in the order of the plan, and why
        /// one of them is zero.
        runs_s: Vec<u32>,
        short: &'static str,
    },
    Held(String),
    /// Its controller still owes the startup stop. The zone goes on waiting.
    Waits,
    /// The history or the controller could not be asked.
    Unknown,
}

impl<'a> Resume<'a> {
    pub(super) async fn run(self) -> Owed {
        let store = self.runs.morning_plans();
        let day = self.today.to_string();
        let now = self.now_utc.timestamp();
        let plans = match store.up_to(&day).await {
            Ok(plans) => plans,
            Err(error) => {
                warn!(%error, "smart morning: the saved plan could not be read; retrying");
                return Owed::NotYet;
            }
        };
        let (mut todays, earlier): (Vec<_>, Vec<_>) =
            plans.into_iter().partition(|p| p.date_local == day);
        for plan in &earlier {
            if !close(self.runs, plan, hours_over(plan), plan.finish_epoch).await {
                return Owed::NotYet;
            }
        }
        let Some(mut plan) = todays.pop() else {
            return Owed::NoPlan;
        };
        if plan.state != PlanState::Open {
            // A stop closed it before this round. History names its zones.
            if dispatch_gate::stop_requested_since(self.stops) {
                let by_stop = |s: &Segment| s.reason.as_deref() == Some(STOPPED_REASON);
                tell(self.runs, &plan, by_stop, STOPPED_REASON, now).await;
            }
            return Owed::Settled;
        }
        // The plan knows a later time than this clock: it is not right yet.
        let started = plan.segments.iter().filter_map(|s| s.started_epoch);
        if now + LATE_S < started.fold(plan.created_epoch, i64::max) {
            return Owed::NotYet;
        }

        let (own, mark) = (session(self.today, ""), RESTART_UNKNOWN_DURATION_REASON);
        let marks = store.explain_restart_marks(&plan, &own, mark, PLAN_KNOWS);
        if let Err(error) = marks.await {
            // Then they stay, and hold their zones.
            warn!(%error, "smart morning: the restart marks could not be compared with the plan");
        }
        let rows = match self.runs.window(plan.created_epoch, now + 1).await {
            Ok(rows) => rows,
            Err(error) => {
                warn!(%error, "smart morning: the runs of this morning could not be read; retrying");
                return Owed::NotYet;
            }
        };
        if !self.settle_running(&store, &mut plan, &rows).await {
            return Owed::NotYet;
        }
        let saved = Saved {
            day,
            store: Some(store),
        };
        if !plan.segments.iter().any(waits) {
            saved.finish().await;
            return Owed::Settled;
        }

        if dispatch_gate::stop_requested_since(self.stops) {
            return self.close(&plan, STOPPED_REASON).await;
        }
        let latest = plan.finish_epoch + CATCH_UP_GRACE_S;
        if now > latest {
            let held = self.after_hold.then_some(HELD_MORNING_REASON);
            return self
                .close(&plan, held.unwrap_or_else(|| hours_over(&plan)))
                .await;
        }
        let hold = self.controllers.restart_hold();
        if !hold.lets_water(self.snap, now) {
            return Owed::NotYet;
        }
        if !snapshot_is_fresh(self.snap.last_refresh_epoch, now) || self.snap.zones.is_empty() {
            return Owed::NotYet;
        }
        if let Some(answer) = self.held_yard(&plan).await {
            return answer;
        }

        let mut slugs: Vec<&str> = Vec::new();
        for s in plan.segments.iter().filter(|s| waits(s)) {
            let asked = self.waiting.is_none_or(|z| z.contains(&s.zone_slug));
            if asked && !slugs.contains(&s.zone_slug.as_str()) {
                slugs.push(&s.zone_slug);
            }
        }
        let mut rests = Vec::new();
        for slug in slugs {
            match self.rest_of(&plan, slug, &rows).await {
                Rest::Unknown => return Owed::NotYet,
                rest => rests.push((slug, rest)),
            }
        }
        // Everything is known. What gets no more water is written down first.
        let started = plan.segments.iter().any(|s| s.started_epoch.is_some());
        let still = rests.iter().filter(|(_, r)| matches!(r, Rest::Waits));
        let mut waits_for_stop: Vec<String> = still.map(|(zone, _)| zone.to_string()).collect();
        let (mut zones, mut steps) = (Vec::new(), Vec::new());
        for (slug, rest) in rests {
            let of_zone = move |s: &&Segment| waits(s) && s.zone_slug == slug;
            let waiting = || plan.segments.iter().filter(of_zone);
            let (reason, runs_s) = match &rest {
                Rest::Water { runs_s, short, .. } => (*short, runs_s.clone()),
                Rest::Held(reason) => (reason.as_str(), vec![0; waiting().count()]),
                Rest::Waits | Rest::Unknown => continue,
            };
            for (s, run_s) in waiting().zip(runs_s) {
                if run_s > 0 {
                    steps.push(WalkStep {
                        zone_idx: zones.len(),
                        seq: s.seq,
                        run_s,
                        soak_s: s.soak_s,
                        cycle_index: s.cycle_index,
                        cycle_count: s.cycle_count,
                        delivered_s: s.delivered_s,
                    });
                    continue;
                }
                let reason = reason.to_string();
                if !saved.record(s.seq, Change::GivenUp { reason }).await {
                    return Owed::NotYet;
                }
            }
            match rest {
                Rest::Water { zone, .. } => zones.push(zone),
                _ => {
                    info!(
                        zone = slug,
                        reason, "smart morning: no more water this morning"
                    );
                    add_row(self.runs, waiting(), reason, now).await;
                }
            }
        }
        let note = match (steps.is_empty(), self.after_hold) {
            (true, false) => NOTHING_RESUMED,
            (true, true) => NOTHING_AFTER_HOLD,
            (false, false) => RESUMED,
            (false, true) => RESUMED_AFTER_HOLD,
        };
        // The first walk of this start wrote it already.
        if self.waiting.is_none() {
            if let Err(error) = self.runs.morning_plans().note(&saved.day, note).await {
                warn!(%error, "smart morning: the note about the restart could not be saved");
            }
        }
        if steps.is_empty() {
            saved.finish().await;
            return Owed::after_walk(waits_for_stop);
        }
        steps.sort_by_key(|s| s.seq);
        let total_s: u64 = steps.iter().map(|s| u64::from(s.run_s)).sum();
        info!(
            zones = zones.len(),
            segments = steps.len(),
            total_s,
            after_hold = self.after_hold,
            "smart morning: going on with the saved plan"
        );
        let walked = walk(Walk {
            controllers: self.controllers,
            runs: Some(self.runs),
            active_runs: self.active_runs,
            push: self.push,
            today: self.today,
            now_utc: self.now_utc,
            run_push_reason: format!(
                "Catch-up run: {}, {} min total",
                crate::voice::counted(zones.len(), "zone"),
                (total_s as f64 / 60.0).round() as u32
            ),
            zones,
            steps,
            saved,
            cycle_start_epoch: self.stops,
            announced: started,
            over_in_s: Some((latest - now) as u64),
            clock: self.clock,
        })
        .await;
        let Some(unsent) = walked else {
            return Owed::Held;
        };
        waits_for_stop.extend(unsent);
        Owed::after_walk(waits_for_stop)
    }

    /// Decide what the segments had that ran when LocalSky stopped. False: a
    /// record may still come, or the answer could not be saved.
    async fn settle_running(
        &self,
        store: &MorningPlanStore,
        plan: &mut MorningPlan,
        rows: &[RunRow],
    ) -> bool {
        let early = self.up_s < RECORD_WAIT_S;
        let running = plan
            .segments
            .iter_mut()
            .filter(|s| s.state == SegmentState::Running);
        for s in running {
            let ran_s = recorded_s(rows, &session(self.today, &s.zone_slug), s);
            let keeps_record = || {
                let controller = self.controllers.get(&s.controller_id);
                controller.is_some_and(|c| c.supports().history_query && !c.simulated())
            };
            if ran_s.is_none() && early && keeps_record() {
                return false;
            }
            let had_s = ran_s.map_or(s.run_s, |ran_s| s.run_s.min(s.delivered_s + ran_s));
            let change = if s.run_s - had_s < MIN_REST_S {
                s.state = SegmentState::Done;
                Change::Done {
                    delivered_s: had_s,
                    reason: ran_s.is_none().then(|| COUNTED_IN_FULL.to_string()),
                }
            } else {
                s.state = SegmentState::Waiting;
                Change::Waiting {
                    delivered_s: had_s,
                    reason: None,
                }
            };
            s.delivered_s = had_s;
            if let Err(error) = store.record(&plan.date_local, s.seq, change).await {
                warn!(%error, "smart morning: the saved plan could not be updated; retrying");
                return false;
            }
        }
        true
    }

    /// The hold of the whole yard, asked again. None: something may still run.
    async fn held_yard(&self, plan: &MorningPlan) -> Option<Owed> {
        let check = &self.snap.skip_check;
        let waiting = |z: &&ZoneState| {
            let mut segments = plan.segments.iter();
            segments.any(|s| waits(s) && s.zone_slug == z.slug)
        };
        let zones = || self.snap.zones.iter().filter(waiting);
        // Right after a start a reading can be missing that comes in a moment.
        let early = self.up_s < READINGS_WAIT_S;
        let unread =
            |code: &str| early && matches!(code, "live_data" | "soil_probe" | "planning_forecast");
        let mut verdicts = zones().filter_map(|z| zone_skip_verdict(self.snap, z));
        if verdicts.any(|v| unread(&v.reason_code)) {
            return Some(Owed::NotYet);
        }
        if !check.will_skip {
            return None;
        }
        // Saved settings that are not in use yet hold the yard until they are.
        if check.reason_code == "restart_required" || unread(&check.reason_code) {
            return Some(Owed::NotYet);
        }
        if zones().any(|z| zone_exempt_from_yard_skip(self.snap, z).is_some()) {
            return None;
        }
        let why = match (self.waiting, self.after_hold) {
            (Some(_), _) => None,
            (None, true) => Some("The morning's watering waited for saved settings"),
            (None, false) => Some("LocalSky restarted during the morning's watering"),
        };
        let reason = why.map_or(check.reason.clone(), |why| {
            format!("{why} and did not go on. {}", check.reason)
        });
        Some(self.close(plan, reason.trim_end()).await)
    }

    /// What this zone still gets, by the checks a new morning asks of it.
    async fn rest_of(&self, plan: &MorningPlan, slug: &str, rows: &[RunRow]) -> Rest<'a> {
        let now = self.now_utc.timestamp();
        let Some(zone) = self.snap.zones.iter().find(|z| z.slug == slug) else {
            return Rest::Held("This zone is no longer in the settings.".into());
        };
        let held_by_restart = |r: &RunRow| r.zone_slug == slug && restart_duration_hold(r);
        if let Some(row) = rows.iter().find(|r| held_by_restart(r)) {
            return Rest::Held(row.skip_reason.clone().unwrap_or_default());
        }
        let check = &self.snap.skip_check;
        if check.will_skip && zone_exempt_from_yard_skip(self.snap, zone).is_none() {
            let own = zone_verdict(self.snap, zone).filter(|v| v.verdict == "skip");
            let reason = own.map_or(&check.reason, |v| &v.reason);
            return Rest::Held(reason.clone());
        }
        if let Some(v) = zone_skip_verdict(self.snap, zone) {
            return Rest::Held(v.reason.clone());
        }
        let own_schedule = zone.smart_suppressed.as_ref();
        if own_schedule.is_some_and(|s| s.active_today) {
            return Rest::Held("This zone's own schedule waters it today.".into());
        }
        let of_zone = move |s: &&Segment| s.zone_slug == slug;
        let segments = || plan.segments.iter().filter(of_zone);
        // A zone that had some of its water may well need nothing more by the
        // new count; one that had none is asked like on any other morning.
        let started = segments().any(|s| s.started_epoch.is_some());
        if !started && zone.planned_run_seconds == 0 {
            return Rest::Held(NEEDS_NONE.into());
        }
        let bound = self
            .zone_controller
            .get(crate::engine::ZoneSlug::new(slug).as_str());
        let controller = self.controllers.for_zone(bound.map(String::as_str));
        let Some(controller) = controller.or_else(|| self.controllers.default()) else {
            return Rest::Held(NO_CONTROLLER.into());
        };
        // It did not answer the walk before this. The valve check asks it for
        // that stop until it does.
        if self.waiting.is_some() && owes_stop(self.active_runs, controller.id()) {
            return Rest::Waits;
        }
        if already_running(zone) && still_running(&controller, slug).await {
            return Rest::Held("This zone was already open when the watering went on.".into());
        }

        let planned_s: u32 = segments().map(|s| s.run_s).sum();
        let had_s = segments().map(|s| s.delivered_s).sum::<u32>()
            + water_beside(plan, rows, &session(self.today, slug), slug, now);
        let owed_s = planned_s.saturating_sub(had_s);
        if owed_s == 0 {
            return Rest::Held(HAD_ENOUGH.into());
        }
        // The longest run as it is set now, with the minutes of a restriction:
        // the readings carry the same number a new morning is cut to.
        let longest_s = zone.math.as_ref().map_or(0, |m| m.max_duration_seconds);
        let allowed_s = match longest_s {
            0 => owed_s,
            longest_s => owed_s.min(longest_s.saturating_sub(had_s)),
        };
        if allowed_s == 0 {
            return Rest::Held(LONGEST_RUN.into());
        }
        let cap_s = daily_cap_s(self.max_duration_s, slug);
        let mut left_s = match admit(Some(self.runs), slug, cap_s, allowed_s, now).await {
            Admission::Allow(s) => s,
            Admission::Refuse(usage) => return Rest::Held(refusal_reason(usage)),
            Admission::Unavailable => return Rest::Unknown,
        };
        let quantum_s = controller.supports().duration_quantum_s.max(1);
        let mut runs_s = Vec::new();
        for s in segments().filter(|s| waits(s)) {
            // Down to what the controller takes, never up: the plan is the most
            // it gets. A short run is worth the valve only as it was planned.
            let part_s = s.left_s().min(left_s) / quantum_s * quantum_s;
            let run_s = if part_s == s.run_s || part_s >= MIN_REST_S {
                part_s
            } else {
                0
            };
            left_s -= run_s;
            runs_s.push(run_s);
        }
        let cut = allowed_s < owed_s;
        if runs_s.iter().all(|s| *s == 0) {
            return Rest::Held(if cut { LONGEST_RUN } else { TOO_SHORT }.into());
        }
        // The soak after its last run goes on where the restart found it. The
        // rest of an interrupted run belongs to the same cycle.
        let mut ready_in_s = 0;
        let mut next_runs = runs_s.iter();
        for s in segments() {
            if waits(s) && next_runs.next().is_some_and(|run_s| *run_s > 0) {
                if s.delivered_s > 0 {
                    ready_in_s = 0;
                }
                break;
            }
            if let Some(end) = s.end_epoch {
                ready_in_s = end.min(now) + i64::from(s.soak_s) - now;
            }
        }
        Rest::Water {
            zone: WalkZone {
                zone,
                controller,
                planned_s,
                ready_in_s: ready_in_s.max(0) as u64,
            },
            runs_s,
            short: if cut { LONGEST_RUN } else { HAD_ENOUGH },
        }
    }

    async fn close(&self, plan: &MorningPlan, reason: &str) -> Owed {
        if close(self.runs, plan, reason, self.now_utc.timestamp()).await {
            Owed::Settled
        } else {
            Owed::NotYet
        }
    }
}

fn waits(s: &Segment) -> bool {
    s.state == SegmentState::Waiting
}

/// The controller refused this segment. It has a row that says so.
fn refused(s: &Segment) -> bool {
    waits(s) && s.reason.is_some()
}

/// Why the rest of a plan is left out when its hours are over. A refused zone
/// keeps a plan open without any restart.
pub(super) fn hours_over(plan: &MorningPlan) -> &'static str {
    let zone_refused = |slug: &str| {
        let mut segments = plan.segments.iter();
        segments.any(|s| refused(s) && s.zone_slug == slug)
    };
    let cut_short = |s: &Segment| s.is_open() && !zone_refused(&s.zone_slug);
    if plan.segments.iter().any(cut_short) {
        RESTARTED_HOURS_OVER
    } else {
        HOURS_OVER
    }
}

/// End the plan of `day` with what still waits, from inside its walk.
pub(super) async fn close_rest(runs: &RunsStore, day: &str, reason: &str, at: i64) {
    match runs.morning_plans().up_to(day).await {
        Ok(plans) => {
            for plan in plans.iter().filter(|p| p.date_local == day) {
                close(runs, plan, reason, at).await;
            }
        }
        Err(error) => warn!(%error, "smart morning: the saved plan could not be read to close it"),
    }
}

/// End a plan before all of it ran, with a History row for each zone that was
/// still waiting. False when the plan could not be closed.
async fn close(runs: &RunsStore, plan: &MorningPlan, reason: &str, at: i64) -> bool {
    warn!(day = %plan.date_local, reason, "smart morning: closing the plan before all of it ran");
    if let Err(error) = runs.morning_plans().close(&plan.date_local, reason).await {
        warn!(%error, "smart morning: the saved plan could not be closed; retrying");
        return false;
    }
    tell(runs, plan, waits, reason, at).await;
    true
}

/// A History row for each zone with segments the plan left out.
async fn tell(
    runs: &RunsStore,
    plan: &MorningPlan,
    left_out: impl Fn(&Segment) -> bool,
    reason: &str,
    at: i64,
) {
    let mut told: Vec<&str> = Vec::new();
    for s in plan.segments.iter().filter(|s| left_out(s)) {
        if told.contains(&s.zone_slug.as_str()) {
            continue;
        }
        told.push(&s.zone_slug);
        let zone = plan.segments.iter().filter(|z| z.zone_slug == s.zone_slug);
        if !zone.clone().any(refused) {
            add_row(runs, zone.filter(|z| left_out(z)), reason, at).await;
        }
    }
}

/// One History row for the segments of a zone that get no more water.
async fn add_row<'s>(
    runs: &RunsStore,
    segments: impl Iterator<Item = &'s Segment>,
    reason: &str,
    at: i64,
) {
    let segments: Vec<&Segment> = segments.collect();
    let Some(first) = segments.first() else {
        return;
    };
    let left_s = segments.iter().map(|s| s.left_s()).sum();
    // History takes one row for a zone and a second, and the startup stop may
    // have written its mark in this one.
    let row = held_row(&first.zone_slug, &first.controller_id, left_s, at + 1);
    if let Err(error) = runs.insert_skipped(row, reason.to_string()).await {
        warn!(zone = %first.zone_slug, %error, "smart morning: the row for an unfinished zone could not be saved");
    }
}

/// How long the run's own records say the last command of a segment ran: the
/// dispatcher's row, which the startup stop cuts at its own moment, or what the
/// controller's record gave. None: they do not say.
fn recorded_s(rows: &[RunRow], session: &str, s: &Segment) -> Option<u32> {
    let started = s.started_epoch?;
    rows.iter()
        .filter(|r| r.zone_slug == s.zone_slug)
        .filter(|r| {
            let own = r.source == "smart_morning" && r.session_id.as_deref() == Some(session);
            let ended = matches!(r.status.as_str(), "completed" | "aborted");
            (own || r.source == read_back::SOURCE) && ended
        })
        .filter(|r| (started - EARLY_S..=started + LATE_S).contains(&r.start_epoch))
        .filter_map(|r| Some(r.end_epoch? - r.start_epoch.min(started)))
        .filter_map(|ran_s| u32::try_from(ran_s).ok())
        .max()
}

/// Seconds this zone was watered since the plan was made that the plan does not
/// count: a run by hand, another schedule. The rows of its own runs, and what an
/// observer saw of them, are the plan's.
fn water_beside(plan: &MorningPlan, rows: &[RunRow], session: &str, slug: &str, now: i64) -> u32 {
    let own: Vec<RunSegment> = plan
        .segments
        .iter()
        .filter(|s| s.zone_slug == slug)
        .filter_map(|s| {
            let start = s.started_epoch?;
            Some(RunSegment {
                session_id: None,
                start_epoch: start,
                end_epoch: s.end_epoch?.min(start + i64::from(s.delivered_s)),
            })
        })
        .collect();
    let seen_of_own = |r: &RunRow| {
        let observed = r.source == "ha_refresher" || r.source == read_back::SOURCE;
        let within = |o: &RunSegment| {
            r.start_epoch >= o.start_epoch - EARLY_S
                && r.end_epoch.is_some_and(|end| end <= o.end_epoch + LATE_S)
        };
        observed && own.iter().any(within)
    };
    let others: Vec<RunRow> = rows
        .iter()
        .filter(|r| r.session_id.as_deref() != Some(session) && !seen_of_own(r))
        .cloned()
        .collect();
    let open_s = |segments: &[RunSegment]| -> i64 {
        let intervals = union_intervals(segments);
        intervals.iter().map(|i| i.valve_open_s).sum()
    };
    let mut all = valve_windows(&others, slug, now);
    all.extend(own.iter().cloned());
    u32::try_from(open_s(&all) - open_s(&own)).unwrap_or(u32::MAX)
}
