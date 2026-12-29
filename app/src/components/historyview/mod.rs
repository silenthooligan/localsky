// History, "history that sings" (marquee feature 4, first cut). Reads the
// existing /api/irrigation/history window and renders it on the new chart
// primitives: KPI stat tiles, a daily-watered-minutes line chart across
// the range, and per-zone rows each with a sparkline. A range switch
// (30/90/365 days) drives every panel; a Print button turns the page into
// a seasonal report (@media print hides the app chrome).
//
// Year-over-year + rain-vs-watered correlation need a longer/wider data
// feed (rainfall history) and are the follow-ups; this cut delivers the
// scannable "what happened" view from data we already have.

use leptos::prelude::*;
use leptos_router::hooks::{use_location, use_navigate};
use leptos_router::NavigateOptions;

use crate::components::ui::{Button, Fact, LineChart, PageHead, Series, Sparkline, ViewSwitch};
use crate::components::units_fmt::{fmt_rain_amount, use_unit_prefs, UnitPrefs, IMPERIAL};
mod daily;
mod pages;
use crate::first_frame::PageRows;
use crate::history::types::{HistoryWindow, RunRecord, EXPORT_MAX_DAYS};
use crate::measure::Text;
#[cfg(feature = "hydrate")]
use crate::model::IrrigationSnapshot;
use crate::reason_render::render_reason;
use crate::timefmt::{format_hm, format_md, format_wday_short};
use serde::{Deserialize, Serialize};

use crate::timefmt::day_key_in_tz;

/// Daily watered-minutes buckets, oldest -> newest, length `days`.
/// Minutes are the union-clustered watering evidence (the shared
/// history::rollup rule): a manual run recorded twice (manual row +
/// observer row) counts once, and dry-run/skip rows never count, so the
/// chart can never show more minutes than the water balance credits.
fn day_buckets(runs: &[RunRecord], days: i64, zone: Option<&str>, tz: &str) -> Vec<f64> {
    day_buckets_at(runs, days, zone, tz, crate::timefmt::now_epoch())
}

/// `day_buckets` judged at `now_epoch`, in the deployment's timezone.
/// Days are calendar days in `tz`, the same rule `run_log_days` keys on,
/// so a run at 04:00 local lands in the same day on the chart, the run
/// log and the water balance. This used to bucket from the render
/// clock's midnight: the server's zone at SSR, the browser's on hydrate.
fn day_buckets_at(
    runs: &[RunRecord],
    days: i64,
    zone: Option<&str>,
    tz: &str,
    now_epoch: i64,
) -> Vec<f64> {
    let n = days.max(1) as usize;
    let mut b = vec![0f64; n];
    let filtered: Vec<RunRecord> = runs
        .iter()
        .filter(|r| zone.map(|z| r.zone == z).unwrap_or(true))
        .cloned()
        .collect();
    for events in crate::history::rollup::watering_intervals_per_zone(&filtered).values() {
        for e in events {
            for (start, end) in crate::timefmt::split_local_days(e.start_epoch, e.end_epoch, tz) {
                let Some(back) = crate::timefmt::days_between_in_tz(now_epoch, start, tz) else {
                    continue;
                };
                if back >= 0 && (back as usize) < n {
                    b[back as usize] += (end - start) as f64 / 60.0;
                }
            }
        }
    }
    b.reverse();
    b
}

/// Map a structured `reason_code` (carried on captured decision traces) to a
/// "why it skipped" headline bucket. `Some(bucket)` for a recognized code (incl.
/// `Some("other")` for codes that don't map to a weather/soil headline);
/// `None` for an empty/unknown code so the caller falls back to substring
/// classification of the legacy baked reason.
fn classify_skip_code(code: &str, reason: &str) -> Option<&'static str> {
    use crate::gates_catalog::GateFamily;
    match code {
        // The soil rows tally as soil, not water: this page counts what
        // held the yard, and moist soil is its own answer here.
        "soil_saturation" | "soil_quarantine" | "soil_floor" => return Some("soil"),
        // Recognized but non-headline codes (control gates, live-data, a clean
        // run): bucket as "other" without dropping to substring guessing.
        "override" | "live_data" | "dry_run" | "condition" | "run" => return Some("other"),
        "" => return None,
        _ => {}
    }
    match GateFamily::of(code, reason) {
        GateFamily::Water => Some("rain"),
        GateFamily::Wind => Some("wind"),
        GateFamily::Restriction => Some("restriction"),
        GateFamily::Freeze => Some("cold"),
        GateFamily::Pause | GateFamily::SoilModel | GateFamily::NoData => Some("other"),
        GateFamily::Other => None,
    }
}

/// Categorize skip *days* into headline buckets for the "why" breakdown.
/// Recorded automatic outcomes, one final result per zone and local day.
/// Live verdict transitions do not establish that the scheduled run skipped.
fn skip_breakdown(runs: &[RunRecord], tz: &str) -> Vec<(&'static str, usize, &'static str)> {
    use std::collections::HashMap;
    let mut latest: HashMap<(String, String), &RunRecord> = HashMap::new();
    for row in runs.iter().filter(|r| r.source == "smart_morning") {
        let key = (day_key_in_tz(row.start_epoch, tz), row.zone.clone());
        latest
            .entry(key)
            .and_modify(|current| {
                if row.start_epoch >= current.start_epoch {
                    *current = row;
                }
            })
            .or_insert(row);
    }
    let (mut rain, mut wind, mut restriction, mut cold, mut soil, mut other) = (0, 0, 0, 0, 0, 0);
    for row in latest.values() {
        if row.status != "skipped" {
            continue;
        }
        let reason = row.skip_reason.as_deref().unwrap_or("");
        let code = "";
        match classify_skip_code(code, reason) {
            Some("rain") => rain += 1,
            Some("wind") => wind += 1,
            Some("restriction") => restriction += 1,
            Some("cold") => cold += 1,
            Some("soil") => soil += 1,
            Some(_) => other += 1,
            None => {
                // Legacy / uncoded row: the shared prose ladder, with moist
                // soil tallied as soil the way the coded rows are.
                use crate::gates_catalog::{GateFamily, WaterKind};
                match GateFamily::from_prose(reason) {
                    GateFamily::Water => match crate::gates_catalog::water_kind("", reason) {
                        WaterKind::Soil => soil += 1,
                        _ => rain += 1,
                    },
                    GateFamily::Wind => wind += 1,
                    GateFamily::Restriction => restriction += 1,
                    GateFamily::Freeze => cold += 1,
                    _ => {
                        let l = reason.to_lowercase();
                        if l.contains("soil") || l.contains("enough") || l.contains("budget") {
                            soil += 1;
                        } else {
                            other += 1;
                        }
                    }
                }
            }
        }
    }
    let mut v = vec![
        ("Rain", rain, "var(--accent-rain)"),
        ("Wind", wind, "var(--chart-wind)"),
        ("Watering restriction", restriction, "var(--accent-warn)"),
        ("Cold", cold, "var(--verdict-skip)"),
        ("Enough water already", soil, "var(--accent-good)"),
        ("Other", other, "var(--text-faint)"),
    ];
    v.retain(|(_, c, _)| *c > 0);
    v.sort_by_key(|r| std::cmp::Reverse(r.1));
    v
}

/// Format minutes with negative-zero normalized away ("-0" reads as a
/// bug, and float sums love producing it).
fn fmt_min(v: f64) -> String {
    let v = if v == 0.0 { 0.0 } else { v };
    format!("{v:.0}")
}

/// Chronological run log grouped by day, newest first: when each zone
/// actually ran (or why it was skipped), so History answers "what
/// happened" precisely instead of only in totals. Grouped by the deployment
/// timezone `tz` calendar day; each group carries a representative epoch (the
/// day's earliest run) so the header renders in that same TZ.
fn run_log_days(runs: &[RunRecord], tz: &str) -> Vec<(i64, Vec<RunRecord>)> {
    use std::collections::BTreeMap;
    // Key on the deployment-TZ day string (sortable) so grouping matches the
    // controller's calendar day; value carries the runs for that day.
    let mut by_day: BTreeMap<String, Vec<RunRecord>> = BTreeMap::new();
    for group in crate::history::rollup::group_run_records(runs) {
        let key = day_key_in_tz(group[0].start_epoch, tz);
        by_day.entry(key).or_default().extend(group);
    }
    let mut days: Vec<(i64, Vec<RunRecord>)> = by_day
        .into_values()
        .map(|mut rs| {
            rs.sort_by_key(|r| r.start_epoch);
            // Representative epoch for the day header: the earliest run's start.
            let rep = rs.first().map(|r| r.start_epoch).unwrap_or(0);
            (rep, rs)
        })
        .collect();
    // BTreeMap iterates oldest-first by key; reverse for newest-first display.
    days.reverse();
    days
}

/// "Sunday, Jun 28" style day header for a run-log group, in the deployment
/// timezone. Long-weekday + short month + day, all from `epoch` via timefmt
/// (timefmt has no long-weekday helper, so the full names live here).
fn fmt_day_header(epoch: i64, tz: &str) -> String {
    let wday = match format_wday_short(epoch, tz).as_str() {
        "Mon" => "Monday",
        "Tue" => "Tuesday",
        "Wed" => "Wednesday",
        "Thu" => "Thursday",
        "Fri" => "Friday",
        "Sat" => "Saturday",
        "Sun" => "Sunday",
        // Some locales/Intl may already return a long name; pass it through.
        other => other,
    }
    .to_string();
    let md = format_md(epoch, tz);
    if wday.is_empty() {
        md
    } else {
        format!("{wday}, {md}")
    }
}

/// 24-hour, deployment-local clock "HH:MM" for a run-log row's start time.
fn fmt_clock(epoch: i64, tz: &str) -> String {
    format_hm(epoch, tz)
}

fn fmt_duration(s: i64) -> String {
    let m = s / 60;
    let sec = s % 60;
    if m == 0 {
        format!("{sec}s")
    } else if sec == 0 {
        format!("{m} min")
    } else {
        format!("{m}m {sec:02}s")
    }
}

/// Local-time epoch bounds [start, end) of a calendar month, for the run
/// log's month jump.
fn month_bounds(y: i32, m: u32, tz: &str) -> (i64, i64) {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (month_start_in_tz(y, m, tz), month_start_in_tz(ny, nm, tz))
}

/// How many days back the run log's choice reaches, seen at `now`: a month
/// from its first day, else the range. 0 is everything.
fn runlog_reach(log: i64, month: Option<(i32, u32)>, tz: &str, now: i64) -> i64 {
    match month {
        Some((y, m)) => {
            let (start, _) = month_bounds(y, m, tz);
            ((now - start) / 86_400 + 2).max(1)
        }
        None => log,
    }
}

/// The CSV of the range the run log shows.
fn export_path(reach: i64) -> String {
    let most = i64::from(EXPORT_MAX_DAYS);
    let days = if reach == 0 { most } else { reach.min(most) };
    format!("/api/v1/irrigation/export?format=csv&days={days}")
}

/// Local midnight on the first of a month in `tz`. Probes from noon UTC on
/// the first, which lands inside the local first everywhere from UTC-11
/// to UTC+11, and corrects by a day for the zones past that.
fn month_start_in_tz(y: i32, m: u32, tz: &str) -> i64 {
    let Some(first) = chrono::NaiveDate::from_ymd_opt(y, m, 1) else {
        return 0;
    };
    let noon_utc = first
        .and_hms_opt(12, 0, 0)
        .expect("noon")
        .and_utc()
        .timestamp();
    let mut probe = noon_utc;
    for _ in 0..3 {
        match crate::timefmt::day_in_tz(probe, tz) {
            Some(d) if d == first => return crate::timefmt::local_midnight_epoch(probe, tz),
            Some(d) if d > first => probe -= 86_400,
            Some(_) => probe += 86_400,
            None => break,
        }
    }
    crate::timefmt::local_midnight_epoch(noon_utc, tz)
}

/// The last 24 months, newest first, as (year, month, "April 2026") for
/// the month-jump select. Built client-side after hydration so the SSR
/// frame never depends on the render clock.
#[cfg(feature = "hydrate")]
fn month_options(tz: &str) -> Vec<(i32, u32, String)> {
    use chrono::Datelike;
    let today = crate::timefmt::today_in_tz(tz);
    let (mut y, mut m) = (today.year(), today.month());
    let mut out = Vec::with_capacity(24);
    for _ in 0..24 {
        let label = chrono::NaiveDate::from_ymd_opt(y, m, 1)
            .map(|d| d.format("%B %Y").to_string())
            .unwrap_or_default();
        out.push((y, m, label));
        if m == 1 {
            y -= 1;
            m = 12;
        } else {
            m -= 1;
        }
    }
    out
}

/// Who started a run, in the words of the app. None for the usual ones, the
/// automatic runs and those the controller reported, and where the row's note
/// already says it ("ended by restart").
fn started_by(source: &str) -> Option<&'static str> {
    Some(match source {
        "manual" => "started by hand",
        "dry_run" => "simulated",
        s if s.starts_with("manual:") => "your schedule",
        s if s.starts_with("dry_run:") => "simulated",
        _ => return None,
    })
}

/// Why a row was skipped, with its values.
fn skip_text(r: &RunRecord) -> Option<Text> {
    let reason = r.skip_reason.as_deref()?;
    Some(Text::of(reason, &r.skip_reason_text))
}

/// Whether a search (in lower case) finds this reason: as it was recorded, or
/// as this reader sees it.
fn reason_has(reason: &Text, query: &str, p: UnitPrefs) -> bool {
    [IMPERIAL, p]
        .into_iter()
        .any(|p| render_reason("", reason, p).to_lowercase().contains(query))
}

fn render_run_record(r: RunRecord, tz: &str, p: UnitPrefs) -> impl IntoView {
    let skipped = r.skip_reason.is_some();
    let badge = if skipped {
        "Skipped"
    } else if crate::history::rollup::is_watering_record(&r) {
        "Watered"
    } else {
        "Recorded"
    };
    let detail = skip_text(&r)
        .map(|reason| render_reason("", &reason, p))
        .unwrap_or_else(|| {
            let duration = fmt_duration(r.duration_s);
            match r.note.as_deref() {
                Some(note) => format!("{duration} · {note}"),
                None => duration,
            }
        });
    let detail = match r.cycle_index.zip(r.cycle_count) {
        Some((i, n)) => format!("{detail} · cycle {} of {n}", i + 1),
        None => detail,
    };
    view! {
        <div class="runlog-row" class:runlog-row--skip=skipped>
            <span class="runlog-row__time">{fmt_clock(r.start_epoch, tz)}</span>
            <span class="runlog-row__zone">{r.zone.replace('_', " ")}</span>
            <span class="runlog-row__badge">{badge}</span>
            <span class="runlog-row__detail">{detail}{started_by(&r.source).map(|by| view! { <small>{format!(" · {by}")}</small> })}</span>
        </div>
    }
}

fn render_run_group(group: Vec<RunRecord>, tz: &str, p: UnitPrefs) -> AnyView {
    let first = &group[0];
    if first.session_id.is_none() {
        let zones: Vec<&str> = group.iter().map(|r| r.zone.as_str()).collect();
        let zone = zones.join(", ");
        return render_run_record(
            RunRecord {
                zone,
                ..first.clone()
            },
            tz,
            p,
        )
        .into_any();
    }
    let seconds: i64 = crate::history::rollup::watering_intervals_per_zone(&group)
        .values()
        .flatten()
        .map(|e| e.valve_open_s)
        .sum();
    let cycles = group
        .iter()
        .filter_map(|r| r.cycle_index)
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let description = if cycles > 1 {
        format!("{} · {cycles} cycles", fmt_duration(seconds))
    } else {
        fmt_duration(seconds)
    };
    let watered = group.iter().any(crate::history::rollup::is_watering_record);
    let row = view! {
        <span class="runlog-row">
            <span class="runlog-row__time">{fmt_clock(first.start_epoch, tz)}</span>
            <span class="runlog-row__zone">{first.zone.replace('_', " ")}</span>
            <span class="runlog-row__badge">{if watered { "Watered" } else { "Recorded" }}</span>
            <span class="runlog-row__detail">{description}</span>
        </span>
    }
    .into_any();
    let records = group
        .into_iter()
        .map(|r| render_run_record(r, tz, p).into_any())
        .collect_view();
    view! {
        <crate::components::ui::Disclosure class="runlog-session" row=row>
            {records}
        </crate::components::ui::Disclosure>
    }
    .into_any()
}

/// Zones skipped in the same minute for the same reason share one line.
fn skipped_together(groups: Vec<Vec<RunRecord>>) -> Vec<Vec<RunRecord>> {
    let mut out: Vec<Vec<RunRecord>> = Vec::new();
    for group in groups {
        let joins = out.last().is_some_and(|last| {
            let (a, b) = (&last[0], &group[0]);
            [a, b]
                .iter()
                .all(|r| r.session_id.is_none() && r.cycle_index.is_none())
                && a.skip_reason.is_some()
                && skip_text(a).map(|t| t.canonical()) == skip_text(b).map(|t| t.canonical())
                && a.source == b.source
                && a.start_epoch / 60 == b.start_epoch / 60
        });
        if !joins {
            out.push(group);
        } else if let Some(last) = out.last_mut() {
            last.extend(group);
        }
    }
    out
}

/// Draws the whole range, then prints. The dialog opens in a later task: the
/// browser takes its picture the moment `print()` is called, and until this
/// click is over the new days are not on the page.
fn print_page(printing: RwSignal<bool>) {
    printing.set(true);
    #[cfg(feature = "hydrate")]
    let _ = set_timeout(
        || {
            let _ = window().print();
        },
        std::time::Duration::ZERO,
    );
}

fn render_run_day(rep_epoch: i64, rows: &[RunRecord], tz: &str, p: UnitPrefs) -> AnyView {
    // Day-total minutes reduce through the same union clustering as every
    // other minutes surface; the row list below stays the precise record.
    let watered_s: i64 = crate::history::rollup::watering_intervals_per_zone(rows)
        .values()
        .flatten()
        .map(|e| e.valve_open_s)
        .sum();
    let total = if watered_s >= 60 {
        format!("{} min total", watered_s / 60)
    } else if watered_s > 0 {
        "under a minute watered".to_string()
    } else {
        "no watering".to_string()
    };
    view! {
        <div class="runlog-day">
            <div class="runlog-day__head">
                <span class="runlog-day__date">{fmt_day_header(rep_epoch, tz)}</span>
                <span class="runlog-day__total">{total}</span>
            </div>
            {skipped_together(crate::history::rollup::group_run_records(rows)).into_iter()
                .map(|group| render_run_group(group, tz, p)).collect_view()}
        </div>
    }
    .into_any()
}

/// Render the watering heatmap as a week-aligned, GitHub-contribution-graph
/// grid: 7 weekday columns (Sunday-first, US convention), one row per week,
/// oldest week on top. `b` is the daily watered-minutes buckets oldest ->
/// newest (the `day_buckets` orientation), so its last element is today; the
/// range never extends past today.
///
/// The single status encoding (watered intensity vs skip vs none) is the
/// cell background, unchanged from before; this adds spatial structure
/// (week rows + weekday columns), weekday header letters, per-month-boundary
/// labels, and a ring on today's cell.
fn cal_weeks(b: &[f64], max: f64, tz: &str) -> impl IntoView {
    use chrono::Datelike;

    let n = b.len();
    let now_epoch = crate::timefmt::now_epoch();
    // Today in the DEPLOYMENT timezone, so the grid's geometry and the
    // cells' hover titles agree with the buckets on which day is which.
    let today = crate::timefmt::today_in_tz(tz);
    // The first rendered bucket (index 0) is the oldest day in the window.
    let first = today.checked_sub_days(chrono::Days::new((n.saturating_sub(1)) as u64));

    // Leading blanks: push the first day under its correct weekday column.
    // Week starts Sunday, so the offset is the first day's distance from
    // Sunday (Sun=0 .. Sat=6). E.g. first day Wednesday => 3 blanks
    // (Sun, Mon, Tue) before it.
    let lead = first
        .map(|d| d.weekday().num_days_from_sunday() as usize)
        .unwrap_or(0);

    // Flatten into a slot stream: `lead` placeholders, then one slot per day,
    // padded to a whole number of weeks. Each real slot carries its date so
    // we can place month labels and mark today.
    #[derive(Clone)]
    enum Slot {
        Blank,
        Day {
            date: chrono::NaiveDate,
            epoch: i64,
            minutes: f64,
        },
    }
    let mut slots: Vec<Slot> = Vec::with_capacity(lead + n + 6);
    for _ in 0..lead {
        slots.push(Slot::Blank);
    }
    for (i, &m) in b.iter().enumerate() {
        let date = first.and_then(|d| d.checked_add_days(chrono::Days::new(i as u64)));
        // Bucket i is (n-1-i) days back from today (oldest -> newest).
        let epoch = now_epoch - ((n - 1 - i) as i64) * 86_400;
        match date {
            Some(date) => slots.push(Slot::Day {
                date,
                epoch,
                minutes: m,
            }),
            None => slots.push(Slot::Blank),
        }
    }
    // Pad the trailing partial week so every row has 7 columns.
    while !slots.len().is_multiple_of(7) {
        slots.push(Slot::Blank);
    }

    let weeks: Vec<Vec<Slot>> = slots.chunks(7).map(|c| c.to_vec()).collect();

    let header = ["S", "M", "T", "W", "T", "F", "S"];

    view! {
        // A heat map, not a data grid: the cells are read one at a time
        // by their titles, so each is an image with a name and the whole
        // is a named group (a `grid` would need rows the CSS layout has
        // no element for).
        <div class="hist-cal" role="group" aria-label="Watering calendar by week">
            <div class="hist-cal__corner" aria-hidden="true"></div>
            {header.iter().map(|d| view! {
                <div class="hist-cal__dow" aria-hidden="true">{*d}</div>
            }).collect_view()}
            {weeks.into_iter().map(|week| {
                // A month is named once, on the week it begins in.
                let month_label = week.iter().find_map(|s| match s {
                    Slot::Day { date, .. } if date.day() == 1 => Some(month_abbr(date.month())),
                    _ => None,
                }).unwrap_or_default();
                view! {
                    <div class="hist-cal__month" aria-hidden="true">{month_label}</div>
                    {week.into_iter().map(|slot| match slot {
                        Slot::Blank => view! {
                            <span class="hist-cal__cell hist-cal__cell--blank" aria-hidden="true"></span>
                        }.into_any(),
                        Slot::Day { date, epoch, minutes } => {
                            let bg = if minutes <= 0.0 {
                                "var(--elev-1)".to_string()
                            } else {
                                let pct = (18.0 + (minutes / max).min(1.0) * 67.0) as i32;
                                format!("color-mix(in oklab, var(--chart-water) {pct}%, transparent)")
                            };
                            let is_today = date == today;
                            // Weekday + date in the deployment TZ (e.g. "Sun, Jun 28").
                            let title = format!(
                                "{}, {}: {:.0} min",
                                format_wday_short(epoch, tz),
                                format_md(epoch, tz),
                                minutes,
                            );
                            view! {
                                <span
                                    class="hist-cal__cell"
                                    class:is-today=is_today
                                    role="img"
                                    aria-label=title.clone()
                                    style=format!("background:{bg}")
                                    title=title
                                ></span>
                            }.into_any()
                        }
                    }).collect_view()}
                }
            }).collect_view()}
        </div>
    }
}

/// Three-letter month abbreviation for the calendar's month labels (avoids a
/// chrono format alloc per row and is locale-stable for the label rail).
fn month_abbr(m: u32) -> &'static str {
    match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}

/// Read one `key=value` from a raw search string ("?a=1&b=2"), value-decoded
/// only enough for our numeric/`y-m` params (no percent-encoding in play here).
fn search_param(search: &str, key: &str) -> Option<String> {
    search
        .trim_start_matches('?')
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")).map(str::to_string))
        .filter(|v| !v.is_empty())
}

/// What the address asks the log for. The server reads it for the page it
/// draws (`LogRows`), the browser for the page it shows.
#[derive(Debug, Clone, PartialEq)]
pub struct LogAsk {
    pub daily: bool,
    /// The range chip: days back, 0 for all retained history.
    days: i64,
    /// The month jump. It overrides the range chip.
    month: Option<(i32, u32)>,
    /// One day of the run log, from a link in the daily log.
    date: Option<String>,
}

impl LogAsk {
    pub fn of(search: &str) -> Self {
        let month = || {
            let v = search_param(search, "month")?;
            let (y, m) = v.split_once('-')?;
            let (y, m) = (y.parse::<i32>().ok()?, m.parse::<u32>().ok()?);
            (1..=12).contains(&m).then_some((y, m))
        };
        Self {
            daily: search_param(search, "view").as_deref() == Some("daily"),
            days: search_param(search, "log")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|d| matches!(d, 0 | 7 | 30 | 90))
                .unwrap_or(0),
            month: month(),
            date: search_param(search, "date"),
        }
    }

    /// A single day or month is small: it is drawn whole.
    fn whole(&self) -> bool {
        self.month.is_some() || (self.date.is_some() && !self.daily)
    }
}

/// The run log an address asks for, newest day first. `q` is what the search
/// box holds, in lower case.
fn run_log(
    runs: &[RunRecord],
    ask: &LogAsk,
    q: &str,
    tz: &str,
    now: i64,
    p: UnitPrefs,
) -> Vec<(i64, Vec<RunRecord>)> {
    let (lo, hi) = match ask.month {
        Some((y, m)) => month_bounds(y, m, tz),
        None if ask.days == 0 => (i64::MIN, i64::MAX),
        None => (now - ask.days * 86_400, i64::MAX),
    };
    let zone_q = q.replace('_', " ");
    let runs: Vec<RunRecord> = runs
        .iter()
        .filter(|r| (lo..hi).contains(&r.start_epoch))
        .filter(|r| {
            let date = ask.date.as_ref();
            date.is_none_or(|date| day_key_in_tz(r.start_epoch, tz) == *date)
        })
        .filter(|r| {
            q.is_empty()
                || r.zone.to_lowercase().replace('_', " ").contains(&zone_q)
                || skip_text(r).is_some_and(|reason| reason_has(&reason, q, p))
                || (r.skip_reason.is_none() && "watered".contains(q))
                || (r.skip_reason.is_some() && "skipped".contains(q))
        })
        .cloned()
        .collect();
    run_log_days(&runs, tz)
}

/// What History opens with (`first_frame`): the rows of the days it draws
/// first, and no more.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LogRows {
    pub timezone: String,
    /// Every row since `from_epoch`; for a month or a date, that one's rows.
    pub window: HistoryWindow,
    /// How many days the log has, when these are only its newest.
    pub days_in_all: Option<usize>,
}

/// The rows of each day of the log, by when they began, newest day first.
#[cfg(feature = "ssr")]
fn epochs_by_day(window: &HistoryWindow, ask: &LogAsk, tz: &str) -> Vec<Vec<i64>> {
    if ask.daily {
        return daily::epochs(window, tz, ask.month);
    }
    run_log(&window.runs, ask, "", tz, window.to_epoch, IMPERIAL)
        .iter()
        .map(|(_, rows)| rows.iter().map(|r| r.start_epoch).collect())
        .collect()
}

#[cfg(feature = "ssr")]
impl LogRows {
    /// How many days back the log at this address reaches, 0 for all.
    pub fn reach(ask: &LogAsk, tz: &str, now: i64) -> u32 {
        u32::try_from(runlog_reach(ask.days, ask.month, tz, now)).unwrap_or(0)
    }

    /// The first days of `window`, which holds the whole log.
    pub fn first_of(mut window: HistoryWindow, ask: &LogAsk, tz: String) -> Self {
        let days = epochs_by_day(&window, ask, &tz);
        let (mut from, mut to) = (window.from_epoch, i64::MAX);
        let mut days_in_all = None;
        if ask.whole() {
            let rows = || days.iter().flatten().copied();
            from = rows().min().unwrap_or(to);
            to = rows().max().unwrap_or(to);
        } else if days.len() > pages::PAGE {
            days_in_all = Some(days.len());
            let rows = days[..pages::PAGE].iter().flatten().copied();
            from = rows.min().unwrap_or(from);
            // A session belongs to the day it began on, so one that ran past
            // midnight comes whole or not at all.
            let sessions = crate::history::rollup::group_run_records(&window.runs);
            while let Some(began) = sessions
                .iter()
                .filter(|s| s[s.len() - 1].start_epoch >= from)
                .map(|s| s[0].start_epoch)
                .min()
                .filter(|began| *began < from)
            {
                from = began;
            }
        }
        window.from_epoch = from;
        window.runs.retain(|r| (from..=to).contains(&r.start_epoch));
        window.daily.retain(|d| (from..=to).contains(&d.epoch));
        if !ask.daily {
            // The run log only asks whether there is one (`nothing_yet`).
            window.daily.retain(|d| !d.zones.is_empty());
            window.daily.truncate(1);
        }
        Self {
            timezone: tz,
            window,
            days_in_all,
        }
    }
}

/// Put the rows a page brought behind the older ones that were asked for.
#[cfg(any(feature = "hydrate", test))]
fn joined(mut older: HistoryWindow, newest: HistoryWindow) -> HistoryWindow {
    let from = older.from_epoch;
    let runs = newest.runs.into_iter().filter(|r| r.start_epoch >= from);
    older.runs.extend(runs);
    let daily = newest.daily.into_iter().filter(|d| d.epoch >= from);
    older.daily.extend(daily);
    older.to_epoch = newest.to_epoch;
    older
}

/// The rows of the last `days` days, 0 for all. The ones the page brought are
/// not asked for again.
#[cfg(feature = "hydrate")]
async fn fetch_window(days: i64, newest: Option<HistoryWindow>) -> Option<HistoryWindow> {
    let before = newest
        .as_ref()
        .map(|newest| format!("&before={}", newest.from_epoch))
        .unwrap_or_default();
    let url = format!("/api/irrigation/history?days={days}{before}");
    let response = gloo_net::http::Request::get(&url).send().await.ok()?;
    if !response.ok() {
        return None;
    }
    let window = response.json::<HistoryWindow>().await.ok()?;
    Some(match newest {
        Some(newest) => joined(window, newest),
        None => window,
    })
}

/// Replace-mode navigate options: a filter change updates the URL (so refresh
/// and share keep the range) without pushing a back-stack entry.
fn replace_nav() -> NavigateOptions {
    NavigateOptions {
        replace: true,
        ..Default::default()
    }
}

/// Build the History URL from the three filter values, omitting defaults so a
/// clean range yields a bare `/history`. Pure (no captures) so each navigate
/// callback can call it freely.
fn history_url(range: i64, log: i64, month: Option<(i32, u32)>, daily: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if daily {
        parts.push("view=daily".into());
    }
    if range != 30 {
        parts.push(format!("range={range}"));
    }
    if log != 0 {
        parts.push(format!("log={log}"));
    }
    if let Some((y, m)) = month {
        parts.push(format!("month={y}-{m}"));
    }
    if parts.is_empty() {
        "/history".to_string()
    } else {
        format!("/history?{}", parts.join("&"))
    }
}

const FIRST_RUN_TO_COME: &str =
    "After the first watering morning this page lists what was watered, \
    what was skipped, and why.";
const NOTHING_TO_WATER: &str = "Once LocalSky controls your sprinklers, this page lists what was \
    watered, what was skipped, and why.";

/// In place of the records while there are none: what will appear here.
#[component]
fn HistoryNothing() -> impl IntoView {
    let has_irrigation = use_context::<crate::app::HasIrrigation>();
    move || {
        let (body, label, href) = if has_irrigation.is_some_and(|h| h.0.get()) {
            (FIRST_RUN_TO_COME, "See the next run", "/irrigation")
        } else {
            let devices = "/settings?section=devices";
            (NOTHING_TO_WATER, "Add a controller", devices)
        };
        view! {
            <div class="hist-nothing">
                <crate::components::ui::EmptyState
                    title="No watering recorded yet"
                    body=body
                    cta_label=label
                    cta_href=href
                    icon="calendar"
                />
            </div>
        }
    }
}

#[component]
pub fn HistoryPage() -> impl IntoView {
    // The three range filters are URL state (?range / ?log / ?month), not bare
    // signals, so a refresh or a shared link keeps the range. Changes navigate
    // with replace:true: a filter tweak shouldn't push a back-stack entry (back
    // should leave History, not undo a chip), it just makes the URL durable.
    // SSR + hydrate both derive from the same URL, so no mismatch. An
    // unknown/missing value maps to the default (no phantom state).
    let loc = use_location();
    let nav = use_navigate();
    // The address changes to the next page's before this one is gone. Going by
    // it then would ask for every day again, for a page nobody sees.
    let search = Memo::new(move |last: Option<&String>| match last {
        Some(last) if !loc.pathname.get().contains("/history") => last.clone(),
        _ => loc.search.get(),
    });
    let ask = Signal::derive(move || LogAsk::of(&search.get()));
    let daily_view = Signal::derive(move || ask.get().daily);
    // Per-device display-unit preference (depth shown in the scoreboard's
    // forecast-vs-gauge rows). Read prefs.get() inside the render closures so a
    // unit toggle (or the post-hydration localStorage load) re-renders.
    let prefs = use_unit_prefs();

    // Page window (KPIs, charts, calendar): 30 / 90 / 365, default 30.
    let days = Signal::derive(move || {
        search_param(&search.get(), "range")
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|d| matches!(d, 30 | 90 | 365))
            .unwrap_or(30)
    });
    // All months means all retained history, independent of chart ranges.
    let runlog_days = Signal::derive(move || ask.get().days);
    // Month jump (?month=YYYY-M) overrides the run-log range chips while set.
    let runlog_month = Signal::derive(move || ask.get().month);

    // Merge the three current values (only the changed one differs) and
    // replace-navigate, so each filter is durable without adding history.
    // Callbacks are Copy so they reuse freely across buttons / map closures;
    // each clones its own navigate handle (use_navigate's closure is Clone).
    // Set just the page window, preserving the run-log selection.
    let n_days = nav.clone();
    let set_days: Callback<i64> = Callback::new(move |d: i64| {
        let url = history_url(
            d,
            runlog_days.get_untracked(),
            runlog_month.get_untracked(),
            daily_view.get_untracked(),
        );
        n_days(&url, replace_nav());
    });
    // Set the run-log range chip (clears any month jump), preserving the window.
    let n_log = nav.clone();
    let set_runlog_days: Callback<i64> = Callback::new(move |d: i64| {
        let url = history_url(days.get_untracked(), d, None, daily_view.get_untracked());
        n_log(&url, replace_nav());
    });
    // Set / clear the month jump, preserving window + run-log range.
    let n_view = nav.clone();
    let set_daily_view: Callback<bool> = Callback::new(move |daily| {
        if daily == daily_view.get_untracked() {
            return;
        }
        n_view(
            &history_url(
                days.get_untracked(),
                runlog_days.get_untracked(),
                runlog_month.get_untracked(),
                daily,
            ),
            Default::default(),
        );
    });
    let n_month = nav;
    let set_runlog_month: Callback<Option<(i32, u32)>> = Callback::new(move |m| {
        let url = history_url(days.get_untracked(), 0, m, daily_view.get_untracked());
        n_month(&url, replace_nav());
    });

    let runlog_query = RwSignal::new(String::new());
    let printing = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    pages::watch_print(printing);
    // Which log is on the page, for the days drawn that Back brings again.
    let log_place = Signal::derive(move || format!("{}|{}", search.get(), runlog_query.get()));
    let month_opts: RwSignal<Vec<(i32, u32, String)>> = RwSignal::new(Vec::new());
    // The log's first days, when the page was opened here.
    let brought = match PageRows::brought() {
        Some(PageRows::History(rows)) => Some(rows),
        _ => None,
    };
    let first = brought.clone().unwrap_or_default();
    // The run log fetches its own window sized to the selection, so "All"
    // and month jumps reach past the page-level 30/90/365 range.
    let runlog_window = RwSignal::new(first.window);
    let runlog_loaded = RwSignal::new(brought.is_some());
    let runlog_error = RwSignal::new(false);
    let rest = RwSignal::new(
        first
            .days_in_all
            .map_or(pages::Rest::Here, pages::Rest::Coming),
    );
    #[cfg(feature = "hydrate")]
    let runlog_generation = RwSignal::new(0u64);
    let window = RwSignal::new(HistoryWindow::default());
    let loaded = RwSignal::new(false);
    let window_error = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    let window_generation = RwSignal::new(0u64);
    // Forecast-accuracy scoreboard (per-day forecast vs observed rain).
    let scoreboard = RwSignal::new(crate::model::AccuracyResult::default());
    let scoreboard_loaded = RwSignal::new(false);
    let scoreboard_error = RwSignal::new(false);
    #[cfg(feature = "hydrate")]
    let scoreboard_generation = RwSignal::new(0u64);
    // Deployment IANA timezone for every user-facing date/time render on this
    // page. It comes with the rows of a page opened here. Otherwise we fetch
    // one irrigation snapshot to learn it (History has no snapshot prop); empty
    // until it lands, which timefmt treats as browser-local.
    let tz = RwSignal::new(first.timezone);
    // The run log and Download CSV cover the same range. Only a month's first
    // day depends on the time zone.
    let reach = move || {
        let month = runlog_month.get();
        let zone = month.map(|_| tz.get()).unwrap_or_default();
        runlog_reach(runlog_days.get(), month, &zone, crate::timefmt::now_epoch())
    };

    #[cfg(feature = "hydrate")]
    {
        let tz_known = brought.is_some();
        Effect::new(move |_| {
            if tz_known {
                return;
            }
            leptos::task::spawn_local(async move {
                if let Ok(resp) = gloo_net::http::Request::get("/api/irrigation/snapshot")
                    .send()
                    .await
                {
                    if let Ok(s) = resp.json::<IrrigationSnapshot>().await {
                        if !s.timezone.is_empty() {
                            tz.set(s.timezone);
                        }
                    }
                }
            });
        });
        Effect::new(move |_| {
            let d = days.get();
            let request = scoreboard_generation.get_untracked() + 1;
            scoreboard_generation.set(request);
            scoreboard_loaded.set(false);
            scoreboard_error.set(false);
            leptos::task::spawn_local(async move {
                let url = format!("/api/v1/irrigation/accuracy?days={d}");
                let result = async {
                    let response = gloo_net::http::Request::get(&url).send().await.ok()?;
                    if !response.ok() {
                        return None;
                    }
                    response.json::<crate::model::AccuracyResult>().await.ok()
                }
                .await;
                if scoreboard_generation.try_get_untracked() != Some(request) {
                    return;
                }
                match result {
                    Some(value) => scoreboard.set(value),
                    None => scoreboard_error.set(true),
                }
                scoreboard_loaded.set(true);
            });
        });
        // The newest days are in the page, unless it shows one month or date.
        let mut newest = brought
            .as_ref()
            .filter(|_| !ask.get_untracked().whole())
            .map(|b| b.window.clone());
        Effect::new(move |_| {
            let d = days.get();
            let newest = newest.take();
            let request = window_generation.get_untracked() + 1;
            window_generation.set(request);
            loaded.set(false);
            window_error.set(false);
            leptos::task::spawn_local(async move {
                let result = fetch_window(d, newest).await;
                if window_generation.try_get_untracked() != Some(request) {
                    return;
                }
                match result {
                    Some(value) => window.set(value),
                    None => window_error.set(true),
                }
                loaded.set(true);
            });
        });
        let mut brought = brought;
        Effect::new(move |_| {
            let fetch_days = reach();
            let brought = brought.take();
            let request = runlog_generation.get_untracked() + 1;
            runlog_generation.set(request);
            if let Some(brought) = brought {
                // On the page already. Older days join it in place, so
                // whatever is open or has the focus stays as it is.
                let Some(days_in_all) = brought.days_in_all else {
                    return;
                };
                leptos::task::spawn_local(async move {
                    let result = fetch_window(fetch_days, Some(brought.window)).await;
                    if runlog_generation.try_get_untracked() != Some(request) {
                        return;
                    }
                    match result {
                        Some(value) => {
                            runlog_window.set(value);
                            rest.set(pages::Rest::Here);
                        }
                        None => rest.set(pages::Rest::Missing(days_in_all)),
                    }
                });
                return;
            }
            runlog_loaded.set(false);
            runlog_error.set(false);
            rest.set(pages::Rest::Here);
            leptos::task::spawn_local(async move {
                let result = fetch_window(fetch_days, None).await;
                if runlog_generation.try_get_untracked() != Some(request) {
                    return;
                }
                match result {
                    Some(value) => runlog_window.set(value),
                    None => runlog_error.set(true),
                }
                runlog_loaded.set(true);
            });
        });
        Effect::new(move |_| {
            month_opts.set(month_options(&tz.get()));
        });
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = (window, runlog_window, scoreboard, scoreboard_loaded, tz);

    // Nothing was ever recorded. Zeros and an empty calendar would read as a
    // result, so the page says what will appear here instead (HistoryNothing).
    // A month or a date cannot tell: its rows may have come alone.
    let nothing_yet = Memo::new(move |_| {
        let ask = ask.get();
        runlog_loaded.get()
            && !runlog_error.get()
            && ask.days == 0
            && !ask.whole()
            && runlog_window
                .with(|w| w.runs.is_empty() && w.daily.iter().all(|d| d.zones.is_empty()))
    });

    view! {
        <div class="hist-page" class:hist-page--empty=move || nothing_yet.get()>
            <PageHead title="History">
                <div class="hist-page__tools">
                    <Button variant="ghost" icon="print" on_click=Callback::new(move |_| print_page(printing))>"Print"</Button>
                    // Portable export of the range chosen below. The
                    // attachment header makes it a download.
                    {move || view! {
                        <Button
                            variant="ghost"
                            icon="download"
                            href=crate::base::url(&export_path(reach()))
                        >
                            "Download CSV"
                        </Button>
                    }}
                </div>
            </PageHead>

            <Show when=move || nothing_yet.get()><HistoryNothing/></Show>

            // The log and the insights: side by side where a line stays short
            // enough to read, one after the other everywhere else.
            <div class="hist-columns">
            <div class="hist-log">
            <ViewSwitch
                shown=Signal::derive(move || String::from(if daily_view.get() { "daily" } else { "runs" }))
                options=vec![("daily", "Daily log"), ("runs", "Run log")]
                aria_label="History view"
                go=Callback::new(move |view: String| set_daily_view.run(view == "daily"))
            />

            // Run log: the precise record, one row per run or skip. Its own
            // range chips (default 7 days) so a long memory doesn't shove
            // the rest of the page below the fold.
            <section class="hist-panel">
                <div class="hist-panel__head-row">
                    <div>
                        <h2 class="hist-panel__title">{move || if daily_view.get() { "Daily log" } else { "Run log" }}</h2>
                        <p class="hist-panel__sub">{move || if daily_view.get() { "What watered, what was skipped, and why." } else { "Every run and every skip." }}</p>
                    </div>
                    // A month chosen below stands in for the range, so none is marked.
                    <ViewSwitch
                        shown=Signal::derive(move || match runlog_month.get() {
                            Some(_) => String::new(),
                            None => runlog_days.get().to_string(),
                        })
                        options=vec![("7", "7 days"), ("30", "30 days"), ("90", "90 days"), ("0", "All")]
                        aria_label="Run log range"
                        go=Callback::new(move |days: String| set_runlog_days.run(days.parse().unwrap_or(0)))
                    />
                </div>
                <div class="runlog-tools">
                    <input
                        type="search"
                        class="runlog-tools__search"
                        placeholder="Search zone or reason"
                        aria-label="Search run log"
                        prop:value=move || runlog_query.get()
                        on:input=move |ev| runlog_query.set(event_target_value(&ev))
                    />
                    <select
                        class="runlog-tools__month"
                        aria-label="Jump to a month"
                        on:change=move |ev| {
                            let v = event_target_value(&ev);
                            let ym = v.split_once('-').and_then(|(a, b)| Some((a.parse::<i32>().ok()?, b.parse::<u32>().ok()?)));
                            set_runlog_month.run(ym);
                        }
                    >
                        <option value="recent" disabled hidden selected=move || runlog_month.get().is_none() && runlog_days.get() != 0>"Recent range"</option>
                        <option value="" selected=move || runlog_month.get().is_none() && runlog_days.get() == 0>"All months"</option>
                        {move || month_opts.get().into_iter().map(|(y, m, label)| view! {
                            <option value=format!("{y}-{m:02}") selected=move || runlog_month.get() == Some((y, m))>{label}</option>
                        }).collect_view()}
                    </select>
                </div>
                {move || search_param(&search.get(), "date").map(|date| view! {
                    <p class="hist-panel__sub">{format!("Sessions for {date} · ")}
                        <a href=crate::base::url("/history")>"Show all dates"</a>
                    </p>
                })}
                {move || {
                    if daily_view.get() {
                        return view! { <daily::DailyLog window=runlog_window loaded=runlog_loaded error=runlog_error rest tz month=runlog_month query=runlog_query place=log_place printing/> }.into_any();
                    }
                    if !runlog_loaded.get() {
                        return view! { <crate::components::ui::SkeletonRows count=4/> }.into_any();
                    }
                    if runlog_error.get() {
                        return view! { <p role="alert">"Run records could not be loaded. Change the range or reload to try again."</p> }.into_any();
                    }
                    let ask = ask.get();
                    let whole = ask.whole();
                    let q = runlog_query.get().trim().to_lowercase();
                    if let Some(waiting) = pages::waits_for_the_rest(&q, rest) {
                        return waiting;
                    }
                    let searching = !q.is_empty();
                    let p = prefs.get();
                    let tzs = tz.get();
                    let zone = tzs.clone();
                    // Not a reader of the window: it changes with `loaded`, or
                    // with `rest`, which the memo follows.
                    let days = Memo::new(move |_| {
                        let drawable = rest.get().drawable();
                        let mut days = runlog_window.with_untracked(|w| {
                            run_log(&w.runs, &ask, &q, &zone, crate::timefmt::now_epoch(), p)
                        });
                        days.truncate(drawable);
                        days
                    });
                    if days.with_untracked(Vec::is_empty) {
                        if searching {
                            return view! {
                                <p class="empty-note">"No runs or skips match that search in this range."</p>
                            }.into_any();
                        }
                        return view! {
                            <p class="empty-note">"Nothing recorded in this range yet. Choose a longer range above, or wait for the next run or skip."</p>
                        }.into_any();
                    }
                    let here = Signal::derive(move || days.with(Vec::len));
                    let day: pages::DrawDay = std::sync::Arc::new(move |i| {
                        days.with_untracked(|days| match days.get(i) {
                            Some((rep_epoch, rows)) => render_run_day(*rep_epoch, rows, &tzs, p),
                            None => ().into_any(),
                        })
                    });
                    view! { <pages::LogPages here rest day class="runlog-days" whole log=log_place.get_untracked() printing/> }.into_any()
                }}
                <p class="hist-panel__hint">
                    "Manage stored records in " <a href="/settings?section=history">"History retention"</a>"."
                </p>
            </section>
            </div>

            <div class="hist-insights">
            <div class="hist-insights-heading">
                <div><h2 class="hist-panel__title">"How it adds up"</h2>
                <p class="hist-panel__sub">{move || format!("The past {} days", days.get())}</p></div>
                <ViewSwitch
                    shown=Signal::derive(move || days.get().to_string())
                    options=vec![("30", "30 days"), ("90", "90 days"), ("365", "1 year")]
                    aria_label="Period"
                    go=Callback::new(move |d: String| set_days.run(d.parse().unwrap_or(30)))
                />
            </div>

            <Show when=move || !window_error.get() fallback=|| view! {
                <p role="alert" class="hist-panel">"These numbers could not be loaded. Choose another period or reload the page."</p>
            }>
            // What the period adds up to; dashes hold the lines until it is read.
            {move || {
                let [time, sessions, skipped, average] = if loaded.get() {
                    period_totals(&window.get(), days.get(), &tz.get())
                } else {
                    std::array::from_fn(|_| "-".to_string())
                };
                view! {
                    <div class="facts-room">
                        <dl class="facts facts--columns hist-kpis">
                            <Fact label="Watering time" value=time/>
                            <Fact label="Watering sessions" value=sessions/>
                            <Fact label="Times a zone was skipped" value=skipped/>
                            <Fact label="Average a day" value=average/>
                        </dl>
                    </div>
                }
            }}

            // Daily watered-minutes line chart.
            <section class="hist-panel">
                <h2 class="hist-panel__title">"Watered minutes per day"</h2>
                {move || {
                    if !loaded.get() {
                        return view! { <crate::components::ui::Skeleton variant="chart"/> }.into_any();
                    }
                    let w = window.get();
                    let b = day_buckets(&w.runs, days.get(), None, &tz.get());
                    if b.iter().all(|m| *m <= 0.0) {
                        return view! {
                            <p class="empty-note">"No watering recorded in this period yet."</p>
                        }
                        .into_any();
                    }
                    let pts: Vec<(f64, f64)> = b.iter().enumerate().map(|(i, m)| (i as f64, *m)).collect();
                    // Index i is "i days ago" (day_buckets orientation). Label each
                    // from an epoch rendered "Jun 28"-style in the DEPLOYMENT TZ.
                    let now_epoch = crate::timefmt::now_epoch();
                    let tzs = tz.get();
                    let n = b.len();
                    let labels: Vec<String> = (0..n)
                        .map(|i| {
                            // Buckets run oldest -> newest; label to match.
                            let epoch = now_epoch - ((n - 1 - i) as i64) * 86_400;
                            format_md(epoch, &tzs)
                        })
                        .collect();
                    let series = vec![Series::new("Watered (min)", "var(--chart-water)", pts)];
                    view! { <LineChart series height=200 y_unit=" min".to_string() x_labels=labels/> }.into_any()
                }}
            </section>

            <section class="hist-panel">
                <h2 class="hist-panel__title">"Watering calendar"</h2>
                <p class="hist-panel__hint">"Each square is a day. The deeper the blue, the longer it watered."</p>
                {move || {
                    // Gate on `loaded` like the KPI + line-chart sections. cal_weeks
                    // derives its grid structure (leading blanks + whole-week row
                    // count) from today's date, and the snapshot that carries the
                    // deployment timezone arrives after hydration: if SSR and the
                    // browser's first frame disagreed on the date across a week
                    // boundary they would emit a different number of <div>
                    // children and the tachys hydration walker would panic
                    // (=abort, dead app). Keeping both first frames on the
                    // skeleton makes them structurally identical; cal_weeks only
                    // runs post-load on the client.
                    if !loaded.get() {
                        return view! { <crate::components::ui::Skeleton variant="chart"/> }.into_any();
                    }
                    let w = window.get();
                    let b = day_buckets(&w.runs, days.get(), None, &tz.get());
                    let max = b.iter().cloned().fold(0.0f64, f64::max).max(1.0);
                    cal_weeks(&b, max, &tz.get()).into_any()
                }}
            </section>

            // Why it skipped, the headline "story" of the period.
            <section class="hist-panel">
                <h2 class="hist-panel__title">"Why watering was skipped"</h2>
                <p class="hist-panel__hint">"The reason that counted, for each zone and day."</p>
                {move || {
                    if !loaded.get() {
                        return view! { <crate::components::ui::SkeletonRows count=3/> }.into_any();
                    }
                    let bd = skip_breakdown(&window.get().runs, &tz.get());
                    let total: usize = bd.iter().map(|(_, c, _)| *c).sum();
                    if total == 0 {
                        return view! { <p class="empty-note">"No skipped watering recorded in this period."</p> }.into_any();
                    }
                    view! {
                        <div class="hist-breakdown">
                            {bd.into_iter().map(|(label, count, color)| {
                                let pct = (count as f64 / total as f64 * 100.0).round() as i32;
                                view! {
                                    <div class="hist-bar">
                                        <span class="hist-bar__label">{label}</span>
                                        <span class="hist-bar__track">
                                            <span class="hist-bar__fill" style=format!("width:{pct}%; background:{color}")></span>
                                        </span>
                                        <span class="hist-bar__val">{count}" ("{pct}"%)"</span>
                                    </div>
                                }
                            }).collect_view()}
                        </div>
                    }.into_any()
                }}
            </section>

            // Per-zone breakdown.
            <section class="hist-panel">
                <h2 class="hist-panel__title">"By zone"</h2>
                {move || {
                    if !loaded.get() {
                        return view! { <crate::components::ui::SkeletonRows count=3/> }.into_any();
                    }
                    let w = window.get();
                    let d = days.get();
                    let mut zones: Vec<String> = w.runs.iter().map(|r| r.zone.clone()).collect();
                    zones.sort();
                    zones.dedup();
                    if zones.is_empty() {
                        return view! { <p class="empty-note">"No runs recorded in this period yet."</p> }.into_any();
                    }
                    zones.into_iter().map(|z| {
                        let b = day_buckets(&w.runs, d, Some(&z), &tz.get());
                        let total: f64 = b.iter().sum();
                        view! {
                            <div class="hist-zone-row">
                                <span class="hist-zone-row__name">{z.replace('_', " ")}</span>
                                <span class="hist-zone-row__spark"><Sparkline points=b accent="var(--chart-water)".to_string() height=34/></span>
                                <span class="hist-zone-row__total">{format!("{:.0} min", total)}</span>
                            </div>
                        }
                    }).collect_view().into_any()
                }}
            </section>
            </Show>
            <crate::components::ui::Disclosure label="Was the rain forecast right?" class="hist-forecast-review">
                <crate::components::zones::tuning::RainDecisionSummary/>
                <p class="hist-panel__hint">"For each finished day, the forecast rain beside the rain that fell."</p>
                {move || {
                    if !scoreboard_loaded.get() {
                        return view! { <crate::components::ui::Skeleton variant="chart"/> }.into_any();
                    }
                    if scoreboard_error.get() {
                        return view! { <p role="alert">"The forecasts could not be loaded. Choose another period or reload the page."</p> }.into_any();
                    }
                    let sb = scoreboard.get();
                    let (scored, matched) = (sb.scored, sb.matched);
                    if scored == 0 {
                        return view! {
                            <p class="empty-note">
                                "No rain forecast to compare in this period yet. The next one "
                                "that names rain, or rain on a watering day, appears here."
                            </p>
                        }
                        .into_any();
                    }
                    let pct = (matched as f64 / scored as f64 * 100.0).round() as u32;
                    let rain_days: Vec<_> =
                        sb.days.into_iter().filter(|d| d.correct.is_some()).collect();
                    let p = prefs.get();
                    view! {
                        <p>"The forecast was right on "{matched}" of "{scored}" days ("{pct}"%)."</p>
                        <ul class="scoreboard__list">
                            {rain_days.into_iter().map(|d| {
                                let ok = d.correct.unwrap_or(false);
                                let mark_cls = if ok { "scoreboard__mark is-ok" } else { "scoreboard__mark is-miss" };
                                let pred = d.predicted_in.map(|v| fmt_rain_amount(v, p)).unwrap_or_else(|| "-".into());
                                let obs = d.observed_in.map(|v| fmt_rain_amount(v, p)).unwrap_or_else(|| "-".into());
                                view! {
                                    <li class="scoreboard__row">
                                        <span class=mark_cls>{if ok { "✓" } else { "✗" }}</span>
                                        <span class="scoreboard__date">{d.date}</span>
                                        <span class="scoreboard__assess">{Text::of(&d.assessment, &d.assessment_text).show(p)}</span>
                                        <span class="scoreboard__rain">"forecast "{pred}", measured "{obs}</span>
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                    }
                    .into_any()
                }}
            </crate::components::ui::Disclosure>
            </div>
            </div>
        </div>
    }
}

/// Watering time, sessions, skipped zone mornings and minutes a day.
fn period_totals(w: &HistoryWindow, days: i64, tz: &str) -> [String; 4] {
    // Union-clustered watering evidence (the shared rollup rule): totals agree
    // with the water balance's applied credit, and sessions count irrigation
    // events, not the duplicate rows a manual run persists.
    let minutes: f64 = crate::history::rollup::watering_intervals_per_zone(&w.runs)
        .values()
        .flatten()
        .map(|e| e.valve_open_s as f64 / 60.0)
        .sum();
    let sessions: usize = crate::history::rollup::watering_sessions_per_zone(&w.runs)
        .values()
        .map(|v| v.len())
        .sum();
    // Skip *days* (from the decision feed), not run records: runs are only
    // actual waterings, so that count is always ~0.
    let skipped: usize = skip_breakdown(&w.runs, tz).iter().map(|(_, c, _)| c).sum();
    let daily = day_buckets(&w.runs, days, None, tz);
    let average = daily.iter().sum::<f64>() / daily.len().max(1) as f64;
    [
        format!("{} min", fmt_min(minutes)),
        sessions.to_string(),
        skipped.to_string(),
        format!("{} min", fmt_min(average)),
    ]
}

#[cfg(test)]
mod started_by_tests {
    #[test]
    fn zones_skipped_together_share_a_line() {
        let skip = |zone: &str, at: i64, reason: &str| {
            vec![super::RunRecord {
                zone: zone.into(),
                start_epoch: at,
                skip_reason: (!reason.is_empty()).then(|| reason.into()),
                ..Default::default()
            }]
        };
        let lines = super::skipped_together(vec![
            skip("front", 600, "Rain"),
            skip("back", 610, "Rain"),
            skip("side", 610, "Wind"),
            skip("beds", 700, "Wind"),
            skip("drip", 700, ""),
            skip("pots", 700, ""),
        ]);
        let sizes: Vec<usize> = lines.iter().map(Vec::len).collect();
        assert_eq!(sizes, [2, 1, 1, 1, 1]);
    }

    #[test]
    fn a_run_says_who_started_it_in_words() {
        use super::started_by;
        assert_eq!(started_by("manual"), Some("started by hand"));
        assert_eq!(started_by("manual:garden"), Some("your schedule"));
        assert_eq!(started_by("dry_run:garden"), Some("simulated"));
        // The last one's note names who recorded it and why LocalSky did not.
        for silent in [
            "smart_morning",
            "",
            "unknown",
            "restart",
            "controller_history",
        ] {
            assert_eq!(started_by(silent), None, "{silent}");
        }
    }
}

#[cfg(all(test, feature = "ssr"))]
mod first_page_tests {
    use super::*;
    use crate::history::types::DailyDecision;

    /// 40 nights up to 20 September 2026: two zones that water in turns from
    /// 22:00 to 01:00 UTC, one session each, and a decision at 09:00 UTC.
    fn log() -> HistoryWindow {
        let now = 1_789_862_400;
        let row = |zone: &str, night: i64, start_epoch: i64| RunRecord {
            session_id: Some(format!("night {night}")),
            zone: zone.into(),
            start_epoch,
            duration_s: 600,
            ..Default::default()
        };
        let mut runs = Vec::new();
        let mut daily = Vec::new();
        for night in (1..=40).rev() {
            let ten = now - night * 86_400 + 22 * 3600;
            for turn in 0..6 {
                runs.push(row("lawn", night, ten + turn * 1800));
                runs.push(row("beds", night, ten + turn * 1800 + 900));
            }
            let epoch = ten - 13 * 3600;
            daily.insert(
                0,
                DailyDecision {
                    date_local: day_key_in_tz(epoch, "UTC"),
                    epoch,
                    ..Default::default()
                },
            );
        }
        HistoryWindow {
            from_epoch: 0,
            to_epoch: now,
            runs,
            daily,
        }
    }

    #[test]
    fn the_page_has_the_first_days_and_the_browser_asks_for_the_others() {
        // The sessions cross midnight in the last two.
        for tz in ["America/New_York", "UTC", "Europe/London"] {
            for search in ["", "?view=daily", "?view=daily&log=30", "?log=30"] {
                let ask = LogAsk::of(search);
                let mut all = log();
                if ask.days > 0 {
                    all.from_epoch = all.to_epoch - ask.days * 86_400;
                    all.runs.retain(|r| r.start_epoch >= all.from_epoch);
                    all.daily.retain(|d| d.epoch >= all.from_epoch);
                }
                let days = epochs_by_day(&all, &ask, tz);
                let page = LogRows::first_of(all.clone(), &ask, tz.into());
                assert_eq!(page.days_in_all, Some(days.len()), "{tz} {search}");
                let here = epochs_by_day(&page.window, &ask, tz);
                assert_eq!(here[..pages::PAGE], days[..pages::PAGE], "{tz} {search}");
                assert!(here.len() <= pages::PAGE + 1, "{tz} {search}: no more");

                // What `/history?before=` leaves out is what the page has.
                let mut older = all.clone();
                let from = page.window.from_epoch;
                older.runs.retain(|r| r.start_epoch < from);
                older.daily.retain(|d| d.epoch < from);
                let whole = joined(older, page.window);
                assert_eq!(whole.runs, all.runs, "{tz} {search}");
                assert_eq!(epochs_by_day(&whole, &ask, tz), days, "{tz} {search}");
            }
        }
    }

    #[test]
    fn a_month_or_a_date_comes_whole_and_alone() {
        for search in [
            "?month=2026-9",
            "?view=daily&month=2026-9",
            "?date=2026-09-10",
        ] {
            let ask = LogAsk::of(search);
            let all = log();
            let days = epochs_by_day(&all, &ask, "UTC");
            assert!(!days.is_empty());
            let page = LogRows::first_of(all, &ask, "UTC".into());
            assert_eq!(page.days_in_all, None, "{search}");
            assert_eq!(epochs_by_day(&page.window, &ask, "UTC"), days, "{search}");
            let (first, last) = (page.window.runs.first(), page.window.runs.last());
            for run in [first, last].into_iter().flatten() {
                let day = day_key_in_tz(run.start_epoch, "UTC");
                assert!(day.starts_with(if ask.month.is_some() {
                    "2026-09"
                } else {
                    "2026-09-10"
                }));
            }
        }
        // Nothing recorded then is an answer too.
        let none = LogRows::first_of(log(), &LogAsk::of("?date=2020-01-01"), "UTC".into());
        assert!(none.window.runs.is_empty() && none.days_in_all.is_none());
    }

    #[test]
    fn a_short_log_is_all_there() {
        let mut few = log();
        few.runs
            .retain(|r| r.start_epoch > few.to_epoch - 5 * 86_400);
        few.daily.clear();
        let runs = few.runs.len();
        let page = LogRows::first_of(few, &LogAsk::of(""), "UTC".into());
        assert_eq!(page.days_in_all, None);
        assert_eq!((page.window.runs.len(), page.window.from_epoch), (runs, 0));
    }
}

#[cfg(all(test, feature = "ssr"))]
mod tz_bucket_tests {
    use super::*;

    #[test]
    fn recorded_holds_count_zones_and_later_automatic_watering_resolves_a_hold() {
        let row = RunRecord {
            zone: "front".into(),
            start_epoch: 1_788_624_000,
            source: "smart_morning".into(),
            status: "skipped".into(),
            skip_reason: Some("Rain expected within 4h".into()),
            ..Default::default()
        };
        let mut rows = vec![row.clone(), row.clone()];
        rows.push(RunRecord {
            zone: "back".into(),
            ..row.clone()
        });
        rows.push(RunRecord {
            source: "manual".into(),
            zone: "bed".into(),
            ..row
        });
        assert_eq!(skip_breakdown(&rows, "Pacific/Auckland")[0].1, 2);
        rows.push(RunRecord {
            zone: "front".into(),
            start_epoch: 1_788_624_060,
            duration_s: 60,
            source: "smart_morning".into(),
            status: "completed".into(),
            ..Default::default()
        });
        assert_eq!(skip_breakdown(&rows, "Pacific/Auckland")[0].1, 1);
    }

    /// A run at 04:00 local in Auckland lands in today's bucket on the chart
    /// and under today's key in the run log, whatever zone the test runs in.
    /// Bucketing from the render clock's midnight put it in yesterday on a
    /// UTC server and in tomorrow on a browser west of the date line.
    #[test]
    fn auckland_chart_and_run_log_agree_on_the_day() {
        let tz = "Pacific/Auckland";
        // 6 September 2026, 04:00 NZST (UTC+12) = 5 September 16:00 UTC.
        let run_start = 1_788_624_000;
        // Looked at the same day at 10:00 NZST.
        let now = run_start + 6 * 3600;
        let runs = vec![RunRecord {
            zone: "front".into(),
            start_epoch: run_start,
            duration_s: 600,
            skip_reason: None,
            source: "manual".into(),
            status: "completed".into(),
            ..Default::default()
        }];
        let b = day_buckets_at(&runs, 7, None, tz, now);
        assert!(
            b[6] > 9.9 && b[6] < 10.1,
            "today's bucket holds the run: {b:?}"
        );
        assert!(b[..6].iter().all(|m| *m == 0.0), "{b:?}");
        let log = run_log_days(&runs, tz);
        assert_eq!(log.len(), 1);
        assert_eq!(
            crate::timefmt::day_key_in_tz(log[0].0, tz),
            crate::timefmt::day_key_in_tz(now, tz),
            "the run log keys the run under today"
        );
        assert_eq!(crate::timefmt::day_key_in_tz(now, tz), "2026-09-06");
    }
    #[test]
    fn physical_intervals_split_at_real_midnight_without_duplicating_observations() {
        use chrono::TimeZone;
        for (tz, year, month, day, expected_hours) in [
            ("America/New_York", 2026, 3, 8, 23),
            ("America/New_York", 2026, 11, 1, 25),
            ("Asia/Kathmandu", 2026, 9, 12, 24),
            ("America/Santiago", 2026, 9, 6, 23),
        ] {
            let zone: chrono_tz::Tz = tz.parse().unwrap();
            let date = chrono::NaiveDate::from_ymd_opt(year, month, day).unwrap();
            // Noon is valid even on Santiago's missing-midnight transition.
            let noon = zone
                .from_local_datetime(&date.and_hms_opt(12, 0, 0).unwrap())
                .single()
                .unwrap()
                .timestamp();
            let next_noon = zone
                .from_local_datetime(&date.succ_opt().unwrap().and_hms_opt(12, 0, 0).unwrap())
                .single()
                .unwrap()
                .timestamp();
            let begin = crate::timefmt::split_local_days(noon - 36 * 3600, noon, tz)
                .last()
                .unwrap()
                .0;
            let end = crate::timefmt::split_local_days(noon, next_noon, tz)[0].1;
            assert_eq!(end - begin, expected_hours * 3600, "{tz}");
            let row = RunRecord {
                session_id: Some("overnight".into()),
                zone: "front".into(),
                start_epoch: begin - 600,
                duration_s: end - begin + 1200,
                source: "manual".into(),
                status: "completed".into(),
                ..Default::default()
            };
            let mut observed = row.clone();
            observed.source = "ha_refresher".into();
            let runs = [row, observed];
            assert_eq!(
                day_buckets_at(&runs, 3, None, tz, next_noon),
                vec![10.0, expected_hours as f64 * 60.0, 10.0],
                "{tz}"
            );
            assert_eq!(run_log_days(&runs, tz).len(), 1);
        }
    }

    #[test]
    fn the_csv_covers_the_range_the_run_log_shows() {
        let now = 1_781_524_800; // 15 June 2026, 12:00 UTC
        let path = |log, month| export_path(runlog_reach(log, month, "Australia/Sydney", now));
        let days = |n: u32| format!("/api/v1/irrigation/export?format=csv&days={n}");
        for log in [7, 30, 90] {
            assert_eq!(path(i64::from(log), None), days(log));
        }
        // All, and a month from before the route's reach, ask for the most.
        assert_eq!(path(0, None), days(EXPORT_MAX_DAYS));
        assert_eq!(path(0, Some((2012, 1))), days(EXPORT_MAX_DAYS));
        // May began 45 days ago: the file starts on or before its first day.
        assert_eq!(path(0, Some((2026, 5))), days(47));
    }

    #[test]
    fn session_log_does_not_split_a_job_at_midnight_or_count_cycles_as_jobs() {
        let start = 1_749_945_600 + 23 * 3600;
        let row = |session: &str, epoch| RunRecord {
            session_id: Some(session.into()),
            zone: "orchard".into(),
            start_epoch: epoch,
            duration_s: 600,
            source: "manual".into(),
            status: "completed".into(),
            ..Default::default()
        };
        let runs = vec![
            row("a", start),
            row("b", start + 1200),
            row("a", start + 7200),
        ];
        let days = run_log_days(&runs, "UTC");
        assert_eq!(days.len(), 1);
        assert_eq!(days[0].1.len(), 3);
        assert_eq!(
            crate::history::rollup::watering_sessions_per_zone(&runs)["orchard"].len(),
            2
        );
        assert_eq!(
            crate::history::rollup::watering_intervals_per_zone(&runs)["orchard"].len(),
            3
        );
        let per_day = day_buckets_at(&runs, 2, None, "UTC", start + 10800);
        assert_eq!(per_day, vec![20.0, 10.0]);
    }
}
