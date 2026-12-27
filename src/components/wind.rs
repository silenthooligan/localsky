// Wind compass + speed gauges. The compass is an inline SVG with a
// rotating two-tone needle driven by `rapid_wind_dir`; CSS handles
// the smooth transition so the needle visibly drifts when the
// selected report updates. Beneath it sit lull / avg / gust as
// horizontal bars scaled to the reported peak or 30 mph so a calm day
// still has scale.
//
// The compass is theme-aware: the disc gradient, ticks, cardinal
// labels, needle, and hub all read from CSS custom properties so the
// face inverts cleanly in light mode without losing depth.

use crate::components::units_fmt::{fmt_wind, use_unit_prefs, UnitPrefs, UNKNOWN};
use crate::tempest::state::Snapshot;
use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;

#[component]
pub fn WindPanel(
    snap: ReadSignal<Snapshot>,
    irrigation: ReadSignal<crate::model::IrrigationSnapshot>,
) -> impl IntoView {
    let prefs = use_unit_prefs();
    let evidence = Memo::new(move |_| {
        irrigation
            .get()
            .current_weather
            .as_ref()
            .and_then(|samples| samples.get("wind_mph"))
            .cloned()
    });
    let live_station = move || snap.with(|s| s.has_live_station);
    // What only a station measures is drawn for a home that has one.
    let has_station = move || snap.with(Snapshot::has_station);
    let waiting = move || snap.with(|s| s.station_configured == Some(true) && !s.has_live_station);
    // Each reading comes with its evidence, refreshed every few seconds beside
    // the watering decision. A reading past its age is not shown. Where there is
    // no evidence, a station's gap is a gap (older snapshots have none at all),
    // and a weather service's wind is the one the card above shows: null until
    // somebody reports it.
    let value = move |field: &str, reading: f64| {
        irrigation.with(|snapshot| {
            let samples = snapshot.current_weather.as_ref();
            if let Some(sample) = samples.and_then(|samples| samples.get(field)) {
                return (sample.observed_epoch > 0
                    && sample.observed_epoch <= snapshot.last_refresh_epoch
                    && snapshot.last_refresh_epoch - sample.observed_epoch <= sample.max_age_s)
                    .then_some(sample.value);
            }
            let shown = if live_station() {
                samples.is_none() && snapshot.last_refresh_epoch > 0
            } else {
                reading.is_finite()
            };
            shown.then_some(reading)
        })
    };
    let dir = move || {
        let s = snap.get();
        if live_station() && irrigation.with(|i| i.current_weather.is_none()) {
            return irrigation.with(|i| i.last_refresh_epoch > 0).then_some(
                if s.rapid_wind_mph > 0.0 || s.last_packet_epoch == 0 {
                    s.rapid_wind_dir
                } else {
                    s.wind_dir_deg
                },
            );
        }
        value("rapid_wind_bearing_deg", s.rapid_wind_dir)
            .or_else(|| value("wind_bearing_deg", s.wind_dir_deg))
    };
    let cardinal = move || dir().map(cardinal_for).unwrap_or(UNKNOWN);
    let scale = move || {
        let s = snap.get();
        s.wind_gust_mph
            .max(s.wind_avg_mph)
            .max(s.rapid_wind_mph)
            .max(30.0)
    };

    // 16-tick rose: every 22.5° gets a tick mark; the four cardinal
    // ticks (N, E, S, W) are longer and read as accents.
    let ticks: Vec<_> = (0..16)
        .map(|i| {
            let is_cardinal = i % 4 == 0;
            let angle_deg = (i as f64) * 22.5;
            let angle_rad = (angle_deg - 90.0).to_radians();
            let (inner_r, outer_r) = if is_cardinal {
                (78.0, 92.0)
            } else {
                (84.0, 92.0)
            };
            let cos = angle_rad.cos();
            let sin = angle_rad.sin();
            let x1 = 100.0 + inner_r * cos;
            let y1 = 100.0 + inner_r * sin;
            let x2 = 100.0 + outer_r * cos;
            let y2 = 100.0 + outer_r * sin;
            let cls = if is_cardinal {
                "compass-tick compass-tick--cardinal"
            } else {
                "compass-tick"
            };
            view! {
                <line
                    x1={format!("{:.2}", x1)}
                    y1={format!("{:.2}", y1)}
                    x2={format!("{:.2}", x2)}
                    y2={format!("{:.2}", y2)}
                    class=cls
                />
            }
            .into_any()
        })
        .collect();

    view! {
        <section class="panel wind">
            <h2 class="panel-title">"Wind"</h2>
            <Show when=has_station>
                <p class="wind-update-note">
                    {move || if waiting() {
                        "Waiting for your station's first report."
                    } else {
                        "Updates automatically as sources report. Station samples and cloud averages can update at different rates."
                    }}
                </p>
            </Show>
            <Show when=move || evidence.get().is_some()>
                <crate::components::ui::Disclosure
                    class="wind-evidence"
                    label=Signal::derive(move || evidence.get().map(|sample| format!("Average: {}", sample.summary_at(irrigation.get().last_refresh_epoch))).unwrap_or_default())
                >
                    <p>{move || evidence.get().map(|sample| sample.selection_reason)}
                        " · "<a href="/settings?section=devices&view=priority">"Change wind sources"</a>
                    </p>
                    {move || [ ("wind_gust_mph", "Gust"), ("wind_lull_mph", "Lull"), ("rapid_wind_mph", "Now"), ("wind_bearing_deg", "Direction"), ("rapid_wind_bearing_deg", "Direction now") ].into_iter().filter_map(|(field, label)| {
                        let snapshot = irrigation.get();
                        snapshot.current_weather.as_ref().and_then(|samples| samples.get(field)).map(|sample| view! { <p>{format!("{label}: {}", sample.summary_at(snapshot.last_refresh_epoch))}</p> })
                    }).collect_view()}
                </crate::components::ui::Disclosure>
            </Show>
            <div class="wind-row">
                <div class="compass" aria-label=move || dir().map(|_| format!("Wind from {}", cardinal())).unwrap_or_else(|| "Wind direction unavailable".into())>
                    <svg viewBox="0 0 200 200" class="compass-svg" aria-hidden="true">
                        <defs>
                            <radialGradient id="compass-disc" cx="50%" cy="35%" r="70%">
                                <stop offset="0%" stop-color="var(--compass-bg-top)"/>
                                <stop offset="100%" stop-color="var(--compass-bg-bot)"/>
                            </radialGradient>
                            <linearGradient id="compass-needle-n" x1="0" y1="0" x2="0" y2="1">
                                <stop offset="0%" stop-color="var(--accent-cool)"/>
                                <stop offset="100%" stop-color="var(--accent)"/>
                            </linearGradient>
                            <linearGradient id="compass-needle-s" x1="0" y1="0" x2="0" y2="1">
                                <stop offset="0%" stop-color="var(--compass-needle-s-top)"/>
                                <stop offset="100%" stop-color="var(--compass-needle-s-bot)"/>
                            </linearGradient>
                            <radialGradient id="compass-hub" cx="35%" cy="30%" r="80%">
                                <stop offset="0%" stop-color="var(--compass-hub-top)"/>
                                <stop offset="100%" stop-color="var(--compass-hub-bot)"/>
                            </radialGradient>
                        </defs>

                        // Disc backdrop with a soft top-down highlight gradient.
                        <circle cx="100" cy="100" r="94" fill="url(#compass-disc)" class="compass-disc"/>
                        <circle cx="100" cy="100" r="94" class="compass-disc-border" fill="none"/>

                        // 16 tick marks (cardinals longer).
                        <g class="compass-ticks">{ticks}</g>

                        // Inner ring for a hint of inset depth.
                        <circle cx="100" cy="100" r="68" class="compass-inner-ring" fill="none"/>

                        // Cardinal labels.
                        <text x="100" y="24" class="compass-mark compass-mark--n">"N"</text>
                        <text x="178" y="102" class="compass-mark">"E"</text>
                        <text x="100" y="180" class="compass-mark">"S"</text>
                        <text x="22"  y="102" class="compass-mark">"W"</text>

                        // Two-tone needle. North half is the brand accent
                        // (this is what the wind is "from"); south half is a
                        // muted ink so it reads as a tail, not an arrow.
                        <g class="compass-needle"
                           style=move || format!("transform: rotate({}deg); visibility: {};", dir().unwrap_or(0.0), if dir().is_some() { "visible" } else { "hidden" })>
                            <polygon
                                class="compass-needle-n"
                                fill="url(#compass-needle-n)"
                                points="100,30 108,96 100,100 92,96"
                            />
                            <polygon
                                class="compass-needle-s"
                                fill="url(#compass-needle-s)"
                                points="100,100 105,158 100,164 95,158"
                            />
                            <circle cx="100" cy="100" r="10" class="compass-hub-rim"/>
                            <circle cx="100" cy="100" r="7" fill="url(#compass-hub)" class="compass-hub"/>
                            <circle cx="100" cy="100" r="2.5" class="compass-hub-jewel"/>
                        </g>
                    </svg>
                    <div class="compass-readout">
                        <div class="compass-card">{cardinal}</div>
                        <div class="compass-deg">{move || dir().map(|d| format!("{d:.0}°")).unwrap_or_else(|| UNKNOWN.into())}</div>
                    </div>
                </div>
                <div class="wind-bars">
                    // Without a station, only what the weather service gives.
                    <Show when=move || has_station() || value("wind_lull_mph", snap.get().wind_lull_mph).is_some()>
                        <WindBar label="low" mph=move || value("wind_lull_mph", snap.get().wind_lull_mph) scale=scale color="cool" prefs=prefs/>
                    </Show>
                    <WindBar label="average"  mph=move || value("wind_mph", snap.get().wind_avg_mph)  scale=scale color="mid" prefs=prefs/>
                    <Show when=move || has_station() || value("wind_gust_mph", snap.get().wind_gust_mph).is_some()>
                        <WindBar label="gust" mph=move || value("wind_gust_mph", snap.get().wind_gust_mph) scale=scale color="hot" prefs=prefs/>
                    </Show>
                    // Show rapid wind only while that field has a usable report.
                    // HA average wind alone does not establish a native now value.
                    <Show when=move || value("rapid_wind_mph", snap.get().rapid_wind_mph).is_some()>
                        <WindBar label="now"  mph=move || value("rapid_wind_mph", snap.get().rapid_wind_mph) scale=scale color="live" prefs=prefs/>
                    </Show>
                </div>
            </div>
            <Show when=has_station>
                <p class="chart-note">"Low, average, gust, and Now share one speed scale. Source details above show where each reading came from and its age."</p>
            </Show>
        </section>
    }
}

#[component]
fn WindBar<F, S>(
    label: &'static str,
    mph: F,
    scale: S,
    color: &'static str,
    prefs: Signal<UnitPrefs>,
) -> impl IntoView
where
    F: Fn() -> Option<f64> + Copy + Send + Sync + 'static,
    S: Fn() -> f64 + Copy + Send + Sync + 'static,
{
    // Proportion math stays in mph (the stored/internal unit); only the
    // readout value+unit converts at the display boundary.
    let pct = move || (mph().unwrap_or(0.0) / scale().max(0.1)) * 100.0;
    view! {
        <div class={format!("wind-bar wind-bar-{}", color)}>
            <span class="wind-bar-label">{label}</span>
            <div class="wind-bar-track">
                <div class="wind-bar-fill" style=move || format!("width: {:.1}%;", pct())></div>
            </div>
            <span class="wind-bar-value">{move || mph().map(|v| fmt_wind(v, prefs.get())).unwrap_or_else(|| UNKNOWN.into())}</span>
        </div>
    }
}

fn cardinal_for(deg: f64) -> &'static str {
    let d = ((deg % 360.0) + 360.0) % 360.0;
    let idx = ((d + 11.25) / 22.5).floor() as usize % 16;
    [
        "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW",
        "NW", "NNW",
    ][idx]
}
