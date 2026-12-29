// UV / Illuminance / Solar radiation row. UV uses the WHO 0 to 11+ scale
// with its standard color steps (green/yellow/orange/red/purple).

use crate::components::ui::StatTile;
use crate::components::units_fmt::{fmt_reading, meter_pct};
use crate::tempest::state::Snapshot;
use leptos::prelude::*;

#[component]
pub fn SolarPanel(snap: ReadSignal<Snapshot>) -> impl IntoView {
    let uv_class = move || {
        let uv = snap.get().uv_index;
        match uv {
            x if x < 3.0 => "uv-low",
            x if x < 6.0 => "uv-moderate",
            x if x < 8.0 => "uv-high",
            x if x < 11.0 => "uv-very-high",
            x if x.is_finite() => "uv-extreme",
            _ => "",
        }
    };
    let uv_label = move || {
        let uv = snap.get().uv_index;
        match uv {
            x if x < 3.0 => "Low",
            x if x < 6.0 => "Moderate",
            x if x < 8.0 => "High",
            x if x < 11.0 => "Very high",
            x if x.is_finite() => "Extreme",
            _ => "Not reported",
        }
    };
    let uv_pct = move || meter_pct(snap.get().uv_index, 11.0);
    // Only a station's light sensor reads lux; a weather service gives UV and
    // solar radiation.
    let has_station = move || snap.with(Snapshot::has_station);

    view! {
        <section class="panel solar">
            <h2 class="panel-title">"Sun"</h2>
            <div class="solar-row">
                <div class={move || format!("uv-block {}", uv_class())}>
                    <div class="uv-number">{move || fmt_reading(snap.get().uv_index, 1, "")}</div>
                    <div class="uv-label">{uv_label}</div>
                    <div class="uv-bar">
                        <div class="uv-bar-fill" style=move || format!("width: {:.1}%;", uv_pct())></div>
                    </div>
                </div>
                <div class="panel-substats">
                    <StatTile label="Sunlight" value=Signal::derive(move || fmt_reading(snap.get().solar_w_m2, 0, " W/m²"))/>
                    <Show when=has_station>
                        <StatTile label="Brightness" value=Signal::derive(move || format_lux(snap.get().illuminance_lx))/>
                    </Show>
                </div>
            </div>
        </section>
    }
}

fn format_lux(lx: f64) -> String {
    if lx >= 1000.0 {
        format!("{:.1} klx", lx / 1000.0)
    } else {
        fmt_reading(lx, 0, " lx")
    }
}
