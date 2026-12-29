// ZoneDetail, the single, responsive per-zone view: a page of its own at
// /zones/:slug, and the pane beside the list on /zones. A status header, KPI
// StatTiles, a 30-day watered-minutes LineChart, a Run (with duration
// stepper) / Stop control, and the "why this duration?" math breakdown.
// Reads the live IrrigationSnapshot + the existing /api/irrigation/history
// endpoint, no new backend.
//
// The snapshot is new with every live update, and most updates change nothing
// here. So each part reads what it shows through a memo (`ZoneSource::memo`)
// and is drawn again only when that changed. The frame around the parts goes by
// `Shown`, which changes with the zone and not with its readings: an open
// section, the focus and a pointer on a chart stay where they are.

mod command;
mod head;
mod math;
mod probe;
mod soil_model;
mod watered;

use std::sync::Arc;

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;

use crate::components::ui::{Fact, Icon};
use crate::components::units_fmt::{deficit_amount_mm, use_unit_prefs, UnitPrefs};
use crate::components::zones::tuning::ZoneTuningPanel;
use crate::history::types::HistoryWindow;
use crate::model::{IrrigationSnapshot, WaterBudget, ZoneState};
use command::{Commands, ZoneActions};
use head::ZoneHead;
use math::ZoneMathPanel;
use probe::ProbePanel;
use soil_model::SoilModelPanel;
use watered::{Watered, WateredPanel};

/// One zone of the snapshot, for the parts of its detail.
#[derive(Clone)]
struct ZoneSource {
    snap: ReadSignal<IrrigationSnapshot>,
    slug: Arc<str>,
}

impl ZoneSource {
    /// What `read` makes of the zone. Whoever shows it is told only when it
    /// changed. Once the zone is gone it is the default, until the whole
    /// detail goes with it.
    fn memo<T>(
        &self,
        read: impl Fn(&IrrigationSnapshot, &ZoneState) -> T + Send + Sync + 'static,
    ) -> Memo<T>
    where
        T: Default + PartialEq + Send + Sync + 'static,
    {
        let Self { snap, slug } = self.clone();
        Memo::new(move |_| {
            snap.with(|s| zone_in(s, &slug).map(|z| read(s, z)))
                .unwrap_or_default()
        })
    }
}

fn zone_in<'a>(snap: &'a IrrigationSnapshot, slug: &str) -> Option<&'a ZoneState> {
    snap.zones.iter().find(|z| z.slug == slug)
}

/// This zone's row from the allocator that governs it (weekly by default;
/// the soil model when selected), soil preview fields included.
fn budget_of<'a>(snap: &'a IrrigationSnapshot, zone: &ZoneState) -> Option<&'a WaterBudget> {
    snap.water_budgets.iter().find(|b| b.zone_slug == zone.slug)
}

/// Which model governs this zone's watering: the weekly plan also on JSON
/// from a producer that predates the soil model.
fn soil_governs(snap: &IrrigationSnapshot, zone: &ZoneState) -> bool {
    budget_of(snap, zone).is_some_and(|b| b.scheduling_model == "soil")
}

/// A zone the engine will SKIP waters 0 minutes regardless of any leftover
/// planned duration on the snapshot, so the "Planned" tile, the status pill
/// and the soil panel all reflect the skip (T4).
fn skips(zone: &ZoneState) -> bool {
    zone.verdict.as_ref().is_some_and(|v| v.verdict == "skip")
}

/// What stands on the page. Not the readings: those are read by the parts.
#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Nothing,
    Unreachable,
    Missing,
    Loading,
    Zone(Arc<str>),
}

impl Shown {
    /// Without a matching zone: before the first snapshot streams in we can't
    /// tell "still loading" from "bad slug", so show the skeleton; once the
    /// snapshot has loaded (`has_arrived`) an unmatched slug is a real miss
    /// and gets an explicit empty state instead of an infinite skeleton.
    fn of(snap: &IrrigationSnapshot, slug: &str, alone: bool) -> Self {
        if zone_in(snap, slug).is_some() {
            Self::Zone(slug.into())
        } else if !alone && snap.has_arrived() && snap.zones.is_empty() {
            // Beside an empty list there is no zone to miss: the list says why.
            Self::Nothing
        } else if snap.never_reached() {
            Self::Unreachable
        } else if snap.has_arrived() {
            Self::Missing
        } else {
            Self::Loading
        }
    }
}

/// The title of a panel, one level below the zone's name.
#[component]
pub(super) fn PanelTitle(
    /// The zone is the page: its name is the `h1`. Beside the list that is
    /// "Zones", the name is an `h2` and this an `h3`.
    alone: bool,
    children: Children,
) -> impl IntoView {
    if alone {
        view! { <h2 class="zone-detail__panel-title">{children()}</h2> }.into_any()
    } else {
        view! { <h3 class="zone-detail__panel-title">{children()}</h3> }.into_any()
    }
}

/// The zone detail body, parameterized by a reactive slug so it can render
/// both standalone on `/zones/:slug` (back link shown) and inline in the
/// Zones master-detail pane (back link hidden, selection-driven).
#[component]
pub fn ZoneDetailView(
    snap: ReadSignal<IrrigationSnapshot>,
    slug: Signal<String>,
    #[prop(default = false)] back: bool,
) -> impl IntoView {
    // Per-device display-unit preferences, read inside the memos, so a units
    // change writes the converted values again.
    let prefs = use_unit_prefs();

    // 30-day history for the watered-minutes chart.
    let history = RwSignal::new(HistoryWindow::default());
    let history_loaded = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = slug.get();
            leptos::task::spawn_local(async move {
                if let Ok(resp) = gloo_net::http::Request::get("/api/irrigation/history?days=30")
                    .send()
                    .await
                {
                    if let Ok(w) = resp.json::<HistoryWindow>().await {
                        history.set(w);
                        history_loaded.set(true);
                    }
                }
            });
        });
    }

    // Made here and not with the zone below: an answer that comes after the
    // reader has gone on to another zone must still find its callback.
    let commands = Commands::new(snap);

    let shown = Memo::new(move |_| slug.with(|slug| snap.with(|s| Shown::of(s, slug, back))));
    let back_link = move || {
        back.then(|| view! { <a class="zone-detail__back" href="/zones"><Icon name="chevron-right" size=16 class="zone-detail__back-icon".to_string()/>"Zones"</a> })
    };

    move || {
        match shown.get() {
        Shown::Nothing => ().into_any(),
        Shown::Unreachable => view! { <super::ZonesUnreachable/> }.into_any(),
        Shown::Missing if back => view! {
            <crate::app::NotFound
                says="No zone has this address. It may have been renamed or removed."
                way=("/zones", "Go to Zones")
            />
        }
        .into_any(),
        Shown::Missing => view! {
            <div class="zone-detail">
                <crate::components::ui::EmptyState
                    title="Zone not found"
                    body="No zone with this address exists in the current configuration; it may have been renamed or removed."
                    cta_label="Back to Zones"
                    cta_href="/zones"
                    icon="zones"
                />
            </div>
        }
        .into_any(),
        Shown::Loading => view! {
            <div class="zone-detail">
                {back_link()}
                <div class="zone-detail__empty"><crate::components::ui::SkeletonRows count=5/></div>
            </div>
        }
        .into_any(),
        Shown::Zone(slug) => {
            let zone = ZoneSource { snap, slug };
            let waiting = commands.waiting(&zone);
            let run_min = commands.minutes(&zone);
            let watered = Watered::memo(&zone, history);
            view! {
                <div class="zone-detail">
                    {back_link()}
                    <ZoneHead zone=zone.clone() waiting prefs alone=back/>
                    <ZoneStats zone=zone.clone() watered history_loaded prefs/>
                    <SoilModelPanel zone=zone.clone() prefs alone=back/>
                    <ProbePanel zone=zone.clone() prefs alone=back/>
                    <WateredPanel watered alone=back/>
                    <ZoneTuningPanel slug=zone.slug.to_string() alone=back/>
                    <ZoneActions zone=zone.clone() commands waiting run_min alone=back/>
                    <ZoneMathPanel zone prefs alone=back/>
                </div>
            }
            .into_any()
        }
    }
    }
}

/// What is planned and what was done, under the name.
#[component]
fn ZoneStats(
    zone: ZoneSource,
    watered: Memo<Watered>,
    history_loaded: RwSignal<bool>,
    prefs: Signal<UnitPrefs>,
) -> impl IntoView {
    let planned = zone.memo(|_, z| {
        if skips(z) {
            "0 min".to_string()
        } else {
            format!("{} min", (z.planned_run_seconds + 30) / 60)
        }
    });
    // Use the same completed, unioned valve evidence as the chart. The
    // deprecated snapshot field has no producer. A failed or pending history
    // read remains unknown rather than claiming zero.
    let today = Signal::derive(move || {
        if history_loaded.get() {
            crate::timefmt::whole_minutes((watered.with(Watered::today) * 60.0) as i64)
        } else {
            "-".to_string()
        }
    });
    // Bucket deficit is stored in mm; convert at the display boundary through
    // the shared deficit formatter (magnitude; the label carries the
    // direction, matching the soil panel's positive phrasing). The soil
    // model's evidence replay produces it for every zone with agronomy config
    // (negative = needs water); `None` means no bucket could be derived
    // (env-var zones), and the line shows a dash for that rather than a
    // fabricated 0.00.
    let deficit = zone.memo(move |_, z| {
        let p = prefs.get();
        z.bucket_mm
            .map_or_else(|| "-".to_string(), |mm| deficit_amount_mm(mm, p))
    });
    let last_run = zone.memo(|s, z| {
        if z.last_run_epoch > 0 {
            // "Jun 28, 14:05" in the deployment timezone (24-hour, local).
            format!(
                "{}, {}",
                crate::timefmt::format_md(z.last_run_epoch, &s.timezone),
                crate::timefmt::format_hm(z.last_run_epoch, &s.timezone),
            )
        } else {
            "-".into()
        }
    });
    view! {
        <div class="facts-room">
            <dl class="facts facts--columns zone-detail__stats">
                <Fact label="Planned" value=planned/>
                <Fact label="Today" value=today/>
                <Fact label="Soil needs" value=deficit/>
                <Fact label="Last run" value=last_run/>
            </dl>
        </div>
    }
}

/// Route wrapper for /zones/:slug, reads the slug param and shows the
/// detail standalone with a back link.
#[component]
pub fn ZoneDetailPage(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    let params = use_params_map();
    let slug = Signal::derive(move || {
        params
            .get()
            .get("slug")
            .map(|s| s.to_string())
            .unwrap_or_default()
    });
    view! {
        <ZoneDetailView snap slug back=true/>
        <crate::components::settings::zones::ZoneEditorHost/>
    }
}

/// A snapshot with one zone, for the tests of the parts.
#[cfg(test)]
fn yard(zone: ZoneState, budget: Option<WaterBudget>) -> IrrigationSnapshot {
    IrrigationSnapshot {
        last_refresh_epoch: 1_788_000_000,
        water_budgets: budget
            .map(|b| WaterBudget {
                zone_slug: zone.slug.clone(),
                ..b
            })
            .into_iter()
            .collect(),
        zones: vec![zone],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(slug: &str) -> ZoneState {
        ZoneState {
            slug: slug.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_missing_zone_is_said_only_when_somebody_answered() {
        let mut snap = IrrigationSnapshot::default();
        assert_eq!(Shown::of(&snap, "back", true), Shown::Loading);
        assert_eq!(Shown::of(&snap, "back", false), Shown::Loading);
        snap.refresh_failed = true;
        assert_eq!(Shown::of(&snap, "back", true), Shown::Unreachable);
        // An answer without any zone: beside the list, the list says it.
        snap.last_refresh_epoch = 1_788_000_000;
        assert_eq!(Shown::of(&snap, "back", true), Shown::Missing);
        assert_eq!(Shown::of(&snap, "back", false), Shown::Nothing);
        snap.zones = vec![zone("front")];
        assert_eq!(Shown::of(&snap, "back", false), Shown::Missing);
        assert_eq!(
            Shown::of(&snap, "front", false),
            Shown::Zone("front".into())
        );
    }

    /// The frame is drawn again for another zone, never for another reading.
    #[test]
    fn readings_do_not_change_what_stands_on_the_page() {
        let mut snap = yard(zone("front"), None);
        let before = Shown::of(&snap, "front", true);
        snap.last_refresh_epoch += 10;
        snap.zones[0].planned_run_seconds = 600;
        snap.zones[0].last_run_epoch = 1_788_000_000;
        assert_eq!(Shown::of(&snap, "front", true), before);
    }
}
