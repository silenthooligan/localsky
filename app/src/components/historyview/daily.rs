use crate::components::units_fmt::{use_unit_prefs, UnitPrefs, IMPERIAL};
use crate::history::types::{DailyDecision, HistoryWindow, RunRecord};
use crate::measure::Text;
use crate::reason_render::render_reason;
use crate::timefmt::day_key_in_tz;
use leptos::prelude::*;

#[derive(Clone, Default, PartialEq)]
struct DayLog {
    date: String,
    runs: Vec<RunRecord>,
    decisions: Vec<DailyDecision>,
}

fn days(window: &HistoryWindow, tz: &str, month: Option<(i32, u32)>) -> Vec<DayLog> {
    let bounds = month.map(|(y, m)| super::month_bounds(y, m, tz));
    let included = |epoch| bounds.is_none_or(|(lo, hi)| epoch >= lo && epoch < hi);
    let mut days = std::collections::BTreeMap::<String, DayLog>::new();
    for run in &window.runs {
        if included(run.start_epoch) {
            let date = day_key_in_tz(run.start_epoch, tz);
            days.entry(date.clone())
                .or_insert_with(|| DayLog {
                    date,
                    ..Default::default()
                })
                .runs
                .push(run.clone());
        }
    }
    for decision in &window.daily {
        if included(decision.epoch) {
            days.entry(decision.date_local.clone())
                .or_insert_with(|| DayLog {
                    date: decision.date_local.clone(),
                    ..Default::default()
                })
                .decisions
                .push(decision.clone());
        }
    }
    days.into_values().rev().collect()
}

/// The rows of each day, by when they began, newest day first.
#[cfg(feature = "ssr")]
pub(super) fn epochs(window: &HistoryWindow, tz: &str, month: Option<(i32, u32)>) -> Vec<Vec<i64>> {
    days(window, tz, month)
        .iter()
        .map(|day| {
            let runs = day.runs.iter().map(|r| r.start_epoch);
            runs.chain(day.decisions.iter().map(|d| d.epoch)).collect()
        })
        .collect()
}

/// The same words for a day as the run log's headings.
fn day_title(day: &DayLog, tz: &str) -> String {
    let decided = day.decisions.first().map(|d| d.epoch);
    let epoch = decided.or_else(|| day.runs.first().map(|r| r.start_epoch));
    epoch.map_or_else(
        || day.date.clone(),
        |epoch| super::fmt_day_header(epoch, tz),
    )
}

fn render_day(day: DayLog, tz: String, p: UnitPrefs) -> AnyView {
    let seconds: i64 = crate::history::rollup::watering_intervals_per_zone(&day.runs)
        .values()
        .flatten()
        .map(|r| r.valve_open_s)
        .sum();
    let automatic = day.runs.iter().any(|r| {
        crate::history::rollup::is_automatic_record(r)
            && crate::history::rollup::is_watering_record(r)
    });
    let title = day_title(&day, &tz);
    let legacy = day.decisions.iter().any(|d| d.kind == "recorded_decision");
    // Each reason once. Two are one when their records say the same.
    let mut reasons: Vec<(String, Text)> = day
        .decisions
        .iter()
        .flat_map(|d| &d.zones)
        .map(|z| Text::of(&z.reason, &z.reason_text))
        .chain(day.runs.iter().filter_map(super::skip_text))
        .map(|reason| (render_reason("", &reason, IMPERIAL), reason))
        .collect();
    reasons.sort_by(|a, b| a.0.cmp(&b.0));
    reasons.dedup_by(|a, b| a.0 == b.0);
    let headline = if seconds > 0 {
        format!(
            "{} watered{}",
            crate::timefmt::whole_minutes(seconds),
            if automatic {
                ""
            } else {
                ", started by hand or by the controller"
            }
        )
    } else {
        "No watering".into()
    };
    view! {
        <crate::components::ui::Disclosure class="daily-log__day" row=view! {
            <span class="daily-log__row"><time datetime=day.date.clone()>{title}</time><strong>{headline}</strong><span>{format!("{} reason{}", reasons.len(), if reasons.len() == 1 { "" } else { "s" })}</span></span>
        }.into_any()>
            <div class="daily-log__body">
                {day.decisions.iter().flat_map(|d| &d.zones).map(|z| {
                    let zone_runs: Vec<_> = day.runs.iter().filter(|r| r.zone.replace('-', "_") == z.zone.replace('-', "_")).cloned().collect();
                    let watered: i64 = crate::history::rollup::watering_intervals_per_zone(&zone_runs).values().flatten().map(|r| r.valve_open_s).sum();
                    let outcome = if watered > 0 { format!("{} watered", crate::timefmt::whole_minutes(watered)) }
                        else if z.planned_seconds > 0 { "Watering not confirmed".into() }
                        else { "No run planned".into() };
                    view! { <div class="daily-log__zone"><b>{z.name.clone()}</b><strong>{outcome}</strong><p>{render_reason(&z.reason, &z.reason_text, p)}</p></div> }
                }).collect_view()}
                {day.decisions.is_empty().then(|| reasons.into_iter().map(|(_, reason)| view! { <p>{render_reason("", &reason, p)}</p> }).collect_view())}
                {day.decisions.iter().find(|d| matches!(d.kind.as_str(), "scheduled" | "scheduled_legacy")).map(|d| view! { <small>{format!("Decided at {}. The minutes are how long the valves were open.", crate::timefmt::format_hm(d.epoch, &tz))}</small> })}
                {legacy.then(|| view! { <small>"Records this old say what LocalSky decided, not whether the watering took place."</small> })}
                {(!day.runs.is_empty()).then(|| view! { <a class="daily-log__runs-link" href=crate::base::url(&format!("/history?date={}", day.date))>"This day in the run log →"</a> })}
            </div>
        </crate::components::ui::Disclosure>
    }
    .into_any()
}

#[component]
pub(super) fn DailyLog(
    window: RwSignal<HistoryWindow>,
    loaded: RwSignal<bool>,
    error: RwSignal<bool>,
    rest: RwSignal<super::pages::Rest>,
    tz: RwSignal<String>,
    month: Signal<Option<(i32, u32)>>,
    query: RwSignal<String>,
    /// Which log this is, for the days drawn that Back brings again.
    place: Signal<String>,
    printing: RwSignal<bool>,
) -> impl IntoView {
    let prefs = use_unit_prefs();
    view! {
        <div class="daily-log">
            {move || {
                if !loaded.get() { return view! { <crate::components::ui::SkeletonRows count=3/> }.into_any(); }
                if error.get() { return view! { <p role="alert">"Daily records could not be loaded."</p> }.into_any(); }
                let query = query.get().trim().to_lowercase().replace('_', " ");
                if let Some(waiting) = super::pages::waits_for_the_rest(&query, rest) { return waiting; }
                let tz = tz.get();
                let p = prefs.get();
                let zone = tz.clone();
                let month = month.get();
                // As in the run log: the window is read when `rest` changes.
                let logs = Memo::new(move |_| {
                    let drawable = rest.get().drawable();
                    let mut logs = window.with_untracked(|w| days(w, &zone, month));
                    if !query.is_empty() {
                        logs.retain(|d| d.date.contains(&query) || day_title(d, &zone).to_lowercase().contains(&query) || d.runs.iter().any(|r| r.zone.replace('_', " ").to_lowercase().contains(&query)
                            || super::skip_text(r).is_some_and(|reason| super::reason_has(&reason, &query, p)))
                            || d.decisions.iter().flat_map(|d| &d.zones).any(|z| z.name.to_lowercase().contains(&query) || super::reason_has(&Text::of(&z.reason, &z.reason_text), &query, p)));
                    }
                    logs.truncate(drawable);
                    logs
                });
                if logs.with_untracked(Vec::is_empty) { return view! { <p class="empty-note">"No daily decisions or watering events recorded in this range."</p> }.into_any(); }
                let here = Signal::derive(move || logs.with(Vec::len));
                let day: super::pages::DrawDay = std::sync::Arc::new(move |i| {
                    match logs.with_untracked(|logs| logs.get(i).cloned()) {
                        Some(day) => render_day(day, tz.clone(), p),
                        None => ().into_any(),
                    }
                });
                view! {
                    <super::pages::LogPages here rest day class="daily-log__list" whole=month.is_some() log=place.get_untracked() printing/>
                }.into_any()
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waterless_decisions_and_older_months_are_not_dropped() {
        let window = HistoryWindow {
            runs: vec![RunRecord {
                start_epoch: 1778407557,
                duration_s: 60,
                ..Default::default()
            }],
            daily: vec![DailyDecision {
                date_local: "2026-09-12".into(),
                epoch: 1789210317,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(days(&window, "America/New_York", None).len(), 2);
        assert_eq!(days(&window, "America/New_York", Some((2026, 9))).len(), 1);
    }
}
