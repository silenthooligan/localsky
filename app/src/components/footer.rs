// Bottom strip, battery + station identity. Battery percent comes from
// the linear voltage map in `Snapshot::battery_pct_from_v`.

use crate::tempest::state::Snapshot;
use leptos::prelude::*;

#[component]
pub fn Footer(snap: ReadSignal<Snapshot>) -> impl IntoView {
    let bat_class = move || {
        let pct = snap.get().battery_pct;
        if pct < 25.0 {
            "bat-bad"
        } else if pct < 60.0 {
            "bat-mid"
        } else {
            "bat-good"
        }
    };
    let name = move || {
        snap.with(|s| match s.source_label.as_str() {
            "" => "-".to_string(),
            label => crate::config::kind_labels::friendly_source_name(label),
        })
    };
    // Only a Tempest reports a serial number.
    let serial = move || {
        snap.with(|s| match s.station_serial.as_str() {
            "" => String::new(),
            serial => format!(" · {serial}"),
        })
    };
    // Only a real physical station has a battery to report. A cloud-only
    // (Open-Meteo) deployment has battery_v == 0 and no serial, so showing
    // "battery 0%, 0.000 V" (red, low-battery class) would be alarming and
    // wrong. Gate the battery span on a voltage somebody measured.
    let has_station_battery = move || snap.get().battery_v > 0.0;
    view! {
        <footer class="site-footer">
            <span class="footer-station">{name}<span class="nerd-only">{serial}</span></span>
            <Show when=has_station_battery>
                <span class={move || format!("footer-battery {}", bat_class())}>
                    {move || format!("Battery {:.0}%", snap.get().battery_pct)}
                    <span class="nerd-only">{move || format!(", {:.3} V", snap.get().battery_v)}</span>
                </span>
            </Show>
        </footer>
    }
}
