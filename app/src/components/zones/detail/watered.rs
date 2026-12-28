// The minutes this zone was watered on each of the last 30 days.

use leptos::prelude::*;

use super::{PanelTitle, ZoneSource};
use crate::components::ui::{LineChart, Series};
use crate::history::types::{HistoryWindow, RunRecord};

const DAYS: usize = 30;

/// A bar and its label for each day, the oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Watered {
    minutes: Vec<f64>,
    labels: Vec<String>,
}

impl Watered {
    fn of(window: &HistoryWindow, slug: &str, now_epoch: i64, tz: &str) -> Self {
        // Day bars run oldest -> newest; bar i is (DAYS-1-i) days back. Each
        // label is that day in the DEPLOYMENT timezone (not the viewer's
        // browser TZ), read at noon: from midnight a clock change would name
        // one day twice.
        let noon = crate::timefmt::local_midnight_epoch(now_epoch, tz) + 12 * 3_600;
        let labels = (0..DAYS as i64)
            .rev()
            .map(|back| crate::timefmt::format_md(noon - back * 86_400, tz))
            .collect();
        Self {
            minutes: zone_day_buckets(window, slug, now_epoch, tz),
            labels,
        }
    }

    /// The history arrives once and the day changes once a day. Only then are
    /// the bars counted again.
    pub(super) fn memo(zone: &ZoneSource, history: RwSignal<HistoryWindow>) -> Memo<Self> {
        let ZoneSource { snap, slug } = zone.clone();
        let tz = Memo::new(move |_| snap.with(|s| s.timezone.clone()));
        let day = Memo::new(move |_| {
            // The clock is no signal: it is read again with every update.
            snap.track();
            tz.with(|tz| crate::timefmt::day_key_in_tz(crate::timefmt::now_epoch(), tz))
        });
        Memo::new(move |_| {
            // The time zone first: the day is made from it.
            tz.with(|tz| {
                day.track();
                let now = crate::timefmt::now_epoch();
                history.with(|h| Self::of(h, &slug, now, tz))
            })
        })
    }

    pub(super) fn today(&self) -> f64 {
        self.minutes.last().copied().unwrap_or_default()
    }
}

/// Daily watered-minutes buckets for one zone, oldest -> newest.
/// Minutes are the union-clustered watering evidence (the shared
/// history::rollup rule, same filter + clustering the water balance
/// credits), so this chart and the balance can never disagree.
fn zone_day_buckets(window: &HistoryWindow, slug: &str, now_epoch: i64, tz: &str) -> Vec<f64> {
    // Calendar days in the deployment's timezone, the same rule the
    // History page and the water balance use, so this chart cannot put a
    // 04:00 run on a different day than they do.
    let mut b = vec![0f64; DAYS];
    let zone_rows: Vec<RunRecord> = window
        .runs
        .iter()
        .filter(|r| r.zone == slug)
        .cloned()
        .collect();
    for events in crate::history::rollup::watering_intervals_per_zone(&zone_rows).values() {
        for e in events {
            let Some(back) = crate::timefmt::days_between_in_tz(now_epoch, e.start_epoch, tz)
            else {
                continue;
            };
            if back >= 0 && (back as usize) < DAYS {
                b[back as usize] += e.valve_open_s as f64 / 60.0;
            }
        }
    }
    b.reverse();
    b
}

#[component]
pub(super) fn WateredPanel(watered: Memo<Watered>, alone: bool) -> impl IntoView {
    view! {
        <section class="zone-detail__panel">
            <PanelTitle alone>"Watered minutes, last 30 days"</PanelTitle>
            {move || {
                let Watered { minutes, labels } = watered.get();
                let pts: Vec<(f64, f64)> =
                    minutes.into_iter().enumerate().map(|(i, m)| (i as f64, m)).collect();
                view! { <LineChart series=vec![Series::new("Recorded watering", "var(--chart-water)", pts)] height=180 y_unit=" min".to_string() x_labels=labels/> }
            }}
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TZ: &str = "America/New_York";

    fn at(day: u32, hour: u32, minute: u32) -> i64 {
        use chrono::TimeZone;
        chrono_tz::America::New_York
            .with_ymd_and_hms(2026, 3, day, hour, minute, 0)
            .unwrap()
            .timestamp()
    }

    fn run(zone: &str, start_epoch: i64, minutes: i64) -> RunRecord {
        RunRecord {
            zone: zone.into(),
            start_epoch,
            duration_s: minutes * 60,
            status: "completed".into(),
            ..Default::default()
        }
    }

    /// Half an hour into the day after the clocks went forward. Counted back
    /// in steps of 24 hours, 8 March had no label and 6 March came twice.
    #[test]
    fn every_day_has_one_bar_and_its_own_label() {
        let window = HistoryWindow {
            runs: vec![
                run("back", at(9, 0, 5), 10),
                run("back", at(7, 23, 30), 20),
                run("front", at(8, 4, 0), 30),
            ],
            ..Default::default()
        };
        let watered = Watered::of(&window, "back", at(9, 0, 30), TZ);
        assert_eq!(watered.labels.len(), DAYS);
        assert_eq!(
            watered.labels[DAYS - 4..],
            ["Mar 6", "Mar 7", "Mar 8", "Mar 9"]
        );
        assert_eq!(watered.minutes[DAYS - 4..], [0.0, 20.0, 0.0, 10.0]);
        assert_eq!(watered.today(), 10.0);
        let mut labels = watered.labels.clone();
        labels.dedup();
        assert_eq!(labels.len(), DAYS);
    }
}
