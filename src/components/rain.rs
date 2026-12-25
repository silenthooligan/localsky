// Rain panel: instantaneous rate, today accumulation, precip-type tag.

use crate::components::units_fmt::{fmt_rain_amount, fmt_rain_rate, meter_pct, use_unit_prefs};
use crate::tempest::state::Snapshot;
use leptos::prelude::*;

#[component]
pub fn RainPanel(snap: ReadSignal<Snapshot>) -> impl IntoView {
    let prefs = use_unit_prefs();
    // Only a station counts rain by the minute.
    let has_station = move || snap.with(Snapshot::has_station);
    let kind = move || match snap.get().precip_type {
        1 => "rain",
        2 => "hail",
        _ => "none",
    };
    // Cap the visual gauge at 1 in/hr, heavier than that pegs the meter.
    // Threshold math stays in inches (the stored/internal unit).
    let pct = move || meter_pct(snap.get().rain_intensity_in_hr, 1.0);

    view! {
        <section class="panel rain">
            <h2 class="panel-title">"Rain"</h2>
            <div class={move || format!("rain-pill kind-{}", kind())}>{kind}</div>
            <div class="rain-rate">
                <div class="big-number">
                    {move || fmt_rain_rate(snap.get().rain_intensity_in_hr, prefs.get())}
                </div>
                <div class="rain-meter">
                    <div class="rain-meter-fill"
                        style=move || format!("width: {:.1}%;", pct())></div>
                </div>
            </div>
            <div class="rain-stats">
                <div class="kv">
                    <span class="k">"today"</span>
                    <span class="v">
                        {move || fmt_rain_amount(snap.get().rain_in_today, prefs.get())}
                    </span>
                </div>
                <Show when=has_station>
                    <div class="kv">
                        <span class="k">"last min"</span>
                        <span class="v">
                            {move || fmt_rain_amount(snap.get().rain_in_last_min, prefs.get())}
                        </span>
                    </div>
                </Show>
            </div>
        </section>
    }
}
