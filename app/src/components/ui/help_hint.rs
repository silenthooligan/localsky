// HelpHint. A tiny ? glyph that reveals a 1-2 sentence explanation of
// the dashboard panel it sits next to. Implemented as a native
// <details>/<summary> disclosure widget so it works without JavaScript,
// announces correctly to screen readers, and toggles consistently on
// touch + mouse.
//
// Topics are looked up from a static table; the topic string is part of
// the component API so misspellings show up as a "(no help topic
// configured)" placeholder rather than a silent miss.

use crate::docs::doc_url;
use leptos::prelude::*;

#[component]
pub fn HelpHint(
    /// Topic key from the static lookup table in help_topic. Also used
    /// as the slug for the "Read full doc" link, which `doc_url` resolves
    /// to an app-local, ingress-aware, same-origin /docs/<topic> path
    /// (e.g. topic="verdict-strip" -> /docs/verdict-strip) served from
    /// the docs bundled into the image. The pages are authored; each
    /// topic resolves to a real help_topic body and a real docs page.
    #[prop(into)]
    topic: String,
) -> impl IntoView {
    let body = help_topic(&topic);
    let url = doc_url(&topic);
    view! {
        <details class="help-hint">
            <summary
                class="help-hint__trigger"
                aria-label="Show help for this panel"
            >
                "?"
            </summary>
            <div class="help-hint__body">
                <p class="help-hint__text">{body}</p>
                <a
                    class="help-hint__doc-link"
                    href=url
                    target="_blank"
                    rel="noopener noreferrer"
                >
                    "Read full doc \u{2192}"
                </a>
            </div>
        </details>
    }
}

/// Lookup table for panel help text. Keep entries under ~160 characters
/// so the popover doesn't dominate the panel it explains.
pub fn help_topic(topic: &str) -> &'static str {
    match topic {
        "verdict-strip" =>
            "Forecast-driven view of whether each of the next 7 days will water, skip, or run extended, using the same skip-check that fires every morning.",
        "water-budget" =>
            "How much water this week's rain + irrigation has put down vs. what the lawn is reckoned to have needed. Negative means the lawn ran short.",
        "soil-sensors" =>
            "Live soil-moisture percentages from each zone's probe. Watering is skipped entirely when every zone is at or above its saturation threshold.",
        "first-soil-sensor" =>
            "Three ways to add a soil probe: an Ecowitt gateway on the LAN (native), any MQTT-published probe, or a Home Assistant soil entity. Then bind it to a zone.",
        "forecast" =>
            "Next-rain probability, expected amounts, and the heat-stress + wind metrics the skip rules check. Live, refreshed every 30 minutes.",
        "skip-breakdown" =>
            "Each row compares a current input with its threshold. Read the rule result and final decision together; exemptions can change whether a rule stops watering.",
        "advisor" =>
            "Optional AI explanations. A language model reads the same inputs the decision uses and explains the result in plain words. Off by default. Set it up under Settings, AI explanations.",
        "location" =>
            "Where this deployment sits. Latitude, longitude, and elevation feed the solar + ET math; the timezone sets when the next run is judged.",
        "llm" =>
            "Connect a language model (Ollama, llama.cpp, or any OpenAI-compatible endpoint) for AI explanations of a decision. Leave blank to keep it off.",
        "notifications" =>
            "Outbound channels for run/skip alerts: Web Push, MQTT discovery, ntfy, and Slack. Each is independent; fill in only the ones you use.",
        "history" =>
            "What actually happened: completed runs and skipped days over the selected window. The timeline plots every run per zone; per-zone cards break down minutes, cadence, and recent events.",
        "radar" =>
            "Animated precipitation on your station, plus optional alert, storm, lightning, and wind overlays. The map offers the radar sources that cover your location (Recommended); switch to Custom to pick your own.",
        "restrictions" =>
            "Encode local watering rules: allowed days by address parity, forbidden hours, seasonal windows, and a per-zone minute cap. They gate the verdict before the weather rules.",
        "advanced" =>
            "Debug and recovery: Nerd mode shows the raw engine math, Kiosk mode hides controls on shared screens, plus config-rollback snapshots and full backup/restore.",
        "controllers" =>
            "The hardware that fires your valves. OpenSprinkler talks direct on the LAN; a DIY ESP32 board works over a simple HTTP contract or MQTT; Rachio, Hydrawise, B-hyve and Rain Bird use cloud APIs; HA covers the rest.",
        "devices" =>
            "Every controller, source, and sensor LocalSky uses, native or mirrored from Home Assistant. Add a source or controller here, or scan the LAN to adopt a gateway.",
        "schedules" =>
            "Fire a zone at a fixed weekday and time. Override replaces automatic watering for that zone; Floor fires alongside it. Restrictions still gate and cap each run.",
        "skip-rules" =>
            "The checks that run before every watering: rain already fallen + forecast, freeze, wind, and heat-stress. Cross any threshold and the next run is skipped. The defaults suit most lawns; tune only if your climate needs it.",
        "sources" =>
            "Where weather data comes in: a local station (Tempest, Ecowitt), a cloud service (Open-Meteo, WeatherKit, NWS), MQTT, or Home Assistant. When several report the same reading, the higher-priority source wins. Add and edit these in Devices.",
        "zones" =>
            "A zone is one chunk of yard on one valve. Its grass species, soil texture, and area drive how much water is scheduled; everything else has a sensible default under Advanced.",
        "theme" =>
            "Choose Field Green, Slate, or Classic Blue, then Light, Dark, Auto, or High contrast. Choices apply instantly and stay in this browser.",
        "irrigation-engine" =>
            "How a run is sized: soil or weekly watering, cycle-and-soak pacing, and the seasonal water budget. The thresholds that skip a run live on Skip rules.",
        "zone-math" =>
            "How this morning's minutes were worked out: the deficit or the weekly target, this zone's throughput, the seasonal adjustment, and any limit on run time.",
        "sensors" =>
            "Every weather and soil reading LocalSky holds, and which source each one came from. A receiver shows its readings the moment they arrive.",
        "units" =>
            "Imperial or Metric for what you see (temperature, rain, wind, area). LocalSky works in metric internally, so switching mostly changes what you read. Zone area is the exception: you enter it, so its unit feeds the water math.",
        _ => "(no help topic configured)",
    }
}
