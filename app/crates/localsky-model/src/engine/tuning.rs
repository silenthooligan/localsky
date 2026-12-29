// Results-based tuning: pure rules that read a window of outcomes (runs,
// probe readings, rain observations, live clamp state) and emit at most
// one plain-language recommendation per zone, plus one install-wide
// forecast-skip scorecard. skip_rules.rs style: typed inputs in, typed
// outcomes out, no I/O, no async, deterministic strings. The thin
// assembly layer that gathers inputs from the stores lives in
// src/tuning.rs; the serde wire types live in crate::history::types so
// the WASM client can deserialize the report (engine is ssr-only).
//
// Contracts the checks honor:
//   * Probe % is a RELATIVE calibration scale (soil_forecast.rs KNOWN
//     LIMITATION #4b): the drift check compares SLOPES only, never
//     absolute levels.
//   * Honest unknowns: every check that lacks data reports its specific
//     insufficiency; counts stay null until they are real.
//   * One knob per recommendation; ranking is cap > drift > backout >
//     interval, and the backout check is only consulted when the drift
//     check did not flag the zone in the same report.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde_json::{json, Value};

use crate::config::schema::{GrassSpecies, SoilTexture};
use crate::engine::soil_catalog;
use crate::engine::species_catalog;
use crate::history::types::{
    TuningCompanionField, TuningRecommendation, TuningScorecard, ZoneTuning,
};
use crate::measure::{Depth, RainRate, Said, Text};
use crate::say;
use crate::voice::counted;

/// Report window bounds (days). The API clamps ?days into this range.
pub const MIN_WINDOW_DAYS: u32 = 7;
pub const MAX_WINDOW_DAYS: u32 = 30;
pub const DEFAULT_WINDOW_DAYS: u32 = 14;

/// Scorecard thresholds. WET/SIG mirror `assess_day` in
/// persistence::verdict_history (a test there pins the equality) so the
/// tuning scorecard and the accuracy scoreboard can never disagree on
/// what counts as rain.
/// Re-exported: the tuning report scores against the same definition
/// of a wet day the engine gates on.
pub use crate::engine::WET_DAY_IN as WET_IN;
pub const SIG_IN: f64 = 0.10;
/// A local day with at least this much observed rain breaks a dry stretch
/// and disqualifies a backout event.
pub const RAIN_DAY_IN: f64 = 0.02;
/// The scorecard reads its own fixed window: rain-family skips are sparse
/// and a 7-day report window would rarely reach the minimum sample.
pub const SCORECARD_WINDOW_DAYS: u32 = 30;
/// Scored rain-skip days required before the scorecard states a tally.
pub const SCORECARD_MIN_SCORED: u32 = 3;

// Same-morning clustering + the watering-evidence filter live in
// crate::history::rollup (compiled for BOTH server and WASM client so
// the history surfaces reduce minutes exactly the way the balance
// credits them); re-exported here so engine callers keep one path.
pub use crate::history::rollup::{
    applied_in_window, cluster_events, is_watering_evidence, is_watering_row, IrrigationEvent,
    RunSegment, WindowedApplied,
};

/// Drift check gates.
pub const DRIFT_MIN_STRETCH_S: i64 = 48 * 3600;
pub const DRIFT_MIN_STRETCHES: usize = 2;
pub const DRIFT_MIN_READINGS: usize = 8;
pub const DRIFT_RATIO_HIGH: f64 = 1.6;
pub const DRIFT_RATIO_LOW: f64 = 0.6;

/// Backout check gates.
pub const BACKOUT_SETTLE_MIN_S: i64 = 45 * 60;
pub const BACKOUT_SETTLE_MAX_S: i64 = 3 * 3600;
pub const BACKOUT_MIN_EVENTS: usize = 3;
pub const BACKOUT_TOLERANCE: f64 = 0.30;

/// Interval plausibility bounds (days). Catches gross mis-config only.
pub const INTERVAL_MIN_DAYS: f64 = 1.5;
pub const INTERVAL_MAX_DAYS: f64 = 21.0;

/// Cap check: run days in the window required before "chronically" applies.
pub const CAP_MIN_RUN_DAYS: u32 = 3;

/// Outcome of one check for one zone.
#[derive(Debug, Clone, PartialEq)]
pub enum CheckOutcome {
    /// The check fired and produced an actionable recommendation.
    Recommend(Box<TuningRecommendation>),
    /// The check could not be evaluated; the line states exactly why.
    Insufficient(Text),
    /// The check evaluated cleanly and found nothing to flag.
    Pass,
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

/// Stable content id for a recommendation: FNV-1a 64 over
/// (zone, field, suggested value). Apply regenerates the recommendation
/// server-side and compares ids, so a stale Apply (config or data moved
/// underneath the open page) is refused instead of writing a value the
/// evidence no longer supports.
pub fn recommendation_id(slug: &str, field: &str, suggested: &Value) -> String {
    let canon = format!("{slug}|{field}|{suggested}");
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in canon.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Median of a set of samples. `None` when empty. Shared by the drift
/// and backout checks and by the assembly's probe-scale cross-check so
/// every consumer summarizes the same way.
pub fn median_of(mut samples: Vec<f64>) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    samples.sort_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal));
    let n = samples.len();
    Some(if n % 2 == 1 {
        samples[n / 2]
    } else {
        (samples[n / 2 - 1] + samples[n / 2]) / 2.0
    })
}

/// How closely the drift and backout ratios must agree (max/min) for the
/// probe-scale cross-check to suspect the probe rather than the config.
pub const CROSSCHECK_AGREEMENT: f64 = 1.25;

/// Probe-scale cross-check: a pure probe scale error (the sensor's 0 to
/// 100% spanning more or less water than the configured bucket) inflates
/// the drift ratio (measured/modeled drying) and the backout ratio
/// (median derived rate / configured rate) by the SAME factor in the
/// SAME direction. When both ratios exist, sit on the same side of 1.0,
/// and agree within `CROSSCHECK_AGREEMENT`, the probe's calibration is
/// the likelier single cause and neither check should recommend a config
/// write. Returns the shared insufficiency line in that case.
pub fn probe_scale_crosscheck(
    drift_ratio: Option<f64>,
    backout_ratio: Option<f64>,
) -> Option<Text> {
    let (c, d) = (drift_ratio?, backout_ratio?);
    if !(c.is_finite() && d.is_finite() && c > 0.0 && d > 0.0) {
        return None;
    }
    let same_direction = (c > 1.0 && d > 1.0) || (c < 1.0 && d < 1.0);
    if !same_direction {
        return None;
    }
    let agreement = (c / d).max(d / c);
    if agreement > CROSSCHECK_AGREEMENT {
        return None;
    }
    let factor = (c + d) / 2.0;
    Some(say!(
        "Probe calibration suspected: drying and delivery both read about {:.1}x off \
         in the same direction, which a probe scale error alone produces. Calibrate the \
         probe before applying texture or rate changes.",
        factor
    ))
}

/// Least-squares slope of a time series in value-units per DAY. `None`
/// when fewer than 2 readings or all readings share one epoch.
pub fn slope_per_day(readings: &[(i64, f64)]) -> Option<f64> {
    if readings.len() < 2 {
        return None;
    }
    let n = readings.len() as f64;
    let t0 = readings[0].0;
    let mean_t: f64 = readings.iter().map(|(e, _)| (*e - t0) as f64).sum::<f64>() / n;
    let mean_v: f64 = readings.iter().map(|(_, v)| *v).sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (e, v) in readings {
        let dt = (*e - t0) as f64 - mean_t;
        num += dt * (*v - mean_v);
        den += dt * dt;
    }
    if den <= 0.0 {
        return None;
    }
    Some(num / den * 86_400.0)
}

/// Maximal sub-intervals of `[window_start, window_end)` not covered by
/// any `busy` interval, at least `min_len_s` long. `busy` holds both
/// irrigation-event intervals (padded by the caller so post-run settle
/// time never reads as drying) and wet-day intervals.
pub fn dry_stretches(
    window_start: i64,
    window_end: i64,
    busy: &[(i64, i64)],
    min_len_s: i64,
) -> Vec<(i64, i64)> {
    let mut spans: Vec<(i64, i64)> = busy
        .iter()
        .copied()
        .filter(|(a, b)| *b > window_start && *a < window_end)
        .map(|(a, b)| (a.max(window_start), b.min(window_end)))
        .collect();
    spans.sort();
    let mut out = Vec::new();
    let mut cursor = window_start;
    for (a, b) in spans {
        if a > cursor && a - cursor >= min_len_s {
            out.push((cursor, a));
        }
        cursor = cursor.max(b);
    }
    if window_end > cursor && window_end - cursor >= min_len_s {
        out.push((cursor, window_end));
    }
    out
}

/// Resolve the zone's root depth and MAD in the SAME override order
/// `water_balance::summarize` uses: explicit override, else the species
/// default.
pub fn resolve_root_mad(
    species: GrassSpecies,
    root_depth_mm_override: Option<f64>,
    mad_pct_override: Option<f64>,
) -> (f64, f64) {
    let profile = species_catalog::lookup(species);
    (
        root_depth_mm_override.unwrap_or(profile.root_depth_mm),
        mad_pct_override.unwrap_or(profile.mad_pct),
    )
}

/// USDA texture ladder in the config enum's order, for one-step moves.
pub const TEXTURE_ORDER: [SoilTexture; 7] = [
    SoilTexture::Sand,
    SoilTexture::LoamySand,
    SoilTexture::SandyLoam,
    SoilTexture::Loam,
    SoilTexture::SiltLoam,
    SoilTexture::ClayLoam,
    SoilTexture::Clay,
];

fn aw_per_mm(t: SoilTexture) -> f64 {
    let p = soil_catalog::lookup(t);
    p.field_capacity - p.wilting_point
}

/// The ADJACENT texture (one ladder step) whose available water moves in
/// the wanted direction. When both neighbors qualify (the ladder's AW is
/// not monotone around loam), the smaller AW move wins so the suggestion
/// stays a one-step correction. `None` when neither neighbor moves AW
/// the right way.
pub fn adjacent_texture_toward(current: SoilTexture, want_higher_aw: bool) -> Option<SoilTexture> {
    let idx = TEXTURE_ORDER.iter().position(|t| *t == current)?;
    let cur_aw = aw_per_mm(current);
    let mut best: Option<(f64, SoilTexture)> = None;
    for cand_idx in [idx.checked_sub(1), idx.checked_add(1)] {
        let Some(ci) = cand_idx else { continue };
        let Some(t) = TEXTURE_ORDER.get(ci) else {
            continue;
        };
        let aw = aw_per_mm(*t);
        let qualifies = if want_higher_aw {
            aw > cur_aw
        } else {
            aw < cur_aw
        };
        if !qualifies {
            continue;
        }
        let dist = (aw - cur_aw).abs();
        if best.map(|(d, _)| dist < d).unwrap_or(true) {
            best = Some((dist, *t));
        }
    }
    best.map(|(_, t)| t)
}

/// serde snake_case slug for a texture, matching the config wire format.
pub fn texture_slug(t: SoilTexture) -> &'static str {
    match t {
        SoilTexture::Sand => "sand",
        SoilTexture::LoamySand => "loamy_sand",
        SoilTexture::SandyLoam => "sandy_loam",
        SoilTexture::Loam => "loam",
        SoilTexture::SiltLoam => "silt_loam",
        SoilTexture::ClayLoam => "clay_loam",
        SoilTexture::Clay => "clay",
    }
}

fn texture_label(t: SoilTexture) -> &'static str {
    match t {
        SoilTexture::Sand => "sand",
        SoilTexture::LoamySand => "loamy sand",
        SoilTexture::SandyLoam => "sandy loam",
        SoilTexture::Loam => "loam",
        SoilTexture::SiltLoam => "silt loam",
        SoilTexture::ClayLoam => "clay loam",
        SoilTexture::Clay => "clay",
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

// ---------------------------------------------------------------------
// Check A: cap-clamped runs
// ---------------------------------------------------------------------

/// Inputs for the cap-clamp check. Live clamp state comes from the
/// current snapshot (v1 contract: current config's clamp state plus run
/// frequency over the window).
///
/// The two clamp signals stay separate because their evidence differs:
/// `session_capped` is the weekly allocator's per-session slice over the
/// cap, `deficit_cap_binding` is a ONE-SHOT soil-deficit refill over it.
/// Since the cap became real per-zone config (max_run_minutes), raising it
/// is the PRIMARY remedy for both; the sessions/budget knobs are the
/// session-capped fallback when the raise is blocked by the ceiling or the
/// dispatch window.
///
/// The assembly feeds exactly one arm per zone by governing model: a
/// weekly-governed row feeds `session_capped`, a soil-governed row feeds
/// `deficit_cap_binding` from `SoilZonePlan.session_capped` (the cap
/// shorted the refill) with the uncapped refill seconds beside it.
#[derive(Debug, Clone, Default)]
pub struct CapClampInputs {
    /// WaterBudget.session_capped on a WEEKLY-governed row: the
    /// allocator's per-session seconds exceed the cap. The assembly
    /// passes false for soil-governed zones, whose row flag means the
    /// deficit arm below.
    pub session_capped: bool,
    /// The one-shot soil-deficit refill exceeds the cap. Produced for
    /// soil-governed zones from the soil plan's session_capped flag;
    /// sessions/budget knobs never shape this refill, so the raise is
    /// the whole remedy chain.
    pub deficit_cap_binding: bool,
    /// The allocator's desired seconds per WEEKLY session before the cap
    /// (WaterBudget.seconds_per_session). Only meaningful alongside
    /// `session_capped`; never the one-shot deficit refill.
    pub desired_seconds: Option<u32>,
    /// The one-shot refill seconds (uncapped) when `deficit_cap_binding`;
    /// sizes the deficit-path raise.
    pub deficit_refill_seconds: Option<u32>,
    /// The EFFECTIVE cap that clamps it (snapshot math value, already
    /// restriction-tightened when a restriction is active).
    pub max_duration_s: Option<u32>,
    /// The RAW configured ZoneConfig.max_run_minutes (null when unset =
    /// the 60 minute default). Feeds the recommendation's current_value
    /// and the already-configured guard.
    pub configured_max_run_minutes: Option<u32>,
    /// Whether the morning sequence still fits the dispatch window with
    /// this zone's run raised to the needed length. Computed by the
    /// assembly from the live snapshot + policy; None when any input is
    /// missing (the recommendation proceeds and the window line is
    /// omitted from evidence).
    pub raised_fits_window: Option<bool>,
    /// True when the EFFECTIVE cap is tighter than the configured zone
    /// limit, i.e. an active watering restriction is the clamp (the
    /// assembly compares math.max_duration_seconds against the
    /// configured minutes). Raising the zone limit cannot unclamp
    /// anything then, and reshaping sessions or budget around a
    /// transient regulatory cap would persist a change sized to a
    /// temporary limit, so both cap arms pause with an informational
    /// line instead of recommending.
    pub restriction_clamped: bool,
    /// Distinct local days with completed watering in the window.
    pub run_days: u32,
    /// Effective sessions per week (config value or agronomic default).
    pub sessions_per_week: u32,
    /// Raw configured values (null on the wire when unset).
    pub configured_sessions: Option<u32>,
    pub configured_weekly_budget_in: Option<f64>,
    /// Effective weekly budget (inches) and the delivery rate, for the
    /// budget fallback when sessions cannot go higher. Delivery is GROSS
    /// (no capture or heat factor), in lockstep with the balance's
    /// session sizing.
    pub weekly_budget_in: f64,
    pub throughput_mm_hr: f64,
    /// The operator's EXPLICIT weekly target is clamping delivery on a
    /// soil-governed zone this tick (the row's `soil_ceiling_binding`).
    /// Inferred targets never set it (they never cap), so the ceiling
    /// arm stays silent for them by construction. The assembly passes
    /// false for weekly-governed zones.
    pub ceiling_binding: bool,
    /// The soil model's gross weekly demand estimate (inches): mean
    /// daily crop ET x 7 / capture efficiency. Sizes the ceiling arm's
    /// suggested target; None emits the raise-or-clear guidance with no
    /// number (suggested_value null).
    pub soil_weekly_demand_in: Option<f64>,
    /// Replayed depletion and root-zone capacity (mm) for the ceiling
    /// arm's evidence; absent when the row carries no bucket.
    pub soil_depletion_mm: Option<f64>,
    pub soil_taw_mm: Option<f64>,
}

/// Ceiling on a recommended per-zone run limit (minutes); matches the
/// validator's `zone_max_run_minutes_range` band.
pub const MAX_RUN_MINUTES_CEILING: u32 = 360;

/// The raise the cap check suggests for a needed run: whole minutes,
/// rounded UP to the next 5-minute step.
fn suggested_cap_minutes(needed_seconds: u32) -> u32 {
    needed_seconds.div_ceil(60).div_ceil(5) * 5
}

/// Outcome of sizing a run-limit raise for a needed run length.
enum CapRaise {
    Recommend(Box<TuningRecommendation>),
    /// The configured limit already covers the needed run: the effective
    /// clamp is a restriction cap, or a just-applied raise the snapshot
    /// has not caught up with. Nothing to recommend either way.
    Covered,
    /// An active watering restriction is the effective clamp; run-length
    /// suggestions pause (informational line) while it is in effect.
    RestrictionPaused,
    /// The raise cannot be recommended: the suggestion would exceed the
    /// ceiling, or the longer morning no longer fits the dispatch window.
    Blocked,
}

/// The informational line both cap arms emit while a watering
/// restriction is the effective clamp. A raise would be a no-op until
/// the restriction lifts (and would then silently go live), and a
/// sessions/budget reshape would be sized to a temporary regulatory
/// limit; neither is a recommendation worth persisting.
fn restriction_paused_line(max_dur_s: u32) -> CheckOutcome {
    let cap_min = (max_dur_s as f64 / 60.0).round();
    CheckOutcome::Insufficient(say!(
        "An active watering restriction caps runs at {:.0} minutes; run-length \
         suggestions are paused while it is in effect.",
        cap_min
    ))
}

/// Size a max_run_minutes raise that fits `needed_seconds`, honoring the
/// ceiling, the dispatch-window fit, and the already-configured guard.
fn evaluate_cap_raise(
    slug: &str,
    inp: &CapClampInputs,
    needed_seconds: u32,
    headline: impl FnOnce(u32) -> Text,
    mut evidence: Vec<Text>,
) -> CapRaise {
    let suggested_min = suggested_cap_minutes(needed_seconds);
    // Covered first: a just-applied raise the snapshot has not caught up
    // with must read Pass, never a restriction line it does not have.
    if inp
        .configured_max_run_minutes
        .unwrap_or(crate::config::schema::DEFAULT_MAX_RUN_MINUTES)
        >= suggested_min
    {
        return CapRaise::Covered;
    }
    if inp.restriction_clamped {
        return CapRaise::RestrictionPaused;
    }
    if suggested_min > MAX_RUN_MINUTES_CEILING || inp.raised_fits_window == Some(false) {
        return CapRaise::Blocked;
    }
    if inp.raised_fits_window == Some(true) {
        evidence.push(
            "The longer morning still finishes before sunrise inside the dispatch window.".into(),
        );
    }
    let suggested = json!(suggested_min);
    let id = recommendation_id(slug, "max_run_minutes", &suggested);
    let recommendation = TuningRecommendation {
        id,
        field: "max_run_minutes".to_string(),
        current_value: inp
            .configured_max_run_minutes
            .map(|v| json!(v))
            .unwrap_or(Value::Null),
        suggested_value: suggested,
        confidence: "medium".to_string(),
        ..Default::default()
    };
    CapRaise::Recommend(recommendation.saying(headline(suggested_min), evidence))
}

pub fn check_cap_clamped(slug: &str, inp: &CapClampInputs) -> CheckOutcome {
    if inp.run_days == 0 {
        return CheckOutcome::Insufficient(
            "No completed runs in this window yet, so the cap check has nothing to measure.".into(),
        );
    }
    if inp.run_days < CAP_MIN_RUN_DAYS {
        return CheckOutcome::Pass;
    }
    // The ceiling arm, checked first: when the operator's explicit
    // weekly target is what clamps a soil-governed zone's delivery, the
    // target is the binding knob and raising the run limit fixes
    // nothing. Only an explicit target ever sets `ceiling_binding`
    // (inferred targets never cap), and the CAP_MIN_RUN_DAYS gate above
    // keeps a one-off clamp from firing this: the zone has watered on
    // enough days in the window for the starvation to be a pattern.
    if inp.ceiling_binding {
        let suggested_in = inp
            .soil_weekly_demand_in
            .map(round1)
            .filter(|v| *v > 0.0)
            // A demand estimate at or under the configured target could
            // not lift the ceiling; fall to the raise-or-clear guidance.
            .filter(|v| {
                inp.configured_weekly_budget_in
                    .map(|cur| *v > cur)
                    .unwrap_or(true)
            });
        let suggested = suggested_in.map(|v| json!(v)).unwrap_or(Value::Null);
        let id = recommendation_id(slug, "weekly_budget_in", &suggested);
        let mut evidence: Vec<Text> = vec![
            "The weekly target acts as a delivery ceiling under the soil model, \
             and it clamped this zone's refill."
                .into(),
            say!(
                "Watered on {} in this window.",
                counted(inp.run_days, "day")
            ),
        ];
        if let (Some(dep), Some(taw)) = (inp.soil_depletion_mm, inp.soil_taw_mm) {
            evidence.push(say!(
                "Depletion sits at {} of {} root-zone capacity while the \
                 ceiling binds.",
                Depth::mm(dep).tenths_mm().bare(),
                Depth::mm(taw).tenths_mm()
            ));
        }
        let headline = match suggested_in {
            Some(v) => {
                let weekly = Depth::inches(v).tenths().spelled();
                evidence.push(say!(
                    "The soil model's demand estimate is {} per week gross.",
                    weekly
                ));
                say!(
                    "Raise this zone's weekly target to {} (or clear it) so \
                     the soil model can refill the deficit; the target is capping delivery.",
                    weekly
                )
            }
            None => "Raise or clear this zone's weekly target so the soil model \
                     can refill the deficit; the target is capping delivery."
                .into(),
        };
        let recommendation = TuningRecommendation {
            id,
            field: "weekly_budget_in".to_string(),
            current_value: inp
                .configured_weekly_budget_in
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
            suggested_value: suggested,
            confidence: "medium".to_string(),
            ..Default::default()
        };
        return CheckOutcome::Recommend(recommendation.saying(headline, evidence));
    }
    if !inp.session_capped {
        // A one-shot deficit refill over the cap: the run limit is the
        // only knob that shapes it (sessions/budget never feed the
        // deficit chain), and since the limit is real config the check
        // recommends raising it. The ceiling and the dispatch window
        // still gate the raise; when either blocks it, the informational
        // line names the situation as before.
        if inp.deficit_cap_binding {
            let deficit_line = || {
                CheckOutcome::Insufficient(
                    "The one-shot soil-deficit refill this zone wants exceeds its per-run \
                     duration cap, so runs are being trimmed; raising the maximum run duration \
                     is the change that would fit it. Session count and weekly budget do not \
                     shape this refill."
                        .into(),
                )
            };
            let (Some(needed), Some(max_dur)) = (inp.deficit_refill_seconds, inp.max_duration_s)
            else {
                return deficit_line();
            };
            if max_dur == 0 || needed <= max_dur {
                return CheckOutcome::Pass;
            }
            let needed_min = (needed as f64 / 60.0).round();
            let cap_min = (max_dur as f64 / 60.0).round();
            let evidence = vec![
                say!(
                    "The soil-deficit refill wants {:.0} min in one run; the \
                     {:.0} min cap trims it.",
                    needed_min,
                    cap_min
                ),
                say!(
                    "Watered on {} in this window.",
                    counted(inp.run_days, "day")
                ),
            ];
            return match evaluate_cap_raise(
                slug,
                inp,
                needed,
                |m| {
                    say!(
                        "Raise this zone's run limit to {} minutes so the soil-deficit \
                         refill fits in one run.",
                        m
                    )
                },
                evidence,
            ) {
                CapRaise::Recommend(rec) => CheckOutcome::Recommend(rec),
                CapRaise::Covered => CheckOutcome::Pass,
                CapRaise::RestrictionPaused => restriction_paused_line(max_dur),
                CapRaise::Blocked => deficit_line(),
            };
        }
        return CheckOutcome::Pass;
    }
    let (Some(desired), Some(max_dur)) = (inp.desired_seconds, inp.max_duration_s) else {
        return CheckOutcome::Insufficient(
            "The cap is binding but the planned-duration math is not available this refresh."
                .into(),
        );
    };
    if max_dur == 0 || desired <= max_dur {
        return CheckOutcome::Pass;
    }
    let sessions = inp.sessions_per_week.max(1);
    let weekly_desired_s = desired as u64 * sessions as u64;
    let sessions_needed = weekly_desired_s.div_ceil(max_dur as u64) as u32;
    let desired_min = (desired as f64 / 60.0).round();
    let cap_min = (max_dur as f64 / 60.0).round();
    let mut evidence = vec![
        say!(
            "The model wants {:.0} min per session; the {:.0} min cap trims \
             every one of them.",
            desired_min,
            cap_min
        ),
        say!(
            "Watered on {} in this window, each session at the cap.",
            counted(inp.run_days, "day")
        ),
    ];
    // PRIMARY: raise the run limit so each session delivers in full. The
    // sessions split below is the fallback when the raise is blocked by
    // the ceiling or the dispatch window.
    match evaluate_cap_raise(
        slug,
        inp,
        desired,
        |m| {
            say!(
                "Raise this zone's run limit to {} minutes so each session delivers its \
                 full water.",
                m
            )
        },
        evidence.clone(),
    ) {
        CapRaise::Recommend(rec) => return CheckOutcome::Recommend(rec),
        // The configured limit already covers the session: the effective
        // clamp is a restriction cap or a not-yet-refreshed snapshot, and
        // neither is a reason to reshape the week.
        CapRaise::Covered => return CheckOutcome::Pass,
        // An active restriction is the clamp: the sessions split and the
        // budget alignment below would BOTH be sized to the transient
        // regulatory cap, so the whole remedy chain pauses.
        CapRaise::RestrictionPaused => return restriction_paused_line(max_dur),
        CapRaise::Blocked => {}
    }
    if sessions_needed > sessions && sessions_needed <= 7 {
        evidence.push(say!(
            "{} sessions per week would fit the same weekly water under the cap \
             (currently {}).",
            sessions_needed,
            sessions
        ));
        let suggested = json!(sessions_needed);
        let id = recommendation_id(slug, "sessions_per_week", &suggested);
        let headline = say!(
            "Split the weekly water across {} sessions so the \
             {:.0} min cap stops shorting this zone.",
            sessions_needed,
            cap_min
        );
        let recommendation = TuningRecommendation {
            id,
            field: "sessions_per_week".to_string(),
            current_value: inp
                .configured_sessions
                .map(|v| json!(v))
                .unwrap_or(Value::Null),
            suggested_value: suggested,
            confidence: "medium".to_string(),
            ..Default::default()
        };
        return CheckOutcome::Recommend(recommendation.saying(headline, evidence));
    }
    // Sessions cannot go higher (7/week is daily). The honest remaining move
    // is aligning the weekly budget with what the system can deliver: raising
    // it can never unclamp a capped session.
    if inp.throughput_mm_hr <= 0.0 || inp.weekly_budget_in <= 0.0 {
        return CheckOutcome::Insufficient(
            "The cap is binding but the zone's delivery rate is not configured, so no budget \
             suggestion can be made."
                .into(),
        );
    }
    // GROSS delivery, in lockstep with the balance's session sizing: 7
    // capped sessions at the zone's throughput, no capture or heat
    // factor (the weekly target is gross, homeowner semantics).
    let deliverable_week_mm = 7.0 * (max_dur as f64 / 3600.0) * inp.throughput_mm_hr;
    let deliverable_week_in = round1(crate::units::mm_to_in(deliverable_week_mm));
    if deliverable_week_in <= 0.0 || deliverable_week_in >= inp.weekly_budget_in {
        return CheckOutcome::Pass;
    }
    let deliverable = Depth::inches(deliverable_week_in).tenths().spelled();
    evidence.push(say!(
        "Even 7 capped sessions deliver at most {} per week; the \
         current target is {}.",
        deliverable,
        Depth::inches(inp.weekly_budget_in).tenths().spelled()
    ));
    let suggested = json!(deliverable_week_in);
    let id = recommendation_id(slug, "weekly_budget_in", &suggested);
    let headline = say!(
        "Set the weekly target to {}, the most this zone \
         can deliver under its duration cap.",
        deliverable
    );
    let recommendation = TuningRecommendation {
        id,
        field: "weekly_budget_in".to_string(),
        current_value: inp
            .configured_weekly_budget_in
            .map(|v| json!(v))
            .unwrap_or(Value::Null),
        suggested_value: suggested,
        confidence: "medium".to_string(),
        ..Default::default()
    };
    CheckOutcome::Recommend(recommendation.saying(headline, evidence))
}

// ---------------------------------------------------------------------
// Check B: implausible configured interval
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct IntervalInputs {
    pub species: GrassSpecies,
    pub soil_texture: SoilTexture,
    pub root_depth_mm_override: Option<f64>,
    pub mad_pct_override: Option<f64>,
    /// Mean daily crop ET over the FORWARD forecast window (mm/day).
    /// None = no forecast data to estimate demand.
    pub mean_daily_etc_mm: Option<f64>,
}

/// Theoretical watering interval: readily available water / daily demand.
pub fn expected_interval_days(inp: &IntervalInputs) -> Option<f64> {
    let etc = inp.mean_daily_etc_mm?;
    if etc <= 0.0 {
        return None;
    }
    let (root, mad) = resolve_root_mad(
        inp.species,
        inp.root_depth_mm_override,
        inp.mad_pct_override,
    );
    let raw = soil_catalog::raw_mm(inp.soil_texture, root, mad);
    if raw <= 0.0 {
        return None;
    }
    Some(raw / etc)
}

pub fn check_interval(slug: &str, inp: &IntervalInputs) -> CheckOutcome {
    let Some(interval) = expected_interval_days(inp) else {
        return CheckOutcome::Insufficient(
            "No forecast-based water demand is available yet, so the configured bucket cannot \
             be sanity checked."
                .into(),
        );
    };
    if (INTERVAL_MIN_DAYS..=INTERVAL_MAX_DAYS).contains(&interval) {
        return CheckOutcome::Pass;
    }
    let too_small = interval < INTERVAL_MIN_DAYS;
    let profile = species_catalog::lookup(inp.species);
    let evidence_interval = say!(
        "With the current soil settings this zone's water bucket lasts about {:.1} \
         days of demand; a plausible setup lands between {} and \
         {} days.",
        interval,
        INTERVAL_MIN_DAYS,
        INTERVAL_MAX_DAYS
    );
    // Prefer restoring a root-depth override that pushes the bucket in the
    // implausible direction; otherwise take one texture step.
    if let Some(root) = inp.root_depth_mm_override {
        let default_root = profile.root_depth_mm;
        let override_explains = if too_small {
            root < default_root
        } else {
            root > default_root
        };
        if override_explains {
            let suggested = Value::Null;
            let id = recommendation_id(slug, "root_depth_mm", &suggested);
            let headline = say!(
                "Restore the species-default root depth ({}); the \
                 {} override makes the water bucket implausibly {}.",
                Depth::mm(default_root).whole_mm(),
                Depth::mm(root).whole_mm(),
                if too_small { "small" } else { "large" }
            );
            let evidence = vec![evidence_interval, root_depth_line(root, default_root)];
            let recommendation = TuningRecommendation {
                id,
                field: "root_depth_mm".to_string(),
                current_value: json!(root),
                suggested_value: suggested,
                confidence: "medium".to_string(),
                ..Default::default()
            };
            return CheckOutcome::Recommend(recommendation.saying(headline, evidence));
        }
    }
    if too_small {
        // A small bucket with no explaining override is not a misconfig:
        // the driest textures legitimately sit below any fixed floor
        // (sand at default turf roots computes about 0.9 days in summer),
        // and the engine tops such zones up daily just fine. Suggesting a
        // wetter texture here taught owners of sandy yards to misstate
        // their soil, and texture now sets how much storm rain credits
        // the weekly balance, so that lie has a real cost. A texture that
        // is wrong in the dry direction shows up as storms not counting,
        // which the owner can see; it needs no guess from this check.
        return CheckOutcome::Pass;
    }
    let Some(next) = adjacent_texture_toward(inp.soil_texture, too_small) else {
        // No one-step texture move can fix the bucket size; gross-misconfig
        // catching only, so stay quiet rather than suggest a knob that
        // cannot help.
        return CheckOutcome::Pass;
    };
    let suggested = json!(texture_slug(next));
    let id = recommendation_id(slug, "soil_texture", &suggested);
    let headline = say!(
        "Try {} instead of {}; the configured soil holds an implausibly {} amount of \
         water for this zone's demand.",
        texture_label(next),
        texture_label(inp.soil_texture),
        if too_small { "small" } else { "large" }
    );
    let recommendation = TuningRecommendation {
        id,
        field: "soil_texture".to_string(),
        current_value: json!(texture_slug(inp.soil_texture)),
        suggested_value: suggested,
        confidence: "medium".to_string(),
        ..Default::default()
    };
    CheckOutcome::Recommend(recommendation.saying(headline, vec![evidence_interval]))
}

fn root_depth_line(root_mm: f64, default_mm: f64) -> Text {
    say!(
        "Root depth override {} vs the species default {}.",
        Depth::mm(root_mm).whole_mm(),
        Depth::mm(default_mm).whole_mm()
    )
}

// ---------------------------------------------------------------------
// Check C: probe-vs-model drying drift
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct DriftInputs<'a> {
    /// Valid probe readings (0 < value <= 100), ascending by epoch.
    pub readings: &'a [(i64, f64)],
    /// Pre-computed dry stretches (>= 48h, no irrigation, no rain days).
    pub stretches: &'a [(i64, i64)],
    /// Modeled drying slope = mean_daily_etc / TAW * 100 (percent of
    /// bucket per day). None = no forecast demand available.
    pub modeled_slope_pct_per_day: Option<f64>,
    pub soil_texture: SoilTexture,
    pub species: GrassSpecies,
    pub root_depth_mm_override: Option<f64>,
}

/// Median measured drying rate (probe %/day, positive = drying) across
/// qualifying stretches, plus how many stretches qualified.
pub fn measured_drying_slope(
    readings: &[(i64, f64)],
    stretches: &[(i64, i64)],
) -> (Option<f64>, usize) {
    let mut rates: Vec<f64> = Vec::new();
    for (a, b) in stretches {
        let in_stretch: Vec<(i64, f64)> = readings
            .iter()
            .copied()
            .filter(|(e, _)| e >= a && e < b)
            .collect();
        if in_stretch.len() < DRIFT_MIN_READINGS {
            continue;
        }
        if let Some(slope) = slope_per_day(&in_stretch) {
            let drying = -slope;
            if drying > 0.0 {
                rates.push(drying);
            }
        }
    }
    let n = rates.len();
    (median_of(rates), n)
}

pub fn check_probe_drift(slug: &str, inp: &DriftInputs<'_>) -> CheckOutcome {
    let Some(modeled) = inp.modeled_slope_pct_per_day.filter(|m| *m > 0.0) else {
        return CheckOutcome::Insufficient(
            "No forecast-based drying estimate is available yet, so the probe cannot be \
             compared against the model."
                .into(),
        );
    };
    let (measured, stretch_count) = measured_drying_slope(inp.readings, inp.stretches);
    if stretch_count < DRIFT_MIN_STRETCHES {
        return CheckOutcome::Insufficient(say!(
            "Need at least {} dry stretches (48h or more with no watering \
             or rain, {}+ probe readings each) to judge drying; found \
             {}.",
            DRIFT_MIN_STRETCHES,
            DRIFT_MIN_READINGS,
            stretch_count
        ));
    }
    let measured = measured.expect("stretch_count >= 1 implies a median");
    let ratio = measured / modeled;
    if (DRIFT_RATIO_LOW..=DRIFT_RATIO_HIGH).contains(&ratio) {
        return CheckOutcome::Pass;
    }
    let dries_faster = ratio > DRIFT_RATIO_HIGH;
    let mut evidence: Vec<Text> = vec![
        say!(
            "Probe dries at {:.1}% per day across {} dry stretches; the \
             model expects {:.1}% per day (ratio {:.2}).",
            measured,
            stretch_count,
            modeled,
            ratio
        ),
        "Slopes only: probe percent is a relative scale, so absolute levels are never \
         compared."
            .into(),
        "Assumes the probe's 0 to 100% span matches the configured water bucket; a probe \
         scale error of 1.6x or more alone reproduces this signal."
            .into(),
    ];
    // Capped at medium: the probe's percent scale is uncalibrated, and a
    // scale error alone can produce this ratio, so no stretch count earns
    // "high" here.
    let confidence = "medium";
    // A root-depth override that overstates (or understates) the bucket in
    // the drift's direction is the likelier single cause; prefer restoring
    // the species default over a texture step.
    if let Some(root) = inp.root_depth_mm_override {
        let default_root = species_catalog::lookup(inp.species).root_depth_mm;
        let override_explains = if dries_faster {
            root > default_root
        } else {
            root < default_root
        };
        if override_explains {
            let suggested = Value::Null;
            let id = recommendation_id(slug, "root_depth_mm", &suggested);
            evidence.push(root_depth_line(root, default_root));
            let headline = say!(
                "Restore the species-default root depth ({}); the probe \
                 dries {} than the configured bucket predicts.",
                Depth::mm(default_root).whole_mm(),
                if dries_faster { "faster" } else { "slower" }
            );
            let recommendation = TuningRecommendation {
                id,
                field: "root_depth_mm".to_string(),
                current_value: json!(root),
                suggested_value: suggested,
                confidence: confidence.to_string(),
                ..Default::default()
            };
            return CheckOutcome::Recommend(recommendation.saying(headline, evidence));
        }
    }
    // Texture step: drying faster than modeled means the real bucket is
    // smaller (want lower AW); slower means larger (want higher AW).
    let want_higher_aw = !dries_faster;
    let Some(next) = adjacent_texture_toward(inp.soil_texture, want_higher_aw) else {
        return CheckOutcome::Pass;
    };
    let suggested = json!(texture_slug(next));
    let id = recommendation_id(slug, "soil_texture", &suggested);
    let headline = say!(
        "The probe dries {} than the model expects; {} matches the measured drying \
         better than {}.",
        if dries_faster { "faster" } else { "slower" },
        texture_label(next),
        texture_label(inp.soil_texture)
    );
    let recommendation = TuningRecommendation {
        id,
        field: "soil_texture".to_string(),
        current_value: json!(texture_slug(inp.soil_texture)),
        suggested_value: suggested,
        confidence: confidence.to_string(),
        ..Default::default()
    };
    CheckOutcome::Recommend(recommendation.saying(headline, evidence))
}

// ---------------------------------------------------------------------
// Check D: precipitation-rate backout
// ---------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct BackoutInputs<'a> {
    /// Clustered irrigation events in the window.
    pub events: &'a [IrrigationEvent],
    /// Valid probe readings, ascending by epoch.
    pub readings: &'a [(i64, f64)],
    /// Local-day bounds of days with observed rain >= RAIN_DAY_IN.
    pub wet_day_intervals: &'a [(i64, i64)],
    pub taw_mm: f64,
    pub capture_efficiency: f64,
    /// effective_precip_rate_mm_hr(sprinkler_type, precip_rate_mm_hr).
    pub effective_rate_mm_hr: f64,
    /// The raw configured override (null on the wire when unset).
    pub configured_rate_mm_hr: Option<f64>,
}

/// Per-event derived rates from probe rise across clean events.
pub fn backout_rates(inp: &BackoutInputs<'_>) -> Vec<f64> {
    let mut rates = Vec::new();
    if inp.taw_mm <= 0.0 {
        return rates;
    }
    let capture = inp.capture_efficiency.clamp(0.05, 1.0);
    for ev in inp.events {
        if ev.valve_open_s <= 0 {
            continue;
        }
        // A rain day disqualifies the event: the probe rise cannot be
        // attributed to the sprinkler alone.
        let rainy = inp
            .wet_day_intervals
            .iter()
            .any(|(a, b)| ev.start_epoch < *b && ev.end_epoch >= *a);
        if rainy {
            continue;
        }
        let pre = inp
            .readings
            .iter()
            .rev()
            .find(|(e, _)| *e <= ev.start_epoch);
        let post = inp.readings.iter().find(|(e, _)| {
            *e >= ev.end_epoch + BACKOUT_SETTLE_MIN_S && *e <= ev.end_epoch + BACKOUT_SETTLE_MAX_S
        });
        let (Some((_, pre_pct)), Some((_, post_pct))) = (pre, post) else {
            continue;
        };
        let rise_pct = post_pct - pre_pct;
        if rise_pct <= 0.0 {
            // The probe recorded no rise: not attributable, not a clean event.
            continue;
        }
        let rise_mm = rise_pct / 100.0 * inp.taw_mm / capture;
        let hours = ev.valve_open_s as f64 / 3600.0;
        let rate = rise_mm / hours;
        if rate.is_finite() && rate > 0.0 {
            rates.push(rate);
        }
    }
    rates
}

pub fn check_precip_backout(slug: &str, inp: &BackoutInputs<'_>) -> CheckOutcome {
    let rates = backout_rates(inp);
    let n = rates.len();
    if n < BACKOUT_MIN_EVENTS {
        return CheckOutcome::Insufficient(say!(
            "Need at least {} watering events with a clean probe rise (no \
             rain that day, readings before and after) to back out the sprinkler rate; found \
             {}.",
            BACKOUT_MIN_EVENTS,
            n
        ));
    }
    let median = median_of(rates).expect("n >= BACKOUT_MIN_EVENTS implies a median");
    let effective = inp.effective_rate_mm_hr;
    if effective <= 0.0 {
        return CheckOutcome::Insufficient(
            "The zone's configured delivery rate is zero, so the measured rate has no \
             baseline to compare against."
                .into(),
        );
    }
    let rel = (median - effective).abs() / effective;
    if rel <= BACKOUT_TOLERANCE {
        return CheckOutcome::Pass;
    }
    // Clamp into the validator's accepted range, staying positive so the
    // override actually takes effect.
    let suggested_rate = round1(median.clamp(0.1, 200.0));
    let suggested = json!(suggested_rate);
    let id = recommendation_id(slug, "precip_rate_mm_hr", &suggested);
    // Capped at medium: the rise-to-mm conversion inherits the probe's
    // uncalibrated percent scale, so no event count earns "high" here.
    let confidence = "medium";
    let headline = say!(
        "Set this zone's sprinkler rate to the measured {}; runs \
         are planned as if it were {}.",
        RainRate::mm_per_hour(suggested_rate).tenths_mm(),
        RainRate::mm_per_hour(effective).tenths_mm()
    );
    let evidence: Vec<Text> = vec![
        say!(
            "Median rate backed out of {} clean watering events: {} vs \
             the configured {} ({:.0}% apart).",
            n,
            RainRate::mm_per_hour(median).tenths_mm(),
            RainRate::mm_per_hour(effective).tenths_mm(),
            rel * 100.0
        ),
        "Each event's rate comes from the probe's rise between the last reading before \
         the run and the first settled reading after it."
            .into(),
        "Assumes the probe's 0 to 100% span matches the configured water bucket; a probe \
         scale error of 1.3x or more alone reproduces this signal."
            .into(),
    ];
    let recommendation = TuningRecommendation {
        id,
        field: "precip_rate_mm_hr".to_string(),
        current_value: inp
            .configured_rate_mm_hr
            .map(|v| json!(v))
            .unwrap_or(Value::Null),
        suggested_value: suggested,
        companion_fields: vec![TuningCompanionField {
            field: "precip_rate_source".to_string(),
            value: json!("measured"),
        }],
        confidence: confidence.to_string(),
        ..Default::default()
    };
    CheckOutcome::Recommend(recommendation.saying(headline, evidence))
}

// ---------------------------------------------------------------------
// Check E: forecast-skip scorecard (install-wide)
// ---------------------------------------------------------------------

/// The first recorded verdict per configured local day. This is decision
/// history, not evidence that the automatic morning ran or was skipped.
#[derive(Debug, Clone, PartialEq)]
pub struct SkipDayRecord {
    pub date: NaiveDate,
    pub verdict: String,
    /// Stable rule id: DecisionTrace.reason_code when present, else
    /// classify_reason_code on the reason string.
    pub reason_code: String,
}

/// Window-aware confirmation of FORECAST rain skips, plus a separate
/// count of reactive rain skips. Forecast codes: rain_next_4h confirms
/// same-day under the assess_day contract (scored only when rain was a
/// real factor), tomorrow_rain against the NEXT day's observed total,
/// rain_3day against the following 3-day observed sum. Days whose
/// confirmation window is not yet complete stay unscored (today's
/// observed total is partial until the day ends).
///
/// Reactive codes (rain_now, observed_rain, already_wet) are triggered
/// by rain already falling or already on the ground, so confirming them
/// against observed rain would be self-confirming and counting them as
/// forecast calls would distort the tally in both directions; they are
/// counted on their own line with no confirmation math.
pub fn score_forecast_skips(
    days: &[SkipDayRecord],
    obs: &BTreeMap<NaiveDate, (f64, f64)>,
    last_complete_day: NaiveDate,
    window_days: u32,
) -> TuningScorecard {
    let mut scored: u32 = 0;
    let mut confirmed: u32 = 0;
    let mut reactive: u32 = 0;
    for day in days {
        if !day.verdict.starts_with("skip") {
            continue;
        }
        match day.reason_code.as_str() {
            "rain_now" | "observed_rain" | "already_wet" => {
                reactive += 1;
            }
            "rain_next_4h" => {
                if day.date > last_complete_day {
                    continue;
                }
                let Some((pred, observed)) = obs.get(&day.date) else {
                    continue;
                };
                // assess_day contract: a dry day with no significant forecast
                // is not scored, so trivially-dry days cannot inflate the tally.
                if *observed < WET_IN && *pred < SIG_IN {
                    continue;
                }
                scored += 1;
                if *observed >= WET_IN {
                    confirmed += 1;
                }
            }
            "tomorrow_rain" => {
                let Some(next) = day.date.succ_opt() else {
                    continue;
                };
                if next > last_complete_day {
                    continue;
                }
                let Some((_, observed)) = obs.get(&next) else {
                    continue;
                };
                scored += 1;
                if *observed >= SIG_IN {
                    confirmed += 1;
                }
            }
            "rain_3day" => {
                let mut sum = 0.0;
                let mut all_present = true;
                let mut d = day.date;
                for _ in 0..3 {
                    let Some(next) = d.succ_opt() else {
                        all_present = false;
                        break;
                    };
                    d = next;
                    if d > last_complete_day {
                        all_present = false;
                        break;
                    }
                    match obs.get(&d) {
                        Some((_, observed)) => sum += observed,
                        None => {
                            all_present = false;
                            break;
                        }
                    }
                }
                if !all_present {
                    continue;
                }
                scored += 1;
                if sum >= SIG_IN {
                    confirmed += 1;
                }
            }
            _ => {}
        }
    }
    // Reactive skips carry their own additive line, counted only (rain
    // already falling or on the ground confirms itself).
    let (reactive_days, reactive_line) = if reactive > 0 {
        (
            Some(reactive),
            format!(
                "Recent rain prompted skip decisions on \
                 {reactive} days in the last {window_days}."
            ),
        )
    } else {
        (None, String::new())
    };
    if scored >= SCORECARD_MIN_SCORED {
        TuningScorecard {
            window_days,
            scored_days: Some(scored),
            confirmed_days: Some(confirmed),
            min_scored_days: SCORECARD_MIN_SCORED,
            line: format!(
                "Forecast rain prompted skip decisions on {scored} days in the last \
                 {window_days}; rain followed on {confirmed} of {scored}."
            ),
            reactive_days,
            reactive_line,
        }
    } else {
        TuningScorecard {
            window_days,
            scored_days: None,
            confirmed_days: None,
            min_scored_days: SCORECARD_MIN_SCORED,
            line: format!(
                "Not enough forecast-rain skips to judge yet (need {SCORECARD_MIN_SCORED} \
                 scored days; have {scored})."
            ),
            reactive_days,
            reactive_line,
        }
    }
}

// ---------------------------------------------------------------------
// Ranking + per-zone assembly
// ---------------------------------------------------------------------

/// How the zone's soil sensor is bound, for the probe-dependent checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoilBinding {
    /// No probe configured.
    None,
    /// `source:<id>:<key>`: local history exists.
    SourceChannel,
    /// `ha:<entity>` or bare spec: live state only, no local history.
    HaEntity,
}

/// Per-zone check outcomes, in evaluation order.
#[derive(Debug, Clone)]
pub struct ZoneCheckOutcomes {
    pub cap: CheckOutcome,
    pub interval: CheckOutcome,
    /// None = not applicable (no source-bound probe).
    pub drift: Option<CheckOutcome>,
    /// None = not applicable, or suppressed because drift flagged.
    pub backout: Option<CheckOutcome>,
}

/// One operator silencing for a zone (the persistence layer's dismissal
/// rows, pre-filtered to this zone and handed to assembly). A permanent
/// dismissal keys the FIELD (survives value drift); a snooze keys the
/// exact recommendation id until its expiry.
#[derive(Debug, Clone, PartialEq)]
pub struct SilencedRec {
    pub field: String,
    pub rec_id: Option<String>,
    /// "snooze" | "permanent".
    pub kind: String,
    pub until_epoch: Option<i64>,
}

impl SilencedRec {
    /// Whether this silencing applies to a derived recommendation now.
    pub fn silences(&self, field: &str, rec_id: &str, now_epoch: i64) -> bool {
        if self.field != field {
            return false;
        }
        match self.kind.as_str() {
            "permanent" => true,
            "snooze" => {
                self.rec_id.as_deref() == Some(rec_id)
                    && self.until_epoch.map(|u| u > now_epoch).unwrap_or(false)
            }
            _ => false,
        }
    }
}

/// Reduce a zone's check outcomes to the final ZoneTuning: at most one
/// recommendation (priority cap > drift > backout > interval), the
/// cadence line, the probe framing, every insufficiency line, the
/// balance provenance lines, and the muted silencing annotation.
///
/// Silencing happens INSIDE the ranked pick: a silenced Recommend is
/// skipped (recorded into the dismissed markers) and the next-ranked
/// non-silenced suggestion surfaces, so dismissing one field never
/// hides the other checks' suggestions for the zone.
#[allow(clippy::too_many_arguments)]
pub fn assemble_zone(
    slug: &str,
    display_name: &str,
    window_days: u32,
    run_day_count: u32,
    has_any_window_data: bool,
    binding: SoilBinding,
    outcomes: &ZoneCheckOutcomes,
    balance_lines: &[Text],
    silenced: &[SilencedRec],
    now_epoch: i64,
    cal: crate::engine::calendar::Calendar,
) -> ZoneTuning {
    let mut lines: Vec<Text> = Vec::new();
    if run_day_count > 0 {
        lines.push(say!(
            "Watered {} in the last {} days.",
            counted(run_day_count, "time"),
            window_days
        ));
    }
    match binding {
        SoilBinding::None => lines.push(
            "A soil probe would unlock the drying-rate and sprinkler-rate checks for this \
             zone."
                .into(),
        ),
        SoilBinding::HaEntity => lines.push(
            "History is not available for this probe binding (live Home Assistant entity), so \
             the drying-rate and sprinkler-rate checks are unavailable."
                .into(),
        ),
        SoilBinding::SourceChannel => {}
    }

    // Priority pick: cap > drift > backout > interval, skipping silenced
    // suggestions so the next-ranked one can surface.
    let ranked: [Option<&CheckOutcome>; 4] = [
        Some(&outcomes.cap),
        outcomes.drift.as_ref(),
        outcomes.backout.as_ref(),
        Some(&outcomes.interval),
    ];
    let mut recommendation: Option<TuningRecommendation> = None;
    let mut silenced_hits: Vec<(String, &SilencedRec)> = Vec::new();
    for outcome in ranked.into_iter().flatten() {
        match outcome {
            CheckOutcome::Recommend(r) => {
                if let Some(d) = silenced
                    .iter()
                    .find(|d| d.silences(&r.field, &r.id, now_epoch))
                {
                    if !silenced_hits.iter().any(|(f, _)| f == &r.field) {
                        silenced_hits.push((r.field.clone(), d));
                    }
                    continue;
                }
                if recommendation.is_none() {
                    recommendation = Some((**r).clone());
                }
            }
            // Dedupe: the probe-scale cross-check hands drift and backout
            // the SAME line; the reader needs it once.
            CheckOutcome::Insufficient(line) => {
                if !lines.contains(line) {
                    lines.push(line.clone());
                }
            }
            CheckOutcome::Pass => {}
        }
    }

    // Balance provenance lines, then the muted silencing annotation LAST
    // (the UI renders the final line with its Undo when dismissed).
    lines.extend(balance_lines.iter().cloned());
    let dismissed = !silenced_hits.is_empty();
    let dismissed_fields: Vec<String> = silenced_hits.iter().map(|(f, _)| f.clone()).collect();
    if dismissed {
        let line = match silenced_hits.as_slice() {
            [(_, d)] => match (d.kind.as_str(), d.until_epoch) {
                ("snooze", Some(until)) => {
                    let date = cal
                        .local_date(until)
                        .map(|dt| dt.format("%Y-%m-%d").to_string())
                        .unwrap_or_default();
                    format!("1 suggestion snoozed until {date}")
                }
                _ => "1 suggestion dismissed".to_string(),
            },
            hits => format!("{} suggestions dismissed or snoozed", hits.len()),
        };
        lines.push(line.into());
    }

    let status = if recommendation.is_some() {
        "recommendation"
    } else if run_day_count > 0 || has_any_window_data || dismissed {
        "ok"
    } else {
        "insufficient_data"
    };
    let (lines, lines_text) = Text::list(lines);
    ZoneTuning {
        slug: slug.to_string(),
        display_name: display_name.to_string(),
        status: status.to_string(),
        lines,
        lines_text,
        recommendation,
        dismissed,
        dismissed_fields,
    }
}

// ---------------------------------------------------------------------
// Water-balance provenance lines (unknowns register)
// ---------------------------------------------------------------------

use crate::model::SOIL_DIVERGENCE_PREFIX;

/// The soil-vs-weekly line, one per weekly-governed zone with a shadow
/// bucket: what the soil model would have done this morning against
/// what the weekly plan did. Same rounding as every minutes display
/// ((s + 30) / 60). Returns the sentence plus whether the two models
/// DIVERGE (different watering call, or different minutes): a divergent
/// line names where the switch lives and the panel surfaces it beside
/// the lead, while agreement stays a quiet data note. This is the one
/// line that sells the opt-in decision, so it must not read as
/// telemetry filed behind a disclosure. Pure so the copy is pinned by
/// tests.
pub fn soil_comparison_line(
    soil_planned_seconds: u32,
    weekly_today_seconds: u32,
) -> (String, bool) {
    let soil_min = (soil_planned_seconds + 30) / 60;
    let weekly_min = (weekly_today_seconds + 30) / 60;
    const ACTION: &str =
        "Switch models under Settings, then Watering method, or pin this zone in the zone editor.";
    let p = SOIL_DIVERGENCE_PREFIX;
    match (soil_planned_seconds > 0, weekly_today_seconds > 0) {
        (true, true) if soil_min != weekly_min => (
            format!(
                "{p}water {soil_min} min this morning; the weekly plan \
                 waters {weekly_min} min. {ACTION}"
            ),
            true,
        ),
        (true, true) => (
            format!(
                "The soil model and the weekly plan agree this morning: both water about \
                 {soil_min} min."
            ),
            false,
        ),
        (true, false) => (
            format!(
                "{p}water {soil_min} min this morning; the weekly plan \
                 skips watering today. {ACTION}"
            ),
            true,
        ),
        (false, true) => (
            format!("{p}skip watering today; the weekly plan waters {weekly_min} min. {ACTION}"),
            true,
        ),
        (false, false) => (
            "Neither the soil model nor the weekly plan calls for watering today.".to_string(),
            false,
        ),
    }
}

/// A depth in the balance lines: `0.25 in`.
fn balance_depth(depth: Depth) -> Said {
    depth.hundredths().spelled()
}

/// One line per balance term: value, source rung, window, and the
/// specific insufficiency when a rung was skipped. Plain fact; the
/// assembly appends these to the zone's lines. `day_total_upsell` adds
/// the one informational line for US installs whose observed term has
/// no gauge or radar day totals.
pub fn balance_term_lines(b: &crate::model::WaterBudget, day_total_upsell: bool) -> Vec<Text> {
    let mut lines: Vec<Text> = Vec::new();
    // Appended only when the per-day soil cap actually clipped a day
    // (credited equals raw bit-for-bit otherwise), so an unclipped
    // install sees the identical line it always saw.
    let cap_suffix =
        if b.rain_credit_cap_mm > 0.0 && b.observed_rain_credited_mm < b.observed_rain_mm {
            say!(
                "; {} counted after the per-day rain cap",
                balance_depth(Depth::mm(b.observed_rain_credited_mm))
            )
        } else {
            Text::default()
        };
    let observed = balance_depth(Depth::mm(b.observed_rain_mm));
    match b.observed_rain_source.as_str() {
        "gauge" => lines.push(say!(
            "Observed rain: {} over the last 7 days (gauge){}.",
            observed,
            cap_suffix
        )),
        "radar" => lines.push(say!(
            "Observed rain: {} over the last 7 days (radar day totals){}.",
            observed,
            cap_suffix
        )),
        "model_archive" => lines.push(say!(
            "Observed rain: {} over the last 7 days (model archive; no gauge or radar \
             day totals on this install){}.",
            observed,
            cap_suffix
        )),
        _ => lines.push(
            "No observed-rain source; the balance runs on the corrected forecast alone.".into(),
        ),
    }
    if day_total_upsell {
        lines.push(
            "A rain source that reports day totals unlocks the observed-rain credit; NOAA \
             MRMS day-total products qualify."
                .into(),
        );
    }
    if b.applied_mm > 0.0 {
        lines.push(say!(
            "Irrigation applied: {} over the last 7 days; {} of {} sessions remain.",
            balance_depth(Depth::mm(b.applied_mm)),
            b.remaining_sessions,
            b.sessions_per_week
        ));
    } else {
        lines.push("No completed watering in the last 7 days.".into());
    }
    match b.forecast_credit_source.as_str() {
        "bias_forecast" => {
            if (b.bias_sample_count as usize) >= crate::engine::forecast_bias::MIN_OBSERVATIONS {
                lines.push(say!(
                    "Forecast credit: {} until the next session (bias {:.2}x from {} \
                     days).",
                    balance_depth(Depth::mm(b.forecast_credit_mm)),
                    b.bias_multiplier,
                    b.bias_sample_count
                ));
            } else {
                lines.push(say!(
                    "Forecast credit: {} until the next session (no bias correction: \
                     need {} rain days this month, have {}).",
                    balance_depth(Depth::mm(b.forecast_credit_mm)),
                    crate::engine::forecast_bias::MIN_OBSERVATIONS,
                    b.bias_sample_count
                ));
            }
        }
        _ => lines.push("No forward rain credit; the next session is due now.".into()),
    }
    lines
}

/// The numeric balance breakdown, appended to a recommendation's
/// evidence so the numbers behind a suggestion are auditable in place.
/// The rain term is the CREDITED figure whenever the soil cap clipped a
/// day (equal to the raw sum otherwise): this line audits the
/// arithmetic, and the remainder it prints derives from the credited
/// term; the raw depth and the clip live in `balance_term_lines`.
pub fn balance_breakdown_line(b: &crate::model::WaterBudget) -> Text {
    let rain_mm = if b.rain_credit_cap_mm > 0.0 && b.observed_rain_credited_mm < b.observed_rain_mm
    {
        b.observed_rain_credited_mm
    } else {
        b.observed_rain_mm
    };
    say!(
        "Water balance: target {}; rain {}; applied {}; forecast credit \
         {}; remainder {} across {}.",
        balance_depth(Depth::inches(b.weekly_budget_in)),
        balance_depth(Depth::mm(rain_mm)),
        balance_depth(Depth::mm(b.applied_mm)),
        balance_depth(Depth::mm(b.forecast_credit_mm)),
        balance_depth(Depth::mm(b.needed_mm)),
        counted(b.remaining_sessions, "remaining session")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: i64, dur: i64) -> RunSegment {
        RunSegment {
            session_id: Some(format!("fixture-day-{}", start / 86_400)),
            start_epoch: start,
            end_epoch: start + dur,
        }
    }

    // ---- id stability ----

    #[test]
    fn recommendation_id_is_stable_and_input_sensitive() {
        let a = recommendation_id("back_yard", "soil_texture", &json!("loam"));
        let b = recommendation_id("back_yard", "soil_texture", &json!("loam"));
        assert_eq!(a, b, "same inputs must hash identically");
        assert_eq!(a.len(), 16);
        let c = recommendation_id("back_yard", "soil_texture", &json!("clay"));
        assert_ne!(a, c, "a different suggestion must change the id");
        let d = recommendation_id("front_yard", "soil_texture", &json!("loam"));
        assert_ne!(a, d, "a different zone must change the id");
    }

    // ---- slope estimator ----

    #[test]
    fn slope_recovers_a_linear_decline() {
        // 2% per day decline sampled every 6 hours over 3 days.
        let readings: Vec<(i64, f64)> = (0..12)
            .map(|i| (i * 21_600, 50.0 - 2.0 * (i as f64) * 0.25))
            .collect();
        let slope = slope_per_day(&readings).unwrap();
        assert!((slope + 2.0).abs() < 1e-6, "got {slope}");
    }

    #[test]
    fn slope_needs_two_distinct_epochs() {
        assert_eq!(slope_per_day(&[]), None);
        assert_eq!(slope_per_day(&[(100, 50.0)]), None);
        assert_eq!(slope_per_day(&[(100, 50.0), (100, 40.0)]), None);
    }

    // ---- event clustering ----

    #[test]
    fn cluster_merges_cycle_soak_segments() {
        // Three ON segments of one morning (soak gaps of 20 min) plus a
        // separate morning two days later.
        let segments = [
            seg(1_000_000, 600),
            seg(1_001_800, 600),
            seg(1_003_600, 600),
            seg(1_172_800, 900),
        ];
        let events = cluster_events(&segments);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].valve_open_s, 1800, "sums valve-open time only");
        assert_eq!(events[0].start_epoch, 1_000_000);
        assert_eq!(events[0].end_epoch, 1_004_200);
        assert_eq!(events[1].valve_open_s, 900);
    }

    #[test]
    fn cluster_sorts_unordered_segments() {
        let segments = [seg(1_003_600, 600), seg(1_000_000, 600)];
        let events = cluster_events(&segments);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].start_epoch, 1_000_000);
    }

    /// A manual run is persisted twice (manual completed row + the
    /// observer's row for the same valve activity). The cluster's
    /// valve-open time is the interval UNION, so the same minutes count
    /// once and the backed-out rate is not halved.
    #[test]
    fn cluster_union_counts_overlapping_manual_and_observer_rows_once() {
        let t = 1_000_000;
        let segments = [
            RunSegment {
                session_id: None,
                start_epoch: t,
                end_epoch: t + 1200,
            },
            RunSegment {
                session_id: None,
                start_epoch: t + 10,
                end_epoch: t + 1190,
            },
        ];
        let events = cluster_events(&segments);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].valve_open_s, 1200, "union, not the ~2390 sum");
        // A partially overlapping tail still contributes only its
        // non-overlapped portion.
        let segments = [
            RunSegment {
                session_id: None,
                start_epoch: t,
                end_epoch: t + 1200,
            },
            RunSegment {
                session_id: None,
                start_epoch: t + 600,
                end_epoch: t + 1800,
            },
        ];
        let events = cluster_events(&segments);
        assert_eq!(events[0].valve_open_s, 1800);
    }

    // ---- dry stretches ----

    #[test]
    fn dry_stretches_subtract_busy_intervals() {
        let day = 86_400;
        // Window of 10 days; an event on day 2 and a wet day on day 6.
        let busy = [(2 * day, 2 * day + 4 * 3600), (6 * day, 7 * day)];
        let stretches = dry_stretches(0, 10 * day, &busy, DRIFT_MIN_STRETCH_S);
        assert_eq!(stretches.len(), 3);
        assert_eq!(stretches[0], (0, 2 * day));
        assert_eq!(stretches[1], (2 * day + 4 * 3600, 6 * day));
        assert_eq!(stretches[2], (7 * day, 10 * day));
    }

    #[test]
    fn dry_stretches_drop_short_gaps() {
        let day = 86_400;
        let busy = [(day, 2 * day), (3 * day, 4 * day)];
        // The 1-day gap between the busy spans is under 48h and drops out.
        let stretches = dry_stretches(0, 4 * day, &busy, DRIFT_MIN_STRETCH_S);
        assert_eq!(stretches, vec![]);
    }

    // ---- texture ladder ----

    /// The ladder walks the FAO-56 profile: water held climbs from sand
    /// to silt loam, then eases back through the clays, whose high
    /// wilting point leaves less of what they hold available to a plant.
    /// So silt loam is the top of the ladder and clay is the bottom end
    /// of the heavy side, and every step is one texture.
    #[test]
    fn adjacent_texture_walks_the_published_ladder() {
        // Sandy loam wanting more water moves to loam.
        assert_eq!(
            adjacent_texture_toward(SoilTexture::SandyLoam, true),
            Some(SoilTexture::Loam)
        );
        // Loam sits between its neighbors, so both directions step.
        assert_eq!(
            adjacent_texture_toward(SoilTexture::Loam, true),
            Some(SoilTexture::SiltLoam)
        );
        assert_eq!(
            adjacent_texture_toward(SoilTexture::Loam, false),
            Some(SoilTexture::SandyLoam)
        );
        // Silt loam holds the most: wanting more goes nowhere.
        assert_eq!(adjacent_texture_toward(SoilTexture::SiltLoam, true), None);
        // Clay is the dry end of the heavy side: wanting less goes
        // nowhere, wanting more steps to clay loam.
        assert_eq!(adjacent_texture_toward(SoilTexture::Clay, false), None);
        assert_eq!(
            adjacent_texture_toward(SoilTexture::Clay, true),
            Some(SoilTexture::ClayLoam)
        );
        // Ladder ends stay one-step.
        assert_eq!(adjacent_texture_toward(SoilTexture::Sand, false), None);
        assert_eq!(
            adjacent_texture_toward(SoilTexture::Sand, true),
            Some(SoilTexture::LoamySand)
        );
    }

    // ---- check A ----

    fn cap_inputs() -> CapClampInputs {
        CapClampInputs {
            session_capped: true,
            deficit_cap_binding: false,
            desired_seconds: Some(5400),
            deficit_refill_seconds: None,
            max_duration_s: Some(3600),
            configured_max_run_minutes: None,
            raised_fits_window: None,
            restriction_clamped: false,
            run_days: 4,
            sessions_per_week: 2,
            configured_sessions: Some(2),
            configured_weekly_budget_in: Some(1.0),
            weekly_budget_in: 1.0,
            throughput_mm_hr: 10.0,
            ceiling_binding: false,
            soil_weekly_demand_in: None,
            soil_depletion_mm: None,
            soil_taw_mm: None,
        }
    }

    #[test]
    fn suggested_cap_rounds_up_to_the_next_five_minutes() {
        assert_eq!(suggested_cap_minutes(5400), 90); // exactly 90
        assert_eq!(suggested_cap_minutes(4312), 75); // 71.9 -> 72 -> 75
        assert_eq!(suggested_cap_minutes(3601), 65); // 60.02 -> 61 -> 65
        assert_eq!(suggested_cap_minutes(4500), 75); // exactly 75
    }

    #[test]
    fn cap_check_recommends_raising_the_run_limit_first() {
        // Session-capped, raise unblocked: the PRIMARY remedy is the run
        // limit itself, sized to the needed session and 5-min rounded.
        let out = check_cap_clamped("back_yard", &cap_inputs());
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "max_run_minutes");
        assert_eq!(rec.suggested_value, json!(90));
        assert_eq!(rec.current_value, Value::Null, "unset cap reads null");
        assert_eq!(rec.confidence, "medium");
        assert!(rec.companion_fields.is_empty());
        assert!(
            !rec.evidence.iter().any(|e| e.contains("dispatch window")),
            "no window line when the fit was not computed"
        );

        // A computed fit adds the window line to the evidence.
        let mut inp = cap_inputs();
        inp.raised_fits_window = Some(true);
        let CheckOutcome::Recommend(rec) = check_cap_clamped("back_yard", &inp) else {
            panic!("expected a recommendation");
        };
        assert!(
            rec.evidence
                .iter()
                .any(|e| e.contains("finishes before sunrise")),
            "window evidence line present: {:?}",
            rec.evidence
        );
    }

    #[test]
    fn cap_check_splits_sessions_when_the_raise_cannot_fit_the_window() {
        // The dispatch window blocks the raise: the split fallback holds.
        let mut inp = cap_inputs();
        inp.raised_fits_window = Some(false);
        let out = check_cap_clamped("back_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected the split fallback, got {out:?}");
        };
        assert_eq!(rec.field, "sessions_per_week");
        // 5400 * 2 = 10800 weekly desired; / 3600 cap = 3 sessions.
        assert_eq!(rec.suggested_value, json!(3));
        assert_eq!(rec.confidence, "medium");
    }

    #[test]
    fn cap_check_splits_sessions_when_the_raise_would_pass_the_ceiling() {
        // 24000 s = 400 min per session: past the 360 min ceiling, so the
        // raise is off the table. Against a 180 min effective cap the same
        // weekly water still fits 5 capped sessions (2 x 24000 / 10800),
        // so the split fallback holds.
        let mut inp = cap_inputs();
        inp.desired_seconds = Some(24_000);
        inp.max_duration_s = Some(10_800);
        let out = check_cap_clamped("back_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected the split fallback, got {out:?}");
        };
        assert_eq!(rec.field, "sessions_per_week");
        assert_eq!(rec.suggested_value, json!(5));
    }

    /// The ceiling arm: a soil-governed zone the operator's explicit
    /// weekly target starves gets a recommendation on the target field
    /// itself, sized to the soil model's gross weekly demand when one is
    /// available, and raise-or-clear guidance with a null value when it
    /// is not. It outranks the deficit arm (the ceiling is the tighter
    /// clamp when it binds), and the CAP_MIN_RUN_DAYS gate holds a
    /// one-off clamp quiet.
    #[test]
    fn cap_check_ceiling_arm_recommends_raising_or_clearing_the_target() {
        let mut inp = cap_inputs();
        inp.session_capped = false;
        inp.ceiling_binding = true;
        inp.soil_weekly_demand_in = Some(2.03);
        inp.soil_depletion_mm = Some(8.7);
        inp.soil_taw_mm = Some(9.0);
        let CheckOutcome::Recommend(rec) = check_cap_clamped("walk", &inp) else {
            panic!("expected the ceiling recommendation");
        };
        assert_eq!(rec.field, "weekly_budget_in");
        assert_eq!(rec.suggested_value, json!(2.0));
        assert_eq!(rec.current_value, json!(1.0));
        assert!(rec.headline.contains("or clear it"), "{}", rec.headline);
        assert_eq!(rec.confidence, "medium");
        assert!(
            rec.evidence.iter().any(|e| e.contains("delivery ceiling")),
            "{:?}",
            rec.evidence
        );
        assert!(
            rec.evidence.iter().any(|e| e.contains("8.7 of 9.0 mm")),
            "{:?}",
            rec.evidence
        );

        // No demand estimate: raise-or-clear guidance, null value.
        inp.soil_weekly_demand_in = None;
        let CheckOutcome::Recommend(rec) = check_cap_clamped("walk", &inp) else {
            panic!("expected the null-value guidance");
        };
        assert_eq!(rec.suggested_value, Value::Null);
        assert!(
            rec.headline.starts_with("Raise or clear"),
            "{}",
            rec.headline
        );

        // A demand estimate at or under the current target cannot lift
        // the ceiling: same null guidance instead of a no-op number.
        inp.soil_weekly_demand_in = Some(0.9);
        let CheckOutcome::Recommend(rec) = check_cap_clamped("walk", &inp) else {
            panic!("expected the null-value guidance");
        };
        assert_eq!(rec.suggested_value, Value::Null);

        // The ceiling outranks the deficit arm when both bind.
        inp.soil_weekly_demand_in = Some(2.03);
        inp.deficit_cap_binding = true;
        inp.deficit_refill_seconds = Some(7200);
        let CheckOutcome::Recommend(rec) = check_cap_clamped("walk", &inp) else {
            panic!("expected the ceiling recommendation over the deficit arm");
        };
        assert_eq!(rec.field, "weekly_budget_in");

        // The persistence gate holds a one-off clamp quiet.
        let mut early = cap_inputs();
        early.session_capped = false;
        early.ceiling_binding = true;
        early.run_days = CAP_MIN_RUN_DAYS - 1;
        assert!(matches!(
            check_cap_clamped("walk", &early),
            CheckOutcome::Pass
        ));
    }

    /// Inferred targets never cap, so `ceiling_binding` is never set for
    /// them and the ceiling arm stays silent: the flag defaulted false
    /// walks the existing arms untouched.
    #[test]
    fn cap_check_inferred_targets_never_reach_the_ceiling_arm() {
        let mut inp = cap_inputs();
        inp.session_capped = false;
        assert!(matches!(
            check_cap_clamped("walk", &inp),
            CheckOutcome::Pass
        ));
    }

    #[test]
    fn cap_check_pauses_run_length_suggestions_under_an_active_restriction() {
        // An active restriction (1800 s effective vs the 60 min configured
        // default) is the clamp: neither a max_run_minutes raise (a no-op
        // that would silently go live when the restriction lifts) nor a
        // sessions_per_week split (sized to the transient cap) may be
        // recommended; the check states the restriction instead.
        let mut inp = cap_inputs();
        inp.max_duration_s = Some(1800);
        inp.restriction_clamped = true;
        // desired 5400 > 1800: the session path engages fully.
        let out = check_cap_clamped("back_yard", &inp);
        let CheckOutcome::Insufficient(line) = out else {
            panic!("expected the restriction line, got {out:?}");
        };
        let line = line.canonical();
        assert!(line.contains("watering restriction"), "{line}");
        assert!(line.contains("30 minutes"), "{line}");

        // The deficit path pauses identically.
        let mut inp = cap_inputs();
        inp.session_capped = false;
        inp.deficit_cap_binding = true;
        inp.desired_seconds = None;
        inp.deficit_refill_seconds = Some(5400);
        inp.max_duration_s = Some(1800);
        inp.restriction_clamped = true;
        let out = check_cap_clamped("back_yard", &inp);
        let CheckOutcome::Insufficient(line) = out else {
            panic!("expected the restriction line, got {out:?}");
        };
        let line = line.canonical();
        assert!(line.contains("watering restriction"), "{line}");

        // A configured limit that already covers the run still reads Pass
        // first (the just-applied-raise transitional state must never be
        // labeled a restriction it does not have).
        let mut inp = cap_inputs();
        inp.max_duration_s = Some(1800);
        inp.restriction_clamped = true;
        inp.configured_max_run_minutes = Some(120);
        assert_eq!(check_cap_clamped("back_yard", &inp), CheckOutcome::Pass);
    }

    #[test]
    fn cap_check_passes_when_the_configured_limit_already_covers_the_session() {
        // The configured cap already fits the needed session: the
        // effective clamp is a restriction cap or a just-applied raise
        // the snapshot has not caught up with. Neither warrants a
        // recommendation, and the split fallback must NOT fire.
        let mut inp = cap_inputs();
        inp.configured_max_run_minutes = Some(90);
        assert_eq!(check_cap_clamped("back_yard", &inp), CheckOutcome::Pass);
    }

    #[test]
    fn cap_check_requires_chronic_run_days() {
        let mut inp = cap_inputs();
        inp.run_days = 2;
        assert_eq!(check_cap_clamped("back_yard", &inp), CheckOutcome::Pass);
    }

    #[test]
    fn cap_check_passes_when_not_clamped() {
        let mut inp = cap_inputs();
        inp.session_capped = false;
        assert_eq!(check_cap_clamped("back_yard", &inp), CheckOutcome::Pass);
    }

    /// A one-shot soil-deficit refill over the cap (deficit_cap_binding
    /// without a session-capped budget) now earns a real max_run_minutes
    /// recommendation sized to the refill; it must never turn into a
    /// sessions/budget recommendation (neither knob feeds the deficit
    /// chain). The ceiling and the dispatch window fall back to the
    /// informational line as before.
    #[test]
    fn cap_check_deficit_binding_recommends_the_run_limit() {
        let mut inp = cap_inputs();
        inp.session_capped = false;
        inp.deficit_cap_binding = true;
        inp.desired_seconds = None;
        inp.deficit_refill_seconds = Some(5400);
        let out = check_cap_clamped("back_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "max_run_minutes");
        assert_eq!(rec.suggested_value, json!(90));
        assert!(rec.headline.contains("refill"), "{}", rec.headline);

        // Window blocked -> the informational line, never sessions/budget.
        inp.raised_fits_window = Some(false);
        let CheckOutcome::Insufficient(line) = check_cap_clamped("back_yard", &inp) else {
            panic!("expected the informational fallback line");
        };
        let line = line.canonical();
        assert!(line.contains("maximum run duration"), "{line}");
        assert!(line.contains("do not shape this refill"), "{line}");

        // Ceiling blocked (400 min) -> same informational fallback.
        inp.raised_fits_window = None;
        inp.deficit_refill_seconds = Some(24_000);
        assert!(matches!(
            check_cap_clamped("back_yard", &inp),
            CheckOutcome::Insufficient(_)
        ));

        // Refill seconds unavailable -> the informational line as before.
        inp.deficit_refill_seconds = None;
        assert!(matches!(
            check_cap_clamped("back_yard", &inp),
            CheckOutcome::Insufficient(_)
        ));

        // Configured limit already covers the refill -> Pass (a restriction
        // cap or a not-yet-refreshed snapshot is doing the clamping).
        inp.deficit_refill_seconds = Some(5400);
        inp.configured_max_run_minutes = Some(120);
        assert_eq!(check_cap_clamped("back_yard", &inp), CheckOutcome::Pass);

        // Still gated on the chronic run-day floor.
        inp.configured_max_run_minutes = None;
        inp.run_days = 2;
        assert_eq!(check_cap_clamped("back_yard", &inp), CheckOutcome::Pass);
    }

    /// The comparison line, every shape: the report's copy is
    /// user-facing and the minutes use the same (s + 30) / 60 rounding
    /// every other minutes display uses. Divergence carries the action
    /// (where the switch lives) and flags true so the zone panel can
    /// surface it beside the lead; agreement stays a quiet note.
    #[test]
    fn soil_comparison_line_covers_every_shape() {
        assert_eq!(
            soil_comparison_line(1560, 900),
            (
                "The soil model would water 26 min this morning; the weekly plan waters \
                 15 min. Switch models under Settings, then Watering method, or pin this zone in \
                 the zone editor."
                    .to_string(),
                true
            )
        );
        assert_eq!(
            soil_comparison_line(1560, 0),
            (
                "The soil model would water 26 min this morning; the weekly plan skips watering \
                 today. Switch models under Settings, then Watering method, or pin this zone in \
                 the zone editor."
                    .to_string(),
                true
            )
        );
        assert_eq!(
            soil_comparison_line(0, 900),
            (
                "The soil model would skip watering today; the weekly plan waters 15 min. Switch \
                 models under Settings, then Watering method, or pin this zone in the zone editor."
                    .to_string(),
                true
            )
        );
        // Agreement, both shapes: quiet, no action sentence, and never
        // the divergence prefix the panel keys on.
        assert_eq!(
            soil_comparison_line(0, 0),
            (
                "Neither the soil model nor the weekly plan calls for watering today.".to_string(),
                false
            )
        );
        let (line, diverges) = soil_comparison_line(1545, 1560);
        assert_eq!(
            line,
            "The soil model and the weekly plan agree this morning: both water about \
             26 min."
        );
        assert!(!diverges);
        assert!(!line.starts_with(SOIL_DIVERGENCE_PREFIX));
    }

    /// The contract the zone Tuning panel places lines by: the returned
    /// flag and the prefix agree on EVERY shape. The panel re-derives
    /// divergence from the prefix alone, so a copy edit that broke this
    /// pairing would file the line that sells the opt-in behind the
    /// data-notes disclosure with nothing failing.
    #[test]
    fn the_divergence_flag_and_the_prefix_never_disagree() {
        for (soil_s, weekly_s) in [
            (1560, 900),
            (1560, 0),
            (0, 900),
            (0, 0),
            (1545, 1560),
            (900, 900),
        ] {
            let (line, diverges) = soil_comparison_line(soil_s, weekly_s);
            assert_eq!(
                line.starts_with(SOIL_DIVERGENCE_PREFIX),
                diverges,
                "({soil_s}, {weekly_s}) -> {line}"
            );
        }
    }

    /// A metric reader sees the balance panel in millimeters. These lines
    /// were written in inches for everyone, so the one panel that explains
    /// the watering arithmetic spoke imperial to every metric yard.
    #[test]
    fn the_balance_lines_speak_the_households_units() {
        let b = crate::model::WaterBudget {
            observed_rain_mm: 25.4,
            observed_rain_credited_mm: 25.4,
            observed_rain_source: "gauge".into(),
            applied_mm: 12.7,
            forecast_credit_mm: 5.0,
            forecast_credit_source: "forecast".into(),
            sessions_per_week: 2,
            remaining_sessions: 1,
            ..Default::default()
        };
        let shown = |p| {
            let lines = balance_term_lines(&b, false);
            lines.iter().map(|l| l.show(p)).collect::<Vec<_>>()
        };
        let imperial = shown(crate::units::IMPERIAL).join(" ");
        assert!(imperial.contains("1.00 in"), "{imperial}");
        assert!(!imperial.contains("mm"), "{imperial}");

        let metric = shown(crate::units::METRIC).join(" ");
        assert!(metric.contains("25.4 mm"), "{metric}");
        assert!(
            !metric.contains(" in "),
            "no inches left for a metric household: {metric}"
        );
        // Same sentences, same order: only the numbers change.
        assert_eq!(
            shown(crate::units::IMPERIAL).len(),
            shown(crate::units::METRIC).len()
        );
    }

    #[test]
    fn cap_check_reports_no_runs_as_insufficient() {
        let mut inp = cap_inputs();
        inp.run_days = 0;
        assert!(matches!(
            check_cap_clamped("back_yard", &inp),
            CheckOutcome::Insufficient(_)
        ));
    }

    #[test]
    fn cap_check_falls_back_to_budget_when_sessions_maxed() {
        let mut inp = cap_inputs();
        inp.sessions_per_week = 7;
        inp.configured_sessions = Some(7);
        inp.desired_seconds = Some(7200);
        inp.weekly_budget_in = 3.0;
        inp.configured_weekly_budget_in = Some(3.0);
        // The raise is window-blocked, sessions are already daily: the
        // budget alignment arm is the remaining move.
        inp.raised_fits_window = Some(false);
        let out = check_cap_clamped("back_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a budget recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "weekly_budget_in");
        // GROSS delivery: 7 sessions * 1h cap * 10 mm/hr = 70 mm = 2.8 in
        // (no capture or heat factor, lockstep with the balance sizing).
        assert_eq!(rec.suggested_value, json!(2.8));
    }

    // ---- check B ----

    fn interval_inputs() -> IntervalInputs {
        IntervalInputs {
            species: GrassSpecies::StAugustine,
            soil_texture: SoilTexture::SandyLoam,
            root_depth_mm_override: None,
            mad_pct_override: None,
            mean_daily_etc_mm: Some(5.0),
        }
    }

    #[test]
    fn interval_math_matches_summarize_resolution_order() {
        // St. Augustine default root/MAD on sandy loam: TAW = 0.13 * 150 =
        // 19.5 mm, RAW = 9.75 mm; at 5 mm/day the interval is ~1.95 days.
        let interval = expected_interval_days(&interval_inputs()).unwrap();
        assert!((interval - 1.95).abs() < 0.01, "got {interval}");
        assert_eq!(
            check_interval("back_yard", &interval_inputs()),
            CheckOutcome::Pass,
            "a plausible interval must not fire"
        );
    }

    #[test]
    fn interval_flags_a_shallow_root_override() {
        let mut inp = interval_inputs();
        inp.root_depth_mm_override = Some(40.0); // TAW 5.2 mm -> ~0.5 day
        let out = check_interval("back_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "root_depth_mm");
        assert_eq!(rec.suggested_value, Value::Null, "null clears the override");
        assert_eq!(rec.current_value, json!(40.0));
    }

    #[test]
    fn honest_sand_never_draws_a_texture_suggestion() {
        // Issue #9: sand at default depth computes ~0.9 days of demand,
        // which is how coastal sand really behaves. The old too-small
        // texture step ("try loamy sand") taught the reporter to misstate
        // his soil, and texture now drives rain crediting, so the honest
        // value must pass clean.
        let mut inp = interval_inputs();
        inp.soil_texture = SoilTexture::Sand;
        assert_eq!(check_interval("back_yard", &inp), CheckOutcome::Pass);
    }

    #[test]
    fn oversized_bucket_still_draws_a_drier_texture_step() {
        // The too-large direction keeps its texture suggestion: a bucket
        // claiming a month of demand is a gross misconfig, and nagging
        // toward drier soil carries no lie incentive.
        // Loam, not clay: clay is the dry end of the heavy side of the
        // ladder, has no drier one-step neighbor, and stays quiet by
        // design. Loam at 0.2 mm/day computes ~56 days and steps down to
        // sandy loam.
        let mut inp = interval_inputs();
        inp.soil_texture = SoilTexture::Loam;
        inp.mean_daily_etc_mm = Some(0.2);
        let out = check_interval("back_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "soil_texture");
        assert_eq!(rec.suggested_value, json!("sandy_loam"));
    }

    #[test]
    fn interval_reports_missing_forecast_as_insufficient() {
        let mut inp = interval_inputs();
        inp.mean_daily_etc_mm = None;
        assert!(matches!(
            check_interval("back_yard", &inp),
            CheckOutcome::Insufficient(_)
        ));
    }

    // ---- check C ----

    /// Readings declining at `pct_per_day` across the given stretches,
    /// 8+ samples per stretch.
    fn declining_readings(stretches: &[(i64, i64)], pct_per_day: f64) -> Vec<(i64, f64)> {
        let mut out = Vec::new();
        for (a, b) in stretches {
            let span = b - a;
            for i in 0..10 {
                let e = a + span * i / 10;
                let days = (e - a) as f64 / 86_400.0;
                out.push((e, 60.0 - pct_per_day * days));
            }
        }
        out.sort_by_key(|(e, _)| *e);
        out
    }

    #[test]
    fn drift_flags_slow_drying_toward_higher_aw() {
        let day = 86_400;
        let stretches = [(0, 3 * day), (5 * day, 8 * day)];
        // Model expects 10%/day; probe dries at 2%/day -> ratio 0.2.
        let readings = declining_readings(&stretches, 2.0);
        let inp = DriftInputs {
            readings: &readings,
            stretches: &stretches,
            modeled_slope_pct_per_day: Some(10.0),
            soil_texture: SoilTexture::SandyLoam,
            species: GrassSpecies::Bermuda,
            root_depth_mm_override: None,
        };
        let out = check_probe_drift("front_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "soil_texture");
        assert_eq!(
            rec.suggested_value,
            json!("loam"),
            "slower-than-modeled drying means the real bucket is larger"
        );
        assert_eq!(rec.confidence, "medium", "capped: probe scale uncalibrated");
        assert!(
            rec.evidence.iter().any(|e| e.contains("probe scale error")),
            "assumption line missing: {:?}",
            rec.evidence
        );
    }

    #[test]
    fn drift_in_band_passes() {
        let day = 86_400;
        let stretches = [(0, 3 * day), (5 * day, 8 * day)];
        let readings = declining_readings(&stretches, 9.0);
        let inp = DriftInputs {
            readings: &readings,
            stretches: &stretches,
            modeled_slope_pct_per_day: Some(10.0),
            soil_texture: SoilTexture::SandyLoam,
            species: GrassSpecies::Bermuda,
            root_depth_mm_override: None,
        };
        assert_eq!(check_probe_drift("front_yard", &inp), CheckOutcome::Pass);
    }

    #[test]
    fn drift_prefers_restoring_root_override() {
        let day = 86_400;
        let stretches = [(0, 3 * day), (5 * day, 8 * day)];
        // Fast drying (ratio 2.0) with a DEEP root override: the override
        // overstates the bucket, so restore it rather than step texture.
        let readings = declining_readings(&stretches, 20.0);
        let inp = DriftInputs {
            readings: &readings,
            stretches: &stretches,
            modeled_slope_pct_per_day: Some(10.0),
            soil_texture: SoilTexture::SandyLoam,
            species: GrassSpecies::Bermuda,
            root_depth_mm_override: Some(500.0),
        };
        let out = check_probe_drift("front_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "root_depth_mm");
        assert_eq!(rec.suggested_value, Value::Null);
    }

    #[test]
    fn drift_requires_two_stretches_with_enough_readings() {
        let day = 86_400;
        let stretches = [(0, 3 * day)];
        let readings = declining_readings(&stretches, 2.0);
        let inp = DriftInputs {
            readings: &readings,
            stretches: &stretches,
            modeled_slope_pct_per_day: Some(10.0),
            soil_texture: SoilTexture::SandyLoam,
            species: GrassSpecies::Bermuda,
            root_depth_mm_override: None,
        };
        assert!(matches!(
            check_probe_drift("front_yard", &inp),
            CheckOutcome::Insufficient(_)
        ));
    }

    // ---- check D ----

    /// One clean event: probe at `pre` before the run, `pre + rise` after
    /// the settle window.
    fn backout_fixture(rise_pct: f64, events: usize) -> (Vec<IrrigationEvent>, Vec<(i64, f64)>) {
        let day = 86_400;
        let mut evs = Vec::new();
        let mut readings = Vec::new();
        for i in 0..events {
            let start = i as i64 * 2 * day;
            let end = start + 3600;
            evs.push(IrrigationEvent {
                session_id: None,
                start_epoch: start,
                end_epoch: end,
                valve_open_s: 3600,
            });
            readings.push((start - 600, 40.0));
            readings.push((end + 3600, 40.0 + rise_pct));
        }
        readings.sort_by_key(|(e, _)| *e);
        (evs, readings)
    }

    #[test]
    fn backout_derives_rate_and_flags_mismatch() {
        // TAW 32.5 mm, capture 0.7: a 38.8% rise over a 1h event backs out
        // ~18 mm/hr. Configured 38 mm/hr differs by >30% -> flag.
        let (events, readings) = backout_fixture(38.8, 3);
        let inp = BackoutInputs {
            events: &events,
            readings: &readings,
            wet_day_intervals: &[],
            taw_mm: 32.5,
            capture_efficiency: 0.70,
            effective_rate_mm_hr: 38.0,
            configured_rate_mm_hr: None,
        };
        let out = check_precip_backout("back_yard", &inp);
        let CheckOutcome::Recommend(rec) = out else {
            panic!("expected a recommendation, got {out:?}");
        };
        assert_eq!(rec.field, "precip_rate_mm_hr");
        let rate = rec.suggested_value.as_f64().unwrap();
        assert!((rate - 18.0).abs() < 0.1, "got {rate}");
        assert_eq!(rec.companion_fields.len(), 1);
        assert_eq!(rec.companion_fields[0].field, "precip_rate_source");
        assert_eq!(rec.companion_fields[0].value, json!("measured"));
        assert_eq!(rec.current_value, Value::Null);
    }

    #[test]
    fn backout_within_tolerance_passes() {
        let (events, readings) = backout_fixture(38.8, 3);
        let inp = BackoutInputs {
            events: &events,
            readings: &readings,
            wet_day_intervals: &[],
            taw_mm: 32.5,
            capture_efficiency: 0.70,
            effective_rate_mm_hr: 16.0,
            configured_rate_mm_hr: Some(16.0),
        };
        assert_eq!(check_precip_backout("back_yard", &inp), CheckOutcome::Pass);
    }

    #[test]
    fn backout_discards_rain_day_events_and_missing_readings() {
        let (events, readings) = backout_fixture(38.8, 3);
        // Wet interval covering the second event.
        let day = 86_400;
        let wet = [(2 * day - 3600, 3 * day)];
        let inp = BackoutInputs {
            events: &events,
            readings: &readings,
            wet_day_intervals: &wet,
            taw_mm: 32.5,
            capture_efficiency: 0.70,
            effective_rate_mm_hr: 38.0,
            configured_rate_mm_hr: None,
        };
        // Only 2 clean events remain -> insufficient, not a recommendation.
        assert!(matches!(
            check_precip_backout("back_yard", &inp),
            CheckOutcome::Insufficient(_)
        ));
    }

    /// The probe percent scale is uncalibrated, so no event count earns
    /// "high": confidence caps at medium and the assumption is stated in
    /// the evidence.
    #[test]
    fn backout_confidence_caps_at_medium_with_stated_assumption() {
        let (events, readings) = backout_fixture(38.8, 6);
        let inp = BackoutInputs {
            events: &events,
            readings: &readings,
            wet_day_intervals: &[],
            taw_mm: 32.5,
            capture_efficiency: 0.70,
            effective_rate_mm_hr: 38.0,
            configured_rate_mm_hr: None,
        };
        let CheckOutcome::Recommend(rec) = check_precip_backout("back_yard", &inp) else {
            panic!("expected a recommendation");
        };
        assert_eq!(rec.confidence, "medium");
        assert!(
            rec.evidence.iter().any(|e| e.contains("probe scale error")),
            "assumption line missing: {:?}",
            rec.evidence
        );
    }

    // ---- probe scale cross-check ----

    #[test]
    fn median_of_handles_odd_even_and_empty() {
        assert_eq!(median_of(vec![]), None);
        assert_eq!(median_of(vec![3.0]), Some(3.0));
        assert_eq!(median_of(vec![3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median_of(vec![4.0, 1.0, 2.0, 3.0]), Some(2.5));
    }

    #[test]
    fn crosscheck_fires_when_ratios_agree_in_direction() {
        // Both read ~2x high in the same direction: probe scale suspected.
        let line = probe_scale_crosscheck(Some(2.0), Some(2.1)).expect("should fire");
        let line = line.canonical();
        assert!(line.contains("Probe calibration suspected"), "{line}");
        assert!(line.contains("2.1x") || line.contains("2.0x"), "{line}");
        // Both low works too.
        assert!(probe_scale_crosscheck(Some(0.5), Some(0.45)).is_some());
    }

    #[test]
    fn crosscheck_stays_quiet_without_agreement() {
        // Opposite directions: not a scale error.
        assert_eq!(probe_scale_crosscheck(Some(0.5), Some(2.0)), None);
        // Same direction but too far apart (2.6/1.7 > 1.25).
        assert_eq!(probe_scale_crosscheck(Some(1.7), Some(2.6)), None);
        // A ratio of exactly 1.0 has no direction.
        assert_eq!(probe_scale_crosscheck(Some(1.0), Some(0.9)), None);
        // Either side missing: nothing to cross-check.
        assert_eq!(probe_scale_crosscheck(None, Some(2.0)), None);
        assert_eq!(probe_scale_crosscheck(Some(2.0), None), None);
    }

    #[test]
    fn backout_ignores_events_with_no_probe_rise() {
        let (events, readings) = backout_fixture(0.0, 4);
        let inp = BackoutInputs {
            events: &events,
            readings: &readings,
            wet_day_intervals: &[],
            taw_mm: 32.5,
            capture_efficiency: 0.70,
            effective_rate_mm_hr: 38.0,
            configured_rate_mm_hr: None,
        };
        assert!(matches!(
            check_precip_backout("back_yard", &inp),
            CheckOutcome::Insufficient(_)
        ));
    }

    // ---- check E ----

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn skip(date: &str, code: &str) -> SkipDayRecord {
        SkipDayRecord {
            date: d(date),
            verdict: "skip".to_string(),
            reason_code: code.to_string(),
        }
    }

    #[test]
    fn scorecard_windows_confirmation_by_reason_code() {
        let days = vec![
            // Same-day code, rain came.
            skip("2026-06-01", "rain_next_4h"),
            // tomorrow_rain: confirmed by the NEXT day's total.
            skip("2026-06-03", "tomorrow_rain"),
            // rain_3day: the following 3-day sum.
            skip("2026-06-05", "rain_3day"),
            // Not rain family: never scored.
            skip("2026-06-09", "wind_now"),
        ];
        let mut obs = BTreeMap::new();
        obs.insert(d("2026-06-01"), (0.30, 0.25)); // same day: confirmed
        obs.insert(d("2026-06-03"), (0.40, 0.00)); // skip day itself dry
        obs.insert(d("2026-06-04"), (0.00, 0.20)); // next day: confirmed
        obs.insert(d("2026-06-06"), (0.00, 0.03));
        obs.insert(d("2026-06-07"), (0.00, 0.03));
        obs.insert(d("2026-06-08"), (0.00, 0.02)); // 3-day sum 0.08 < SIG: miss
        let card = score_forecast_skips(&days, &obs, d("2026-06-30"), 30);
        assert_eq!(card.scored_days, Some(3));
        assert_eq!(card.confirmed_days, Some(2));
        assert!(
            card.line.contains("rain followed on 2 of 3"),
            "{}",
            card.line
        );
    }

    /// Reactive rain skips (rain already falling or on the ground) are
    /// self-confirming and must NEVER enter the forecast tally; they get
    /// their own counted line instead.
    #[test]
    fn scorecard_reactive_codes_never_enter_forecast_tally() {
        let days = vec![
            skip("2026-06-01", "observed_rain"),
            skip("2026-06-02", "already_wet"),
            skip("2026-06-03", "rain_now"),
            // One real forecast skip so the tallies are distinguishable.
            skip("2026-06-05", "rain_next_4h"),
        ];
        let mut obs = BTreeMap::new();
        // Rain-relevant observations on every reactive day: if they were
        // (wrongly) scored, scored_days would be 4.
        obs.insert(d("2026-06-01"), (0.30, 0.00)); // would count as a false miss
        obs.insert(d("2026-06-02"), (0.00, 0.25)); // would count as a false confirmation
        obs.insert(d("2026-06-03"), (0.30, 0.25));
        obs.insert(d("2026-06-05"), (0.30, 0.25));
        let card = score_forecast_skips(&days, &obs, d("2026-06-30"), 30);
        assert_eq!(
            card.scored_days, None,
            "only the one forecast skip is scorable (under the minimum)"
        );
        assert!(card.line.contains("have 1"), "{}", card.line);
        assert_eq!(card.reactive_days, Some(3));
        assert!(
            card.reactive_line
                .contains("Recent rain prompted skip decisions"),
            "{}",
            card.reactive_line
        );
    }

    #[test]
    fn scorecard_reactive_line_absent_when_no_reactive_days() {
        let days = vec![skip("2026-06-01", "rain_next_4h")];
        let mut obs = BTreeMap::new();
        obs.insert(d("2026-06-01"), (0.30, 0.25));
        let card = score_forecast_skips(&days, &obs, d("2026-06-30"), 30);
        assert_eq!(card.reactive_days, None, "null until a reactive day exists");
        assert!(card.reactive_line.is_empty());
    }

    #[test]
    fn scorecard_leaves_incomplete_windows_unscored() {
        // A tomorrow_rain skip whose next day is not complete yet.
        let days = vec![
            skip("2026-06-10", "tomorrow_rain"),
            skip("2026-06-01", "rain_next_4h"),
            skip("2026-06-02", "rain_next_4h"),
        ];
        let mut obs = BTreeMap::new();
        obs.insert(d("2026-06-01"), (0.30, 0.25));
        obs.insert(d("2026-06-02"), (0.30, 0.25));
        obs.insert(d("2026-06-11"), (0.50, 5.00));
        // last complete day is the 10th: the 11th's total is still partial.
        let card = score_forecast_skips(&days, &obs, d("2026-06-10"), 30);
        assert_eq!(
            card.scored_days, None,
            "2 scored days is under the minimum; counts stay null"
        );
        assert!(card.line.contains("need 3"), "{}", card.line);
    }

    #[test]
    fn scorecard_skips_trivially_dry_same_day_calls() {
        // assess_day contract: obs < WET and pred < SIG is not scored.
        let days = vec![
            skip("2026-06-01", "rain_next_4h"),
            skip("2026-06-02", "rain_next_4h"),
            skip("2026-06-03", "rain_next_4h"),
        ];
        let mut obs = BTreeMap::new();
        obs.insert(d("2026-06-01"), (0.02, 0.00));
        obs.insert(d("2026-06-02"), (0.30, 0.00)); // scored, a miss
        obs.insert(d("2026-06-03"), (0.30, 0.25)); // scored, confirmed
        let card = score_forecast_skips(&days, &obs, d("2026-06-30"), 30);
        assert_eq!(card.scored_days, None, "only 2 scored: under the minimum");
    }

    // ---- ranking / assembly ----

    fn rec_for(field: &str) -> Box<TuningRecommendation> {
        Box::new(TuningRecommendation {
            id: recommendation_id("z", field, &json!(1)),
            field: field.to_string(),
            suggested_value: json!(1),
            headline: format!("set {field}"),
            confidence: "medium".to_string(),
            ..Default::default()
        })
    }

    #[test]
    fn ranking_prefers_cap_then_drift_then_backout_then_interval() {
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Recommend(rec_for("sessions_per_week")),
            interval: CheckOutcome::Recommend(rec_for("soil_texture")),
            drift: Some(CheckOutcome::Recommend(rec_for("root_depth_mm"))),
            backout: Some(CheckOutcome::Recommend(rec_for("precip_rate_mm_hr"))),
        };
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &[],
            0,
            crate::engine::calendar::Calendar::utc(),
        );
        assert_eq!(z.status, "recommendation");
        assert_eq!(z.recommendation.unwrap().field, "sessions_per_week");

        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Pass,
            interval: CheckOutcome::Recommend(rec_for("soil_texture")),
            drift: Some(CheckOutcome::Recommend(rec_for("root_depth_mm"))),
            backout: None,
        };
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &[],
            0,
            crate::engine::calendar::Calendar::utc(),
        );
        assert_eq!(z.recommendation.unwrap().field, "root_depth_mm");
    }

    #[test]
    fn assembly_carries_insufficiency_lines_and_cadence() {
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Pass,
            interval: CheckOutcome::Pass,
            drift: Some(CheckOutcome::Insufficient("need more dry stretches".into())),
            backout: Some(CheckOutcome::Insufficient("need more events".into())),
        };
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            3,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &[],
            0,
            crate::engine::calendar::Calendar::utc(),
        );
        assert_eq!(z.status, "ok");
        assert!(z.lines.iter().any(|l| l.contains("Watered 3 times")));
        assert!(z.lines.iter().any(|l| l.contains("dry stretches")));
        assert!(z.lines.iter().any(|l| l.contains("more events")));
    }

    #[test]
    fn assembly_marks_probe_less_and_ha_bound_zones() {
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Pass,
            interval: CheckOutcome::Pass,
            drift: None,
            backout: None,
        };
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            2,
            true,
            SoilBinding::None,
            &outcomes,
            &[],
            &[],
            0,
            crate::engine::calendar::Calendar::utc(),
        );
        assert!(z
            .lines
            .iter()
            .any(|l| l.contains("soil probe would unlock")));
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            2,
            true,
            SoilBinding::HaEntity,
            &outcomes,
            &[],
            &[],
            0,
            crate::engine::calendar::Calendar::utc(),
        );
        assert!(z
            .lines
            .iter()
            .any(|l| l.contains("History is not available for this probe binding")));
    }

    #[test]
    fn assembly_flags_empty_windows_as_insufficient_data() {
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Insufficient("no runs".into()),
            interval: CheckOutcome::Pass,
            drift: None,
            backout: None,
        };
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            0,
            false,
            SoilBinding::None,
            &outcomes,
            &[],
            &[],
            0,
            crate::engine::calendar::Calendar::utc(),
        );
        assert_eq!(z.status, "insufficient_data");
    }

    // ---- silencing inside the ranked pick ----

    fn permanent(field: &str) -> SilencedRec {
        SilencedRec {
            field: field.into(),
            rec_id: None,
            kind: "permanent".into(),
            until_epoch: None,
        }
    }

    /// Silencing the top-ranked suggestion lets the next-ranked one
    /// surface: dismissal is field-keyed, never zone-wide.
    #[test]
    fn silenced_top_pick_falls_through_to_the_next_ranked() {
        let now = 1_700_000_000;
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Recommend(rec_for("max_run_minutes")),
            interval: CheckOutcome::Recommend(rec_for("soil_texture")),
            drift: None,
            backout: None,
        };
        let silenced = [permanent("max_run_minutes")];
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &silenced,
            now,
            crate::engine::calendar::Calendar::utc(),
        );
        assert_eq!(
            z.recommendation.as_ref().unwrap().field,
            "soil_texture",
            "the lower-ranked suggestion surfaces"
        );
        assert_eq!(z.status, "recommendation");
        assert!(z.dismissed, "the silencing is still marked for Undo");
        assert_eq!(z.dismissed_fields, vec!["max_run_minutes".to_string()]);
        assert_eq!(
            z.lines.last().map(String::as_str),
            Some("1 suggestion dismissed"),
            "the muted annotation is the LAST line (the UI renders it with Undo)"
        );
    }

    /// A fully silenced zone strips the recommendation from the wire
    /// (every count-based consumer, including the weekly push trigger,
    /// reads zero) and reads ok with the muted annotation.
    #[test]
    fn fully_silenced_zone_reads_ok_with_no_recommendation() {
        let now = 1_700_000_000;
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Recommend(rec_for("max_run_minutes")),
            interval: CheckOutcome::Pass,
            drift: None,
            backout: None,
        };
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &[permanent("max_run_minutes")],
            now,
            crate::engine::calendar::Calendar::utc(),
        );
        assert!(z.recommendation.is_none(), "total silencing on the wire");
        assert_eq!(z.status, "ok");
        assert!(z.dismissed);
        // The weekly push trigger counts zones with a recommendation.
        let push_count = [z].iter().filter(|z| z.recommendation.is_some()).count();
        assert_eq!(push_count, 0, "an all-dismissed report emits no push");
    }

    /// A snooze silences only the exact recommendation id inside its
    /// window: a drifted id and an expired snooze both surface again.
    #[test]
    fn snooze_keys_the_exact_id_and_expires_in_assembly() {
        let now = 1_700_000_000;
        let until = now + 30 * 86_400;
        let rec = rec_for("max_run_minutes");
        let snooze = SilencedRec {
            field: "max_run_minutes".into(),
            rec_id: Some(rec.id.clone()),
            kind: "snooze".into(),
            until_epoch: Some(until),
        };
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Recommend(rec),
            interval: CheckOutcome::Pass,
            drift: None,
            backout: None,
        };
        let sl = [snooze];
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &sl,
            now,
            crate::engine::calendar::Calendar::utc(),
        );
        assert!(z.recommendation.is_none());
        assert!(z
            .lines
            .last()
            .unwrap()
            .starts_with("1 suggestion snoozed until "));
        // Past expiry the same id surfaces again.
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &sl,
            until + 1,
            crate::engine::calendar::Calendar::utc(),
        );
        assert!(z.recommendation.is_some());
        assert!(!z.dismissed);
        // A drifted id (different suggestion) is not silenced by the snooze.
        let drifted = SilencedRec {
            rec_id: Some("other-id".into()),
            ..sl[0].clone()
        };
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &[],
            &[drifted],
            now,
            crate::engine::calendar::Calendar::utc(),
        );
        assert!(z.recommendation.is_some());
    }

    /// Balance lines ride between the check lines and the muted
    /// annotation, so the annotation stays last for the UI.
    #[test]
    fn balance_lines_precede_the_muted_annotation() {
        let now = 1_700_000_000;
        let outcomes = ZoneCheckOutcomes {
            cap: CheckOutcome::Recommend(rec_for("max_run_minutes")),
            interval: CheckOutcome::Pass,
            drift: None,
            backout: None,
        };
        let balance = ["Observed rain: 0.00 in over the last 7 days (gauge).".into()];
        let z = assemble_zone(
            "z",
            "Zone",
            14,
            5,
            true,
            SoilBinding::SourceChannel,
            &outcomes,
            &balance,
            &[permanent("max_run_minutes")],
            now,
            crate::engine::calendar::Calendar::utc(),
        );
        let n = z.lines.len();
        assert!(z.lines[n - 2].starts_with("Observed rain:"));
        assert_eq!(z.lines[n - 1], "1 suggestion dismissed");
    }

    /// The observed-rain line names the credited figure ONLY when the
    /// per-day soil cap clipped a day; an unclipped install (credited ==
    /// raw) keeps the identical line it always printed, and the numeric
    /// breakdown audits with the credited term so its arithmetic adds
    /// up to the remainder it prints.
    #[test]
    fn balance_rain_line_names_the_soil_cap_only_when_clipped() {
        let unclipped = crate::model::WaterBudget {
            observed_rain_mm: 0.4 * 25.4,
            observed_rain_credited_mm: 0.4 * 25.4,
            rain_credit_cap_mm: 9.0,
            observed_rain_source: "gauge".into(),
            ..Default::default()
        };
        let lines = balance_term_lines(&unclipped, false);
        assert_eq!(
            lines[0].canonical(),
            "Observed rain: 0.40 in over the last 7 days (gauge)."
        );
        let audit = balance_breakdown_line(&unclipped).canonical();
        assert!(audit.contains("rain 0.40 in"), "{audit}");

        let clipped = crate::model::WaterBudget {
            observed_rain_mm: 1.2 * 25.4,
            observed_rain_credited_mm: 9.0,
            rain_credit_cap_mm: 9.0,
            observed_rain_source: "gauge".into(),
            ..Default::default()
        };
        let lines = balance_term_lines(&clipped, false);
        assert_eq!(
            lines[0].canonical(),
            "Observed rain: 1.20 in over the last 7 days (gauge); 0.35 in counted after \
             the per-day rain cap."
        );
        let audit = balance_breakdown_line(&clipped).canonical();
        assert!(audit.contains("rain 0.35 in"), "{audit}");

        // A legacy row (cap 0 = unknown) never grows the suffix.
        let legacy = crate::model::WaterBudget {
            observed_rain_mm: 1.2 * 25.4,
            observed_rain_source: "gauge".into(),
            ..Default::default()
        };
        let lines = balance_term_lines(&legacy, false);
        assert_eq!(
            lines[0].canonical(),
            "Observed rain: 1.20 in over the last 7 days (gauge)."
        );
    }
}
