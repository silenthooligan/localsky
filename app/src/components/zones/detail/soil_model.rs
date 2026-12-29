// The soil model's plan for this zone, in sentences.

use leptos::prelude::*;

use super::{budget_of, skips, soil_governs, PanelTitle, ZoneSource};
use crate::components::units_fmt::{depth_phrase_mm, UnitPrefs};
use crate::components::zones::card::ceiling_note_text;
use crate::model::{IrrigationSnapshot, ZoneState};

/// The soil-model block: the soil plan for this zone, computed on every
/// install. While the weekly plan governs it is a preview; on a soil-governed
/// zone it states that it governs.
#[derive(Debug, Clone, Default, PartialEq)]
struct SoilModel {
    governs: bool,
    /// The plan, a paragraph each.
    lines: Vec<String>,
    /// How far to trust it, below the plan.
    notes: Vec<&'static str>,
}

impl SoilModel {
    fn of(snap: &IrrigationSnapshot, z: &ZoneState, p: UnitPrefs) -> Option<Self> {
        let b = budget_of(snap, z)?;
        let governs = soil_governs(snap, z);
        // A governed zone with NO soil block is the cold-start window every
        // adopter passes through (the evidence-starved guard publishes
        // absence): the panel renders a gathering-evidence state instead of
        // silently vanishing, because an owner who just switched sees nothing
        // change otherwise. A weekly zone with no block renders nothing.
        let Some(depletion_mm) = b.soil_depletion_mm else {
            return governs.then(|| Self {
                governs,
                lines: vec![
                    "The soil model estimates a range while the starting water balance is \
                     uncertain. Water use, rain, and completed runs narrow that range; the \
                     current plan below explains whether watering is justified."
                        .into(),
                ],
                notes: Vec::new(),
            });
        };
        // Today's crop water use for the next-watering estimate, through the
        // ENGINE's own ETc: ET0 times this zone's Kc with no additional
        // weather multiplier: the reference ET already accounts for the
        // atmosphere's demand. Absent ET0 omits the estimate rather than
        // fabricating one.
        let etc_today_mm = snap.forecast.eto_today_mm.map(|e| {
            let m = z.math.as_ref();
            crate::engine::etc_mm(
                e,
                m.map(|m| m.kc).unwrap_or(1.0),
                m.map(|m| m.heat_mult).unwrap_or(1.0),
            )
        });
        // The ladder's hold, governed zones only: the panel must agree with
        // the SKIPPING pill. The verdict reason may be empty; the copy
        // degrades to a bare hold sentence there.
        let held_reason = z
            .verdict
            .as_ref()
            .filter(|_| governs && skips(z))
            .map(|v| crate::reason_render::render_zone_reason(v, p));
        // On a governed zone the panel states what DISPATCHES: the
        // post-seasonal-dial seconds (`planned_run_seconds`, what
        // `apply_budget_plan` produced), naming the dial when it changed the
        // figure, so this panel and the Planned tile above it state one
        // number. The shadow preview keeps the pre-dial soil figure: no
        // dispatched number exists there to disagree with. A governed zone an
        // Override zeroed keeps the soil figure too; the hold note above names
        // the schedule that zeroed it.
        let soil_mins = (b.soil_planned_seconds + 30) / 60;
        let (shown_seconds, dial_scaled) =
            if governs && b.soil_planned_seconds > 0 && z.planned_run_seconds > 0 {
                (
                    z.planned_run_seconds,
                    (z.planned_run_seconds + 30) / 60 != soil_mins,
                )
            } else {
                (b.soil_planned_seconds, false)
            };
        let deferred_reason = match b.soil_deferred_kind {
            // The engine's sentence goes on with the rain expected; a page
            // says it shorter.
            Some(crate::engine::soil_schedule::SoilDeferKind::ForecastRain) => {
                Some("the rain in the forecast should be enough".to_string())
            }
            _ => b.soil_deferred_reason.as_deref().map(|reason| {
                crate::reason_render::render_hold(reason, &b.soil_deferred_reason_text, p)
            }),
        };
        let (status_line, next_line) = soil_preview_lines(
            governs,
            shown_seconds,
            b.soil_due,
            deferred_reason.as_deref(),
            b.soil_ceiling_binding,
            // The row's session_capped is the soil plan's flag only on a
            // governed row; the weekly-governed shadow preview keeps its
            // unqualified sentence.
            governs && b.session_capped,
            held_reason.as_deref(),
            depletion_mm,
            b.soil_raw_mm.unwrap_or(0.0),
            etc_today_mm,
            dial_scaled,
            p,
        );
        // The clamp's numbers, folded in as the panel's second line on the day
        // the explicit weekly target shorts a governed run (the standalone
        // note above is suppressed while this panel renders).
        let ceiling_line = ceiling_note_text(b, p);
        // The first post-starvation mornings publish a deficit built mostly on
        // the assumed-dry fallback; when those days dominate the replay window
        // the panel says so, and the clause drops on its own as measured
        // coverage accumulates past the assumption.
        let early_estimate = (b.soil_fallback_days > b.soil_evidence_days).then_some(
            "Early estimate: days without measurements are assumed dry; the \
             figures get better with every measured day.",
        );
        // The preview keeps its explanatory note; the governed state is
        // carried by the pill in the head.
        let govern_line = (!governs).then_some(
            "This zone waters by its weekly target. This is what it would do if it \
             watered by its soil.",
        );
        Some(Self {
            governs,
            lines: [Some(status_line), ceiling_line, next_line]
                .into_iter()
                .flatten()
                .collect(),
            notes: [early_estimate, govern_line]
                .into_iter()
                .flatten()
                .collect(),
        })
    }
}

#[component]
pub(super) fn SoilModelPanel(
    zone: ZoneSource,
    prefs: Signal<UnitPrefs>,
    alone: bool,
) -> impl IntoView {
    let model = zone.memo(move |s, z| SoilModel::of(s, z, prefs.get()));
    let shown = Memo::new(move |_| model.with(Option::is_some));
    let governs = Memo::new(move |_| model.with(|m| m.as_ref().is_some_and(|m| m.governs)));
    move || {
        shown.get().then(|| {
            view! {
                <section class="zone-detail__panel">
                    <PanelTitle alone>
                        "Soil model"
                        <span class=move || if governs.get() {
                            "zone-detail__panel-pill zone-detail__panel-pill--governs"
                        } else {
                            "zone-detail__panel-pill zone-detail__panel-pill--preview"
                        }>{move || if governs.get() { "In use" } else { "Preview" }}</span>
                    </PanelTitle>
                    {move || model.get().map(|m| view! {
                        {m.lines.into_iter().map(|l| view! { <p class="zone-detail__reason">{l}</p> }).collect_view()}
                        {m.notes.into_iter().map(|l| view! { <p class="zone-detail__panel-note">{l}</p> }).collect_view()}
                    })}
                </section>
            }
        })
    }
}

/// The soil-model block's sentences: the status line and the optional
/// next-watering estimate. Pure so the copy is pinned by tests.
/// `etc_today_mm` is today's crop water use (published ET0 times this
/// zone's Kc); when absent or non-positive the estimate is omitted
/// rather than fabricated. Wire reason strings carry their own prefixes
/// ("deferred: ", "waits for tomorrow: "), stripped here so the sentence
/// does not stack two lead-ins. `session_capped` and `ceiling_binding`
/// name the clamp that shorted a nonzero run, so a partial delivery is
/// never described as a full refill. `held_reason` is Some when the
/// skip ladder holds this governed zone today (the verdict reason,
/// possibly empty): the panel must not promise "Waters about N min
/// today" beside a SKIPPING pill. `dial_scaled` says the caller's
/// seconds are the post-seasonal-dial dispatch figure and the dial
/// changed them, so the sentence names the dial instead of stating a
/// number the soil arithmetic alone does not explain.
#[allow(clippy::too_many_arguments)]
fn soil_preview_lines(
    governs: bool,
    planned_seconds: u32,
    due: bool,
    deferred_reason: Option<&str>,
    ceiling_binding: bool,
    session_capped: bool,
    held_reason: Option<&str>,
    depletion_mm: f64,
    raw_mm: f64,
    etc_today_mm: Option<f64>,
    dial_scaled: bool,
    prefs: UnitPrefs,
) -> (String, Option<String>) {
    let dep = depth_phrase_mm(depletion_mm, prefs);
    // Name the seasonal dial when it changed the minutes the sentence
    // states, so the figure cannot silently disagree with the soil
    // arithmetic the panel describes.
    let with_dial = |s: String| -> String {
        if dial_scaled {
            format!(
                "{}; the seasonal adjustment scaled the minutes.",
                s.trim_end_matches('.')
            )
        } else {
            s
        }
    };
    if planned_seconds > 0 {
        let mins = (planned_seconds + 30) / 60;
        if governs {
            if let Some(hold) = held_reason {
                // The ladder holds this zone today (wind, freeze, rain
                // now, saturation): reflect the effective verdict, the
                // same skip awareness the Planned tile carries.
                let lead = if hold.is_empty() {
                    "No watering today.".to_string()
                } else {
                    format!("No watering today: {hold}.")
                };
                return (
                    with_dial(format!(
                        "{lead} Waters about {mins} min when conditions allow, putting back \
                         the {dep} the soil is missing."
                    )),
                    None,
                );
            }
        }
        let verb = if governs { "Waters" } else { "Would water" };
        if ceiling_binding {
            return (
                with_dial(format!(
                    "{verb} about {mins} min today toward the {dep} the soil is missing, limited by the \
                     weekly target."
                )),
                None,
            );
        }
        if session_capped {
            return (
                with_dial(format!(
                    "{verb} about {mins} min today toward the {dep} the soil is missing, limited by \
                     your longest run; the rest carries to tomorrow."
                )),
                None,
            );
        }
        return (
            with_dial(format!(
                "{verb} about {mins} min today, putting back the {dep} the soil is missing."
            )),
            None,
        );
    }
    if due {
        let verb = if governs {
            "No watering"
        } else {
            "Would skip watering"
        };
        // The rare due-and-zero shape with no wire reason and no ceiling
        // degrades to the bare verb rather than the tautology "the plan
        // holds today" explains nothing with.
        let Some(reason) = deferred_reason
            .map(|r| {
                let r = r.strip_prefix(crate::voice::REASON_DEFERRED).unwrap_or(r);
                r.strip_prefix(crate::voice::REASON_WAITS_FOR_TOMORROW)
                    .unwrap_or(r)
                    .to_string()
            })
            .or_else(|| {
                ceiling_binding.then(|| "this week's target is already reached".to_string())
            })
        else {
            return (format!("{verb} today."), None);
        };
        return (format!("{verb} today: {reason}."), None);
    }
    let raw = depth_phrase_mm(raw_mm, prefs);
    let verb = if governs {
        "No watering"
    } else {
        "Would skip watering"
    };
    let status = format!("{verb} today: the soil is missing {dep}, and watering starts at {raw}.");
    let next = etc_today_mm.filter(|e| *e > 0.0).map(|etc| {
        let days = ((raw_mm - depletion_mm).max(0.0) / etc).ceil().max(1.0) as i64;
        let verb = if governs { "Waters" } else { "Would water" };
        if days == 1 {
            format!("{verb} next in about 1 day at today's drying rate.")
        } else {
            format!("{verb} next in about {days} days at today's drying rate.")
        }
    });
    (status, next)
}

#[cfg(test)]
mod tests {
    use super::super::yard;
    use super::*;
    use crate::model::{WaterBudget, ZoneVerdict};

    fn governed(budget: WaterBudget) -> IrrigationSnapshot {
        yard(
            ZoneState {
                slug: "back".into(),
                planned_run_seconds: 1_200,
                ..Default::default()
            },
            Some(WaterBudget {
                scheduling_model: "soil".into(),
                ..budget
            }),
        )
    }

    /// The panel states the minutes that are dispatched, on a zone the model
    /// governs, and says so when the seasonal adjustment changed them.
    #[test]
    fn the_panel_and_the_planned_tile_state_one_number() {
        let p = UnitPrefs::default();
        let budget = WaterBudget {
            soil_depletion_mm: Some(5.2),
            soil_planned_seconds: 1_560,
            soil_due: true,
            ..Default::default()
        };
        let mut snap = governed(budget.clone());
        let model = SoilModel::of(&snap, &snap.zones[0], p).unwrap();
        assert!(model.governs);
        assert_eq!(
            model.lines,
            [
                "Waters about 20 min today, putting back the 0.20\" the soil is missing; the seasonal \
              adjustment scaled the minutes."
            ]
        );
        assert!(model.notes.is_empty());

        // Held by a skip rule: the sentence agrees with the SKIPPING pill.
        snap.zones[0].verdict = Some(ZoneVerdict {
            verdict: "skip".into(),
            reason: "wind 22 mph".into(),
            ..Default::default()
        });
        let model = SoilModel::of(&snap, &snap.zones[0], p).unwrap();
        assert!(model.lines[0].starts_with("No watering today: wind 22 mph."));

        // A preview keeps its own figure and says that it is one.
        snap = yard(snap.zones[0].clone(), Some(budget));
        let model = SoilModel::of(&snap, &snap.zones[0], p).unwrap();
        assert!(!model.governs);
        assert!(model.lines[0].starts_with("Would water about 26 min today"));
        assert_eq!(model.notes.len(), 1);
    }

    /// Without a balance a governed zone says what it is waiting for. A weekly
    /// zone has nothing to preview.
    #[test]
    fn a_model_without_evidence_is_told_from_no_model() {
        let p = UnitPrefs::default();
        let mut snap = governed(WaterBudget::default());
        let model = SoilModel::of(&snap, &snap.zones[0], p).unwrap();
        assert!(model.lines[0].starts_with("The soil model estimates a range"));
        snap.water_budgets[0].scheduling_model = "weekly".into();
        assert_eq!(SoilModel::of(&snap, &snap.zones[0], p), None);
        snap.water_budgets.clear();
        assert_eq!(SoilModel::of(&snap, &snap.zones[0], p), None);
    }

    /// The soil block's copy is user-facing; pin each shape. Imperial
    /// prefs (the default) render depths as inches with the flush glyph.
    #[test]
    fn soil_preview_planned_run_states_the_refill() {
        let p = UnitPrefs::default();
        let (status, next) = soil_preview_lines(
            false, 1560, true, None, false, false, None, 5.2, 4.5, None, false, p,
        );
        assert_eq!(
            status,
            "Would water about 26 min today, putting back the 0.20\" the soil is missing."
        );
        assert!(next.is_none());
        // The governed variant states the action, not the hypothesis.
        let (status, _) = soil_preview_lines(
            true, 1560, true, None, false, false, None, 5.2, 4.5, None, false, p,
        );
        assert_eq!(
            status,
            "Waters about 26 min today, putting back the 0.20\" the soil is missing."
        );
    }

    /// A holding zone gets the trigger framing plus the drying-rate
    /// estimate; the estimate is omitted when no ETc resolved, never
    /// fabricated.
    #[test]
    fn soil_preview_holding_zone_estimates_next_watering() {
        let p = UnitPrefs::default();
        let (status, next) = soil_preview_lines(
            true,
            0,
            false,
            None,
            false,
            false,
            None,
            2.0,
            6.0,
            Some(2.0),
            false,
            p,
        );
        assert_eq!(
            status,
            "No watering today: the soil is missing 0.08\", and watering starts at 0.24\"."
        );
        assert_eq!(
            next.as_deref(),
            Some("Waters next in about 2 days at today's drying rate.")
        );
        let (_, next) = soil_preview_lines(
            false, 0, false, None, false, false, None, 2.0, 6.0, None, false, p,
        );
        assert!(next.is_none(), "no ETc, no estimate");
        // Metric prefs carry the unit with a space.
        let metric = UnitPrefs {
            rain_mm: true,
            ..Default::default()
        };
        let (status, _) = soil_preview_lines(
            false, 0, false, None, false, false, None, 2.0, 6.0, None, false, metric,
        );
        assert_eq!(
            status,
            "Would skip watering today: the soil is missing 2.0 mm, and watering starts at 6.0 mm."
        );
    }

    /// Wire reasons carry their own lead-ins; the sentence strips them so
    /// the block never reads "hold today: deferred: ...".
    #[test]
    fn soil_preview_strips_wire_reason_prefixes() {
        let p = UnitPrefs::default();
        let (status, _) = soil_preview_lines(
            false,
            0,
            true,
            Some("deferred: forecast rain refills the deficit (3.2 of 5.1 mm expected)"),
            false,
            false,
            None,
            5.2,
            4.5,
            None,
            false,
            p,
        );
        assert_eq!(
            status,
            "Would skip watering today: forecast rain refills the deficit (3.2 of 5.1 mm expected)."
        );
        let (status, _) = soil_preview_lines(
            true,
            0,
            true,
            Some(
                "waits for tomorrow: the morning window fits 1 of 3 zones that need water, \
                 most depleted first",
            ),
            false,
            false,
            None,
            5.2,
            4.5,
            None,
            false,
            p,
        );
        assert_eq!(
            status,
            "No watering today: the morning window fits 1 of 3 zones that need water, most \
             depleted first."
        );
        // Due, zero seconds, no wire reason: the weekly ceiling at zero
        // headroom is the one remaining shape.
        let (status, _) = soil_preview_lines(
            false, 0, true, None, true, false, None, 5.2, 4.5, None, false, p,
        );
        assert_eq!(
            status,
            "Would skip watering today: this week's target is already reached."
        );
    }

    /// A partial clamp is never described as a full refill: the ceiling
    /// branch names the ceiling, the run-cap branch names the carry, and
    /// only an unclamped run claims to refill the deficit. The first
    /// shape mirrors the demo side_yard state (nonzero seconds with the
    /// ceiling binding), which used to render the plain refill sentence.
    #[test]
    fn soil_preview_partial_clamps_name_the_clamp() {
        let p = UnitPrefs::default();
        let (status, next) = soil_preview_lines(
            true, 1560, true, None, true, false, None, 5.2, 4.5, None, false, p,
        );
        assert_eq!(
            status,
            "Waters about 26 min today toward the 0.20\" the soil is missing, limited by the weekly \
             target."
        );
        assert!(next.is_none());
        // Run-cap short without the ceiling: the carry is named.
        let (status, _) = soil_preview_lines(
            true, 3600, true, None, false, true, None, 9.0, 4.5, None, false, p,
        );
        assert_eq!(
            status,
            "Waters about 60 min today toward the 0.35\" the soil is missing, limited by your longest \
             run; the rest carries to tomorrow."
        );
        // The weekly-governed preview keeps the conditional verb.
        let (status, _) = soil_preview_lines(
            false, 1560, true, None, true, false, None, 5.2, 4.5, None, false, p,
        );
        assert_eq!(
            status,
            "Would water about 26 min today toward the 0.20\" the soil is missing, limited by the \
             weekly target."
        );
    }

    /// The governed panel states the post-seasonal-dial minutes (what
    /// dispatches), and names the dial when it changed the figure, so
    /// the panel and the Planned tile can never disagree by the dial's
    /// percentage.
    #[test]
    fn soil_preview_names_the_dial_when_it_scaled_the_minutes() {
        let p = UnitPrefs::default();
        // 1560s pre-dial at 80% -> the caller passes the 1248s dispatch
        // figure with the dial flag set.
        let (status, _) = soil_preview_lines(
            true, 1248, true, None, false, false, None, 5.2, 4.5, None, true, p,
        );
        assert_eq!(
            status,
            "Waters about 21 min today, putting back the 0.20\" the soil is missing; the seasonal \
             adjustment scaled the minutes."
        );
        // The clamped shapes carry the same clause.
        let (status, _) = soil_preview_lines(
            true, 1248, true, None, true, false, None, 5.2, 4.5, None, true, p,
        );
        assert_eq!(
            status,
            "Waters about 21 min today toward the 0.20\" the soil is missing, limited by the weekly \
             target; the seasonal adjustment scaled the minutes."
        );
    }

    /// The rare due-and-zero shape with no wire reason and no ceiling
    /// degrades to the bare verb instead of the old tautology ("Holds
    /// today: the plan holds today.").
    #[test]
    fn soil_preview_degenerate_hold_is_the_bare_verb() {
        let p = UnitPrefs::default();
        let (status, _) = soil_preview_lines(
            true, 0, true, None, false, false, None, 5.2, 4.5, None, false, p,
        );
        assert_eq!(status, "No watering today.");
        let (status, _) = soil_preview_lines(
            false, 0, true, None, false, false, None, 5.2, 4.5, None, false, p,
        );
        assert_eq!(status, "Would skip watering today.");
    }

    /// The ladder's hold outranks the refill promise: a governed zone
    /// with planned seconds and a skip verdict says it holds today and
    /// what happens when conditions allow, matching the SKIPPING pill on
    /// the same page.
    #[test]
    fn soil_preview_reflects_a_ladder_hold() {
        let p = UnitPrefs::default();
        let (status, next) = soil_preview_lines(
            true,
            1560,
            true,
            None,
            false,
            false,
            Some("Wind 28 mph now"),
            5.2,
            4.5,
            None,
            false,
            p,
        );
        assert_eq!(
            status,
            "No watering today: Wind 28 mph now. Waters about 26 min when conditions allow, \
             putting back the 0.20\" the soil is missing."
        );
        assert!(next.is_none());
        // An empty verdict reason degrades to the bare hold sentence.
        let (status, _) = soil_preview_lines(
            true,
            1560,
            true,
            None,
            false,
            false,
            Some(""),
            5.2,
            4.5,
            None,
            false,
            p,
        );
        assert_eq!(
            status,
            "No watering today. Waters about 26 min when conditions allow, putting back the \
             0.20\" the soil is missing."
        );
    }
}
