// Reusable source add/edit form, shared by the Sensors hub (inline,
// no-navigation add/edit), the Settings raw editor, and the setup wizard.
// The panel owns only the draft signals + the assembled entry; the caller
// decides how to persist (config PUT for the hub/settings, wizard-draft
// PUT for setup), so the same widget serves every surface.

use leptos::prelude::*;

use crate::components::ui::{
    Button, FormActions, FormField, FormPart, NumberInput, SaveBar, Toggle,
};
use crate::docs::doc_url;

pub mod field_map_forms;
pub mod field_schema;
pub mod mapping;
pub mod rain_reset;
pub mod soil_forms;
pub use field_map_forms::{
    DeviceFieldMapEditor, HaFieldMapEditor, WeatherFieldMapEditor, WEATHER_FIELD_OPTIONS,
};
pub use field_schema::{source_fields, SourceConfigForm};
pub use soil_forms::{EcowittSoilCalibration, MqttSoilSubscriptions};

/// Short, vendor-specific soil setup hint for the source kinds that carry soil
/// data. Returns nothing for kinds without a soil path, so the form stays lean.
/// Each hint names the exact LocalSky steps for that path and links to the
/// getting-started doc, so a rookie never has to guess at the wiring. Kept in
/// lockstep with `first-soil-sensor.md`.
fn soil_path_hint(kind: &str) -> impl IntoView {
    let text: Option<&'static str> = match kind {
        "ecowitt_gw_poll" | "ecowitt_local" => Some(
            "Soil probes paired with the gateway show up on the Sensors page. Pick one for a zone when you edit the zone.",
        ),
        "mqtt" => Some(
            "For a soil probe, add its topic below with the zone it measures, then pick it as the zone\u{2019}s probe when you edit the zone.",
        ),
        "ha_passthrough" => Some(
            "Soil probes in Home Assistant can be picked for a zone when you edit the zone.",
        ),
        _ => None,
    };
    text.map(|t| {
        view! {
            <p class="source-editor__hint">
                {t}
                " "
                <a href=doc_url("first-soil-sensor") target="_blank" rel="noopener noreferrer">
                    "Add your first soil probe"
                </a>
            </p>
        }
    })
}

/// A concise "what this is + how to set it up" line shown ABOVE the connection
/// form for each kind, with a direct link to the right guide. Answers the
/// up-front questions ("do I need an IP? a key? how do I find it?") so a
/// beginner isn't guessing. Kept short and direct (the field helptext carries
/// the per-field detail).
fn connection_hint(kind: &str) -> impl IntoView {
    let (text, doc): (Option<&'static str>, &'static str) = match kind {
        "tempest_udp" => (
            Some("A Tempest hub sends its readings over your network by itself. They appear on the Sensors page within a minute."),
            "sensors",
        ),
        "tempest_ws" => (
            Some("Needs a token and the number of your station, both from tempestwx.com."),
            "sensors",
        ),
        "davis_wll" => (
            Some("LocalSky reads it over your own network, without a cloud account."),
            "sensors",
        ),
        "ecowitt_gw_poll" => (
            Some("LocalSky reads it over your own network, without a cloud account."),
            "soil-sensors",
        ),
        "ecowitt_local" => (
            Some("The gateway sends its readings to LocalSky. In the gateway\u{2019}s app, set the Customized server to Ecowitt and to the path below."),
            "soil-sensors",
        ),
        "open_meteo" | "nws" | "met_norway" => (
            Some("Free, without a key. Reads the conditions for your location, no station needed."),
            "forecast",
        ),
        "openweather" | "pirate_weather" | "weatherkit" => (
            Some("Needs a key from the provider, some of them free. Reads the conditions for your location, no station needed."),
            "forecast",
        ),
        "synoptic" => (
            Some("Needs a free token from synopticdata.com. Reads the nearest public station; none of them measures rain."),
            "forecast",
        ),
        "mqtt" => (
            Some("Reads the topics your devices publish. Enter the broker here, then say below which topic is which reading."),
            "sensors",
        ),
        "prometheus" | "influxdb" => (
            Some("Reads what your monitoring already stores. Enter the server here, then the query for each reading in the configuration below."),
            "sensors",
        ),
        "ha_passthrough" => (
            Some("Reads values Home Assistant already has. Enter its address and a long-lived token, then say below which entity is which reading."),
            "home-assistant",
        ),
        _ => (None, "sensors"),
    };
    text.map(|t| {
        view! {
            <p class="source-editor__hint">
                {t}
                " "
                <a href=doc_url(doc) target="_blank" rel="noopener noreferrer">"Setup guide"</a>
            </p>
        }
    })
}

/// The kind picker organized by the user's MENTAL MODEL instead of a flat list
/// of 24 protocol names. Each group carries a short caption answering "is this
/// me?" and lists its kinds in onboarding order (the recommended zero-config
/// pick first in its group). This is the ordering the grouped picker renders;
/// `kind_options()` stays the canonical flat list (tests + other surfaces).
///
/// Returns `(group title, group caption, [kind value, ...])`. Every kind in
/// `kind_options()` appears in exactly one group; the grouped picker asserts
/// that coverage in a test so a newly-added kind can't silently vanish from the
/// UI.
pub fn kind_groups() -> Vec<(&'static str, &'static str, Vec<&'static str>)> {
    vec![
        (
            "Weather service",
            "For your location, from a weather service. Start here without a station of your own.",
            // open_meteo FIRST: the recommended zero-config default.
            vec![
                "open_meteo",
                "nws",
                "met_norway",
                "synoptic",
                "openweather",
                "pirate_weather",
                "weatherkit",
            ],
        ),
        (
            "Local weather station",
            "A station or gateway on your own network, without a cloud account.",
            vec![
                "tempest_udp",
                "tempest_ws",
                "davis_wll",
                "ecowitt_local",
                "ecowitt_gw_poll",
            ],
        ),
        (
            "Cloud weather station",
            "Your own station, through its maker's service, with your account.",
            vec!["ambient_weather", "netatmo", "lacrosse"],
        ),
        (
            "Sensors and other systems",
            "Readings that MQTT, Home Assistant, a smart home account or a monitoring system already has.",
            vec![
                "mqtt",
                "http_webhook",
                "rest_poll",
                "prometheus",
                "influxdb",
                "ha_passthrough",
                "yolink",
                "tuya_cloud",
            ],
        ),
        (
            "Demo",
            "Recorded weather, to look around with.",
            // blitzortung omitted pending Blitzortung.org usage permission (see kind_options).
            vec!["demo_replay"],
        ),
    ]
}

/// True for the one recommended zero-config default (Open-Meteo): free, no API
/// key, works the moment it's added. The picker marks it so a hardware-less user
/// knows exactly where to start.
pub fn is_recommended_default(kind: &str) -> bool {
    kind == "open_meteo"
}

/// A plain-language "what this does" line for a kind, written for someone who is
/// NOT sure what they're looking at. Combines (a) what it provides (7-day
/// forecast / live current conditions / soil moisture / lightning / ...) with
/// (b) the one fact that decides whether they can use it right now: FREE & no
/// key, NEEDS AN API KEY/ACCOUNT, or works-immediately. Kept to a sentence or
/// two so it stays scannable under the picker.
pub fn kind_blurb(kind: &str) -> &'static str {
    match kind {
        // ---- Weather forecast (cloud, no hardware) ----
        "open_meteo" => {
            "Weather and forecast for any place, without a key. The best start without a station."
        }
        "nws" => {
            "Weather and forecast of the National Weather Service, for places in the United States."
        }
        "met_norway" => {
            "Weather and forecast of the Norwegian weather service, for any place."
        }
        "synoptic" => {
            "What the public weather station nearest to you measures now. No rain, no forecast."
        }
        "openweather" => {
            "Weather and forecast for any place. Your key needs OpenWeather's One Call subscription."
        }
        "pirate_weather" => {
            "Weather and forecast for any place, much like Dark Sky was."
        }
        "weatherkit" => {
            "Apple's weather and forecast. Only with a paid Apple developer account."
        }
        // ---- Local weather station (on your network) ----
        "tempest_udp" => {
            "A WeatherFlow Tempest station on your own network."
        }
        "tempest_ws" => {
            "Your Tempest station through WeatherFlow's service, for when the hub is not on this network."
        }
        "davis_wll" => {
            "A Davis station with a WeatherLink Live, soil and leaf stations included."
        }
        "ecowitt_local" => {
            "An Ecowitt station with its soil and leaf sensors. The gateway sends the readings here."
        }
        "ecowitt_gw_poll" => {
            "An Ecowitt station with its soil and leaf sensors. LocalSky asks the gateway for the readings."
        }
        // ---- Cloud weather station (your account) ----
        "ambient_weather" => {
            "Your Ambient Weather station. Needs two keys from your account at ambientweather.net."
        }
        "netatmo" => {
            "Your Netatmo station. Needs an app you create at dev.netatmo.com."
        }
        "lacrosse" => {
            "Your La Crosse View station. LocalSky signs in with your account."
        }
        // ---- Sensors & data bridges ----
        "mqtt" => {
            "Readings your devices already send to an MQTT broker, soil probes included."
        }
        "http_webhook" => {
            "Readings a device sends to LocalSky itself, as a web request with JSON in it."
        }
        "rest_poll" => {
            "Readings from any web address that answers with JSON."
        }
        "prometheus" => {
            "Readings your Prometheus server already collects."
        }
        "influxdb" => {
            "Readings your InfluxDB server already stores."
        }
        "ha_passthrough" => {
            "Weather sensors and soil probes that Home Assistant already has."
        }
        "yolink" => {
            "YoLink sensors for temperature, humidity, soil and water."
        }
        "tuya_cloud" => {
            "Tuya, Smart Life and RainPoint sensors. Needs a cloud project at iot.tuya.com."
        }
        // ---- Advanced ----
        "blitzortung" => {
            "Lightning near you, reported by volunteers. Only to look at, never a warning."
        }
        "demo_replay" => {
            "Recorded weather, to try LocalSky without a source of your own."
        }
        _ => "Provides weather data to LocalSky.",
    }
}

/// Icon registry name (ui::Icon) for a source kind.
pub fn kind_icon(kind: &str) -> &'static str {
    match kind {
        "tempest_udp" | "tempest_ws" => "wind",
        "davis_wll" => "thermometer",
        "open_meteo" | "nws" | "openweather" | "pirate_weather" | "met_norway" | "weatherkit"
        | "synoptic" => "cloud",
        "ecowitt_local" | "ecowitt_gw_poll" => "sources",
        "mqtt" => "download",
        "http_webhook" => "download",
        "rest_poll" => "cloud",
        "prometheus" => "sources",
        "influxdb" => "sources",
        "ha_passthrough" => "home",
        "ambient_weather" => "cloud-sun",
        "netatmo" => "cloud-drizzle",
        "yolink" => "sources",
        "lacrosse" => "cloud-sun",
        "tuya_cloud" => "zap",
        "blitzortung" => "zap",
        "demo_replay" => "play",
        _ => "sources",
    }
}

/// THE shared plain-language descriptor for a cloud weather service, the single
/// source of truth reused by BOTH the Settings per-field picker (data_sources.rs)
/// and the wizard add-source kind picker (sources_form KindPicker). For each
/// service it states, in one line a non-expert can act on: what it is, free or
/// paid, whether an API key is needed, and the coverage. So a user who does not
/// know what NWS or OpenWeather are learns it at the exact point of choice.
///
/// Returns `None` for kinds that are not cloud weather services (local stations,
/// bridges, lightning), so callers can show this descriptor only where it
/// applies. No em dashes anywhere (commas / colons / parentheses / periods).
pub use crate::config::kind_labels::{
    cloud_service_name, friendly_source_name, kind_caps, kind_options, kind_pretty,
};

pub fn cloud_service_descriptor(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "open_meteo" => "Free, no key. Worldwide.",
        "nws" => "Free, no key. United States only.",
        "openweather" => "Free up to 1,000 calls a day, with a key. Worldwide.",
        "met_norway" => "Free, no key. Worldwide.",
        "synoptic" => "Free, with a token. Worldwide, with most stations in the United States.",
        "weatherkit" => "With an Apple developer key. Worldwide.",
        "pirate_weather" => "Free, with a key. Worldwide.",
        _ => return None,
    })
}

/// One-line, plain-language descriptor shown beside a candidate in the per-field
/// picker, so selecting it reads plainly. For a cloud weather service this is the
/// shared `cloud_service_descriptor` (free/paid, key, coverage); for a local
/// physical sensor it explains it is a live device reading; for anything else a
/// safe generic line. `field_label` is the human field name ("rain", "wind") so
/// the line can speak in the user's terms.
pub fn candidate_descriptor(tier: &str, kind: &str, field_label: &str) -> String {
    let field = field_label.to_lowercase();
    match tier {
        "device" => format!("A live reading from your own {field} sensor on the network."),
        "cloud" => {
            // The shared cloud-service facts, prefaced so it reads as "use this
            // service's current value as your source, no hardware needed".
            let facts = cloud_service_descriptor(kind).unwrap_or("Free. Worldwide.");
            format!(
                "Use {svc} current {field} as your {field} source, no {field} hardware needed. {facts}",
                svc = cloud_service_name(kind),
            )
        }
        _ => format!("Provides {field} for LocalSky."),
    }
}

pub fn default_config_text(kind: &str) -> String {
    match kind {
        "tempest_udp" => "{\n  \"bind_addr\": \"0.0.0.0:50222\"\n}".into(),
        "tempest_ws" => "{\n  \"access_token\": \"YOUR_TEMPEST_TOKEN\"\n}".into(),
        "davis_wll" => "{\n  \"host\": \"weatherlinklive.local\",\n  \"txid\": 1\n}".into(),
        "open_meteo" => "{\n  \"forecast_days\": 7,\n  \"forecast_hours\": 48,\n  \"past_days\": 3,\n  \"include_radar\": true\n}".into(),
        // Empty user_agent = auto-derived per-install identity at request
        // time. Saving the form unedited ships no template contact string.
        "nws" => "{\n  \"user_agent\": \"\"\n}".into(),
        "met_norway" => "{\n  \"user_agent\": \"\"\n}".into(),
        "synoptic" => "{\n  \"token\": \"YOUR_SYNOPTIC_TOKEN\",\n  \"station_id\": null,\n  \"radius_mi\": 25.0\n}".into(),
        "openweather" => "{\n  \"api_key\": \"YOUR_OWM_KEY\"\n}".into(),
        "pirate_weather" => "{\n  \"api_key\": \"YOUR_PIRATE_KEY\"\n}".into(),
        "weatherkit" => "{\n  \"key_id\": \"YOUR_KEY_ID\",\n  \"team_id\": \"YOUR_TEAM_ID\",\n  \"service_id\": \"com.example.localsky\",\n  \"private_key_pem\": \"-----BEGIN PRIVATE KEY-----\\n...\\n-----END PRIVATE KEY-----\",\n  \"language\": \"en\"\n}".into(),
        "ambient_weather" => "{\n  \"app_key\": \"YOUR_APP_KEY\",\n  \"api_key\": \"YOUR_API_KEY\",\n  \"mac_address\": \"AA:BB:CC:DD:EE:FF\"\n}".into(),
        "netatmo" => "{\n  \"client_id\": \"YOUR_CLIENT_ID\",\n  \"client_secret\": \"YOUR_CLIENT_SECRET\",\n  \"refresh_token\": \"YOUR_REFRESH_TOKEN\",\n  \"device_id\": \"70:ee:50:00:11:22\"\n}".into(),
        "yolink" => "{\n  \"client_id\": \"YOUR_UAID\",\n  \"client_secret\": \"YOUR_SECRET\",\n  \"base_url\": \"https://api.yosmart.com\",\n  \"device_field_map\": [\n    {\n      \"field\": \"AirTempF\",\n      \"device_id\": \"<deviceId from Home.getDeviceList>\",\n      \"device_type\": \"THSensor\",\n      \"state_path\": \"temperature\",\n      \"scale\": 1.0,\n      \"offset\": 0.0\n    }\n  ]\n}".into(),
        "lacrosse" => "{\n  \"email\": \"\",\n  \"password\": \"\",\n  \"device_id\": null\n}".into(),
        "tuya_cloud" => "{\n  \"client_id\": \"YOUR_TUYA_ACCESS_ID\",\n  \"client_secret\": \"YOUR_TUYA_ACCESS_SECRET\",\n  \"base_url\": \"https://openapi.tuyaus.com\",\n  \"device_field_map\": [\n    {\n      \"field\": \"AirTempF\",\n      \"device_id\": \"<deviceId from tuya iot.tuya.com Devices tab>\",\n      \"status_code\": \"temp_current\",\n      \"scale\": 0.18,\n      \"offset\": 32.0\n    }\n  ]\n}".into(),
        "ecowitt_local" => "{\n  \"path\": \"/ingest/ecowitt\",\n  \"shared_secret\": null\n}".into(),
        "ecowitt_gw_poll" => "{\n  \"host\": \"192.0.2.50\",\n  \"poll_interval_s\": 30\n}".into(),
        "mqtt" => "{\n  \"broker_host\": \"broker.local\",\n  \"broker_port\": 1883,\n  \"username\": null,\n  \"password\": null,\n  \"subscriptions\": [\n    {\n      \"topic\": \"sensors/+/soil\",\n      \"field\": \"rh_pct\",\n      \"json_path\": \"moisture\",\n      \"scale\": 1.0,\n      \"offset\": 0.0\n    }\n  ]\n}".into(),
        "http_webhook" => "{\n  \"path\": \"/ingest/webhook/myhook\",\n  \"fields\": [\n    {\"field\": \"air_temp_f\", \"json_path\": \"temperature\", \"scale\": 1.0, \"offset\": 0.0}\n  ]\n}".into(),
        "rest_poll" => "{\n  \"url\": \"https://api.example.com/current?apiKey=YOUR_KEY\",\n  \"method\": \"GET\",\n  \"poll_interval_s\": 300,\n  \"headers\": {},\n  \"fields\": [\n    {\"field\": \"air_temp_f\", \"json_path\": \"current.temp_f\", \"scale\": 1.0, \"offset\": 0.0},\n    {\"zone_slug\": \"garden\", \"json_path\": \"current.soil_pct\", \"scale\": 1.0, \"offset\": 0.0}\n  ]\n}".into(),
        "prometheus" => "{\n  \"url\": \"http://prometheus.local:9090\",\n  \"poll_interval_s\": 60,\n  \"queries\": [\n    {\"field\": \"air_temp_f\", \"query\": \"weather_temp_f{station=\\\"backyard\\\"}\", \"scale\": 1.0, \"offset\": 0.0},\n    {\"zone_slug\": \"garden\", \"query\": \"soil_moisture_pct{zone=\\\"garden\\\"}\", \"scale\": 1.0, \"offset\": 0.0}\n  ]\n}".into(),
        "influxdb" => "{\n  \"url\": \"http://influxdb.local:8086\",\n  \"database\": \"weather\",\n  \"token\": null,\n  \"poll_interval_s\": 60,\n  \"queries\": [\n    {\"field\": \"air_temp_f\", \"query\": \"SELECT last(\\\"temp_f\\\") FROM \\\"weather\\\"\", \"scale\": 1.0, \"offset\": 0.0},\n    {\"zone_slug\": \"garden\", \"query\": \"SELECT last(\\\"soil_pct\\\") FROM \\\"soil\\\" WHERE \\\"zone\\\"='garden'\", \"scale\": 1.0, \"offset\": 0.0}\n  ]\n}".into(),
        "ha_passthrough" => "{\n  \"base_url\": \"http://homeassistant.local:8123\",\n  \"bearer_token\": \"${HA_LONG_LIVED_TOKEN}\",\n  \"field_map\": {}\n}".into(),
        // enabled defaults false on purpose: Blitzortung.org community
        // data is CC BY-SA 4.0, private/non-commercial, display-only.
        // The operator flips it consciously; validation explains terms.
        "blitzortung" => "{\n  \"enabled\": false,\n  \"radius_mi\": 100.0\n}".into(),
        "demo_replay" => "{\n  \"rate\": 10.0\n}".into(),
        _ => "{}".into(),
    }
}

/// Grouped source-kind picker. Renders the 24 kinds under the five mental-model
/// groups from `kind_groups()` (each with a caption), instead of a flat 24-wide
/// pill strip. One option is active at a time; selecting one writes its kind
/// string into `value`. The recommended zero-config default (Open-Meteo) carries
/// a "Recommended" tag in its tile so a hardware-less user knows where to start.
/// Keyboard + screen-reader friendly: a labeled radiogroup per group, native
/// buttons as radios.
#[component]
fn KindPicker(
    /// The selected source kind (two-way; the active tile reflects it).
    value: RwSignal<String>,
) -> impl IntoView {
    view! {
        <div class="source-kind-picker">
            {kind_groups()
                .into_iter()
                .map(|(title, caption, kinds)| {
                    let group_label = title.to_string();
                    view! {
                        <div class="source-kind-group" role="radiogroup" aria-label=group_label>
                            <div class="source-kind-group__head">
                                <span class="source-kind-group__title">{title}</span>
                                <span class="source-kind-group__caption">{caption}</span>
                            </div>
                            <div class="source-kind-group__options">
                                {kinds
                                    .into_iter()
                                    .map(|k| kind_tile(k, value))
                                    .collect_view()}
                            </div>
                        </div>
                    }
                })
                .collect_view()}
        </div>
    }
}

/// One selectable tile in the grouped picker. A free function (not inline view!
/// nesting) so each tile monomorphizes in its own boundary, keeping recursion
/// depth flat per the no-deep-nesting guidance.
fn kind_tile(kind: &'static str, value: RwSignal<String>) -> impl IntoView {
    let label = kind_options()
        .into_iter()
        .find(|(v, _)| v == kind)
        .map(|(_, l)| l)
        .unwrap_or_else(|| kind.to_string());
    let recommended = is_recommended_default(kind);
    view! {
        <button
            class="source-kind-tile"
            class:source-kind-tile--active=move || value.get() == kind
            class:source-kind-tile--recommended=recommended
            role="radio"
            aria-checked=move || (value.get() == kind).to_string()
            type="button"
            on:click=move |_| value.set(kind.to_string())
        >
            <span class="source-kind-tile__label">{label}</span>
            {recommended.then(|| view! {
                <span class="recommended">"Recommended"</span>
            })}
        </button>
    }
}

/// Normalize a source id AS THE USER TYPES: lowercase, and map every character
/// that is not ASCII alphanumeric to an underscore, so "My Station" becomes
/// "my_station" live. Deliberately does NOT collapse or trim underscores here,
/// so typing "ecowitt_gw" is not fought mid-word; that cleanup runs on save.
pub fn normalize_source_id_input(s: &str) -> String {
    s.chars()
        .map(|c| {
            let lc = c.to_ascii_lowercase();
            if lc.is_ascii_alphanumeric() {
                lc
            } else {
                '_'
            }
        })
        .collect()
}

/// An id no other device has: `base`, or `base` with a number.
pub fn unused_id(base: &str, taken: &[String]) -> String {
    let free = |id: &str| taken.iter().all(|other| other != id);
    if free(base) {
        return base.to_string();
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|id| free(id))
        .unwrap_or_default()
}

/// The name of a weather source or a controller. A device keeps no name apart
/// from its id, so the id is made from what is typed and the field says how the
/// device will be called when that differs. Left alone, the stored id stays as
/// it is, and a new device is called after its kind.
#[component]
pub fn DeviceName(
    id: RwSignal<String>,
    /// Set by the first key typed.
    touched: RwSignal<bool>,
    /// What a device without a name of its own is called.
    #[prop(into)]
    automatic: Signal<String>,
) -> impl IntoView {
    let typed = RwSignal::new(String::new());
    let called = move || friendly_source_name(&normalize_source_id_full(&id.get()));
    view! {
        <FormField label="Name">
            <input
                type="text"
                class="ui-input"
                placeholder=move || automatic.get()
                prop:value=move || {
                    if touched.get() {
                        typed.get()
                    } else {
                        friendly_source_name(&id.get())
                    }
                }
                on:input=move |ev| {
                    let text = event_target_value(&ev);
                    id.set(normalize_source_id_input(&text));
                    typed.set(text);
                    touched.set(true);
                }
            />
            {move || {
                let called = called();
                (touched.get() && !called.is_empty() && called != typed.get().trim())
                    .then(|| view! { <p class="form-effect">{format!("Shown as {called}")}</p> })
            }}
        </FormField>
    }
}

/// The stored configuration as text, for what the fields above it do not
/// cover. The two follow each other. It belongs to Nerd mode, except where a
/// kind has parts that can only be written here.
#[component]
pub fn ConfigText(
    config_text: RwSignal<String>,
    #[prop(into, optional)] only_here: Signal<bool>,
) -> impl IntoView {
    view! {
        <div class:nerd-only=move || !only_here.get()>
            <FormPart
                title="Configuration as text"
                intro="What is stored for this device, for the parts without a field above. The two follow each other."
            >
                <textarea
                    class="ui-input config-text"
                    aria-label="Configuration as text"
                    spellcheck="false"
                    prop:value=move || config_text.get()
                    on:input=move |ev| config_text.set(event_target_value(&ev))
                ></textarea>
            </FormPart>
        </div>
    }
}

/// Full normalization applied ON SAVE: the live-typing pass plus collapsing runs
/// of underscores and trimming leading/trailing ones, so the stored id is a
/// clean snake_case slug ("My  Station_" -> "my_station").
pub fn normalize_source_id_full(s: &str) -> String {
    let mut out = String::new();
    let mut prev_us = false;
    for c in normalize_source_id_input(s).chars() {
        if c == '_' {
            if !prev_us {
                out.push('_');
            }
            prev_us = true;
        } else {
            out.push(c);
            prev_us = false;
        }
    }
    out.trim_matches('_').to_string()
}

/// A self-contained add/edit form for one source. Seeds from `existing`
/// (None = add a new source). On save it parses the config JSON, assembles
/// the `{id, priority, enabled, kind, config}` entry (plus `old_id` when an
/// existing source was renamed), and hands it to `on_commit`, the caller
/// persists. `on_cancel` dismisses the form.
/// The (slug, display name) pairs a mapping row can bind a soil probe to,
/// from a full config. Every page that opens `SourceEditorPanel` for an
/// existing install passes these; without them a bound row shows no zones.
pub fn zone_choices(cfg: &serde_json::Value) -> Vec<(String, String)> {
    cfg.get("zones")
        .and_then(|z| z.as_object())
        .map(|zones| {
            zones
                .iter()
                .map(|(slug, z)| {
                    (
                        slug.clone(),
                        z.get("display_name")
                            .and_then(|v| v.as_str())
                            .unwrap_or(slug)
                            .to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The options for a mapping row's zone select as (value, label, selected):
/// every zone, plus the row's stored zone when it is not one of them (renamed,
/// removed, or the list not loaded yet). The select then shows what is stored
/// instead of reading as unbound, and a save cannot silently drop the zone.
pub fn zone_select_options(
    zones: Vec<(String, String)>,
    current: &str,
) -> Vec<(String, String, bool)> {
    let current = current.trim();
    let mut out: Vec<(String, String, bool)> = zones
        .into_iter()
        .map(|(slug, name)| {
            let selected = slug == current;
            (slug, name, selected)
        })
        .collect();
    if !current.is_empty() && !out.iter().any(|(_, _, selected)| *selected) {
        out.push((
            current.to_string(),
            format!("{current} (zone not found)"),
            true,
        ));
    }
    out
}

#[component]
pub fn SourceEditorPanel(
    #[prop(default = None)] existing: Option<serde_json::Value>,
    on_commit: Callback<serde_json::Value>,
    on_cancel: Callback<()>,
    /// Zone slugs (slug, display_name) offered in the MQTT soil-subscription
    /// per-zone binding dropdown. Empty by default (the dropdown then offers
    /// only "no zone"); the Sensors hub passes the live zone list.
    #[prop(optional, into)]
    zone_slugs: Option<Memo<Vec<(String, String)>>>,
    /// Ids of the OTHER configured sources (everything except the one being
    /// edited). Used to reject a rename that collides with a sibling up front
    /// (with a clear in-form message) instead of corrupting the local config and
    /// bouncing off a server 422.
    #[prop(optional)]
    sibling_ids: Vec<String>,
    /// The entry as it is stored, when `existing` is one. The form is long, so
    /// Save then follows it in the shared bar while it differs from this. It
    /// can differ from the start: a rain notice opens it with a time filled in.
    #[prop(default = None)]
    saved: Option<serde_json::Value>,
    /// Why the last save did not happen, shown beside Save. The caller writes
    /// the server's reason here; the form's own checks use the same line.
    #[prop(optional)]
    problem: Option<RwSignal<String>>,
    /// The caller is storing the entry.
    #[prop(into, optional)]
    saving: Signal<bool>,
) -> impl IntoView {
    // "edit" = the seed carries a real id (lock the id field). A seed with no
    // id but a kind/config (e.g. "adopt this discovered gateway") is a
    // prefilled ADD: the id stays editable and we keep the seeded config.
    let editing = existing
        .as_ref()
        .and_then(|s| s.get("id"))
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    // Read only by the hydrate-gated template-swap effect below.
    #[allow(unused_variables)]
    let has_seed_config = existing.as_ref().and_then(|s| s.get("config")).is_some();
    let seed_id = existing
        .as_ref()
        .and_then(|s| s.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let seed_kind = existing
        .as_ref()
        .and_then(|s| s.get("kind"))
        .and_then(|v| v.as_str())
        .unwrap_or("ecowitt_local")
        .to_string();
    let seed_priority = existing
        .as_ref()
        .and_then(|s| s.get("priority"))
        .and_then(|v| v.as_i64())
        .unwrap_or(50) as i32;
    let seed_enabled = existing
        .as_ref()
        .and_then(|s| s.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let seed_config = existing
        .as_ref()
        .and_then(|s| s.get("config"))
        .map(|c| serde_json::to_string_pretty(c).unwrap_or_else(|_| "{}".into()))
        .unwrap_or_else(|| default_config_text(&seed_kind));

    // The id as it was when the form opened, so a rename can tell the caller
    // which slot to replace and which references to migrate.
    let original_id = seed_id.clone();
    let shown_id = seed_id.clone();
    let id = RwSignal::new(seed_id);
    // True once the user actually types in the ID field. Without this, saving an
    // unrelated field (priority/enabled) on a source whose STORED id is a legacy
    // non-slug (e.g. "ecowitt-gw", valid but not clean) would full-normalize the
    // id on save, differ from the original, and trigger a spurious rename the
    // user never asked for. We only rename when the ID field was edited.
    let id_touched = RwSignal::new(false);
    let kind = RwSignal::new(seed_kind);
    let priority = RwSignal::new(seed_priority);
    let enabled = RwSignal::new(seed_enabled);
    let config_text = RwSignal::new(seed_config);
    let error = problem.unwrap_or_else(|| RwSignal::new(String::new()));
    // Zone slugs for the MQTT soil-subscription per-zone dropdown. None = no
    // zone list supplied; default to empty so the dropdown still renders.
    let zone_slugs = zone_slugs.unwrap_or_else(|| Memo::new(|_| Vec::new()));

    // When composing a fresh source (not editing, no seeded config), swap the
    // JSON template as the kind changes. Skip when a config was seeded (adopt)
    // so the prefilled host isn't clobbered.
    #[cfg(feature = "hydrate")]
    if !editing && !has_seed_config {
        Effect::new(move |_| {
            let k = kind.get();
            config_text.set(default_config_text(&k));
        });
    }

    let sibling_ids_for_save = sibling_ids.clone();
    let on_save = Callback::new(move |_: ()| {
        // The id we will store. If the user never edited the ID field, keep the
        // stored id VERBATIM (do not full-normalize a legacy non-slug id, which
        // would look like a rename the user never asked for). Only when they
        // actually typed do we normalize to a clean slug.
        let id_v = if id_touched.get() && !id.with(|id| id.is_empty()) {
            normalize_source_id_full(&id.get())
        } else if original_id.is_empty() {
            unused_id(&kind.get(), &sibling_ids_for_save)
        } else {
            original_id.clone()
        };
        if id_v.is_empty() {
            error.set("Give it a name with at least one letter or number.".into());
            return;
        }
        let is_rename = editing && original_id != id_v;
        // A name another source has is refused here, instead of taking that
        // one's place or bouncing off a server 422.
        if original_id != id_v && sibling_ids_for_save.contains(&id_v) {
            error.set(format!(
                "Another source is already called {}. Choose another name.",
                friendly_source_name(&id_v)
            ));
            return;
        }
        let cfg_value: serde_json::Value = match serde_json::from_str(&config_text.get()) {
            Ok(v) => v,
            Err(e) => {
                error.set(format!("The configuration text cannot be read: {e}"));
                return;
            }
        };
        error.set(String::new());
        let mut payload = serde_json::json!({
            "id": id_v,
            "priority": priority.get(),
            "enabled": enabled.get(),
            "kind": kind.get(),
            "config": cfg_value,
        });
        if let Some(problem) = rain_reset::reset_time_problem(&payload) {
            error.set(problem);
            return;
        }
        // On a RENAME carry the old id so the caller replaces the right slot,
        // migrates every reference (per-reading picks, forecast source, zone soil
        // bindings), and resolves the entry's redacted secrets from the old id.
        if is_rename {
            payload["old_id"] = serde_json::Value::String(original_id.clone());
        }
        on_commit.run(payload);
    });

    let save_bar = saved.map(|saved| {
        let stored = StoredValue::new(saved);
        let draft = move || {
            // Text that does not parse differs from any stored entry.
            let config = serde_json::from_str::<serde_json::Value>(&config_text.get()).ok();
            (id.get(), priority.get(), enabled.get(), config)
        };
        let as_stored = move || {
            stored.with_value(|s| {
                (
                    s["id"].as_str().unwrap_or("").to_string(),
                    s["priority"].as_i64().unwrap_or(50) as i32,
                    s["enabled"].as_bool().unwrap_or(true),
                    s.get("config").cloned(),
                )
            })
        };
        let unsaved = Memo::new(move |_| draft() != as_stored());
        let edits = RwSignal::new(0u32);
        Effect::new(move |_| {
            let _ = draft();
            edits.update(|n| *n += 1);
        });
        let on_discard = Callback::new(move |_: ()| {
            let (stored_id, stored_priority, stored_enabled, config) = as_stored();
            id.set(stored_id);
            id_touched.set(false);
            priority.set(stored_priority);
            enabled.set(stored_enabled);
            // The labeled fields follow this text.
            config_text.set(
                config
                    .and_then(|c| serde_json::to_string_pretty(&c).ok())
                    .unwrap_or_else(|| "{}".into()),
            );
            error.set(String::new());
        });
        view! {
            <SaveBar
                visible=unsaved
                saving=saving
                edits=edits
                problem=error
                on_save=on_save
                on_discard=on_discard
            />
        }
    });
    let has_bar = save_bar.is_some();

    view! {
        <div class="source-editor">
            <h2 class="source-editor__title">
                {if editing { friendly_source_name(&shown_id) } else { "Add a weather source".to_string() }}
            </h2>
            {editing.then(|| view! {
                <p class="source-editor__kind">{kind_pretty(&kind.get_untracked())}</p>
            })}
            <DeviceName
                id=id
                touched=id_touched
                automatic=Signal::derive(move || friendly_source_name(&kind.get()))
            />
            // On ADD the type is chosen here. On EDIT it is fixed: changing a
            // live source's kind would strand its stored keys.
            {(!editing).then(|| view! {
                <FormField
                    label="What kind of weather source is this?"
                    helptext="Without a station of your own, start with a weather forecast."
                >
                    <KindPicker value=kind/>
                </FormField>
            })}
            <div class="source-pick" aria-live="polite">
                <p class="source-pick__blurb">{move || kind_blurb(&kind.get())}</p>
                // Cloud weather services get the SHARED plain-language
                // descriptor (free/paid, API key, coverage), the same copy
                // the Settings per-field picker shows, so a non-expert knows
                // what NWS or OpenWeather are and whether they need a key.
                {move || cloud_service_descriptor(&kind.get()).map(|d| view! {
                    <p class="source-pick__blurb">{d}</p>
                })}
                {move || (!editing && is_recommended_default(&kind.get())).then(|| view! {
                    <p class="source-pick__zero-config">
                        <span class="recommended">"Recommended"</span>
                        "Free, needs no key and works at once."
                    </p>
                })}
                {editing.then(|| view! {
                    <p class="source-pick__blurb">
                        "For another type, remove this source and add a new one."
                    </p>
                })}
            </div>
            <Toggle
                checked=enabled
                id="source-enabled"
                label="Switched on"
                helptext="Off keeps it set up without reading it."
            />

            // PRIMARY editing surface: labeled, per-kind base-config fields
            // (host/port/base_url/tokens/api keys/poll cadence/model, ...),
            // rendered from the declarative field_schema and two-way-synced to
            // `config_text`. The text at the end is the escape hatch for keys not
            // in the schema (and re-seeds these inputs when edited directly).
            <FormPart title="Connection">
                {move || connection_hint(&kind.get())}
                <SourceConfigForm config_text=config_text kind=Signal::derive(move || kind.get())/>
                {move || soil_path_hint(&kind.get())}
            </FormPart>

            // Structured forms for the kinds that say per reading where it comes
            // from. Each operates on the same `config_text`, and never touches
            // the other keys (broker/auth, host/poll).
            {move || (kind.get() == "mqtt").then(|| view! {
                <FormPart title="Topics">
                    <MqttSoilSubscriptions config_text=config_text zone_slugs=zone_slugs/>
                </FormPart>
            })}
            {move || (kind.get() == "ecowitt_gw_poll").then(|| view! {
                <FormPart title="Soil probe calibration">
                    <EcowittSoilCalibration config_text=config_text/>
                </FormPart>
            })}
            {move || matches!(kind.get().as_str(), "http_webhook" | "rest_poll").then(|| view! {
                <FormPart title="Readings">
                    <WeatherFieldMapEditor config_text=config_text zone_slugs=zone_slugs/>
                </FormPart>
            })}
            {move || matches!(kind.get().as_str(), "yolink" | "tuya_cloud").then(|| view! {
                <FormPart title="Readings">
                    <DeviceFieldMapEditor config_text=config_text zone_slugs=zone_slugs kind=kind.get()/>
                </FormPart>
            })}
            {move || (kind.get() == "ha_passthrough").then(|| view! {
                <FormPart title="Readings">
                    <HaFieldMapEditor config_text=config_text/>
                </FormPart>
            })}

            <div class="nerd-only">
                <FormPart title="Starting rank">
                    <FormField
                        label="Rank"
                        helptext="The order of a reading nobody has sorted under Devices, Reading priority. The highest number comes first."
                    >
                        <NumberInput
                            value=Signal::derive(move || Some(f64::from(priority.get())))
                            on_input=Callback::new(move |v: Option<f64>| {
                                if let Some(v) = v {
                                    priority.set(v.round() as i32);
                                }
                            })
                            min=-100.0
                            max=200.0
                            step=1.0
                        />
                    </FormField>
                </FormPart>
            </div>
            <ConfigText
                config_text=config_text
                only_here=Signal::derive(move || matches!(kind.get().as_str(), "prometheus" | "influxdb"))
            />

            // With the bar, what stopped a save is said beside its Save.
            <FormActions why=Signal::derive(move || {
                if has_bar { String::new() } else { error.get() }
            })>
                <Button variant="secondary" on_click=Callback::new(move |_| on_cancel.run(()))>
                    "Cancel"
                </Button>
                {(!has_bar).then(|| view! {
                    <Button variant="primary" loading=saving on_click=Callback::new(move |_| on_save.run(()))>
                        {if editing { "Save changes" } else { "Add source" }}
                    </Button>
                })}
            </FormActions>
            {save_bar}
        </div>
    }
}

#[cfg(test)]
mod tests {
    /// A bound row always shows its zone. With no zone list (or a zone renamed
    /// since) the stored zone is still offered and selected, so the row never
    /// reads as unbound and a save keeps it.
    #[test]
    fn a_stored_zone_is_always_offered_and_selected() {
        let zones = vec![
            ("bed".to_string(), "Bed".to_string()),
            ("lawn".to_string(), "Lawn".to_string()),
        ];
        let opts = super::zone_select_options(zones.clone(), "lawn");
        assert_eq!(opts.iter().filter(|o| o.2).count(), 1);
        assert_eq!(opts[1], ("lawn".to_string(), "Lawn".to_string(), true));
        let lost = super::zone_select_options(Vec::new(), "planter_boxes_tree");
        assert_eq!(
            lost,
            [(
                "planter_boxes_tree".to_string(),
                "planter_boxes_tree (zone not found)".to_string(),
                true
            )]
        );
        let unbound = super::zone_select_options(zones, "");
        assert!(unbound.iter().all(|o| !o.2));
        assert_eq!(unbound.len(), 2);
    }

    #[test]
    fn zone_choices_read_slug_and_display_name() {
        let cfg = serde_json::json!({ "zones": {
            "back_garden_grass": { "display_name": "Garden Grass" },
            "shrubs": {}
        }});
        assert_eq!(
            super::zone_choices(&cfg),
            [
                ("back_garden_grass".to_string(), "Garden Grass".to_string()),
                ("shrubs".to_string(), "shrubs".to_string())
            ]
        );
    }

    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_kind_is_in_exactly_one_group() {
        // The grouped picker must show ALL of kind_options(): a kind that falls
        // out of every group would silently vanish from the add-source UI.
        let flat: BTreeSet<String> = kind_options().into_iter().map(|(v, _)| v).collect();
        let mut grouped: Vec<&'static str> = Vec::new();
        for (_title, _caption, kinds) in kind_groups() {
            grouped.extend(kinds);
        }
        let grouped_set: BTreeSet<String> = grouped.iter().map(|k| k.to_string()).collect();
        // No duplicates across (or within) groups.
        assert_eq!(
            grouped.len(),
            grouped_set.len(),
            "a kind appears in more than one picker group"
        );
        // Exact coverage of the canonical flat list.
        assert_eq!(
            grouped_set, flat,
            "grouped picker kinds must exactly match kind_options()"
        );
    }

    #[test]
    fn open_meteo_leads_its_group_and_is_recommended() {
        // Open-Meteo is the zero-config default: first in the cloud-weather group
        // and the single recommended pick.
        let cloud = kind_groups()
            .into_iter()
            .find(|(title, _, _)| *title == "Weather service")
            .expect("cloud weather group exists");
        assert_eq!(
            cloud.2.first().copied(),
            Some("open_meteo"),
            "Open-Meteo must be first in its group"
        );
        assert!(is_recommended_default("open_meteo"));
        // It is the ONLY recommended default.
        for (kind, _label) in kind_options() {
            assert_eq!(
                is_recommended_default(&kind),
                kind == "open_meteo",
                "only open_meteo should be the recommended default (got {kind})"
            );
        }
    }

    #[test]
    fn every_kind_has_a_real_blurb() {
        // Each kind needs a plain-language "what this does" line; the generic
        // fallback would mean a kind slipped through unlabeled.
        for (kind, label) in kind_options() {
            let blurb = kind_blurb(&kind);
            assert_ne!(
                blurb, "Provides weather data to LocalSky.",
                "kind `{kind}` ({label}) has only the generic blurb fallback"
            );
            assert!(!blurb.is_empty());
        }
    }

    #[test]
    fn kind_pretty_cloud_kinds_drop_the_forecast_suffix() {
        // Cloud sources are live current-conditions feeds, so kind_pretty must
        // read as a plain service name, never "... forecast" (the lagging copy).
        assert_eq!(kind_pretty("open_meteo"), "Open-Meteo");
        assert_eq!(kind_pretty("nws"), "National Weather Service");
        assert_eq!(kind_pretty("openweather"), "OpenWeather");
        assert_eq!(kind_pretty("pirate_weather"), "Pirate Weather");
        assert_eq!(kind_pretty("met_norway"), "MET Norway");
        assert_eq!(kind_pretty("weatherkit"), "Apple WeatherKit");
        for kind in [
            "open_meteo",
            "nws",
            "openweather",
            "pirate_weather",
            "met_norway",
            "weatherkit",
        ] {
            assert!(
                !kind_pretty(kind).to_lowercase().contains("forecast"),
                "kind_pretty(`{kind}`) still says forecast; cloud sources are live current conditions"
            );
        }
    }

    #[test]
    fn friendly_source_name_humanizes_at_the_presentation_boundary() {
        // Cloud services get their brand name (the owner's pain: "open_meteo"
        // should read "Open-Meteo" on the Sensors tab + conditions footer).
        assert_eq!(friendly_source_name("open_meteo"), "Open-Meteo");
        assert_eq!(friendly_source_name("nws"), "National Weather Service");
        // Local stations and gateways get the name on the box, never the raw tag.
        assert_eq!(friendly_source_name("tempest_udp"), "Tempest");
        assert_eq!(friendly_source_name("ecowitt_gw_poll"), "Ecowitt gateway");
        // An id the maps don't know is given back as words (the resolver never
        // hides it behind "Unknown").
        assert_eq!(friendly_source_name("some_future_kind"), "Some Future Kind");
        // Every canonical add-source kind resolves to a non-empty, non-"Unknown"
        // name, so no configured source ever renders a raw tag.
        for (kind, _label) in kind_options() {
            let name = friendly_source_name(&kind);
            assert!(!name.is_empty(), "kind `{kind}` resolved to an empty name");
            assert_ne!(name, "Unknown", "kind `{kind}` leaked the Unknown fallback");
        }
    }
}
