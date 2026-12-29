// 7-day forward verdict strip. Each cell shows: weekday, weather glyph,
// temp range, precip × probability, and a colored border keyed to the
// predicted verdict, following the one-meaning-per-color language (Task D):
// teal=run, blue=skip-rain/wet, red=skip-freeze and skip-wind (the
// alert/stop family), amber=run-extended (heat). Clicking/hovering a cell
// surfaces the reason. The data comes from the server-precomputed
// `seven_day_verdicts` field on IrrigationSnapshot, so the strip
// reflects exactly what the morning skip-check would decide if today's
// conditions matched that day's forecast.

use crate::components::forecast::glyph::weather_code_glyph;
use crate::components::ui::HelpHint;
use crate::components::units_fmt::{
    fmt_optional_rain_amount, fmt_optional_temp_short, optional_temp_value, temp_unit,
    use_unit_prefs, UnitPrefs,
};
use crate::model::{DayVerdict, IrrigationSnapshot};
use crate::timefmt::format_wday_short;
use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

#[component]
pub fn VerdictStrip(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    let prefs = use_unit_prefs();
    view! {
        <section class="verdict-strip">
            <header class="verdict-strip-head">
                <h3 class="verdict-strip-title">
                    "The next 7 days"
                    <HelpHint topic="verdict-strip"/>
                </h3>
                <span class="verdict-strip-subtitle">
                    "Today's decision and what the weather allows after it"
                </span>
            </header>
            <div class="verdict-strip-cells" role="region" aria-live="polite" aria-label="Watering in the next 7 days">
                {move || {
                    // Use a plain iter+collect rather than <For>. The strip
                    // is a fixed-shape 7-cell layout; the SSR-rendered DOM
                    // and the hydrate-initial Vec wouldn't reconcile cleanly
                    // through <For>'s keyed reconciler (SSR has 7 cells,
                    // hydrate starts with an empty Vec until the SSE
                    // snapshot arrives, that's a structural mismatch the
                    // <For> reconciler can't bridge without nuking the
                    // root subtree's other event handlers, which was
                    // killing the top-nav click handlers).
                    let p = prefs.get();
                    let s = snap.get();
                    // This strip is the irrigation page's LEAD element, so a
                    // blank band before the first snapshot reads as broken.
                    // Render 7 shimmer cells (the same skeleton primitive the
                    // daily-forecast row uses) until the verdicts arrive.
                    if s.seven_day_verdicts.is_empty() {
                        // ForecastPending renders 7 shimmer tiles (the grid
                        // sizes them via display:contents) for a grace period,
                        // then an honest "provider hasn't answered" note, so a
                        // forecast outage doesn't shimmer here forever. The
                        // verdicts need a forecast to exist, so "no verdicts"
                        // past the grace window IS a forecast-supply problem.
                        return vec![view! {
                            <crate::components::forecast::ForecastPending
                                variant="tiles"
                                what="outlook"
                            />
                        }
                        .into_any()];
                    }
                    // Deployment IANA tz for the weekday labels (24h local,
                    // not the viewer's browser zone). Empty -> browser-local.
                    let tz = s.timezone.clone();
                    s.seven_day_verdicts
                        .into_iter()
                        .map(|v| view! { <VerdictCell v=v prefs=p tz=tz.clone()/> }.into_any())
                        .collect::<Vec<_>>()
                }}
            </div>
        </section>
    }
}

#[component]
fn VerdictCell(v: DayVerdict, prefs: UnitPrefs, tz: String) -> impl IntoView {
    let weekday = format_weekday(v.time_epoch, v.day_offset, &tz);
    let glyph = weather_code_glyph(v.weather_code, true).0;
    let kind_class = match v.verdict.as_str() {
        "skip" => verdict_skip_class(&v),
        "run_extended" => "verdict-cell-extended",
        _ => "verdict-cell-run",
    };
    let cls = format!("verdict-cell {}", kind_class);
    // The DayVerdict carries the engine's per-day SkipCheck operands only via the
    // baked reason (the 7-day strip doesn't carry per-cell operands), so the
    // tooltip uses the baked reason text. Classification keys on reason_code.
    let tooltip = cell_tooltip(&v, &weekday_long(v.time_epoch, v.day_offset, &tz), prefs);
    // temp_max_f / temp_min_f are °F; route through the unit formatter.
    let temp_str = format!(
        "{}/{}",
        fmt_optional_temp_short(v.temp_max_f, prefs),
        fmt_optional_temp_short(v.temp_min_f, prefs)
    );
    // precip_in is INCHES; route through the unit formatter. The percent is
    // omitted when the provider reported no probability (the old bare 0
    // claimed "0% chance").
    let rain_str = match v.precip_probability_max {
        Some(prob) => format!("{} · {prob}%", fmt_optional_rain_amount(v.precip_in, prefs)),
        None => fmt_optional_rain_amount(v.precip_in, prefs),
    };
    let tag = verdict_short_label(&v);
    // Full-narration label for screen readers. Color + tag carry the
    // same intent visually; the aria-label folds the temp + rain
    // context into a single sentence so a non-sighted user gets the
    // same at-a-glance summary.
    let aria = format!(
        "{weekday}: {tag_lower}, {rain_str}, high {temp_max} {unit}, low {temp_min} {unit}",
        tag_lower = tag.to_lowercase(),
        temp_max = optional_temp_value(v.temp_max_f, prefs),
        temp_min = optional_temp_value(v.temp_min_f, prefs),
        unit = temp_unit(prefs),
    );
    view! {
        <div class=cls title=tooltip role="group" aria-label=aria>
            <div class="verdict-cell-day">{weekday}</div>
            <div class="verdict-cell-glyph" aria-hidden="true">
                <crate::components::ui::Icon name=glyph size=22/>
            </div>
            <div class="verdict-cell-temp" aria-hidden="true">{temp_str}</div>
            <div class="verdict-cell-rain" aria-hidden="true">{rain_str}</div>
            <div class="verdict-cell-tag" aria-hidden="true">{tag}</div>
        </div>
    }
}

/// The hover title: the day spelled out, the verdict as the strip labels
/// it, and the reason. The raw verdict code ("run_extended") is not for a
/// sentence.
fn cell_tooltip(v: &crate::model::DayVerdict, day: &str, p: UnitPrefs) -> String {
    let label = if v.mixed_hold {
        "Partly"
    } else {
        crate::components::verdict::verdict_label(&v.verdict)
    };
    if v.reason.is_empty() {
        format!("{day}: {label}")
    } else {
        format!(
            "{day}: {label}. {}",
            crate::reason_render::render_day_reason(v, p)
        )
    }
}

/// "Today" / "Tomorrow" / "Wednesday", for prose. `format_weekday` is
/// the chip's abbreviation.
fn weekday_long(epoch: i64, offset: u32, tz: &str) -> String {
    match offset {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        _ if epoch == 0 => format!("In {offset} days"),
        _ => {
            let wd = crate::timefmt::format_wday_full(epoch, tz);
            if wd.is_empty() {
                format!("In {offset} days")
            } else {
                wd
            }
        }
    }
}

/// Map the day-offset + epoch to "Today" / "Wed" / etc. Always
/// renders something even if the epoch is 0 (forecast not yet loaded). The
/// weekday is rendered in the deployment's IANA `tz` (24h local), not the
/// viewer's browser zone, so a traveling viewer sees the deployment's calendar
/// day; empty `tz` falls back to browser-local (hydrate) / UTC (ssr).
fn format_weekday(epoch: i64, offset: u32, tz: &str) -> String {
    if offset == 0 {
        return "Today".to_string();
    }
    if epoch == 0 {
        return format!("+{offset}");
    }
    let wd = format_wday_short(epoch, tz);
    if wd.is_empty() {
        format!("+{offset}")
    } else {
        wd
    }
}

/// Drill the skip into a more specific class so the cell border communicates the
/// rule that fired without needing a tooltip. Keys on the structured
/// `reason_code` (P2 units architecture) so the class is unit-independent; legacy
/// cells with an empty code fall back to the baked-reason substring match.
fn verdict_skip_class(v: &DayVerdict) -> &'static str {
    use crate::gates_catalog::GateFamily;
    match GateFamily::of(&v.reason_code, &v.reason) {
        GateFamily::Freeze => "verdict-cell-skip-freeze",
        GateFamily::Wind => "verdict-cell-skip-wind",
        GateFamily::Water => "verdict-cell-skip-rain",
        GateFamily::Pause => "verdict-cell-skip-pause",
        GateFamily::Restriction => "verdict-cell-skip-law",
        GateFamily::SoilModel | GateFamily::NoData | GateFamily::Other => "verdict-cell-skip",
    }
}

/// One-word tag for the cell footer. Echoes the verdict but condensed; keys on
/// `reason_code` with a baked-reason fallback for legacy cells. Two
/// soil-model shapes carry their own tag, because the title attribute
/// has no touch affordance and a hover-only narration is invisible on
/// mobile: a cell the inert-gate demotion rewrote to a run reads SOIL
/// (run tint, the class already keys on the verdict), and a
/// mixed-install decision that holds only some zones reads
/// PARTIAL so the cell itself says the hold is partial (the Week page
/// carries the full sentence).
fn verdict_short_label(v: &DayVerdict) -> &'static str {
    if v.mixed_hold {
        return "Partly";
    }
    match v.verdict.as_str() {
        "run_extended" => "Longer",
        "skip" => match crate::gates_catalog::GateFamily::of(&v.reason_code, &v.reason) {
            crate::gates_catalog::GateFamily::Freeze => "Freeze",
            crate::gates_catalog::GateFamily::Wind => "Wind",
            crate::gates_catalog::GateFamily::Water => "Rain",
            crate::gates_catalog::GateFamily::Pause => "Paused",
            // A restriction is a legal block, not weather; the Week page
            // spells it out, the strip keeps the neutral tag.
            // A day the district refuses is a rule, not a failure of the
            // forecast, and the tag says so.
            crate::gates_catalog::GateFamily::Restriction => "Rules",
            crate::gates_catalog::GateFamily::SoilModel => "Soil",
            crate::gates_catalog::GateFamily::NoData => "No data",
            crate::gates_catalog::GateFamily::Other if v.reason_code.is_empty() => {
                match crate::gates_catalog::GateFamily::from_prose(&v.reason) {
                    crate::gates_catalog::GateFamily::Freeze => "Freeze",
                    crate::gates_catalog::GateFamily::Wind => "Wind",
                    crate::gates_catalog::GateFamily::Water => "Rain",
                    crate::gates_catalog::GateFamily::Pause => "Paused",
                    crate::gates_catalog::GateFamily::Restriction => "Rules",
                    _ => "Skip",
                }
            }
            crate::gates_catalog::GateFamily::Other => "Skip",
        },
        _ if v.reason_code == "soil_model" => "Soil",
        _ => "Water",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(verdict: &str, code: &str, reason: &str) -> DayVerdict {
        DayVerdict {
            verdict: verdict.into(),
            reason_code: code.into(),
            reason: reason.into(),
            ..Default::default()
        }
    }

    /// The demotion and the mixed partial hold are visible IN the cell,
    /// not only in the hover title: a demoted cell reads SOIL on the run
    /// tint, a mixed-install hold reads PARTIAL, and a plain run or a
    /// yard-wide rain skip keeps its shipped tag.
    #[test]
    fn soil_model_cells_carry_their_own_tags() {
        let demoted = cell(
            "run",
            "soil_model",
            "Waters anyway: soil zones already count this forecast rain against their \
             deficit. (Rain expected)",
        );
        assert_eq!(verdict_short_label(&demoted), "Soil");
        // The partial hold is a FIELD now, not a phrase inside the
        // sentence: the strip reads what the refresher set rather than
        // searching the prose for the mixed-install note.
        let mut mixed = cell(
            "skip",
            "tomorrow_rain",
            &format!("Rain expected. {}", crate::model::MIXED_SKIP_NOTE),
        );
        mixed.mixed_hold = true;
        assert_eq!(verdict_short_label(&mixed), "Partly");
        mixed.verdict = "run".into();
        mixed.reason_code = "run".into();
        mixed.reason = "1 of 2 zones can water; 1 will be skipped".into();
        assert_eq!(verdict_short_label(&mixed), "Partly");
        assert!(cell_tooltip(&mixed, "Today", UnitPrefs::default()).starts_with("Today: Partly"));
        // The note alone no longer makes the tag: without the flag this
        // is a whole-yard hold.
        let note_only = cell(
            "skip",
            "tomorrow_rain",
            &format!("Rain expected. {}", crate::model::MIXED_SKIP_NOTE),
        );
        assert_eq!(verdict_short_label(&note_only), "Rain");
        let plain_skip = cell("skip", "tomorrow_rain", "Rain expected");
        assert_eq!(verdict_short_label(&plain_skip), "Rain");
        let plain_run = cell("run", "run", "");
        assert_eq!(verdict_short_label(&plain_run), "Water");

        let mut dry_day = plain_run;
        dry_day.precip_in = Some(0.0);
        assert_eq!(verdict_short_label(&dry_day), "Water");
        for code in [
            "rain_now",
            "rain_today_forecast",
            "rain_next_4h",
            "tomorrow_rain",
            "rain_3day",
            "planning_forecast",
        ] {
            let mut unknown = cell("skip", code, "Rain forecast unavailable; watering skipped");
            unknown.precip_in = None;
            assert_eq!(verdict_short_label(&unknown), "No data", "{code}");
            assert_eq!(verdict_skip_class(&unknown), "verdict-cell-skip", "{code}");
            // Today's reported zero cannot supply missing rain in another interval.
            unknown.precip_in = Some(0.0);
            assert_eq!(verdict_short_label(&unknown), "No data", "{code}");
            assert!(
                cell_tooltip(&unknown, "Tomorrow", UnitPrefs::default()).contains("unavailable")
            );
        }
    }
}

#[cfg(test)]
mod tooltip_tests {
    use super::*;

    /// The hover title speaks the strip's own labels: an extended run
    /// reads "Water longer", never the code "run_extended", and tomorrow is
    /// spelled out.
    #[test]
    fn the_tooltip_labels_an_extended_run() {
        let v = crate::model::DayVerdict {
            verdict: "run_extended".into(),
            reason: "Heat wave ahead".into(),
            ..Default::default()
        };
        let tip = cell_tooltip(
            &v,
            &weekday_long(0, 1, "America/New_York"),
            UnitPrefs::default(),
        );
        assert_eq!(tip, "Tomorrow: Water longer. Heat wave ahead");
        assert!(!tip.contains("run_extended"));
    }
}
