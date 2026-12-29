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
    /// as the slug for the "More in the guide" link, which `doc_url` resolves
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
                    "More in the guide"
                </a>
            </div>
        </details>
    }
}

/// Lookup table for panel help text. Keep entries under ~160 characters
/// so the popover doesn't dominate the panel it explains.
pub fn help_topic(topic: &str) -> &'static str {
    match topic {
        "verdict-strip" => {
            "Whether each of the next 7 days waters, waits, or counts as a hot day. The same checks decide it that run every morning."
        }
        "water-budget" => {
            "The water your lawn got from rain and sprinklers against what it needed. Below zero it ran short."
        }
        "soil-sensors" => {
            "How wet the soil of each zone is. A zone that is wet enough is not watered."
        }
        "first-soil-sensor" => {
            "A probe can come from an Ecowitt gateway, from MQTT or from Home Assistant. Then you choose it in the form of its zone."
        }
        "forecast" => {
            "How likely rain is and how much, with the heat and the wind the watering rules look at."
        }
        "skip-breakdown" => {
            "Every rule with the reading it looked at and its limit. One rule can hold the water although all others are fine."
        }
        "advisor" => {
            "A language model can put a decision into other words. It never decides anything. Off unless you set it up under Settings, AI explanations."
        }
        "location" => {
            "The sun and the weather depend on the place and its height, and the morning on its time zone."
        }
        "llm" => {
            "The language model that puts decisions into words: one you run yourself, or a service. Leave it empty to keep this off."
        }
        "notifications" => {
            "Where LocalSky tells you about watering: on this device, by ntfy, by Slack, or through Home Assistant. Use as many as you like."
        }
        "history" => {
            "The runs that finished and the days without watering. Choose a zone for its own runs and minutes."
        }
        "radar" => {
            "Rain on the map, with warnings, storms, lightning and wind if you want them. The sources offered are the ones for your area."
        }
        "restrictions" => {
            "The watering rules of your town: which days, which hours, how long. They come before everything else."
        }
        "advanced" => {
            "Screens without buttons, more detail on every page, and older settings to go back to."
        }
        "controllers" => {
            "What opens your valves: OpenSprinkler, ESPHome or a board of your own on your network, or Rachio, Hydrawise, B-hyve and Rain Bird through their services."
        }
        "devices" => {
            "Every controller, weather source and probe LocalSky uses. Add one here, or let LocalSky look for them on your network."
        }
        "schedules" => {
            "Water a zone on fixed days at a fixed time, instead of LocalSky's own watering or on top of it. Local watering rules still hold."
        }
        "skip-rules" => {
            "What holds the water: rain, frost, wind, or soil that is wet enough. The limits suit most lawns."
        }
        "sources" => {
            "Where the weather comes from: your own station, a weather service, MQTT or Home Assistant. When two report the same reading, the higher one counts."
        }
        "zones" => {
            "A zone is the part of the yard one valve waters. Its plants, its soil and its size decide how much water it gets."
        }
        "theme" => {
            "The colors of LocalSky and how bright they are. Your choice stays in this browser."
        }
        "irrigation-engine" => {
            "How long the sprinklers run: by what the soil lacks or by a weekly amount, with pauses for the water to sink in."
        }
        "zone-math" => {
            "How this morning's minutes came about: what the zone lacks, how fast its sprinklers water, and the longest run you allow."
        }
        "sensors" => {
            "Every reading LocalSky has right now, and where each one comes from."
        }
        "units" => {
            "What you see: temperature, rain, wind and area. What is stored does not change."
        }
        _ => "(no help topic configured)",
    }
}
