// The title row of a zone's detail: the name, what the zone is doing, which
// model and which verdict, and the way to its settings. Below it the sentences
// that say why it does or does not water.

use leptos::prelude::*;

use super::{budget_of, skips, soil_governs, ZoneSource};
use crate::components::ui::{Icon, LiveTab};
use crate::components::units_fmt::UnitPrefs;
use crate::components::verdict::{verdict_label, verdict_token};
use crate::components::zones::card::{
    ceiling_note_text, hold_reason_text, override_days_text, soil_hold_body,
};
use crate::model::{IrrigationSnapshot, RunState, ZoneState};

/// The status pill.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Status {
    label: &'static str,
    class: &'static str,
}

impl Status {
    /// `waiting` is what was asked for on this page and is not confirmed yet:
    /// a run or a stop.
    ///
    /// A zone the engine will SKIP must not read "SCHEDULED" even when it
    /// carries a leftover planned duration: the skip verdict is the truth, so
    /// it reads "SKIPPING" (after the in-flight/running states, which still
    /// take precedence). (T4) Matches the zone card's status pill.
    fn of(snap: &IrrigationSnapshot, zone: &ZoneState, waiting: Option<bool>) -> Self {
        let running = zone.is_running_or_unconfirmed();
        let (label, class) = match waiting {
            Some(true) if !running => (
                "STARTING…",
                "zone-detail__status zone-detail__status--pending",
            ),
            Some(false) if running => (
                "STOPPING…",
                "zone-detail__status zone-detail__status--pending",
            ),
            _ if zone.run_state() == RunState::Unconfirmed => (
                "RUNNING, UNCONFIRMED",
                "zone-detail__status zone-detail__status--running",
            ),
            _ if running => (
                "RUNNING",
                "zone-detail__status zone-detail__status--running",
            ),
            _ if skips(zone) => (
                "SKIPPING",
                "zone-detail__status zone-detail__status--skipping",
            ),
            _ if zone.planned_run_seconds > 0 => (
                "SCHEDULED",
                "zone-detail__status zone-detail__status--scheduled",
            ),
            _ if held(snap, zone, waiting) => {
                ("SKIPPED", "zone-detail__status zone-detail__status--held")
            }
            _ => ("IDLE", "zone-detail__status zone-detail__status--idle"),
        };
        Self { label, class }
    }
}

/// Why the allocator planned nothing for this zone, in its own words.
fn budget_reason<'a>(snap: &'a IrrigationSnapshot, zone: &ZoneState) -> Option<&'a str> {
    budget_of(snap, zone)
        .filter(|b| b.today_seconds == 0 && !b.today_reason.is_empty())
        .map(|b| b.today_reason.as_str())
}

fn suppressed_today(zone: &ZoneState) -> bool {
    zone.smart_suppressed
        .as_ref()
        .is_some_and(|x| x.active_today)
}

/// A zone the weekly budget zeroed is not idle: the engine decided about it
/// and names the gate. Matches the zone card's pill. An Override schedule
/// covering today zeroes the plan AFTER the allocator sized it, so it leaves
/// no reason behind and has to be its own hold signal or the zone reads IDLE
/// on the one day the schedule explains everything.
fn held(snap: &IrrigationSnapshot, zone: &ZoneState, waiting: Option<bool>) -> bool {
    (budget_reason(snap, zone).is_some() || suppressed_today(zone))
        && zone.planned_run_seconds == 0
        && !zone.is_running_or_unconfirmed()
        && !skips(zone)
        && waiting.is_none()
}

/// Whether the soil panel below stands and governs (it needs the soil block).
/// It then already narrates the hold and the clamp in plain, unit-converted
/// sentences, so the standalone notes stand down on this page rather than
/// stating the same fact twice in two registers. The card keeps both notes: no
/// panel exists there. An Override suppression still surfaces here in full;
/// the panel never names schedules.
fn soil_panel_says_it(snap: &IrrigationSnapshot, zone: &ZoneState) -> bool {
    soil_governs(snap, zone) && budget_of(snap, zone).is_some_and(|b| b.soil_depletion_mm.is_some())
}

/// What held the zone today.
fn hold_note(
    snap: &IrrigationSnapshot,
    zone: &ZoneState,
    waiting: Option<bool>,
    prefs: UnitPrefs,
) -> Option<String> {
    let told_below = soil_panel_says_it(snap, zone) && !suppressed_today(zone);
    if told_below || !held(snap, zone, waiting) {
        return None;
    }
    // A schedule covering today outranks the allocator's sentence: the
    // suppression overwrote the allocator's number, so its reason describes a
    // plan that is not what zeroed the zone. A held soil row composes its body
    // client-side from the structured soil fields (unit-aware, no stacked wire
    // lead-ins).
    let composed = budget_of(snap, zone).and_then(|b| soil_hold_body(b, prefs));
    // The also-held sentence names the soil model only when the soil
    // composition actually produced the body (a governed-but-starved zone's
    // reason is the weekly allocator's and reads as such).
    let soil = composed.is_some();
    let body = composed.or_else(|| budget_reason(snap, zone).map(str::to_string));
    Some(hold_reason_text(
        zone.smart_suppressed.as_ref(),
        body.as_deref(),
        soil,
    ))
}

/// A partial ceiling clamp on a run that still waters: the composed
/// delivered-of-target sentence renders beside the nonzero minutes it explains
/// (the zero-headroom day rides the hold above). Suppressed when the soil
/// panel renders: the panel states the clamp and carries the same numbers as
/// its second line.
fn ceiling_note(snap: &IrrigationSnapshot, zone: &ZoneState, prefs: UnitPrefs) -> Option<String> {
    if soil_panel_says_it(snap, zone) {
        return None;
    }
    budget_of(snap, zone).and_then(|b| ceiling_note_text(b, prefs))
}

/// The hold line names WHICH schedule; this line names HOW OFTEN, so it stays
/// on the day the Override fires. It shortens to the frequency alone when the
/// hold line already named today's schedule, so the pane does not say it twice.
fn override_note(
    snap: &IrrigationSnapshot,
    zone: &ZoneState,
    waiting: Option<bool>,
) -> Option<String> {
    zone.smart_suppressed
        .as_ref()
        .filter(|x| !x.weekdays.is_empty())
        .map(|x| override_days_text(x, held(snap, zone, waiting) && x.active_today))
}

/// The model chip, mixed installs only: rendered when this zone's effective
/// model differs from the engine default, matching the zone card's chip so the
/// list and the detail narrate the pin the same way.
fn model_chip(snap: &IrrigationSnapshot, zone: &ZoneState) -> Option<&'static str> {
    let default = &snap.engine_scheduling_model;
    budget_of(snap, zone)
        .map(|b| &b.scheduling_model)
        .filter(|m| !m.is_empty() && !default.is_empty() && *m != default)
        .map(|m| if m == "soil" { "SOIL" } else { "WEEKLY" })
}

/// One sentence, there only while there is something to say.
#[component]
fn Note(text: Memo<Option<String>>, class: &'static str) -> impl IntoView {
    move || text.get().map(|text| view! { <p class=class>{text}</p> })
}

#[component]
pub(super) fn ZoneHead(
    zone: ZoneSource,
    /// A run or a stop asked for here and not confirmed yet.
    waiting: Memo<Option<bool>>,
    prefs: Signal<UnitPrefs>,
    alone: bool,
) -> impl IntoView {
    let name = zone.memo(|_, z| z.name.clone());
    let status = zone.memo(move |s, z| Status::of(s, z, waiting.get()));
    let chip = zone.memo(model_chip);
    // Per-zone verdict (decide_per_zone): colored pill + reason line.
    let verdict = zone.memo(|_, z| {
        z.verdict
            .as_ref()
            .map(|v| (verdict_token(&v.verdict), verdict_label(&v.verdict)))
    });
    // P2 units architecture: render the reason unit-aware from the structured
    // ZoneVerdict (soil reasons are percent / unit-invariant; global-bound
    // reasons fall back to baked).
    let reason = zone.memo(move |_, z| {
        z.verdict
            .as_ref()
            .filter(|v| !v.reason.is_empty())
            .map(|v| crate::reason_render::render_zone_reason(v, prefs.get()))
    });
    let hold = zone.memo(move |s, z| hold_note(s, z, waiting.get(), prefs.get()));
    let ceiling = zone.memo(move |s, z| ceiling_note(s, z, prefs.get()));
    let days = zone.memo(move |s, z| override_note(s, z, waiting.get()));
    view! {
        <header class="zone-detail__head">
            // Beside the list the page's title is "Zones".
            {if alone {
                view! {
                    <LiveTab tab=Signal::derive(move || format!("{} · Zones", name.get()))/>
                    <h1 class="zone-detail__name">{move || name.get()}</h1>
                }.into_any()
            } else {
                view! { <h2 class="zone-detail__name">{move || name.get()}</h2> }.into_any()
            }}
            <span class=move || status.get().class>{move || status.get().label}</span>
            {move || chip.get().map(|label| view! { <span class="plain-kind">{label}</span> })}
            {move || verdict.get().map(|(color, label)| view! {
                <span class="zone-detail__verdict" style=format!("--vc:{color}")>{label}</span>
            })}
            <a
                class="zone-detail__edit"
                href=format!("?edit={}", zone.slug)
                title="Species, soil, sprinkler, sensor assignment, budgets"
            >
                <Icon name="settings" size=14/>
                "Edit zone"
            </a>
        </header>
        <Note text=reason class="zone-detail__verdict-reason"/>
        <Note text=hold class="zone-detail__reason zone-detail__reason--budget"/>
        <Note text=ceiling class="zone-detail__reason zone-detail__reason--budget"/>
        <Note text=days class="zone-detail__reason zone-detail__reason--suppressed"/>
    }
}

#[cfg(test)]
mod tests {
    use super::super::yard;
    use super::*;
    use crate::model::{SmartSuppression, WaterBudget, ZoneVerdict};

    fn zone() -> ZoneState {
        ZoneState {
            slug: "back".into(),
            running_known: true,
            ..Default::default()
        }
    }

    fn label(zone: ZoneState, budget: Option<WaterBudget>, waiting: Option<bool>) -> &'static str {
        let snap = yard(zone, budget);
        Status::of(&snap, &snap.zones[0], waiting).label
    }

    #[test]
    fn the_pill_names_what_was_asked_then_what_runs_then_the_plan() {
        let running = || ZoneState {
            running: true,
            ..zone()
        };
        assert_eq!(label(zone(), None, None), "IDLE");
        assert_eq!(label(zone(), None, Some(true)), "STARTING…");
        assert_eq!(label(running(), None, Some(true)), "RUNNING");
        assert_eq!(label(running(), None, Some(false)), "STOPPING…");
        assert_eq!(label(zone(), None, Some(false)), "IDLE");
        // Commanded on, on a controller that cannot say.
        let silent = ZoneState {
            running_known: false,
            ledger_running: true,
            ..zone()
        };
        assert_eq!(label(silent, None, None), "RUNNING, UNCONFIRMED");
        let planned = ZoneState {
            planned_run_seconds: 600,
            ..zone()
        };
        assert_eq!(label(planned.clone(), None, None), "SCHEDULED");
        // A leftover plan does not outrank the skip.
        let skipping = ZoneState {
            verdict: Some(ZoneVerdict {
                verdict: "skip".into(),
                ..Default::default()
            }),
            ..planned
        };
        assert_eq!(label(skipping, None, None), "SKIPPING");
    }

    #[test]
    fn a_zone_the_plan_left_out_is_skipped_and_says_why() {
        let p = UnitPrefs::default();
        let zeroed = WaterBudget {
            today_reason: "covered by prior watering".into(),
            ..Default::default()
        };
        let snap = yard(zone(), Some(zeroed.clone()));
        let z = &snap.zones[0];
        assert_eq!(Status::of(&snap, z, None).label, "SKIPPED");
        assert_eq!(
            hold_note(&snap, z, None, p).as_deref(),
            Some("Not watering today: covered by prior watering")
        );
        // A run asked for here ends the hold.
        assert_eq!(hold_note(&snap, z, Some(true), p), None);

        // The soil panel says it itself, except which schedule it was.
        let soil = WaterBudget {
            scheduling_model: "soil".into(),
            soil_depletion_mm: Some(5.2),
            ..zeroed
        };
        let snap = yard(zone(), Some(soil.clone()));
        assert_eq!(hold_note(&snap, &snap.zones[0], None, p), None);
        let covered = ZoneState {
            smart_suppressed: Some(SmartSuppression {
                weekdays: vec![1],
                schedules: vec!["Lawn Days".into()],
                active_today: true,
            }),
            ..zone()
        };
        let snap = yard(covered, Some(soil));
        let z = &snap.zones[0];
        let note = hold_note(&snap, z, None, p).unwrap();
        assert!(note.contains("Override schedule Lawn Days"), "{note}");
        assert_eq!(
            override_note(&snap, z, None).as_deref(),
            Some("Automatic watering is off on Mon.")
        );
    }
}
