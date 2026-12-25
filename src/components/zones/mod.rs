// Zones, master-detail (marquee feature 3), mirroring the Sensors page:
// a top KPI strip, then a column of rich zone cards on the left and a
// slide-out detail pane on the right that updates as you click a card (no
// navigation). `/zones/:slug` still deep-links to the standalone detail.

pub mod card;
pub mod detail;
pub mod tuning;

use leptos::prelude::*;

use crate::components::irrigation::anomaly_banner::AnomalyBanner;
use crate::components::notice_center::NoticeCenter;
use crate::components::ui::StatTile;
use crate::model::IrrigationSnapshot;
use card::ZoneCard;
pub use detail::{ZoneDetailPage, ZoneDetailView};

/// What a page about zones can draw. "No zones yet" is an answer, so it waits
/// for one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZonesView {
    /// Nobody has answered yet.
    Loading,
    /// Home Assistant, where the zones are read from, has not answered since
    /// LocalSky started.
    Unreachable,
    /// Nothing is configured, or an update arrived without zones.
    Empty,
    Listed,
}

impl ZonesView {
    fn of(snap: &IrrigationSnapshot, has_irrigation: bool) -> Self {
        if !snap.zones.is_empty() {
            Self::Listed
        } else if snap.never_reached() && has_irrigation {
            Self::Unreachable
        } else if snap.has_arrived() || !has_irrigation {
            Self::Empty
        } else {
            Self::Loading
        }
    }
}

/// The view for `snap`, tracking whether irrigation is configured at all.
pub fn zones_view(
    snap: &IrrigationSnapshot,
    has_irrigation: Option<crate::app::HasIrrigation>,
) -> ZonesView {
    ZonesView::of(snap, has_irrigation.is_none_or(|h| h.0.get()))
}

/// In place of the zones while Home Assistant has never answered.
#[component]
pub fn ZonesUnreachable() -> impl IntoView {
    view! {
        <crate::components::ui::EmptyState
            title="Home Assistant is not answering"
            body="LocalSky reads your zones from Home Assistant and has had no answer since it started. It keeps trying, and the zones appear here as soon as it answers."
            cta_label="Check the connection"
            cta_href="/settings?section=devices"
            icon="zones"
        />
    }
}

#[component]
pub fn ZonesPage(snap: ReadSignal<IrrigationSnapshot>) -> impl IntoView {
    let override_confirmation = crate::components::irrigation::controls::provide_override_actions();
    // The first zone from the first frame on: a list of zones beside a pane
    // without one reads as a zone that is missing.
    let first_zone = snap.with_untracked(|s| s.zones.first().map(|z| z.slug.clone()));
    let selected: RwSignal<Option<String>> = RwSignal::new(first_zone.clone());
    // The card list is rebuilt from scratch on every streamed snapshot, so
    // a Stop callback created inside a card is disposed while its own
    // response is still in flight and the user sees nothing. Built once
    // HERE, at page scope, and handed down as a prop, it outlives every
    // rebuild. Same defect as the zone detail pane's, one file over.
    let card_toast = crate::components::ui::use_toast();
    let card_stop_done = Callback::new(
        move |result: Result<Option<String>, crate::components::request_error::RequestError>| {
            match result {
                // A controller with no per-zone stop reports the real scope (the
                // whole device stopped); relay it instead of implying one zone did.
                Ok(Some(note)) => card_toast.info(note),
                Ok(None) => {}
                Err(e) => e.show(card_toast, "Stop failed"),
            }
        },
    );
    // The page CONSUMES the app-level tuning report (provided by App()
    // via provide_tuning_summary): the Suggestions KPI, the per-card
    // attention pills, and the recommendation-aware auto-select below all
    // join against that one shared signal, never a second page fetch. The
    // detail pane's Tuning panel keeps its own fetch for its
    // Apply-refetch cycle; its Apply also bumps the app-wide TuningEpoch,
    // which re-fetches the shared report so every surface in the viewport
    // (the nav badge included) reflects the apply without a reload.
    let tuning_report = tuning::use_tuning_report();
    // A Memo, so a report that names the same zones, and the first one mostly
    // names none, does not build every card again.
    let recommended = Memo::new(move |_| {
        tuning_report
            .get()
            .map(|r| tuning::recommended_slugs(&r))
            .unwrap_or_default()
    });
    // What auto-select last picked, so a report arriving after the
    // snapshot can upgrade the initial zones[0] pick to the first zone
    // with a recommendation WITHOUT ever overriding a user's click.
    // Consumed only by the hydrate-only effects below; the let binding
    // keeps the ssr build warning-free.
    let auto_pick: RwSignal<Option<String>> = RwSignal::new(first_zone);
    #[cfg(not(feature = "hydrate"))]
    let _ = auto_pick;

    // Auto-select once the snapshot loads, so the detail pane shows real
    // data immediately. When the report is loaded and a recommendation
    // exists, the first zone carrying one wins over zones[0]; a pick the
    // user made is never overridden (it differs from auto_pick).
    #[cfg(feature = "hydrate")]
    {
        // Entering the page re-fetches the shared report (the per-mount
        // freshness the page-local fetch had before the app context), so
        // the weekly push's "N zones" lands on numbers read NOW, not at
        // app hydrate. On-mount only: the closure reads no signals.
        Effect::new(move |_| {
            tuning::refresh_tuning_report();
        });
        Effect::new(move |_| {
            let s = snap.get();
            if s.zones.is_empty() {
                return;
            }
            let rep = tuning_report.get();
            let cur = selected.get_untracked();
            if cur.is_some() && cur != auto_pick.get_untracked() {
                // The user picked: selection is theirs from here on, and
                // clearing auto_pick lets the focus effect treat every
                // later pick (including re-picking the auto zone) as a
                // real user action.
                auto_pick.set(None);
                return;
            }
            let target = rep
                .as_ref()
                .map(tuning::recommended_slugs)
                .filter(|set| !set.is_empty())
                .and_then(|set| {
                    s.zones
                        .iter()
                        .find(|z| set.contains(&z.slug.replace('-', "_")))
                        .map(|z| z.slug.clone())
                })
                .or_else(|| s.zones.first().map(|z| z.slug.clone()));
            if let Some(t) = target {
                if cur.as_deref() != Some(t.as_str()) {
                    selected.set(Some(t.clone()));
                }
                auto_pick.set(Some(t));
            }
        });
    }

    let detail_slug = Signal::derive(move || selected.get().unwrap_or_default());
    let has_irrigation = use_context::<crate::app::HasIrrigation>();
    // Without zones there is nothing to count and nothing to open.
    let no_zones = Memo::new(move |_| zones_view(&snap.get(), has_irrigation) == ZonesView::Empty);

    // When the user picks a different zone the detail pane swaps in place
    // (no navigation), so move focus into the pane and let SR/keyboard users
    // follow the selection. Skip the first run so SSR/initial auto-select
    // doesn't steal focus on load.
    //
    // The `.focus()` is DEFERRED to a microtask rather than called inline:
    // setting `selected` from a card click re-renders `ZoneDetailView`'s whole
    // subtree (via `detail_slug`) in the SAME reactive batch this effect runs
    // in. Focusing the container synchronously then races that DOM swap, and on
    // the first selection (the auto-select skeleton -> real-content transition)
    // the focus/scroll lands mid-swap, so the click appeared to need a second
    // tap to "take". Deferring lets the pane finish rendering first, so a single
    // click reliably switches the zone while focus-on-change is preserved.
    let detail_pane: NodeRef<leptos::html::Div> = NodeRef::new();
    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |prev: Option<Option<String>>| {
            let cur = selected.get();
            // Auto picks (initial selection + the recommendation upgrade)
            // must not steal focus; only a user's own selection moves it.
            if cur.is_some() && cur == auto_pick.get_untracked() {
                return cur;
            }
            // First run (prev is None): just record, don't focus.
            if let Some(prev_sel) = prev {
                if prev_sel != cur && cur.is_some() {
                    leptos::task::spawn_local(async move {
                        // Yield one microtask so the detail-pane DOM swap that
                        // this same selection triggered has been applied before
                        // we move focus into the (now-current) pane.
                        gloo_timers::future::TimeoutFuture::new(0).await;
                        if let Some(el) = detail_pane.get_untracked() {
                            let _ = el.focus();
                        }
                    });
                }
            }
            cur
        });
    }

    view! {
        <div class="zones-page">
            // Soil-anomaly surface, same component the irrigation page uses.
            // Quiet when there are no anomalies; the single owner of soil
            // offline/suspect warnings (never shown on the weather tab).
            <AnomalyBanner snap/>
            // The one-time notices pop once from the centralized popup
            // (soil opt-in offer first) and leave the page clear.
            <NoticeCenter snap/>
            <header class="page-head">
                <p class="page-eyebrow">"Irrigation"</p>
                <h1 class="page-title">"Zones"</h1>
                <Show when=move || !no_zones.get()>
                    <p class="zones-page__sub">"Every zone at a glance, click one for full detail and control."</p>
                </Show>
            </header>

            <crate::components::irrigation::quick_run::QuickRun snap/>

            // KPI summary strip. The Suggestions tile joins the page-level
            // tuning report, so the weekly push's "N zones" lands on a page
            // whose first visible number matches; a dash until the report
            // loads (unknown is never a fabricated zero).
            {move || {
                if no_zones.get() {
                    return ().into_any();
                }
                let s = snap.get();
                let unknown = matches!(
                    zones_view(&s, has_irrigation),
                    ZonesView::Loading | ZonesView::Unreachable
                );
                let count = |n: usize| if unknown { "-".to_string() } else { n.to_string() };
                let total = s.zones.len();
                let running = s.zones.iter().filter(|z| z.is_running_or_unconfirmed()).count();
                // A controller that does not answer has not said that none runs.
                let running = if running == 0 && !s.unanswering_controllers().is_empty() {
                    "-".to_string()
                } else {
                    count(running)
                };
                // Due and Planned ride the shared skip-aware predicate
                // (snapshot::zone_waters_next_run), the same one the hero
                // and the cards use: a zone carrying a skip verdict with
                // leftover planned seconds must not read as due here while
                // its own card two lines down says SKIPPING and 0 min.
                let due = s
                    .zones
                    .iter()
                    .filter(|z| !z.is_running_or_unconfirmed() && s.zone_waters_next_run(z))
                    .count();
                let planned_min: u32 = s
                    .zones
                    .iter()
                    .filter(|z| s.zone_waters_next_run(z))
                    .map(|z| (z.planned_run_seconds + 30) / 60)
                    .sum();
                let skipping = s
                    .zones
                    .iter()
                    .filter(|z| s.zone_skips_next_run(z))
                    .count();
                let suggestions = tuning_report
                    .get()
                    .map(|r| tuning::recommendation_count(&r).to_string())
                    .unwrap_or_else(|| "-".to_string());
                view! {
                    <div class="zones-kpis">
                        <StatTile label="Zones" value=count(total) icon="zones"/>
                        <StatTile label="Running" value=running icon="play" accent="var(--verdict-run)".to_string()/>
                        <StatTile label="Due this morning" value=count(due) icon="droplet" accent="var(--accent)".to_string()/>
                        <StatTile label="Skipping" value=count(skipping) icon="ban" accent="var(--verdict-skip)".to_string()/>
                        <StatTile label="Planned" value=count(planned_min as usize) unit="min" icon="gauge" accent="var(--chart-water)".to_string()/>
                        <StatTile label="Suggestions" value=suggestions icon="zap" accent="var(--attention)".to_string()/>
                    </div>
                }
                .into_any()
            }}

            // Master-detail: cards left, slide-out detail right.
            <div class="zones-shell" class:zones-shell--empty=move || no_zones.get()>
                <div class="zones-cards">
                    {move || {
                        let s = snap.get();
                        match zones_view(&s, has_irrigation) {
                            ZonesView::Loading => {
                                return view! { <crate::components::ui::SkeletonRows count=4/> }.into_any();
                            }
                            ZonesView::Unreachable => return view! { <ZonesUnreachable/> }.into_any(),
                            ZonesView::Empty => {
                                return view! {
                                    <crate::components::ui::EmptyState
                                        title="No zones yet"
                                        body="Add a controller, scan it for stations, and your zones show up here with live status."
                                        cta_label="Add a controller"
                                        cta_href="/settings?section=devices"
                                        icon="zones"
                                    />
                                }.into_any();
                            }
                            ZonesView::Listed => {}
                        }
                        let soil: std::collections::HashMap<String, f64> = s
                            .soil_forecasts
                            .iter()
                            .filter_map(|f| f.current_pct.map(|p| (f.zone_slug.clone(), p)))
                            .collect();
                        // Per-card attention pills join the ONE page-level
                        // report (underscore-normalized), never a per-card
                        // fetch.
                        let recs = recommended.get();
                        // The allocator's per-zone row, joined by slug. It is the
                        // model that decides whether a zone waters, and its
                        // today_reason had no reader in the whole app.
                        let budgets: std::collections::HashMap<String, crate::model::WaterBudget> = s
                            .water_budgets
                            .iter()
                            .map(|b| (b.zone_slug.clone(), b.clone()))
                            .collect();
                        let engine_model = s.engine_scheduling_model.clone();
                        s.zones
                            .into_iter()
                            .map(|z| {
                                let soil_pct = soil.get(&z.slug).copied();
                                let has_suggestion = recs.contains(&z.slug.replace('-', "_"));
                                let budget = budgets.get(&z.slug).cloned();
                                view! { <ZoneCard zone=z selected soil_pct=soil_pct has_suggestion budget=budget engine_model=engine_model.clone() stop_done=card_stop_done/> }
                            })
                            .collect_view()
                            .into_any()
                    }}
                </div>
                <Show when=move || !no_zones.get()>
                    <div
                        class="zones-detail"
                        node_ref=detail_pane
                        tabindex="-1"
                        aria-live="polite"
                    >
                        <ZoneDetailView snap slug=detail_slug/>
                    </div>
                </Show>
            </div>
            {override_confirmation}
            <crate::components::settings::zones::ZoneEditorHost/>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_zones_is_said_only_when_somebody_answered() {
        let mut snap = IrrigationSnapshot::default();
        assert_eq!(ZonesView::of(&snap, true), ZonesView::Loading);
        // Nothing is configured: the answer is known without an update.
        assert_eq!(ZonesView::of(&snap, false), ZonesView::Empty);
        // The first try failed: that is known, and it is not "no zones".
        snap.refresh_failed = true;
        assert!(snap.has_arrived());
        assert_eq!(ZonesView::of(&snap, true), ZonesView::Unreachable);
        assert_eq!(ZonesView::of(&snap, false), ZonesView::Empty);
        snap.last_refresh_epoch = 1_700_000_000;
        assert_eq!(ZonesView::of(&snap, true), ZonesView::Empty);
        snap.zones.push(Default::default());
        assert_eq!(ZonesView::of(&snap, true), ZonesView::Listed);
        // Zones that are there are shown, whatever an older page was told.
        assert_eq!(ZonesView::of(&snap, false), ZonesView::Listed);
    }
}
