// "Why this duration?": the numbers the minutes come from.

use leptos::prelude::*;

use super::{soil_governs, PanelTitle, ZoneSource};
use crate::components::ui::{Disclosure, HelpHint};
use crate::components::units_fmt::{
    deficit_amount_mm, depth_phrase_mm, fmt_rain_rate_mm, UnitPrefs,
};
use crate::model::{IrrigationSnapshot, WaterPlanZone, ZoneState};

/// This zone's row in today's water plan.
fn plan_today<'a>(snap: &'a IrrigationSnapshot, zone: &ZoneState) -> Option<&'a WaterPlanZone> {
    let slug = zone.slug.replace('-', "_");
    snap.water_plan
        .iter()
        .find(|d| d.day_offset == 0)?
        .zones
        .iter()
        .find(|p| p.zone.replace('-', "_") == slug)
}

/// The rows above the current plan, a name and a value each.
fn rows(
    snap: &IrrigationSnapshot,
    zone: &ZoneState,
    prefs: UnitPrefs,
) -> Vec<(&'static str, String)> {
    let Some(m) = zone.math.as_ref() else {
        return Vec::new();
    };
    let plan = plan_today(snap, zone);
    let depth = |mm: f64| depth_phrase_mm(mm, prefs);
    let deficit = plan
        .and_then(|p| p.depletion_range_mm)
        .filter(|(lo, hi)| (hi - lo).abs() > 0.1)
        .map(|(lo, hi)| format!("{} to {}", depth(lo), depth(hi)))
        .or_else(|| m.bucket_mm.map(|v| deficit_amount_mm(v, prefs)))
        .unwrap_or_else(|| "Not known yet".into());
    let storage = plan.and_then(|p| p.capacity_mm).map(depth);
    let trigger = plan.and_then(|p| p.trigger_mm).map(depth);
    [
        Some(("Soil needs", deficit)),
        storage.map(|v| ("The soil can hold", v)),
        trigger.map(|v| ("Watering starts at", v)),
        Some((
            "Sprinkler rate",
            fmt_rain_rate_mm(m.throughput_mm_hr, prefs),
        )),
        Some((
            "Stays in the soil",
            format!("{:.0}%", m.capture_eff * 100.0),
        )),
        Some(("Plant factor", format!("{:.2}", m.kc))),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The minutes themselves, and whether the longest run cut them short.
fn current_plan(zone: &ZoneState) -> (bool, String) {
    zone.math.as_ref().map_or_else(Default::default, |m| {
        let minutes = m.scheduled_seconds as f64 / 60.0;
        let cap = if m.cap_binding {
            ", the longest run allowed"
        } else {
            ""
        };
        (m.cap_binding, format!("{minutes:.0} min{cap}"))
    })
}

/// Explain the active duration model and distinguish estimated soil water from
/// a probe reading. Weekly mode uses session depth and application rate; soil
/// mode also accounts for retained water in its runtime calculation.
#[component]
pub(super) fn ZoneMathPanel(
    zone: ZoneSource,
    prefs: Signal<UnitPrefs>,
    alone: bool,
) -> impl IntoView {
    let known = zone.memo(|_, z| z.math.is_some());
    let soil = zone.memo(soil_governs);
    let numbers = zone.memo(move |s, z| rows(s, z, prefs.get()));
    let current = zone.memo(|_, z| current_plan(z));
    let water_need = zone.memo(move |s, z| {
        plan_today(s, z).map(|p| {
            crate::reason_render::render_reason(&p.water_need, &p.water_need_text, prefs.get())
        })
    });
    move || {
        known.get().then(|| view! {
            <section class="zone-detail__panel">
                <PanelTitle alone>"Why this long?"<HelpHint topic="zone-math"/></PanelTitle>
                <p class="zone-detail__panel-note">{move || if soil.get() { "Worked out from the weather, your plants and past watering. It is not a sensor reading." } else { "The weekly target sets how much water one run gives. Your sprinkler rate turns that into minutes." }}</p>
                <dl class="zone-detail__math">
                    {move || numbers.get().into_iter().map(|(name, value)| view! {
                        <div><dt>{name}</dt><dd>{value}</dd></div>
                    }).collect_view()}
                    <div class=move || if current.with(|(capped, _)| *capped) {
                        "zone-detail__math-final zone-detail__math-final--capped"
                    } else {
                        "zone-detail__math-final"
                    }><dt>"Planned run"</dt><dd>{move || current.get().1}</dd></div>
                </dl>
                {move || water_need.get().map(|text| view! { <p class="zone-detail__reason nerd-only">{text}</p> })}
                <Disclosure label="How the estimate works" quiet=true>
                    <p class="zone-detail__panel-note">"Plants take water from the soil every day, more in hot, dry or windy weather. Rain and watering put it back."</p>
                    <p class="zone-detail__panel-note">"The soil type and the depth of the roots set how much the soil can hold. The plants set how dry it may get before watering starts."</p>
                    <p class="zone-detail__panel-note">{move || if soil.get() {
                        "Minutes = water to put back ÷ (sprinkler rate × the share that stays in the soil) × 60, up to your longest run. Rain in the forecast can make a run smaller."
                    } else {
                        "Minutes = water for one run ÷ sprinkler rate × 60, up to your longest run. The soil figures are for information."
                    }}</p>
                    <p class="zone-detail__panel-note">"The sprinkler rate is a depth, so the size of the zone does not change the minutes. Sun and shade are saved but not counted yet. A soil sensor adds its own checks."</p>
                    <p class="zone-detail__panel-note">"A rate from the sprinkler list is an assumption. Set out a few cups to measure yours. If the yard still looks too dry or too wet, check soil, plants and root depth."</p>
                </Disclosure>
            </section>
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::yard;
    use super::*;
    use crate::model::{WaterPlanDay, ZoneMath};

    fn names(rows: &[(&'static str, String)]) -> Vec<&'static str> {
        rows.iter().map(|(name, _)| *name).collect()
    }

    #[test]
    fn the_rows_say_what_is_known() {
        let p = UnitPrefs::default();
        let mut snap = yard(
            ZoneState {
                slug: "back-yard".into(),
                math: Some(ZoneMath {
                    kc: 0.8,
                    capture_eff: 0.7,
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        );
        let short = rows(&snap, &snap.zones[0], p);
        assert_eq!(
            names(&short),
            [
                "Soil needs",
                "Sprinkler rate",
                "Stays in the soil",
                "Plant factor"
            ]
        );
        assert_eq!(short[0].1, "Not known yet");
        assert_eq!(short[2].1, "70%");

        // Today's row of the plan, however its zone is spelled; not tomorrow's.
        let day = |day_offset, capacity_mm| WaterPlanDay {
            day_offset,
            zones: vec![WaterPlanZone {
                zone: "back_yard".into(),
                depletion_range_mm: Some((5.0, 10.0)),
                capacity_mm,
                trigger_mm: Some(12.7),
                ..Default::default()
            }],
            ..Default::default()
        };
        snap.water_plan = vec![day(1, None), day(0, Some(25.4))];
        let full = rows(&snap, &snap.zones[0], p);
        assert_eq!(
            names(&full)[1..3],
            ["The soil can hold", "Watering starts at"]
        );
        assert!(full[0].1.contains(" to "), "{}", full[0].1);
    }

    #[test]
    fn a_run_cut_short_names_the_limit() {
        let mut zone = ZoneState {
            math: Some(ZoneMath {
                scheduled_seconds: 2_700,
                max_duration_seconds: 2_700,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(current_plan(&zone), (false, "45 min".to_string()));
        zone.math.as_mut().unwrap().cap_binding = true;
        let (capped, text) = current_plan(&zone);
        assert!(capped);
        assert_eq!(text, "45 min, the longest run allowed");
    }
}
