//! Read-only, progressively disclosed views of the engine's daily water plan.
//! Stable day/zone keys preserve open disclosures through snapshot refreshes.
use super::daily::{morning, plan_note, MorningHistory};
use super::overview::{projected, short_reasons};
use crate::components::ui::{Disclosure, Icon};
use crate::components::units_fmt::{fmt_rain_amount_mm, fmt_rain_range_mm, use_unit_prefs};
use crate::model::{IrrigationSnapshot, WaterPlanDay, WaterPlanZone};
use crate::timefmt::{format_hm, format_md, format_wday_full};
use leptos::prelude::*;

fn zone_reason(zone: &WaterPlanZone) -> String {
    if zone.planned_seconds > 0 {
        if zone.session_capped {
            "The soil needs water. Your longest run limits it."
        } else {
            "The soil needs water"
        }
        .into()
    } else {
        short_reasons(std::iter::once((
            zone.reason_code.as_str(),
            zone.reason.as_str(),
        )))
    }
}

fn duration(seconds: u32) -> String {
    if seconds == 0 {
        "Not watering".into()
    } else if seconds < 60 {
        "Water · <1 min".into()
    } else {
        format!("Water · {} min", (seconds + 30) / 60)
    }
}

/// What the rain ahead is counted over.
fn days_counted(days: usize) -> String {
    match days {
        0 => "No forecast yet".into(),
        1 => "Next day · forecast".into(),
        n => format!("Next {n} days · forecast"),
    }
}

fn zone_tone(zone: &WaterPlanZone) -> &'static str {
    if zone.planned_seconds > 0 {
        "run"
    } else if crate::gates_catalog::GateFamily::of(&zone.reason_code, &zone.reason)
        == crate::gates_catalog::GateFamily::NoData
    {
        "off"
    } else {
        "skip"
    }
}

#[component]
fn PlanZone(zone: Memo<WaterPlanZone>) -> impl IntoView {
    let prefs = use_unit_prefs();
    view! {
        <article class="plan-zone" data-watering=move || zone_tone(&zone.get())>
            <div class="plan-zone__heading">
                <h3>{move || zone.get().name}</h3>
                <span class="watering-state">{move || view! { <Icon name=match zone_tone(&zone.get()) { "run" => "sprinkler", "off" => "alert-triangle", _ => "sprinkler-off" } size=20/> }}{move || if zone_tone(&zone.get()) == "off" { "Waiting for data".into() } else { duration(zone.get().planned_seconds) }}</span>
            </div>
            <p class="plan-zone__reason">{move || zone_reason(&zone.get())}</p>
            <Disclosure label="The numbers behind it" class="plan-zone__detail" quiet=true>
                <div class="plan-zone__evidence">
                    <dl class="facts">
                        <div><dt>"Soil needs"</dt><dd>{move || zone.get().depletion_range_mm.map(|(lo, hi)| fmt_rain_range_mm(lo, hi, prefs.get())).unwrap_or_else(|| "Unknown".into())}</dd></div>
                        <div><dt>"Waters at"</dt><dd>{move || zone.get().trigger_mm.map(|v| fmt_rain_amount_mm(v, prefs.get())).unwrap_or_else(|| "Unknown".into())}</dd></div>
                        <div><dt>"Plants use in a day"</dt><dd>{move || fmt_rain_amount_mm(zone.get().demand_mm, prefs.get())}</dd></div>
                    </dl>
                    <p>{move || zone.with(|z| crate::reason_render::render_reason(&z.reason, &z.reason_text, prefs.get()))}</p>
                </div>
            </Disclosure>
        </article>
    }
}

#[component]
fn PlanDay(snap: ReadSignal<IrrigationSnapshot>, initial: WaterPlanDay) -> impl IntoView {
    let date = initial.date_local.clone();
    let fallback = initial.clone();
    let day = Memo::new(move |_| {
        snap.get()
            .water_plan
            .into_iter()
            .find(|d| d.date_local == date)
            .unwrap_or_else(|| fallback.clone())
    });
    let outlook = Memo::new(move |_| projected(Some(&day.get()), &snap.get().timezone));
    let prefs = use_unit_prefs();
    let tz = snap.get_untracked().timezone;
    let name = if initial.day_offset == 1 {
        "Tomorrow".into()
    } else {
        format_wday_full(initial.time_epoch, &tz)
    };
    view! {
        <Disclosure class="water-plan__day" open={initial.day_offset == 1} row=view! {
            <span class="water-plan__day-row" data-watering=move || outlook.get().tone>
                <span class="water-plan__day-icon">{move || view! { <Icon name=outlook.get().icon size=28/> }}</span>
                <span class="water-plan__date"><strong>{name}</strong><span>{format_md(initial.time_epoch, &tz)}</span></span>
                <span class="water-plan__day-status"><strong>{move || outlook.get().headline}</strong><span>{move || day.get().forecast_rain_mm.map(|r| format!("{} rain expected", fmt_rain_amount_mm(r, prefs.get()))).unwrap_or_else(|| "No rain forecast".into())}</span></span>
            </span>
        }.into_any()>
                {move || day.get().start_epoch.zip(day.get().finish_epoch).map(|(start, end)| view! {
                    <p class="water-plan__timing">{format!("{} to {}, soak time included", format_hm(start, &snap.get().timezone), format_hm(end, &snap.get().timezone))}</p>
                })}
                <div class="water-plan__zones">
                    <For each=move || day.get().zones key=|z| z.zone.clone() children=move |initial_zone| {
                        let zone = Memo::new(move |_| day.get().zones.into_iter().find(|z| z.zone == initial_zone.zone).unwrap_or_else(|| initial_zone.clone()));
                        view! { <PlanZone zone/> }
                    }/>
                </div>
                {move || (!day.get().evidence_complete).then(|| view! { <p class="water-plan__note">"Part of the forecast is missing. Missing rain is not counted."</p> })}
        </Disclosure>
    }
}

#[component]
pub fn WateringPlan(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    let history = expect_context::<MorningHistory>().0;
    let prefs = use_unit_prefs();
    view! {
        <div class="water-plan">
            <section class="water-plan__overview">
                <header class="water-plan__heading">
                    <h2>{move || {
                        let s = snap.get();
                        match s.water_plan.iter().find(|d| d.day_offset == 1) {
                            Some(day) if day.zones.is_empty() => "No plan for tomorrow yet".into(),
                            Some(day) if day.zones.iter().all(|z| z.planned_seconds == 0) => crate::voice::idle::NO_WATER_PLANNED.to_string(),
                            Some(day) => format!("Tomorrow: {:.0} min planned", day.zones.iter().map(|z| f64::from(z.planned_seconds)).sum::<f64>() / 60.0),
                            None => "No plan yet".to_string(),
                        }
                    }}</h2>
                </header>
                <div class="water-plan__evidence">
                    <div><span>"Recent rain · 7 days"</span><strong>{move || snap.get().water_budgets.first().filter(|b| b.observed_rain_source != "none").map(|b| fmt_rain_amount_mm(b.observed_rain_mm, prefs.get())).unwrap_or_else(|| "Unknown".into())}</strong><small>{move || snap.get().water_budgets.first().map(|b| match b.observed_rain_source.as_str() { "gauge" => "Measured at the station", "radar" => "Radar estimate", "model_archive" => "Historical model estimate", _ => "Not measured" }).unwrap_or("Not measured")}</small></div>
                    <div><span>"Rain ahead"</span><strong>{move || {
                        let days: Vec<_> = snap.get().water_plan.into_iter().filter(|d| d.day_offset > 0).collect();
                        days.iter().map(|d| d.forecast_rain_mm).collect::<Option<Vec<_>>>().filter(|_| !days.is_empty()).map(|v| fmt_rain_amount_mm(v.iter().sum(), prefs.get())).unwrap_or_else(|| "Unknown".into())
                    }}</strong><small>{move || days_counted(snap.get().water_plan.iter().filter(|d| d.day_offset > 0).count())}</small></div>
                    <div><span>"Plants use ahead"</span><strong>{move || {
                        let s = snap.get();
                        let sums: Vec<f64> = s.zones.iter().map(|zone| s.water_plan.iter().filter(|d| d.day_offset > 0).flat_map(|d| &d.zones).filter(|z| z.zone == zone.slug).map(|z| z.demand_mm).sum()).collect();
                        if sums.is_empty() || s.water_plan.is_empty() { return "Unknown".into(); }
                        fmt_rain_range_mm(sums.iter().copied().fold(f64::INFINITY, f64::min), sums.iter().copied().fold(0.0, f64::max), prefs.get())
                    }}</strong><small>"In these days, by zone"</small></div>
                </div>
                <div class="water-plan__today">
                    <span class="water-plan__day-label">"This morning"</span>
                    {move || {
                        let s = snap.get();
                        match history.get() {
                            Some(Ok(h)) => {
                                let summary = morning(&h, s.last_refresh_epoch, &s.timezone);
                                let reason = plan_note(&h, s.last_refresh_epoch, &s.timezone)
                                    .unwrap_or_else(|| short_reasons(summary.reasons.iter().map(|r| ("", r.as_str()))));
                                view! { <strong>{summary.headline}</strong><p>{reason}</p> }.into_any()
                            },
                            Some(Err(message)) => view! { <p role="alert">{message}</p> }.into_any(),
                            None => view! { <p>"Loading the recorded morning…"</p> }.into_any(),
                        }
                    }}
                    <a href=crate::base::url("/history?view=daily")>"Daily log and run details →"</a>
                </div>
            </section>
            <section class="water-plan__forecast">
                <header class="decision-section-heading"><h2>"Days ahead"</h2><p>"Open a day for each zone’s plan. Forecasts can change."</p></header>
                <div class="water-plan__days">
                    <For each={move || snap.get().water_plan.into_iter().filter(|d| d.day_offset > 0).collect::<Vec<_>>()} key=|d| d.date_local.clone() children={move |initial| view! { <PlanDay snap initial/> }}/>
                </div>
            </section>
            <Disclosure label="How the times and amounts come about">
                    <p>"Runs finish 15 minutes before sunrise. LocalSky counts back from there: the watering, the soak time and the change from zone to zone."</p>
                    <p>"Rain and watering fill the soil, plants empty it. Soil type, roots, plants, season and weather set how much it holds and when watering starts."</p>
                    <p>"LocalSky waits if the soil lasts until the next rain, and waters less to bridge a dry gap. Rain in the forecast counts by its chance, never as if it had already fallen."</p>
                    <p>"The page follows the weather as it changes. Your restrictions, the sensors and the safety checks decide the final run."</p>
            </Disclosure>
        </div>
    }
}
