// 7-day daily forecast strip. One card per day with weather glyph,
// high/low, rain mm + probability, peak wind, UV index. Today's card
// gets a highlight ring so it's the visual anchor.

use crate::components::forecast::glyph::weather_code_glyph;
use crate::components::units_fmt::{
    fmt_optional_rain_amount, fmt_optional_temp_short, fmt_optional_wind, fmt_rain_rate,
    use_unit_prefs, UnitPrefs,
};
use crate::forecast::snapshot::{DailyEntry, ForecastSnapshot};
use crate::timefmt::{format_md, format_wday_short};
use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

#[component]
pub fn DailyForecast(snap: ReadSignal<ForecastSnapshot>) -> impl IntoView {
    let unit_prefs = use_unit_prefs();
    view! {
        <section class="forecast-daily">
            <header class="forecast-section-head">
                <h2 class="forecast-section-title">"7-day forecast"</h2>
                <span class="forecast-section-meta">
                    {move || {
                        let s = snap.get();
                        let label = if s.source_label.is_empty() { "Forecast".to_string() } else { crate::config::kind_labels::friendly_source_name(&s.source_label) };
                        if s.daily.is_empty() {
                            // Empty: the body panel explains the wait honestly.
                            view! { <span></span> }.into_any()
                        } else if !s.source_reachable {
                            // Data is showing but its provider has gone quiet
                            // (stale re-emit or a rehydrated cache): keep the
                            // unreachable badge over the backup/normal labels.
                            let since = (s.last_refresh_epoch > 0).then(|| {
                                let at = crate::components::connection::since_text(
                                    s.last_refresh_epoch,
                                    &s.timezone,
                                );
                                format!(" since {at}")
                            });
                            view! { <span>{format!("{label} unreachable{}", since.unwrap_or_default())}</span> }.into_any()
                        } else if s.source_is_backup {
                            // Failover honesty: this data is NOT from the
                            // configured primary. Say so, and link to the
                            // Devices hub where per-source status lives.
                            view! {
                                <a class="forecast-source-backup"
                                    href="/settings/devices"
                                    title="The primary forecast source is not answering; a backup provider is serving this forecast. Click for source status.">
                                    {format!("via {label} · backup")}
                                </a>
                            }.into_any()
                        } else {
                            view! { <span>{format!("{label} · {}", s.timezone)}</span> }.into_any()
                        }
                    }}
                </span>
            </header>
            <div class="daily-row" tabindex="0" role="region" aria-label="Daily forecast. Scroll for later days.">
                {move || {
                    let s = snap.get();
                    let prefs = unit_prefs.get();
                    if s.daily.is_empty() {
                        view! { <super::ForecastPending variant="blocks" what="7-day forecast"/> }
                            .into_any()
                    } else {
                        let tz = s.timezone.clone();
                        s.daily.iter().enumerate().take(7).map(|(idx, d)| {
                            view! { <DailyCard entry=d.clone() is_today={idx == 0} prefs tz=tz.clone()/> }.into_any()
                        }).collect::<Vec<_>>().into_any()
                    }
                }}
            </div>
        </section>
    }
}

#[component]
fn DailyCard(entry: DailyEntry, is_today: bool, prefs: UnitPrefs, tz: String) -> impl IntoView {
    let (g, label) = weather_code_glyph(entry.weather_code, true);
    // Weekday + month/day in the DEPLOYMENT timezone, not the viewer's browser
    // TZ, so a traveling viewer sees the deployment's calendar day, not theirs.
    let day_label = if is_today {
        "Today".to_string()
    } else {
        // The marker is an instant inside the day it labels, and `tz` is
        // the deployment zone, so formatting it here yields that day. This
        // is the one legitimate read of the raw stamp: a label, rendered in
        // the frame the label was written in.
        let stamp = entry
            .day_marker
            .provenance_epoch_not_an_instant()
            .unwrap_or(0);
        let d = format_wday_short(stamp, &tz);
        if d.is_empty() {
            "-".to_string()
        } else {
            d
        }
    };
    let date_label = format_md(
        entry
            .day_marker
            .provenance_epoch_not_an_instant()
            .unwrap_or(0),
        &tz,
    );
    let class = if is_today {
        "daily-card daily-card-today"
    } else {
        "daily-card"
    };
    // Rain-character chip from the extended daily variables. Mean intensity
    // (total / wet-hours) splits a soaking day from a burst: the same 0.3in
    // over 8 hours infiltrates, over 40 minutes it partly runs off. Only
    // rendered when the provider reports precipitation_hours (Open-Meteo);
    // advisory context only, the engine still counts the full total.
    let rain_character = entry.precip_sum_in.and_then(|rain| {
        let wet = rain.is_finite() && rain >= 0.1 && entry.precip_hours > 0.0;
        if !wet {
            None
        } else {
            let rate = rain / entry.precip_hours;
            if rate >= 0.35 {
                Some((
                    "burst",
                    format!(
                        "{:.1}h of rain at ~{}: short and heavy, some may run off before soaking in",
                        entry.precip_hours,
                        // Unit-correct rate (in/hr or mm/hr per prefs), not a
                        // hardcoded imperial "in/h" for metric users.
                        fmt_rain_rate(rate, prefs)
                    ),
                ))
            } else if entry.precip_hours >= 6.0 {
                Some((
                    "soaker",
                    format!(
                        "~{:.0}h of steady rain: slow delivery that soaks in well",
                        entry.precip_hours
                    ),
                ))
            } else {
                None
            }
        }
    });

    view! {
        <article class=class>
            <header class="daily-card-head">
                <span class="daily-card-day">{day_label}</span>
                <span class="daily-card-date">{date_label}</span>
            </header>
            <div class="daily-card-glyph" role="img" title=label aria-label=label>
                <crate::components::ui::Icon name=g size=30/>
            </div>
            <div class="daily-card-temps">
                <span class="daily-card-temp-hi">{fmt_optional_temp_short(entry.temp_max_f, prefs)}</span>
                <span class="daily-card-temp-sep">"/"</span>
                <span class="daily-card-temp-lo">{fmt_optional_temp_short(entry.temp_min_f, prefs)}</span>
            </div>
            <div class="daily-card-rain">
                <span class="daily-card-rain-amt">{fmt_optional_rain_amount(entry.precip_sum_in, prefs)}</span>
                // Dash when the provider reported no probability; the old
                // bare 0 rendered a confident "0%".
                <span class="daily-card-rain-pct">
                    {match entry.precip_probability_max {
                        Some(prob) => format!("{prob}%"),
                        None => "-".to_string(),
                    }}
                </span>
            </div>
            {rain_character.map(|(kind, explain)| view! {
                <span class=format!("daily-card-rainchar daily-card-rainchar--{kind}") title=explain.clone() aria-label=explain>
                    {kind}
                </span>
            })}
            <dl class="daily-card-meta">
                <div class="kv">
                    <dt class="k">"wind"</dt>
                    <dd class="v">{fmt_optional_wind(entry.wind_max_mph, prefs)}</dd>
                </div>
                <div class="kv">
                    <dt class="k">"uv"</dt>
                    <dd class="v">{format!("{:.0}", entry.uv_index_max)}</dd>
                </div>
            </dl>
        </article>
    }
}
