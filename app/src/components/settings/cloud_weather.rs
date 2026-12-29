// CloudWeatherServices, the cloud-weather experience for EVERY customer (with
// hardware or without).
//
// GUIDING PRINCIPLE: the customer turns ON weather feeds for their address;
// they never configure a merge engine. The whole point is HONESTY so they can
// judge the watering risk. Every fact on a row is read VERBATIM from the
// server's GET /api/config/source_catalog (handler in src/api/config.rs, backed
// by src/sources/cloud_catalog.rs); this client never duplicates the honesty
// copy. It only renders the catalog + wires the enable PUTs.
//
// THE HONEST RAIN SIGNAL comes from `rain_nature` (NOT the overall
// `data_nature`): Pirate and every model source say their rain is an estimate,
// and only a station gauge or NOAA MRMS says measured. We NEVER print the word
// "live" on a forecast.
//
// LAYOUT. A line that names the source that owns the rain reading right now,
// how it is known and its age; the coverage table; then EVERY provider as a
// plain row, grouped by what it takes to use it (On, Free in your region, Needs
// a key, Other regions). Nothing in the list opens or folds. What a row has no
// room for (cost, limits, attribution, the key field) is in one shared Sheet.
//
// ENABLE has two shapes:
//   * Keyless (open_meteo, nws, met_norway, noaa_mrms): a single Toggle on the
//     row. ON splices {id:kind, kind, enabled:true} into config.sources and PUTs
//     /api/config; the server's normalize_new_cloud_sources stamps region
//     priority + max_age (we NEVER compute priority client-side). OFF flips
//     enabled:false but keeps the entry.
//   * Keyed (pirate_weather, openweather): "Add key" opens the sheet, whose one
//     primary writes key + enabled:true in a single PUT; from then on the row
//     has the same switch. A kind with more than one key field routes to the
//     full SourceEditorPanel instead. We NEVER synthesize an enabled keyed entry
//     with a placeholder key (it would 401 and trip the degraded banner).
//
// WIZARD DRAFT MODE (`write_draft`, issue #7). Embedded in the setup wizard the
// panel edits the WIZARD DRAFT, not the live config: mid-wizard the live config
// typically still has NO location, so a live PUT would 422 on the
// location_unset validation rule before the user ever reaches the final Apply.
// With `write_draft=true` every enable/disable runs the SAME sources splice
// against GET/PUT /api/wizard/draft (echoing the draft's last_updated_epoch so
// a stale write 409s instead of clobbering), the rows' on/off state and the
// location callout overlay from the draft (see overlay_draft_onto_catalog),
// the catalog is asked for the place in the draft, and the saved choice goes
// live at the wizard's final Apply. The list is shorter there: what is free at
// this place, the host's own block for a weather station, what takes a key.
// What cannot be used at this place, the coverage table and the state of a
// running engine are for Settings.

use leptos::prelude::*;
use leptos::tachys::view::any_view::IntoAny;
use serde::Deserialize;

use crate::components::settings::RestartBanner;
use crate::components::ui::{Button, FormField, Icon, SecretInput, Sheet, SkeletonRows, Toggle};
use crate::components::units_fmt::{use_unit_prefs, UnitPrefs};
use crate::measure::Text;

/// One cloud weather kind as GET /api/config/source_catalog returns it: the
/// flattened honesty facts (CloudSourceMeta) plus the live per-deployment
/// wiring. Field names + the snake_case enum strings match the server's
/// `CloudCatalogEntry` (api/config.rs) + `CloudSourceMeta` (cloud_catalog.rs).
#[derive(Clone, Debug, Deserialize)]
pub struct CloudEntry {
    /// Stable kind tag (open_meteo / nws / noaa_mrms / openweather / ...). The
    /// key the enable PUT uses for {id:kind, kind} and the catalog joins on.
    pub kind: String,
    /// "observation" | "radar_qpe" | "nowcast" | "forecast", the OVERALL headline
    /// honesty axis for the whole feed (temp/wind/humidity, not just rain).
    pub data_nature: String,
    /// The HONEST nature of the CURRENT-RAIN signal specifically, which can
    /// differ from `data_nature`. THE ONE RAIN BADGE keys on this, never on
    /// `data_nature`: it is the mislabel fix for Pirate (whose rain is a model
    /// forecast even though its overall headline is a nowcast). Values:
    /// "observation" | "radar_qpe" | "nowcast" | "forecast".
    #[serde(default = "default_forecast_nature")]
    pub rain_nature: String,
    /// How live + how laggy "current" really is (verbatim catalog copy).
    pub real_time: String,
    /// How close to the user's yard the value resolves (verbatim).
    pub localization: String,
    /// The same sentence with its distances as values.
    #[serde(default)]
    pub localization_text: Text,
    /// The one honest watering-decision risk line (verbatim, rendered italic).
    pub watering_risk: String,
    /// "no_key" | "free_key" | "paid", the cost/friction axis.
    pub key_tier: String,
    /// True when the adapter emits a CURRENT rain scalar (every kind but Met.no).
    pub emits_current_rain: bool,
    /// True ONLY for Met.no: its rain probability is synthesized, not measured.
    pub pop_is_synthetic: bool,
    /// Honesty ranking, highest first; the catalog is already sorted by it.
    pub honesty_rank: i32,
    /// Best-rain-DECISION ranking for irrigation, highest first (a gauge on the
    /// yard ranks highest elsewhere ~100, then NOAA MRMS, NWS, Pirate, and so
    /// on). Drives the backup-chain ordering for the rain reading specifically.
    #[serde(default)]
    pub irrigation_rank: i32,
    /// The honest "why you might still want this" upgrade note, `Some` only for
    /// Pirate in CONUS (its free key sharpens temp/wind even though its rain is a
    /// forecast). Shown verbatim in RECOMMENDED, never auto-enabling the source.
    #[serde(default)]
    pub upgrade_reason: Option<String>,
    /// True when a one-click upgrade is offered (mirrors `upgrade_reason` being
    /// Some). The UI promotes the option without flipping it on.
    #[serde(default)]
    pub upgrade_available: bool,
    /// Canonical WeatherField names (snake_case) this kind emits as live current
    /// scalars (the capability matrix lights a column from these).
    #[serde(default)]
    pub live_current_fields: Vec<String>,
    /// The HONEST per-field data nature for EACH field this kind emits, as
    /// `(canonical_field_key, nature_string)` pairs over EXACTLY
    /// `live_current_fields` (same keys, same order). The CAPABILITY MATRIX reads
    /// this to TINT each lit cell by its own truth, the per-cell refinement the
    /// single overall `data_nature` cannot express: Pirate's `wind_mph` carries
    /// "nowcast" while its rain keys carry "forecast" in the SAME row. The nature
    /// strings are the SAME snake_case `CloudDataNature` wire values
    /// ("observation" / "radar_qpe" / "nowcast" / "forecast") the row already
    /// matches `data_nature` / `rain_nature` on. Serializes from the server's
    /// `field_natures` array of `[key, nature]` 2-tuples. Absent (older payload) =
    /// empty, so the matrix simply leaves cells untinted-but-lit, never panics.
    #[serde(default)]
    pub field_natures: Vec<(String, String)>,
    /// True when this kind is the region default here (the server derives this
    /// from `region::is_region_keyless_authority`: Open-Meteo always, NWS +
    /// NOAA MRMS in the US, Met.no in Europe/the Nordics). The "On by default
    /// here" marker AND the RECOMMENDED-section membership key on this.
    #[serde(default)]
    pub recommended_here: bool,
    /// True when this kind is region-APPROPRIATE at the deployment location (the
    /// softer collapse signal). False today only for Met.no outside Europe/the
    /// Nordics; true for every other kind everywhere. A region-INappropriate kind
    /// is tucked into the "More providers" fold. Defaults true so an older
    /// payload (or any kind the server omits the flag for) never gets hidden.
    #[serde(default = "default_true")]
    pub region_appropriate: bool,
    /// The region merge priority the server would seed; informational only (the
    /// UI never sets priority client-side).
    #[serde(default)]
    pub region_priority: i32,
    /// True when a source of this kind is already present AND enabled in config.
    #[serde(default)]
    pub already_configured: bool,
    /// True when a source of this kind exists in config REGARDLESS of enabled.
    /// The device-card list owns every configured source (on or off), so the
    /// "add coverage" discovery list filters on this to never double-show a
    /// disabled cloud source in both the device list and discovery.
    #[serde(default)]
    pub configured_present: bool,
    /// The honest 5-state source-status taxonomy for this kind right now, computed
    /// SERVER-SIDE by the shared `api::health::compute_source_status` fn that also
    /// drives /api/health, so the row word and the health rollup read ONE source of
    /// truth. One of "active" | "watching" | "standby" | "falling_through" |
    /// "offline" (the `SourceStatus::as_str` wire strings). The row maps this enum
    /// (plus which field this kind owns in `field_sources`, plus the enabled/key/
    /// region flags) to the single homeowner status WORD. Absent (older payload)
    /// reads the calm "watching" default, never a false fault.
    #[serde(default = "default_watching_status")]
    pub status: String,
}

/// serde default for `status`: an absent value reads as the calm "watching" state
/// (reachable, nothing to report), never a fault, so an older catalog payload can
/// never red a row.
fn default_watching_status() -> String {
    "watching".to_string()
}

/// serde default for `rain_nature`: an absent value reads as the honest
/// fallback, a forecast (never green, never "live").
fn default_forecast_nature() -> String {
    "forecast".to_string()
}

/// serde default for the `region_appropriate` flag: absent reads as appropriate,
/// so a kind the server does not annotate is never wrongly hidden.
fn default_true() -> bool {
    true
}

/// The GET /api/config/source_catalog payload.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CloudCatalog {
    #[serde(default)]
    pub lat: f64,
    #[serde(default)]
    pub lon: f64,
    #[serde(default)]
    pub cloud_sources: Vec<CloudEntry>,
}

/// The canonical "current" weather fields a cloud row can advertise, in a
/// stable display order, as (snake_case field name, short human label). The
/// compact capability SUMMARY ("Covers: temp, wind, humidity, rain") reads the
/// ones in `live_current_fields`; the per-field backup chain uses the same keys.
///
/// HONESTY INVARIANT: the field KEY is NEVER a hand-typed literal local to this
/// file. Each key is resolved from `sources_form::WEATHER_FIELD_OPTIONS`, the
/// canonical client-side `(WeatherField key, label)` list every source form
/// already shares. Those keys are pinned to the real `WeatherField` by an ssr
/// unit test (`every_field_option_is_a_real_weather_field` parses each via
/// `mqtt_subscribe::parse_weather_field`), and they ARE the snapshot's
/// `field_sources` / merge keys, so a listed field always maps to a real
/// reading. A UI label once drifted from the merge key (the Solar chip shipped
/// "solar_wm2" while the merge key is "solar_w_m2", so it read as permanently
/// dark even when Open-Meteo emitted solar); sourcing the key from the shared
/// canonical const makes that class of drift impossible. Only the short
/// capability LABEL and the display ORDER live here, addressed by canonical key.
fn capability_fields() -> Vec<(&'static str, &'static str)> {
    use crate::components::sources_form::WEATHER_FIELD_OPTIONS;
    // (canonical key, short label) in display order. The key is looked up in the
    // shared canonical list, so a typo here resolves to no key and is a
    // compile-visible empty set in tests, never a silently mislabeled one.
    const CHIPS: &[(&str, &str)] = &[
        ("air_temp_f", "Temp"),
        ("rh_pct", "Humidity"),
        ("wind_mph", "Wind"),
        ("rain_today_in", "Rain"),
        ("pressure_in_hg", "Pressure"),
        ("solar_w_m2", "Solar"),
        ("uv_index", "UV"),
    ];
    CHIPS
        .iter()
        .filter_map(|(key, label)| {
            // Resolve the key to the canonical entry so a field name cannot drift
            // from the merge layer (every WEATHER_FIELD_OPTIONS key is a real
            // WeatherField, enforced by the ssr unit test next to it).
            WEATHER_FIELD_OPTIONS
                .iter()
                .find(|(k, _)| k == key)
                .map(|(k, _)| (*k, *label))
        })
        .collect()
}

/// The canonical merge key the live RAIN reading is owned under in the
/// snapshot's `field_sources` map. Resolved from the shared capability list (the
/// "Rain" label), never a local literal, so it tracks the merge key the engine
/// actually writes. Falls back to the known key if the label is ever renamed.
fn rain_field_key() -> &'static str {
    capability_fields()
        .into_iter()
        .find(|(_, label)| *label == "Rain")
        .map(|(k, _)| k)
        .unwrap_or("rain_today_in")
}

/// The lowercase friendly word for a canonical capability field, for the
/// homeowner status line ("Feeding wind now"). Resolved off the same shared
/// capability label list the row + chain use, so it tracks the merge key and can
/// never drift. Falls back to the raw key only if a label is renamed away.
fn friendly_field_word(field_key: &str) -> String {
    capability_fields()
        .into_iter()
        .find(|(k, _)| *k == field_key)
        .map(|(_, label)| label.to_lowercase())
        .unwrap_or_else(|| field_key.to_string())
}

/// The single CALM homeowner status WORD for a row, mapped from the catalog
/// `status` enum PLUS which field this kind owns right now PLUS the enable / key /
/// region flags. Returns (semantic-color slug, the one word the homeowner reads).
/// This is the ONLY status text on the collapsed row: no pill, no sentence, one
/// weighted word in one semantic color (slug -> `cloud-word--<slug>` in main.scss).
///
/// Decision order (honest, never "stale"/"offline"/"error" for a calm state):
///   region-gated                         -> dim     "Not in your area"
///   not enabled, keyed                   -> warn    "Add key to turn on"
///   not enabled, keyless                 -> dim     "Off"
///   active, owns the rain field          -> owner   "Feeding rain now"
///   active, owns another field           -> owner   "Feeding <field> now"
///   standby                              -> neutral "On, standby"
///   watching                             -> neutral "Watching, no rain"
///   falling_through                      -> neutral "Quiet here right now"
///   offline (a true fault, enabled)      -> fault   "Not reachable right now"
///
/// `owned_rain` / `owned_other` are this kind's live field ownership read off the
/// snapshot `field_sources` (matched by friendly label), so the `active` word can
/// name the exact reading it is feeding. `status` is the verbatim catalog string.
///
/// Made `pub` so the Devices hub's weather-source cards reuse the EXACT same calm
/// word for a cloud source that is already configured (looked up in the catalog by
/// its `source_kind`), instead of inventing a second status vocabulary.
pub fn homeowner_status_word(
    status: &str,
    enabled: bool,
    keyless: bool,
    region_gated: bool,
    owned_rain: bool,
    owned_other_field: Option<String>,
) -> (&'static str, String) {
    // The off / gated cases are flag-driven, congruent with the contract: the
    // catalog reads `offline` for a not-enabled kind, but the homeowner word comes
    // off the enable + key + region flags, never the raw `offline` enum.
    if region_gated {
        return ("dim", "Not in your area".to_string());
    }
    if !enabled {
        return if keyless {
            ("dim", "Off".to_string())
        } else {
            ("warn", "Add key to turn on".to_string())
        };
    }
    match status {
        "active" => {
            if owned_rain {
                ("owner", "Feeding rain now".to_string())
            } else if let Some(field) = owned_other_field {
                ("owner", format!("Feeding {field} now"))
            } else {
                // Active per the catalog but the snapshot has not surfaced which
                // field yet (a refresh-timing gap); read the calm generic "now".
                ("owner", "Feeding readings now".to_string())
            }
        }
        "standby" => ("neutral", "On, standby".to_string()),
        "falling_through" => ("neutral", "Quiet here right now".to_string()),
        // A genuinely-unreachable enabled source is the ONLY fault word. Plain,
        // never the raw source id, never "stale"/"error".
        "offline" => ("fault", "Not reachable right now".to_string()),
        // watching (and any unknown value): the calm reachable-but-quiet default.
        _ => ("neutral", "Watching, no rain".to_string()),
    }
}

/// THE one honest rain badge, derived from `rain_nature` (NOT `data_nature`).
/// Returns (css-modifier slug, glyph name, word). Color + glyph + word together
/// (the a11y rule). The word "live" never appears on a Forecast.
///
///   * observation -> green "Measures rain"        (a real station gauge)
///   * radar_qpe   -> green/teal "Radar-measured rain" (gauge-corrected radar)
///   * nowcast     -> blue "Nowcast"               (live radar + station blend)
///   * forecast    -> amber "Forecast only"        (a model / ML estimate)
///
/// The eyebrow rain badge it built was retired from the row (the rain nature now
/// reads as plain prose in the expand via `rain_badge_meaning`), so this mapping
/// is kept only as the honesty CONTRACT GUARD its unit test exercises.
#[cfg(test)]
fn rain_badge(rain_nature: &str) -> (&'static str, &'static str, &'static str) {
    match rain_nature {
        "observation" => ("measures", "droplet", "Measures rain"),
        "radar_qpe" => ("radar", "activity", "Radar-measured rain"),
        "nowcast" => ("nowcast", "cloud-drizzle", "Nowcast"),
        // forecast (and any unknown value falls back to the honest default).
        _ => ("forecast", "cloud-sun", "Forecast only"),
    }
}

/// The plain-English hover meaning behind the rain badge, keyed off the same
/// `rain_nature`. No jargon, no em dashes.
fn rain_badge_meaning(rain_nature: &str) -> Text {
    Text::from_ours(match rain_nature {
        "observation" => {
            "Its rain reading is a real station gauge measurement. It can lag and \
             it is not your exact yard, but rain that registered actually fell."
        }
        "radar_qpe" => {
            "Its rain reading is gauge-corrected radar, observation grade. It \
             measures the rain that fell on a 1 km cell over your block, the best \
             off-yard read short of your own gauge."
        }
        "nowcast" => {
            "Its rain reading is a very-short-range analysis blending live radar \
             and station reports. Seconds of lag, a grid estimate."
        }
        // forecast (and any unknown value).
        _ => {
            "Its rain reading is a model or ML estimate for the current interval, \
             never a direct measurement. Treat it as a prediction, not proof."
        }
    })
}

/// How the live rain reading is known, for the status line, from the snapshot's
/// `rain_nature` ("measured" | "radar_qpe" | "model"). Distinct enum from the
/// catalog's per-kind `rain_nature`.
fn snapshot_rain_word(nature: &str) -> &'static str {
    match nature {
        "measured" => "measured",
        "radar_qpe" => "measured by radar",
        // model (and any unknown value): an honest estimate, never "live".
        _ => "estimated by a forecast model",
    }
}

/// The name of a weather service, the same on every page.
fn cloud_title(kind: &str) -> String {
    crate::components::sources_form::cloud_service_name(kind).to_string()
}

/// The provider get-a-key URL for a keyed kind. Shown next to the SecretInput so
/// the customer can fetch a key without leaving the page. None for keyless kinds.
fn get_a_key_url(kind: &str) -> Option<&'static str> {
    match kind {
        "pirate_weather" => Some("https://pirate-weather.apiable.io/"),
        "openweather" => Some("https://openweathermap.org/api"),
        "weatherkit" => Some("https://developer.apple.com/weatherkit/"),
        _ => None,
    }
}

/// True when a kind is keyless (a single Toggle enables it). The keyless kinds
/// need no account: Open-Meteo, NWS, NOAA MRMS, Met.no. Everything else is keyed.
fn is_keyless(kind: &str) -> bool {
    matches!(kind, "open_meteo" | "nws" | "met_norway" | "noaa_mrms")
}

/// True when a keyed kind takes more than one secret or field, so writing one
/// typed key would store an entry that cannot work: WeatherKit signs with FOUR
/// pieces (the server refuses it without all of them), and the station clouds
/// and Synoptic have fields of their own. These open the full
/// `SourceEditorPanel`. Pirate Weather + OpenWeather take a single `api_key`.
fn needs_full_editor(kind: &str) -> bool {
    !is_keyless(kind) && !matches!(kind, "pirate_weather" | "openweather")
}

/// The catalog for a place, or for the configured one.
#[cfg(feature = "hydrate")]
async fn fetch_catalog(place: Option<(f64, f64)>) -> Result<CloudCatalog, String> {
    use gloo_net::http::Request;
    let url = match place {
        Some((lat, lon)) => format!("/api/config/source_catalog?lat={lat}&lon={lon}"),
        None => "/api/config/source_catalog".to_string(),
    };
    let resp = Request::get(&url).send().await.map_err(|e| e.to_string())?;
    if !resp.ok() {
        let body = resp.text().await.unwrap_or_default();
        return Err(crate::components::settings_ui::load_error_message(
            resp.status(),
            &body,
        ));
    }
    resp.json::<CloudCatalog>().await.map_err(|e| e.to_string())
}

/// The place the wizard's draft names, once it is picked.
#[cfg(any(feature = "hydrate", test))]
fn draft_place(draft: &serde_json::Value) -> Option<(f64, f64)> {
    let of = |key: &str| {
        draft
            .pointer("/config/deployment/location")?
            .get(key)?
            .as_f64()
    };
    Some((of("lat")?, of("lon")?)).filter(|place| *place != (0.0, 0.0))
}

/// WIZARD DRAFT overlay for the catalog (issue #7). The server reads what is
/// set up from the LIVE config, which mid-wizard is NOT the config the user is
/// building: a location set on the wizard's location step and a source enabled
/// on this step both live in the DRAFT until the final Apply. In draft mode the
/// catalog, asked for the draft's place, is overlaid from GET
/// /api/wizard/draft before render:
///   * lat/lon read the draft's deployment.location, so a user who set their
///     location on the wizard step never sees a stale "set your location
///     first" callout;
///   * `already_configured` reads "a draft source of this kind exists AND is
///     enabled" (enabled defaults true, the config schema default), so the
///     toggles reflect the draft state;
///   * `configured_present` reads "the draft has it, on or off": a service with
///     a key that is switched off keeps its switch.
#[cfg(any(feature = "hydrate", test))]
fn overlay_draft_onto_catalog(catalog: &mut CloudCatalog, draft: &serde_json::Value) {
    if let Some(loc) = draft.pointer("/config/deployment/location") {
        if let (Some(lat), Some(lon)) = (
            loc.get("lat").and_then(|v| v.as_f64()),
            loc.get("lon").and_then(|v| v.as_f64()),
        ) {
            catalog.lat = lat;
            catalog.lon = lon;
        }
    }
    let empty = Vec::new();
    let sources = draft
        .pointer("/config/sources")
        .and_then(|s| s.as_array())
        .unwrap_or(&empty);
    for entry in catalog.cloud_sources.iter_mut() {
        let mut own = sources
            .iter()
            .filter(|s| s.get("kind").and_then(|k| k.as_str()) == Some(entry.kind.as_str()))
            .map(|s| s.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true))
            .peekable();
        entry.configured_present = own.peek().is_some();
        entry.already_configured = own.any(|enabled| enabled);
    }
}

/// The live per-field owner map off the irrigation snapshot's `field_sources`
/// (field_name -> the source id currently driving it), plus the live rain
/// reading's honest nature + the snapshot freshness, so the lead line + the row
/// states can tell "warming up" from "active owner" and name the rain owner with
/// its honest nature. Best-effort: defaults on any failure read as "warming up".
#[cfg(feature = "hydrate")]
#[derive(Clone, Debug, Default)]
struct LiveChain {
    /// field_name -> owning source id (the live winner right now).
    owners: std::collections::BTreeMap<String, String>,
    /// The honest nature of the live rain reading: "measured" | "radar_qpe" |
    /// "model" (off the snapshot's forecast.rain_nature). Default "model".
    rain_nature: String,
    /// UTC epoch of the most recent successful refresh; 0 = cold start.
    refresh_epoch: i64,
}

#[cfg(feature = "hydrate")]
async fn fetch_live_chain() -> LiveChain {
    use gloo_net::http::Request;
    let Ok(resp) = Request::get("/api/v1/irrigation/snapshot").send().await else {
        return Default::default();
    };
    let Ok(v) = resp.json::<serde_json::Value>().await else {
        return Default::default();
    };
    let owners = v
        .get("field_sources")
        .and_then(|o| o.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, val)| Some((k.clone(), val.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let rain_nature = v
        .get("forecast")
        .and_then(|f| f.get("rain_nature"))
        .and_then(|n| n.as_str())
        .unwrap_or("model")
        .to_string();
    let refresh_epoch = v
        .get("last_refresh_epoch")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    LiveChain {
        owners,
        rain_nature,
        refresh_epoch,
    }
}

/// One LOCAL (non-cloud) weather STATION entry as the chain reads it: the saved
/// config id, the friendly display name, the configured merge priority (a LAN
/// station seeds ~100, well above any cloud region priority), and the canonical
/// field keys it emits. The position-aware backup chain merges these into the
/// per-field candidate list so a PRIMARY station lands at its TRUE rank (the head
/// of every field it carries), never appended as a terminal "(last resort)".
#[derive(Clone, Debug, Default)]
pub struct StationEntry {
    /// The saved config source id (the merge key); also matched against the live
    /// `field_sources` owner so a station that is live-owning a field is bolded.
    pub id: String,
    /// The friendly display name (kind-pretty) shown in the chain.
    pub friendly_name: String,
    /// The configured merge priority (LAN station ~100). Higher wins.
    pub priority: i32,
    /// The canonical `field_overrides::field_name` keys this station emits, the
    /// SAME keys the cloud entries' `live_current_fields` use, so a station lands
    /// in the per-field candidate list for exactly the fields it covers.
    pub fields: Vec<String>,
}

/// The canonical LAN-station source kinds: a real station on the user's network
/// (or its hub cloud) that the merge ranks at ~100, ABOVE every cloud region
/// priority. These are the only `/api/config` source kinds the chain treats as a
/// LOCAL station candidate; every other kind is either a cloud catalog kind or a
/// generic mapping source that is not a station. Kept as one list so the chain
/// and any future caller agree on what "a station" is. Used by the hydrate-only
/// config fetch (and the unit tests), so it is gated to those builds.
#[cfg(any(feature = "hydrate", test))]
const LAN_STATION_KINDS: &[&str] = &[
    "tempest_udp",
    "tempest_ws",
    "ecowitt_local",
    "ecowitt_gw_poll",
    "davis_wll",
];

/// True when a `/api/config` source `kind` string is a LAN weather station (a
/// real station the merge ranks at ~100), so the chain reads it as the LOCAL
/// owner candidate rather than a cloud or generic-mapping source.
#[cfg(any(feature = "hydrate", test))]
fn is_lan_station_kind(kind: &str) -> bool {
    LAN_STATION_KINDS.contains(&kind)
}

/// The canonical field keys a LAN station of `kind` emits as live current
/// scalars, mirroring `runtime::source_field_names`' declared sets for the
/// stations so the client chain covers exactly the fields the station can own.
/// A full station carries the whole capability set (incl. Lightning for the
/// Tempest/Ecowitt families); Davis omits Lightning. Unknown kinds (never
/// reached, guarded by `is_lan_station_kind`) read empty.
#[cfg(any(feature = "hydrate", test))]
fn station_field_keys(kind: &str) -> Vec<&'static str> {
    match kind {
        "tempest_udp" | "tempest_ws" | "ecowitt_local" => vec![
            "air_temp_f",
            "rh_pct",
            "dew_point_f",
            "wind_mph",
            "wind_gust_mph",
            "wind_bearing_deg",
            "pressure_in_hg",
            "solar_w_m2",
            "uv_index",
            "rain_today_in",
            "rain_intensity_in_hr",
            "lightning_count",
        ],
        "ecowitt_gw_poll" => vec![
            "air_temp_f",
            "rh_pct",
            "dew_point_f",
            "wind_mph",
            "wind_gust_mph",
            "pressure_in_hg",
            "solar_w_m2",
            "uv_index",
            "rain_today_in",
            "rain_intensity_in_hr",
        ],
        // Davis WeatherLink Live: a full station minus the lightning channel.
        "davis_wll" => vec![
            "air_temp_f",
            "rh_pct",
            "dew_point_f",
            "wind_mph",
            "wind_gust_mph",
            "wind_bearing_deg",
            "pressure_in_hg",
            "solar_w_m2",
            "uv_index",
            "rain_today_in",
            "rain_intensity_in_hr",
        ],
        _ => Vec::new(),
    }
}

/// Fetch GET /api/config (via the shared `config_client`) and extract the
/// enabled non-cloud LAN STATION entries for the position-aware backup chain,
/// as `StationEntry { id, friendly_name, priority, fields }`. Same round-trip
/// every settings page uses; the priority round-trips on each source entry, and
/// the kind+config sit flattened (the `SourceKind` serde tag) so we read `kind`
/// directly. Only `is_lan_station_kind` entries that are enabled are returned;
/// a disabled or cloud/generic source is skipped. Best-effort: any failure
/// (network, non-2xx, malformed) reads as no station.
#[cfg(feature = "hydrate")]
async fn fetch_station_entries() -> Vec<StationEntry> {
    let Ok(cfg) = crate::components::config_client::get_config().await else {
        return Vec::new();
    };
    let Some(sources) = cfg.get("sources").and_then(|s| s.as_array()) else {
        return Vec::new();
    };
    sources
        .iter()
        .filter_map(|s| {
            let kind = s.get("kind").and_then(|k| k.as_str())?;
            if !is_lan_station_kind(kind) {
                return None;
            }
            // Default enabled=true (matches the config schema default) when the
            // flag is absent, so a hand-trimmed entry is not silently dropped.
            let enabled = s.get("enabled").and_then(|e| e.as_bool()).unwrap_or(true);
            if !enabled {
                return None;
            }
            let id = s.get("id").and_then(|i| i.as_str())?.to_string();
            // The priority the MERGE will use when the entry omits one,
            // read from the schema rather than assumed. This said 100
            // while the config default is 50, so an entry with no
            // explicit priority was drawn in the wrong place on the chain.
            let priority = s
                .get("priority")
                .and_then(|p| p.as_i64())
                .map(|p| p as i32)
                .unwrap_or(crate::config::schema::DEFAULT_SOURCE_PRIORITY);
            let friendly_name = crate::components::sources_form::friendly_source_name(kind);
            let fields = station_field_keys(kind)
                .into_iter()
                .map(|f| f.to_string())
                .collect();
            Some(StationEntry {
                id,
                friendly_name,
                priority,
                fields,
            })
        })
        .collect()
}

/// GET the live config, run a mutation on its `sources` array, PUT it back.
/// Same round-trip every settings page uses, so untouched config + secrets
/// survive (the server unredacts the sentinel). Returns the restart_reasons the
/// PUT carried (empty when the change hot-reloaded). NEVER computes priority:
/// the server's normalize_new_cloud_sources stamps region rank + max_age for any
/// source added on this write.
#[cfg(feature = "hydrate")]
async fn patch_sources<F>(mutate: F) -> Result<Vec<String>, String>
where
    F: Fn(&mut Vec<serde_json::Value>),
{
    let (_, outcome) = crate::components::config_client::change(|cfg| {
        let obj = cfg
            .as_object_mut()
            .ok_or_else(|| "config is not an object".to_string())?;
        let arr = obj
            .entry("sources")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .ok_or_else(|| "sources is not an array".to_string())?;
        mutate(arr);
        Ok(())
    })
    .await?;
    Ok(outcome.restart_reasons)
}

/// GET the WIZARD DRAFT, run the SAME `sources` mutation the live path uses on
/// draft.config.sources, PUT the whole draft back. The wizard-draft twin of
/// `patch_sources` (issue #7): mid-wizard the live config is not the config
/// the user is building, and a live PUT 422s on the unset location. The draft
/// round-trips VERBATIM except config.sources, so unknown fields survive, the
/// echoed `last_updated_epoch` satisfies the draft's optimistic-concurrency
/// check (a stale echo 409s instead of clobbering another writer), and any
/// secret the GET redacted rides back as the sentinel for the server to
/// unredact against the stored draft. A NEWLY typed key is the real secret,
/// never the sentinel, so the draft's unmatched-sentinel guard stays quiet.
/// NEVER computes priority, same as the live path: the entry rides without one
/// and the schema default carries it to Apply.
#[cfg(feature = "hydrate")]
async fn patch_draft_sources<F>(mutate: F) -> Result<(), String>
where
    F: FnOnce(&mut Vec<serde_json::Value>),
{
    use crate::components::setup::draft;
    // GET /api/wizard/draft always answers 200 (a default draft when none is
    // stored), so `None` here is a real failure (network, auth, server), never
    // "no draft yet". The shared client folds the status into that `None`, so
    // this path cannot echo the server's status word; it refuses to write
    // instead: PUTting a fresh default draft over a stored one would clobber
    // every earlier wizard step.
    let mut draft = draft::fetch().await.ok_or_else(|| {
        "Couldn't load your setup draft, so nothing was saved. Reload the page and try again."
            .to_string()
    })?;
    {
        let obj = draft
            .as_object_mut()
            .ok_or_else(|| "draft is not an object".to_string())?;
        let cfg = obj
            .entry("config")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or_else(|| "draft config is not an object".to_string())?;
        let arr = cfg
            .entry("sources")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
            .ok_or_else(|| "draft sources is not an array".to_string())?;
        mutate(arr);
    }
    draft::save(&draft).await
}

/// Route a sources splice to the store the panel is editing: the WIZARD DRAFT
/// when `write_draft` (no restart reasons; a draft change applies at the final
/// Apply), the live config otherwise. One switch so the three enable/disable
/// flows each own EXACTLY one splice, never a draft/live copy that can drift.
#[cfg(feature = "hydrate")]
async fn patch_sources_via<F>(write_draft: bool, mutate: F) -> Result<Vec<String>, String>
where
    F: Fn(&mut Vec<serde_json::Value>),
{
    if write_draft {
        patch_draft_sources(mutate).await.map(|()| Vec::new())
    } else {
        patch_sources(mutate).await
    }
}

/// Build the `config` block for a SINGLE-SECRET keyed kind from the secret the
/// customer typed. Only pirate_weather + openweather qualify: each takes one
/// `api_key`. WeatherKit is deliberately NOT here: it needs four pieces
/// (key_id, team_id, service_id, .p8), so a one-click that wrote only the .p8
/// with empty ids would 401 at Apple and be rejected by the server validator;
/// WeatherKit routes to the full source editor instead (see `needs_full_editor`
/// / `KeyedEnable`). A keyless kind, or any kind that needs the full editor,
/// needs no one-click config block (returns null).
#[cfg(feature = "hydrate")]
fn keyed_config(kind: &str, secret: &str) -> serde_json::Value {
    match kind {
        "pirate_weather" | "openweather" => serde_json::json!({ "api_key": secret }),
        _ => serde_json::Value::Null,
    }
}

/// The default `config` block for a keyless kind when first splicing it in. NWS +
/// Met.no want a User-Agent; Open-Meteo wants its forecast knobs; NOAA MRMS is
/// keyless with no scalar config (an empty object). The server validates +
/// normalizes, so these match the form's `default_config_text`.
#[cfg(feature = "hydrate")]
fn keyless_config(kind: &str) -> serde_json::Value {
    match kind {
        // Empty user_agent = the server-side adapter derives the real
        // per-install identity at request time. The one-click used to bake a
        // template contact ("you@example.com") that was sent verbatim to
        // api.weather.gov / api.met.no, with no form for the user to see it.
        "nws" | "met_norway" => serde_json::json!({ "user_agent": "" }),
        "open_meteo" => serde_json::json!({
            "forecast_days": 7,
            "forecast_hours": 48,
            "past_days": 3,
            "include_radar": true,
        }),
        // NOAA MRMS is keyless with no required scalar config; the server stamps
        // its product default. An empty object lets normalize fill the rest.
        "noaa_mrms" => serde_json::json!({}),
        _ => serde_json::Value::Null,
    }
}

/// Where a provider stands in the list. Every one of them is shown; the group
/// says what it takes to use it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ProviderGroup {
    SetUp,
    Free,
    NeedsKey,
    OtherRegions,
}

impl ProviderGroup {
    const ALL: [Self; 4] = [Self::SetUp, Self::Free, Self::NeedsKey, Self::OtherRegions];

    fn of(entry: &CloudEntry) -> Self {
        // On or off: one that is switched off keeps its key and its settings.
        if entry.already_configured || entry.configured_present {
            Self::SetUp
        } else if region_gated(entry) || !entry.region_appropriate {
            Self::OtherRegions
        } else if is_keyless(&entry.kind) {
            Self::Free
        } else {
            Self::NeedsKey
        }
    }

    /// Its group in the setup wizard, where a service stays in its place when
    /// it is turned on or off. None for one that cannot be used at this place.
    fn in_setup(entry: &CloudEntry) -> Option<Self> {
        let used = entry.already_configured || entry.configured_present;
        let usable = !region_gated(entry) && entry.region_appropriate;
        (used || usable).then(|| {
            if is_keyless(&entry.kind) {
                Self::Free
            } else {
                Self::NeedsKey
            }
        })
    }

    fn title(self) -> &'static str {
        match self {
            Self::SetUp => "Set up",
            Self::Free => "Free in your region",
            Self::NeedsKey => "Needs a key",
            Self::OtherRegions => "Other regions",
        }
    }
}

/// NWS and NOAA MRMS cover the US only, so elsewhere they cannot be used.
fn region_gated(entry: &CloudEntry) -> bool {
    matches!(entry.kind.as_str(), "nws" | "noaa_mrms") && !entry.recommended_here
}

/// How close to the yard the readings of a service are.
fn how_local(entry: &CloudEntry) -> Text {
    Text::of(&entry.localization, &entry.localization_text)
}

/// The one line a row carries: the readings a service has, then how close to
/// the yard they are (the catalog's own words).
fn adds_line(entry: &CloudEntry, prefs: UnitPrefs) -> String {
    let local = how_local(entry).show(prefs);
    let readings: Vec<String> = capability_fields()
        .into_iter()
        .filter(|(key, _)| entry.live_current_fields.iter().any(|f| f == key))
        .map(|(_, label)| match label {
            "UV" => label.to_string(),
            _ => label.to_lowercase(),
        })
        .collect();
    let mut line = readings.join(", ");
    if let Some(first) = line.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    match (line.is_empty(), local.is_empty()) {
        (true, _) => local,
        (false, true) => format!("{line}."),
        (false, false) => format!("{line}. {local}"),
    }
}

/// What a service costs, and what to know about its key.
fn key_facts(entry: &CloudEntry) -> (&'static str, Option<&'static str>) {
    match entry.key_tier.as_str() {
        "no_key" => ("Free, no key needed", None),
        "free_key" => (
            "Free key",
            Some("Heads up: the free key rides in the request URL."),
        ),
        // paid (and any unknown): the conservative honest default.
        _ => (
            "Paid",
            Some(match entry.kind.as_str() {
                "weatherkit" => "An Apple Developer account, 99 dollars a year.",
                "openweather" => {
                    "One Call API subscription (OneCall 4.0 at checkout): first 1,000 calls a day \
                     free."
                }
                _ => "A card on file with the provider.",
            }),
        ),
    }
}

/// Put the focus back on a provider's switch after its row was drawn again,
/// without moving the page.
#[cfg(feature = "hydrate")]
async fn focus_switch(kind: &str) {
    use wasm_bindgen::JsCast;
    gloo_timers::future::TimeoutFuture::new(0).await;
    let Some(switch) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| {
            d.query_selector(&format!("[data-provider=\"{kind}\"] .ui-toggle__switch"))
                .ok()
                .flatten()
        })
        .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    else {
        return;
    };
    let opts = web_sys::FocusOptions::new();
    opts.set_prevent_scroll(true);
    let _ = switch.focus_with_options(&opts);
}

/// The catalog panel. Owns the catalog fetch + the live chain, renders the
/// section header + the lead "rain right now" line + the scannable provider LIST
/// (split RECOMMENDED / More), then the read-only backup chain beneath it.
/// First-class for every customer: a `for_hardware` host (a local
/// weather_gateway exists) sees the same list framed as a complement / backup, a
/// no-hardware host sees it as the primary path.
///
/// `on_changed` lets the host (Devices hub) refresh its device list after an
/// enable/disable PUT lands.
#[component]
pub fn CloudWeatherServices(
    /// True when the customer already has a local weather station. Only changes
    /// the framing copy (local sensors outrank cloud, cloud complements/backs
    /// up); the list + every honesty element is identical either way.
    #[prop(into, default = Signal::derive(|| false))]
    for_hardware: Signal<bool>,
    /// Whether to render the read-only backup-chain visualization beneath the
    /// provider list. Default `true` (the Settings/Devices posture, where a
    /// running engine has live owners to show). The WIZARD passes `false`: at
    /// setup there is no running engine to derive live owners from, and the
    /// hero + matrix + toggles already tell the capability truth, so the
    /// operational chain would only add noise. Strictly additive: the panel API
    /// is not forked, the wizard just hides one section.
    #[prop(default = true)]
    show_chain: bool,
    /// True when the panel edits the WIZARD DRAFT instead of the live config
    /// (the setup wizard's sources step embeds it this way). Mid-wizard the
    /// live config typically still has NO location, so a live PUT would 422 on
    /// the location_unset validation rule before the user ever reaches Apply
    /// (issue #7). In draft mode every enable/disable runs the same sources
    /// splice against GET/PUT /api/wizard/draft, and the rows' on/off state +
    /// the location callout overlay from the draft. Nothing live consumes the
    /// change, so there is no restart banner, and the switch itself says what
    /// was saved. Default false: the Settings/Devices posture PUTs the live
    /// config exactly as before.
    #[prop(default = false)]
    write_draft: bool,
    /// Fired after a successful enable/disable PUT so the host can refresh.
    #[prop(into, optional)]
    on_changed: Option<Callback<()>>,
    /// Asked to open the FULL source editor for a kind (the kind string).
    /// Multi-field keyed sources (WeatherKit) cannot use the single-SecretInput
    /// one-click flow without writing a dead, 401-ing entry, so they route here
    /// instead; the host (Devices hub) opens its `SourceEditorPanel` prefilled
    /// with that kind. None when no host wired it (the simple one-click stays
    /// the only path; a multi-field row then shows a disabled control + a note,
    /// never a one-click that would save a dead source).
    #[prop(into, optional)]
    on_edit_full: Option<Callback<String>>,
    /// Open the editor of the entry a kind already has in the config.
    #[prop(into, optional)]
    on_edit: Option<Callback<String>>,
    /// Remove the entry a kind has in the config, its key with it. The host
    /// clears what pointed at it and offers Undo.
    #[prop(into, optional)]
    on_remove: Option<Callback<String>>,
    /// A monotonic bump the HOST raises after it toggles/removes a source from the
    /// device-card list, so this panel refetches its catalog + chain. Without it,
    /// removing a source from the list would leave it stale in this panel's matrix
    /// + discovery (the two own separate catalog signals).
    #[prop(into, default = Signal::derive(|| 0u32))]
    reload_trigger: Signal<u32>,
    /// Setup only: the block between the free services and the ones with a key.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let catalog: RwSignal<CloudCatalog> = RwSignal::new(CloudCatalog::default());
    let loaded = RwSignal::new(false);
    let error = RwSignal::new(String::new());
    // Live per-field ownership off the snapshot, for the lead line + the "active
    // owner" / "backup" row states + the backup chain ownership strip.
    let live_owners: RwSignal<std::collections::BTreeMap<String, String>> =
        RwSignal::new(std::collections::BTreeMap::new());
    // The honest nature of the live rain reading right now ("measured" |
    // "radar_qpe" | "model"), off the snapshot's forecast.rain_nature.
    let live_rain_nature: RwSignal<String> = RwSignal::new("model".to_string());
    let live_refresh: RwSignal<i64> = RwSignal::new(0);
    // The enabled LOCAL (non-cloud) weather STATION entries off /api/config, for
    // the position-aware backup chain: a PRIMARY station merges into the per-field
    // candidate list at its TRUE priority (~100) so it reads as the HEAD of every
    // field it carries, never appended as a terminal "(last resort)".
    let stations: RwSignal<Vec<StationEntry>> = RwSignal::new(Vec::new());
    // A monotonic bump to re-fetch the catalog + live chain after a PUT.
    let reload = RwSignal::new(0u32);
    let saving = RwSignal::new(false);
    let result_msg = RwSignal::new(String::new());
    let result_ok = RwSignal::new(false);
    // Persistent, dismissible restart-required banner (a newly enabled source
    // needs a boot-wired refresher); routine toggles hot-reload and leave it
    // empty. Reset on each restart-required save.
    let restart_reasons: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    let restart_dismissed = RwSignal::new(false);
    // The provider whose switch was just used: turning one on moves its row to
    // another group, and the focus goes with it.
    let refocus: RwSignal<Option<String>> = RwSignal::new(None);

    // reload_trigger is consumed only by the hydrate-gated fetch effect below.
    #[cfg(not(feature = "hydrate"))]
    let _ = reload_trigger;

    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            let _ = reload.get();
            // Also refetch when the HOST bumps its trigger (a device-card
            // toggle/remove), so this panel's matrix + discovery never go stale.
            let _ = reload_trigger.get();
            wasm_bindgen_futures::spawn_local(async move {
                // Mid-wizard the live config is not what the user is building:
                // the draft says where the home is and what is on. A draft that
                // does not load leaves the catalog as the server computed it.
                let draft = if write_draft {
                    crate::components::setup::draft::fetch().await
                } else {
                    None
                };
                let listed = fetch_catalog(draft.as_ref().and_then(draft_place));
                // Asked for together and shown together. The station entries
                // come off the config the PUTs round-trip, so a station's TRUE
                // priority drives its rank in the chain.
                let (listed, live) = futures::future::join(listed, async {
                    if write_draft {
                        return None;
                    }
                    Some(futures::future::join(fetch_live_chain(), fetch_station_entries()).await)
                })
                .await;
                if let Some((live, entries)) = live {
                    live_owners.set(live.owners);
                    live_rain_nature.set(live.rain_nature);
                    live_refresh.set(live.refresh_epoch);
                    stations.set(entries);
                }
                match listed {
                    Ok(mut c) => {
                        if let Some(draft) = &draft {
                            overlay_draft_onto_catalog(&mut c, draft);
                        }
                        catalog.set(c);
                        error.set(String::new());
                        if let Some(kind) = refocus.try_update(Option::take).flatten() {
                            focus_switch(&kind).await;
                        }
                    }
                    Err(e) => error.set(e),
                }
                loaded.set(true);
            });
        });
    }
    #[cfg(not(feature = "hydrate"))]
    {
        let _ = (
            reload,
            error,
            live_owners,
            live_rain_nature,
            live_refresh,
            stations,
            on_changed,
            refocus,
        );
    }

    // One sheet for every provider: its facts and, for one that takes a key,
    // the key itself.
    let sheet_open = RwSignal::new(false);
    let sheet_kind = RwSignal::new(String::new());
    let secret = RwSignal::new(String::new());
    let open_sheet = Callback::new(move |kind: String| {
        secret.set(String::new());
        result_msg.set(String::new());
        sheet_kind.set(kind);
        sheet_open.set(true);
    });

    // Why the last save was refused, for the sheet it was made in.
    let failed = move || {
        if result_ok.get() {
            String::new()
        } else {
            result_msg.get()
        }
    };

    // After any PUT: refresh result, raise/clear the restart banner, bump reload,
    // and notify the host. Shared by every row's enable/disable path. Only the
    // hydrate build drives a PUT, so the ssr build never calls it. A change to
    // the wizard draft waits for the final Apply, so there is no restart to
    // speak of, and the switch that moved is the confirmation.
    #[cfg_attr(not(feature = "hydrate"), allow(unused_variables))]
    let apply_result = move |outcome: Result<Vec<String>, String>| {
        saving.set(false);
        match outcome {
            Ok(reasons) => {
                sheet_open.set(false);
                // The closed sheet stays in the page, so the key goes now.
                secret.set(String::new());
                result_ok.set(true);
                if !write_draft {
                    result_msg.set(crate::voice::SAVED_LIVE.to_string());
                    restart_dismissed.set(false);
                    restart_reasons.set(reasons);
                }
                if let Some(cb) = on_changed {
                    cb.run(());
                }
                reload.update(|n| *n += 1);
            }
            Err(e) => {
                result_ok.set(false);
                result_msg.set(e);
                // Draw the rows again from what is stored, so a switch does
                // not stand where the save did not follow.
                catalog.update(|_| {});
            }
        }
    };

    // Turn a kind on or off: flip its entry, or add {id:kind, kind, enabled,
    // config} the first time a keyless one is turned on. The server stamps the
    // region priority. A kind with a key keeps it, so turning it back on needs
    // no retype.
    #[allow(unused_variables)]
    let set_enabled = Callback::new(move |(kind, on): (String, bool)| {
        #[cfg(feature = "hydrate")]
        {
            saving.set(true);
            result_msg.set(String::new());
            refocus.set(Some(kind.clone()));
            wasm_bindgen_futures::spawn_local(async move {
                let kind_for_mut = kind.clone();
                let outcome = patch_sources_via(write_draft, move |arr| {
                    if let Some(slot) = arr
                        .iter_mut()
                        .find(|s| s.get("kind").and_then(|v| v.as_str()) == Some(&kind_for_mut))
                    {
                        // Flip the existing entry; keep its config + any
                        // server-stamped priority untouched.
                        if let Some(obj) = slot.as_object_mut() {
                            obj.insert("enabled".into(), serde_json::Value::Bool(on));
                        }
                    } else if on {
                        // First add. NEVER set priority; normalize stamps it.
                        arr.push(serde_json::json!({
                            "id": kind_for_mut,
                            "kind": kind_for_mut,
                            "enabled": true,
                            "config": keyless_config(&kind_for_mut),
                        }));
                    }
                })
                .await;
                apply_result(outcome);
            });
        }
    });

    // Enable a KEYED kind with the secret the customer typed: write key +
    // enabled:true in a SINGLE PUT (never a placeholder-key entry that 401s).
    // An entry that exists keeps the rest of its config.
    #[allow(unused_variables)]
    let save_key = Callback::new(move |()| {
        #[cfg(feature = "hydrate")]
        {
            let typed = secret.get_untracked();
            if typed.trim().is_empty() || saving.get_untracked() {
                return;
            }
            saving.set(true);
            result_msg.set(String::new());
            let kind_for_mut = sheet_kind.get_untracked();
            wasm_bindgen_futures::spawn_local(async move {
                let outcome = patch_sources_via(write_draft, move |arr| {
                    let cfg = keyed_config(&kind_for_mut, &typed);
                    if let Some(slot) = arr
                        .iter_mut()
                        .find(|s| s.get("kind").and_then(|v| v.as_str()) == Some(&kind_for_mut))
                        .and_then(|s| s.as_object_mut())
                    {
                        slot.insert("enabled".into(), serde_json::Value::Bool(true));
                        match (
                            slot.get_mut("config").and_then(|c| c.as_object_mut()),
                            cfg.as_object(),
                        ) {
                            (Some(stored), Some(new)) => stored.extend(new.clone()),
                            _ => {
                                slot.insert("config".into(), cfg);
                            }
                        }
                    } else {
                        arr.push(serde_json::json!({
                            "id": kind_for_mut,
                            "kind": kind_for_mut,
                            "enabled": true,
                            "config": cfg,
                        }));
                    }
                })
                .await;
                apply_result(outcome);
            });
        }
    });

    let rows_of = move |group: ProviderGroup| {
        catalog
            .with(|c| c.cloud_sources.clone())
            .into_iter()
            .filter(|entry| {
                if write_draft {
                    ProviderGroup::in_setup(entry) == Some(group)
                } else {
                    ProviderGroup::of(entry) == group
                }
            })
            .map(|entry| {
                view! {
                    <CloudRow
                        entry=entry
                        live_owners=live_owners
                        set_enabled=set_enabled
                        open_sheet=open_sheet
                        on_edit=on_edit
                        on_remove=on_remove
                        in_setup=write_draft
                    />
                }
            })
            .collect::<Vec<_>>()
    };
    // The rest of the setup step waits with the list (`_panels.scss`).
    let loading = move || {
        (!loaded.get()).then(|| {
            view! {
                <p class="sr-only" role="status">"Loading weather services\u{2026}"</p>
                <SkeletonRows count=6/>
            }
        })
    };

    // Every provider the server knows, in its group. An empty group has no
    // heading.
    let groups = move || {
        ProviderGroup::ALL
            .into_iter()
            .filter_map(|group| {
                let rows = rows_of(group);
                (!rows.is_empty()).then(|| {
                    view! {
                        <section class="cloud-group">
                            <h3 class="cloud-group__title">{group.title()}</h3>
                            <ul class="cloud-group__list">{rows}</ul>
                        </section>
                    }
                })
            })
            .collect_view()
    };

    // Location gate, surfaced BEFORE the first failed save: every cloud
    // provider fetches for the configured coordinates, and the config
    // validator refuses to save while location is 0,0 (issue #6). In wizard
    // draft mode the coordinates overlay from the DRAFT (issue #7).
    let location_callout = move || {
        let unset = loaded.get() && catalog.with(|c| c.lat == 0.0 && c.lon == 0.0);
        unset.then(|| {
            // In wizard draft mode the fix lives on the wizard's own location
            // step, not the settings page.
            let (href, why) = if write_draft {
                (
                    "/setup/location",
                    "What is free depends on where you are. Pick your place first. ",
                )
            } else {
                (
                    "/settings/location",
                    "Set your location first: weather services fetch for your coordinates, \
                     and settings cannot be saved while the location is unset. ",
                )
            };
            view! {
                <p class="cloud-weather__callout">
                    <Icon name="alert-triangle" size=16/>
                    <span>
                        {why}
                        <a href=href>"Set location"</a>
                    </span>
                </p>
            }
        })
    };

    // True once ANY source is on, a local station OR an enabled cloud entry.
    // Until then the status line and the table have nothing to say.
    let any_source_on = move || {
        !stations.get().is_empty()
            || catalog.with(|c| c.cloud_sources.iter().any(|e| e.already_configured))
    };

    // Where the rain reading comes from right now, how it is known, how old.
    let status_line = move || {
        match live_owners.with(|o| o.get(rain_field_key()).cloned()) {
            Some(label) => {
                let owner = crate::components::sources_form::friendly_source_name(&label);
                let known = snapshot_rain_word(&live_rain_nature.get());
                let ago = relative_ago(live_refresh.get());
                view! {
                    "Rain right now comes from " <strong>{owner}</strong>
                    {format!(": {known}, updated {ago}.")}
                }
                .into_any()
            }
            // Nothing owns rain yet: warming up, never a false "live" claim.
            None => view! {
                "No rain reading yet. This line names the source once one reports rain."
            }
            .into_any(),
        }
    };

    let sheet_body = move || {
        let kind = sheet_kind.get();
        let entry = catalog.with(|c| c.cloud_sources.iter().find(|e| e.kind == kind).cloned())?;
        let edit_full = Callback::new(move |kind: String| {
            sheet_open.set(false);
            if let Some(open) = on_edit_full {
                open.run(kind);
            }
        });
        Some(view! {
            <ProviderSheet
                entry=entry
                live_owners=live_owners
                secret=secret
                saving=saving
                problem=Signal::derive(failed)
                save_key=save_key
                on_edit_full=on_edit_full.map(|_| edit_full)
            />
        })
    };

    let load_error = move || {
        let e = error.get();
        (!e.is_empty()).then(|| {
            view! {
                <p class="setup-result setup-result--err" role="alert">
                    {format!("Couldn't load the weather services: {e}")}
                </p>
            }
        })
    };
    let save_result = move || {
        let m = result_msg.get();
        (!m.is_empty()).then(|| {
            let cls = if result_ok.get() {
                "setup-result setup-result--ok"
            } else {
                "setup-result setup-result--err"
            };
            view! { <p class=cls role="status">{m}</p> }
        })
    };
    let sheet = view! {
        <Sheet open=sheet_open title=Signal::derive(move || cloud_title(&sheet_kind.get()))>
            {sheet_body}
        </Sheet>
    };

    if write_draft {
        let block = move |group: ProviderGroup, lede: &'static str| {
            let rows = rows_of(group);
            (!rows.is_empty()).then(|| {
                view! {
                    <section class="setup-sources-block entity-stripe entity-stripe--source">
                        <div class="setup-sources-block__head">
                            <h3 class="setup-sources-block__title">{group.title()}</h3>
                            <p class="setup-sources-block__lede">{lede}</p>
                        </div>
                        <ul class="cloud-group__list">{rows}</ul>
                    </section>
                }
            })
        };
        return view! {
            <div class="cloud-weather-step" class:is-loading=move || !loaded.get()>
                {location_callout}
                {load_error}
                {save_result}
                {loading}
                {move || block(
                    ProviderGroup::Free,
                    "No account needed. Turn off what you do not want.",
                )}
                {children.map(|station| station())}
                {move || block(
                    ProviderGroup::NeedsKey,
                    "Only if you have an account with one of them.",
                )}
                {sheet}
            </div>
        }
        .into_any();
    }

    view! {
        <section class="cloud-weather" class:is-loading=move || !loaded.get()>
            <h2 class="sr-only">"Weather services"</h2>
            <Show when=move || loaded.get() fallback=|| view! { <SkeletonRows count=6/> }>
            {location_callout}
            {move || any_source_on().then(|| view! {
                <p class="cloud-weather__status" role="status">{status_line}</p>
            })}
            <p class="cloud-weather__lede">{move || if for_hardware.get() {
                "Your weather station always wins for the readings it covers; a service fills the \
                 rest, or takes over if it goes quiet."
            } else {
                "Free services need no account, and the default for your region is already on."
            }}</p>

            <RestartBanner reasons=restart_reasons dismissed=restart_dismissed/>
            {save_result}
            {load_error}

            {move || any_source_on().then(|| view! { <CapabilityMatrix catalog=catalog/> })}
            <div class="panel">{groups}</div>

            // Off everywhere (`show_chain=false`): Reading priority is the one
            // home for which source provides a reading. Kept for a host that
            // wants the read-only picture.
            {move || (show_chain && any_source_on()).then(|| view! {
                <ActiveChain
                    catalog=catalog
                    stations=stations
                    live_owners=live_owners
                />
            })}
            </Show>
            {sheet}
        </section>
    }
    .into_any()
}

/// The class a lit cell's dot is tinted with, from that reading's own nature
/// (the shared snake_case CloudDataNature wire values).
fn nature_class(nature: &str) -> &'static str {
    match nature {
        // Measured (a real gauge) and radar QPE both read healthy green.
        "observation" | "radar_qpe" => "cloud-matrix__dot cloud-matrix__dot--measured",
        "nowcast" => "cloud-matrix__dot cloud-matrix__dot--nowcast",
        // Forecast (and any unknown) reads the amber "needs judgement" tone.
        _ => "cloud-matrix__dot cloud-matrix__dot--forecast",
    }
}

/// Which provider covers which reading: one row per ENABLED provider, one
/// column per current reading, a dot tinted by that reading's own nature. It
/// reads the same catalog fields the rows do, so it cannot drift from the merge.
#[component]
fn CapabilityMatrix(catalog: RwSignal<CloudCatalog>) -> impl IntoView {
    let table = move || {
        let fields = capability_fields();
        let enabled: Vec<CloudEntry> = catalog.with(|c| {
            c.cloud_sources
                .iter()
                .filter(|e| e.already_configured)
                .cloned()
                .collect()
        });
        if enabled.is_empty() {
            return view! {
                <p class="empty-note">"Turn on a weather service to compare what each reading covers."</p>
            }
            .into_any();
        }
        let head_cells = fields
            .iter()
            .map(|(_, label)| view! { <th scope="col">{*label}</th> })
            .collect_view();
        let body_rows = enabled
            .iter()
            .map(|e| {
                let cells = fields
                    .iter()
                    .map(|(key, label)| {
                        let cell = if e.live_current_fields.iter().any(|f| f == key) {
                            // Falls back to the row's headline nature.
                            let nature = e
                                .field_natures
                                .iter()
                                .find(|(k, _)| k == key)
                                .map_or(e.data_nature.as_str(), |(_, n)| n.as_str());
                            view! {
                                <span role="img" aria-label=format!("{label}: covered") class=nature_class(nature)></span>
                            }
                            .into_any()
                        } else {
                            view! {
                                <span role="img" aria-label=format!("{label}: not covered") class:u-faint=true>"-"</span>
                            }
                            .into_any()
                        };
                        view! { <td>{cell}</td> }
                    })
                    .collect_view();
                view! { <tr><th scope="row">{cloud_title(&e.kind)}</th>{cells}</tr> }
            })
            .collect_view();
        view! {
            // On a phone the table is wider than the page: it scrolls by itself,
            // and a keyboard can reach it to do so.
            <div class="cloud-matrix__scroll" tabindex="0" role="region" aria-label="What each service covers">
                <table class="cloud-matrix__table">
                    <thead><tr><th scope="col">"Provider"</th>{head_cells}</tr></thead>
                    <tbody>{body_rows}</tbody>
                </table>
            </div>
        }
        .into_any()
    };

    view! {
        <section class="panel">
            <h3 class="cloud-group__title">"What each service covers"</h3>
            {table}
            <p class="cloud-matrix__legend">
                <span><i class=nature_class("observation")></i>"Measured"</span>
                <span><i class=nature_class("nowcast")></i>"Nowcast"</span>
                <span><i class=nature_class("forecast")></i>"Forecast"</span>
                <a
                    href=crate::docs::doc_url("provider-matrix")
                    target="_blank"
                    rel="noopener noreferrer"
                >
                    "Full comparison \u{2192}"
                </a>
            </p>
        </section>
    }
}

/// "2 min ago", from a UTC epoch. 0 (cold start) reads "just now" so nothing
/// shows a nonsense age before the first refresh. The ssr build never renders
/// a live age, so it returns a stable placeholder.
#[cfg(feature = "hydrate")]
pub(crate) fn relative_ago(epoch: i64) -> String {
    if epoch <= 0 {
        return "just now".to_string();
    }
    let secs = ((js_sys::Date::now() / 1000.0) as i64 - epoch).max(0);
    match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=172_799 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

#[cfg(not(feature = "hydrate"))]
pub(crate) fn relative_ago(_epoch: i64) -> String {
    "just now".to_string()
}

/// One provider: its name, what it adds, its state, and at the right end the
/// switch or the key button. Nothing in it opens.
#[component]
fn CloudRow(
    entry: CloudEntry,
    live_owners: RwSignal<std::collections::BTreeMap<String, String>>,
    set_enabled: Callback<(String, bool)>,
    open_sheet: Callback<String>,
    on_edit: Option<Callback<String>>,
    on_remove: Option<Callback<String>>,
    /// In the wizard nothing runs yet: on or off is all there is to say, and
    /// what there is to know about a service is in Settings.
    in_setup: bool,
) -> impl IntoView {
    let prefs = use_unit_prefs();
    let adds = entry.clone();
    let kind = entry.kind.clone();
    let title = cloud_title(&kind);
    let enabled = entry.already_configured;
    // In the config, on or off: its key is stored, and its switch can go back on.
    let present = enabled || entry.configured_present;
    let keyless = is_keyless(&kind);
    let gated = region_gated(&entry);

    // Its state: the calm homeowner word for a service in use, what it costs
    // for one without a key.
    let status = entry.status.clone();
    let tier = key_facts(&entry).0;
    // `live_owners` holds source ids; ids and kinds meet in the name.
    let friendly = crate::components::sources_form::friendly_source_name(&kind);
    let state = move || {
        let (slug, word) = if !keyless && !present {
            ("dim", tier.to_string())
        } else if in_setup {
            if enabled {
                ("owner", "On".to_string())
            } else {
                ("dim", "Off".to_string())
            }
        } else {
            let owns = |field: &str| {
                live_owners.with(|o| {
                    o.get(field).is_some_and(|owner| {
                        crate::components::sources_form::friendly_source_name(owner) == friendly
                    })
                })
            };
            let other = capability_fields()
                .into_iter()
                .find(|(field, _)| *field != rain_field_key() && owns(field))
                .map(|(field, _)| friendly_field_word(field));
            // A stored key that is switched off reads "Off", not "Add key".
            homeowner_status_word(
                &status,
                enabled,
                keyless || present,
                gated,
                owns(rain_field_key()),
                other,
            )
        };
        view! { <span class=format!("cloud-word cloud-word--{slug}")>{word}</span> }
    };

    let run = |cb: Callback<String>| {
        let kind = kind.clone();
        Callback::new(move |_: leptos::ev::MouseEvent| cb.run(kind.clone()))
    };
    let control = if keyless || present {
        let kind = kind.clone();
        view! {
            <Toggle
                checked=RwSignal::new(enabled)
                label=format!("Use {title}")
                disabled=gated && !enabled
                on_change=Callback::new(move |on| set_enabled.run((kind.clone(), on)))
            />
        }
        .into_any()
    } else {
        view! {
            <Button
                variant="secondary"
                size="sm"
                aria_label=format!("Add key for {title}")
                on_click=run(open_sheet)
            >
                "Add key"
            </Button>
        }
        .into_any()
    };
    let quiet = |label: &'static str,
                 spoken: String,
                 on_click: Callback<leptos::ev::MouseEvent>| {
        view! { <Button variant="ghost" size="sm" aria_label=spoken on_click=on_click>{label}</Button> }
    };
    let about =
        (keyless && !in_setup).then(|| quiet("About", format!("About {title}"), run(open_sheet)));
    // A key that is not one field is changed in the full editor.
    let change_key = (!keyless && present)
        .then(|| {
            if needs_full_editor(&kind) {
                on_edit
            } else {
                Some(open_sheet)
            }
        })
        .flatten()
        .map(|cb| quiet("Change key", format!("Change key for {title}"), run(cb)));
    let remove = on_remove.filter(|_| present).map(|cb| {
        let label = if keyless { "Remove" } else { "Remove key" };
        let spoken = if keyless {
            format!("Remove {title}")
        } else {
            format!("Remove key for {title}")
        };
        quiet(label, spoken, run(cb))
    });
    let edit = on_edit
        .filter(|_| present)
        .map(|cb| quiet("Edit", format!("Edit {title}"), run(cb)));

    // In setup, a service that waits for a key is one line: its name, what it
    // costs, and the button to what there is to know about it.
    let one_line = in_setup && !keyless && !present;

    view! {
        <li class="cloud-row" class:cloud-row--line=one_line data-provider=kind.clone()>
            <div class="cloud-row__text">
                <span class="cloud-row__title">{title.clone()}</span>
                {(!one_line).then(|| view! {
                    <span class="cloud-row__adds">{move || adds_line(&adds, prefs.get())}</span>
                })}
            </div>
            <span class="cloud-row__state">{state}</span>
            <div class="cloud-row__actions">{about}{edit}{change_key}{remove}</div>
            <div class="cloud-row__control">{control}</div>
        </li>
    }
}

/// What the shared sheet shows for one provider: the key field first when it
/// takes a key, then the facts the catalog has about it.
#[component]
fn ProviderSheet(
    entry: CloudEntry,
    live_owners: RwSignal<std::collections::BTreeMap<String, String>>,
    secret: RwSignal<String>,
    saving: RwSignal<bool>,
    #[prop(into)] problem: Signal<String>,
    save_key: Callback<()>,
    on_edit_full: Option<Callback<String>>,
) -> impl IntoView {
    let prefs = use_unit_prefs();
    let rain = rain_badge_meaning(&entry.rain_nature);
    let local = how_local(&entry);
    let kind = entry.kind.clone();
    let title = cloud_title(&kind);
    let present = entry.already_configured || entry.configured_present;
    let (tier, tier_note) = key_facts(&entry);
    let get_a_key = get_a_key_url(&kind).map(|u| {
        view! {
            <a class="cloud-key__link" href=u target="_blank" rel="noopener noreferrer external">
                "Get a key \u{2192}"
            </a>
        }
    });

    let key_form = if is_keyless(&kind) {
        ().into_any()
    } else if needs_full_editor(&kind) {
        let action = match on_edit_full {
            Some(open) => {
                let kind = kind.clone();
                view! {
                    <Button variant="primary" on_click=Callback::new(move |_| open.run(kind.clone()))>
                        "Open its form"
                    </Button>
                }
                .into_any()
            }
            None => {
                view! { <p class="cloud-key__note">"Add it in Settings, Devices after setup."</p> }
                    .into_any()
            }
        };
        view! {
            <div class="cloud-key">
                <p class="cloud-key__note">
                    {if kind == "weatherkit" {
                        "WeatherKit needs a key id, team id, service id, and the .p8 key, entered together."
                    } else {
                        "It needs more than one key field, so it has its own form."
                    }}
                </p>
                {get_a_key}
                {action}
            </div>
        }
        .into_any()
    } else {
        view! {
            <form
                class="cloud-key"
                on:submit=move |ev: leptos::ev::SubmitEvent| {
                    ev.prevent_default();
                    save_key.run(());
                }
            >
                <FormField
                    label=if present { "New API key" } else { "API key" }
                    error=Signal::derive(move || Some(problem.get()).filter(|p| !p.is_empty()))
                >
                    <SecretInput
                        value=secret
                        on_input=Callback::new(move |v: String| secret.set(v))
                        autocomplete="off"
                    />
                </FormField>
                {get_a_key}
                <Button
                    variant="primary"
                    loading=Signal::derive(move || saving.get())
                    disabled=Signal::derive(move || secret.with(|s| s.trim().is_empty()))
                    on_click=Callback::new(move |_| save_key.run(()))
                >
                    "Save key and turn on"
                </Button>
            </form>
        }
        .into_any()
    };

    // The calm "who is covering" line for a source that is on but not feeding
    // rain, so a quiet backup reads as handled.
    let covering = entry.already_configured
        && !region_gated(&entry)
        && matches!(
            entry.status.as_str(),
            "standby" | "watching" | "falling_through"
        );
    let friendly = crate::components::sources_form::friendly_source_name(&kind);
    let cover = move || {
        let owner = live_owners.with(|o| {
            o.get(rain_field_key())
                .map(|id| crate::components::sources_form::friendly_source_name(id))
        })?;
        (covering && owner != friendly).then(|| {
            view! {
                <p>{format!("Your rain reading comes from {owner} now. {title} takes over if that stops.")}</p>
            }
        })
    };

    view! {
        {key_form}
        <div class="cloud-facts">
            {cover}
            {entry.upgrade_reason.clone().map(|u| view! { <p>{u}</p> })}
            <dl>
                <dt>"Cost"</dt>
                <dd>{tier}{tier_note.map(|n| format!(". {n}"))}</dd>
                <dt>"Rain"</dt>
                <dd>{move || rain.show(prefs.get())}</dd>
                <dt>"How current"</dt>
                <dd>{entry.real_time.clone()}</dd>
                <dt>"How local"</dt>
                <dd>{move || local.show(prefs.get())}</dd>
                <dt>"For watering"</dt>
                <dd>
                    {entry.watering_risk.clone()}
                    {entry.pop_is_synthetic.then_some(" Its chance of rain is its own estimate, not a forecast probability.")}
                </dd>
            </dl>
        </div>
    }
}

/// Read-only per-field BACKUP CHAIN. For each canonical reading it draws a
/// one-line arrow chain of the sources that can emit it, ordered by their TRUE
/// merge priority (a LOCAL station seeds ~100, ABOVE every cloud region
/// priority), with the LIVE owner bolded. The role is derived from POSITION, not
/// from "is it a station": index 0 is the HEAD (no suffix; a station head keeps
/// its teal tint as the strongest signal), and only the genuine terminal lowest
/// link of a multi-link chain reads "(backstop)". So a PRIMARY station reads
/// FIRST on every field it carries, never appended as a terminal "(last resort)".
/// Only when there is genuinely nothing behind the owner does a field read "no
/// backup". No new endpoint: the cloud links come from the catalog's enabled
/// entries by region_priority, the station links from the saved /api/config
/// station entries by their ~100 priority, joined to the snapshot's
/// field_sources for the live owner.
#[component]
fn ActiveChain(
    catalog: RwSignal<CloudCatalog>,
    stations: RwSignal<Vec<StationEntry>>,
    live_owners: RwSignal<std::collections::BTreeMap<String, String>>,
) -> impl IntoView {
    // The per-field arrow chains. Each field: ONE merged, priority-sorted
    // candidate list of the enabled cloud sources (region priority) PLUS any
    // local station that emits the field (its ~100 priority), so the station
    // lands at its TRUE rank, the head of every field it covers.
    let strip = move || {
        let owners = live_owners.get();
        let station_entries = stations.get();
        let enabled: Vec<CloudEntry> = catalog.with(|c| {
            c.cloud_sources
                .iter()
                .filter(|e| e.already_configured)
                .cloned()
                .collect()
        });

        if enabled.is_empty() && station_entries.is_empty() {
            return view! {
                <p class="empty-note">
                    "No source is on yet. Turn one on above to build a backup chain."
                </p>
            }
            .into_any();
        }

        let rows: Vec<_> = capability_fields()
            .iter()
            .map(|(field, label)| {
                let owner_id = owners.get(*field).cloned();
                let links =
                    merge_field_chain(field, &enabled, &station_entries, owner_id.as_deref());
                view! {
                    <li class="cloud-chain__field">
                        <span class="cloud-chain__field-name">{*label}</span>
                        {render_chain(&links)}
                    </li>
                }
            })
            .collect();
        view! { <ul class="cloud-chain__strip">{rows}</ul> }.into_any()
    };

    view! {
        <section class="cloud-chain">
            <h3 class="cloud-chain__title">"Your backup chain"</h3>
            <p class="cloud-chain__lede">
                "Your own station leads for the readings it carries; cloud fills the rest and covers it if it goes quiet."
            </p>
            {strip}
        </section>
    }
}

/// One link in a per-field backup chain: a source name, its TRUE merge priority
/// (used to order the merged station+cloud candidate list), the honesty rank
/// tie-break, whether it is the live owner (bolded), and whether it is a local
/// station (so a station HEAD keeps its teal tint). The HEAD vs BACKSTOP role is
/// derived from POSITION at render time, never from `is_station`.
#[derive(Clone)]
struct ChainLink {
    name: String,
    priority: i32,
    honesty_rank: i32,
    is_owner: bool,
    is_station: bool,
}

/// Build the ONE merged, priority-sorted candidate list for a single field: every
/// enabled cloud source that emits it (keyed by `region_priority`) PLUS every
/// local station that carries it (its real ~100 priority). The list is sorted by
/// TRUE priority descending (honesty rank breaks ties), so a PRIMARY station
/// (priority ~100) lands at the HEAD of every field it covers, ahead of
/// MRMS/NWS/Open-Meteo, instead of being appended as a terminal "(last resort)".
/// The live owner (matched by id: a cloud id equals its kind; a station id equals
/// its config id) is flagged so the head bolds when it is live. This is the data
/// core of the position-aware chain fix, pure so it is unit-testable.
fn merge_field_chain(
    field: &str,
    enabled: &[CloudEntry],
    stations: &[StationEntry],
    owner_id: Option<&str>,
) -> Vec<ChainLink> {
    let mut links: Vec<ChainLink> = enabled
        .iter()
        .filter(|e| e.live_current_fields.iter().any(|f| f == field))
        .map(|e| ChainLink {
            name: cloud_title(&e.kind),
            priority: e.region_priority,
            honesty_rank: e.honesty_rank,
            is_owner: owner_id == Some(e.kind.as_str()),
            is_station: false,
        })
        .collect();

    for st in stations {
        if st.fields.iter().any(|f| f == field) {
            links.push(ChainLink {
                name: st.friendly_name.clone(),
                priority: st.priority,
                // A station has no cloud honesty rank; rank it above any cloud at
                // an equal priority (which never happens, a station is ~100) so a
                // tie still keeps it ahead.
                honesty_rank: i32::MAX,
                is_owner: owner_id == Some(st.id.as_str()),
                is_station: true,
            });
        }
    }

    // Higher priority wins, so sort descending; ties keep honesty order.
    links.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then(b.honesty_rank.cmp(&a.honesty_rank))
    });
    links
}

/// The POSITION-derived role suffix for a chain link: the "(backstop)" tag
/// attaches ONLY to the genuine terminal lowest-priority link of a MULTI-link
/// chain (`index == len - 1 && len > 1`), never to a link because it is a station
/// (the old `is_station` bug that read a PRIMARY station as "(last resort)" even
/// at the head). The head (index 0) and a single-link chain read with no suffix.
fn chain_link_suffix(index: usize, len: usize) -> &'static str {
    if len > 1 && index == len - 1 {
        " (backstop)"
    } else {
        ""
    }
}

/// Render a per-field chain as "A -> B -> C (backstop)", bolding the live owner
/// and tinting a station link teal. The role is POSITION-derived: index 0 is the
/// HEAD (no suffix, the strongest signal), and only the terminal lowest-priority
/// link of a multi-link chain reads "(backstop)". A single-link chain has no
/// suffix (it is both head and only option). An empty chain reads "no backup"
/// (nothing can emit the field and no station stands behind it).
fn render_chain(links: &[ChainLink]) -> impl IntoView {
    if links.is_empty() {
        return view! {
            <span class="cloud-chain__nobackup">"no backup"</span>
        }
        .into_any();
    }
    let last = links.len() - 1;
    let len = links.len();
    let parts: Vec<_> = links
        .iter()
        .enumerate()
        .map(|(i, link)| {
            let mut cls = String::from("cloud-chain__link");
            if link.is_owner {
                cls.push_str(" cloud-chain__link--owner");
            }
            if link.is_station {
                cls.push_str(" cloud-chain__link--station");
            }
            if i == 0 {
                cls.push_str(" cloud-chain__link--head");
            }
            let suffix = chain_link_suffix(i, len);
            let arrow = (i < last).then(|| {
                view! { <span class="cloud-chain__arrow">{" \u{2192} "}</span> }
            });
            view! {
                <span class=cls>{format!("{}{suffix}", link.name)}</span>
                {arrow}
            }
        })
        .collect();
    view! { <span class="cloud-chain__links">{parts}</span> }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::field_overrides::parse_field_name;

    /// A test CloudEntry builder so the unit tests stay terse.
    fn mk(kind: &str, rain_nature: &str, recommended: bool, configured: bool) -> CloudEntry {
        CloudEntry {
            kind: kind.to_string(),
            data_nature: "forecast".to_string(),
            rain_nature: rain_nature.to_string(),
            real_time: String::new(),
            localization: String::new(),
            localization_text: Text::default(),
            watering_risk: String::new(),
            key_tier: "no_key".to_string(),
            emits_current_rain: true,
            pop_is_synthetic: false,
            honesty_rank: 0,
            irrigation_rank: 0,
            upgrade_reason: None,
            upgrade_available: false,
            live_current_fields: Vec::new(),
            field_natures: Vec::new(),
            recommended_here: recommended,
            region_appropriate: true,
            region_priority: 50,
            already_configured: configured,
            configured_present: configured,
            status: "watching".to_string(),
        }
    }

    #[test]
    fn solar_capability_chip_uses_the_canonical_merge_key() {
        // The Solar chip once shipped "solar_wm2" while the canonical merge key
        // (field_overrides::field_name for SolarWm2) is "solar_w_m2", so the chip
        // read as permanently dark even when Open-Meteo emitted solar. Sourcing
        // the key from WeatherField makes that impossible: the Solar chip must
        // resolve the canonical key the snapshot's field_sources uses.
        let fields = capability_fields();
        let solar = fields
            .iter()
            .find(|(_, label)| *label == "Solar")
            .expect("a Solar capability chip exists");
        assert_eq!(
            solar.0, "solar_w_m2",
            "the Solar chip must use the canonical merge key, not a drifted literal"
        );
        // The buggy literal must be gone entirely.
        assert!(
            !fields.iter().any(|(key, _)| *key == "solar_wm2"),
            "the stale 'solar_wm2' key must not appear"
        );
    }

    #[test]
    fn every_capability_key_is_a_canonical_weather_field() {
        // No capability key may be a hand-typed literal that drifts from the
        // merge layer: each must parse back to a real WeatherField (the inverse
        // of the field_name mapping the keys are now sourced from).
        for (key, label) in capability_fields() {
            assert!(
                parse_field_name(key).is_some(),
                "capability key '{key}' (chip '{label}') is not a canonical WeatherField name"
            );
        }
    }

    #[test]
    fn rain_field_key_resolves_the_canonical_rain_key() {
        // The lead line + chain own the rain reading under the canonical merge
        // key, never a local literal; it must parse back to a real WeatherField.
        let key = rain_field_key();
        assert_eq!(key, "rain_today_in", "rain owner key is the canonical one");
        assert!(parse_field_name(key).is_some());
    }

    #[test]
    fn rain_badge_is_honest_per_contract() {
        // THE one rain badge keys off rain_nature, never data_nature. Green for a
        // measured nature, blue for nowcast, amber for forecast, and NEVER the
        // word "live" anywhere.
        let (slug_obs, _, word_obs) = rain_badge("observation");
        assert_eq!(slug_obs, "measures");
        assert_eq!(word_obs, "Measures rain");

        let (slug_radar, _, word_radar) = rain_badge("radar_qpe");
        assert_eq!(slug_radar, "radar");
        assert_eq!(word_radar, "Radar-measured rain");

        let (slug_now, _, word_now) = rain_badge("nowcast");
        assert_eq!(slug_now, "nowcast");
        assert_eq!(word_now, "Nowcast");

        // Forecast (and the unknown fallback) read amber "Forecast only".
        for n in ["forecast", "", "totally-unknown"] {
            let (slug, _, word) = rain_badge(n);
            assert_eq!(slug, "forecast", "{n} is a forecast nature");
            assert_eq!(word, "Forecast only", "{n} reads forecast only");
        }
        // The word "live" never rides the badge for any nature.
        for n in ["observation", "radar_qpe", "nowcast", "forecast"] {
            let (_, _, word) = rain_badge(n);
            assert!(
                !word.to_lowercase().contains("live"),
                "the rain badge never says 'live' ({n})"
            );
        }
    }

    #[test]
    fn every_provider_has_its_group() {
        let of = ProviderGroup::of;
        assert!(of(&mk("nws", "observation", true, true)) == ProviderGroup::SetUp);
        assert!(of(&mk("noaa_mrms", "radar_qpe", true, false)) == ProviderGroup::Free);
        // US only, elsewhere; and one that is weak outside its region.
        assert!(of(&mk("noaa_mrms", "radar_qpe", false, false)) == ProviderGroup::OtherRegions);
        let mut metno = mk("met_norway", "forecast", false, false);
        metno.region_appropriate = false;
        assert!(of(&metno) == ProviderGroup::OtherRegions);
        // An upgrade offer does not hide that a key is needed.
        let mut pirate = mk("pirate_weather", "forecast", false, false);
        pirate.upgrade_available = true;
        assert!(of(&pirate) == ProviderGroup::NeedsKey);
        // Its key is stored and it is switched off: it needs no key.
        pirate.configured_present = true;
        assert!(of(&pirate) == ProviderGroup::SetUp);
        // Set up wins over everything: what is in use is at the top.
        metno.already_configured = true;
        assert!(of(&metno) == ProviderGroup::SetUp);
    }

    #[test]
    fn a_row_says_what_the_service_adds() {
        let mut e = mk("noaa_mrms", "radar_qpe", true, false);
        e.localization = "A 1 km radar grid.".to_string();
        assert_eq!(adds_line(&e, UnitPrefs::default()), "A 1 km radar grid.");
        e.live_current_fields = ["rain_today_in", "uv_index", "air_temp_f", "pop"]
            .map(String::from)
            .to_vec();
        e.localization_text = Text::from_ours("A 1 km radar grid.");
        assert_eq!(
            adds_line(&e, crate::units::METRIC),
            "Temp, rain, UV. A 1 km radar grid."
        );
        assert_eq!(
            adds_line(&e, UnitPrefs::default()),
            "Temp, rain, UV. A 0.6 mi radar grid."
        );
    }

    #[test]
    fn one_typed_key_is_enough_for_two_kinds_only() {
        // A one-field save for any other keyed kind would store an entry that
        // cannot work, so those open the full editor.
        for kind in [
            "weatherkit",
            "synoptic",
            "ambient_weather",
            "netatmo",
            "lacrosse",
        ] {
            assert!(needs_full_editor(kind), "{kind}");
        }
        for kind in [
            "pirate_weather",
            "openweather",
            "nws",
            "open_meteo",
            "noaa_mrms",
        ] {
            assert!(!needs_full_editor(kind), "{kind}");
        }
    }

    #[test]
    fn noaa_mrms_is_keyless() {
        // NOAA MRMS is a keyless cloud rain service (a single toggle enables it),
        // alongside Open-Meteo, NWS, and Met.no.
        assert!(is_keyless("noaa_mrms"));
        assert!(is_keyless("nws"));
        assert!(is_keyless("open_meteo"));
        assert!(is_keyless("met_norway"));
        assert!(!is_keyless("pirate_weather"));
        assert!(!is_keyless("openweather"));
        assert!(!is_keyless("weatherkit"));
    }

    #[test]
    fn snapshot_rain_word_never_says_live() {
        // How the live rain is known: measured, by radar, or an estimate; never
        // "live".
        assert_eq!(snapshot_rain_word("measured"), "measured");
        assert_eq!(snapshot_rain_word("radar_qpe"), "measured by radar");
        assert_eq!(snapshot_rain_word("model"), "estimated by a forecast model");
        for n in ["measured", "radar_qpe", "model", "unknown"] {
            assert!(!snapshot_rain_word(n).to_lowercase().contains("live"));
        }
    }

    #[test]
    fn friendly_field_word_uses_the_lowercase_capability_label() {
        // The "Feeding <field> now" word reads the shared capability label,
        // lowercased, so it tracks the merge key and never drifts.
        assert_eq!(friendly_field_word("wind_mph"), "wind");
        assert_eq!(friendly_field_word("air_temp_f"), "temp");
        assert_eq!(friendly_field_word("rain_today_in"), "rain");
        // An unknown key falls back to itself rather than panicking.
        assert_eq!(friendly_field_word("not_a_field"), "not_a_field");
    }

    #[test]
    fn homeowner_status_word_maps_the_contract_words() {
        // The OFF / gated / add-key cases are flag-driven, never the raw enum.
        assert_eq!(
            homeowner_status_word("offline", false, true, false, false, None),
            ("dim", "Off".to_string()),
            "a not-enabled keyless source reads Off, never the raw offline enum"
        );
        assert_eq!(
            homeowner_status_word("offline", false, false, false, false, None),
            ("warn", "Add key to turn on".to_string()),
            "a not-enabled keyed source reads Add key to turn on"
        );
        assert_eq!(
            homeowner_status_word("offline", false, true, true, false, None),
            ("dim", "Not in your area".to_string()),
            "a region-gated source reads Not in your area"
        );

        // ACTIVE: the word names the exact field it is feeding.
        assert_eq!(
            homeowner_status_word("active", true, true, false, true, None),
            ("owner", "Feeding rain now".to_string())
        );
        assert_eq!(
            homeowner_status_word("active", true, true, false, false, Some("wind".to_string())),
            ("owner", "Feeding wind now".to_string())
        );

        // The calm non-owning states.
        assert_eq!(
            homeowner_status_word("standby", true, true, false, false, None),
            ("neutral", "On, standby".to_string())
        );
        assert_eq!(
            homeowner_status_word("watching", true, true, false, false, None),
            ("neutral", "Watching, no rain".to_string())
        );
        assert_eq!(
            homeowner_status_word("falling_through", true, true, false, false, None),
            ("neutral", "Quiet here right now".to_string())
        );

        // The ONLY fault word: a genuinely-unreachable ENABLED source.
        assert_eq!(
            homeowner_status_word("offline", true, true, false, false, None),
            ("fault", "Not reachable right now".to_string())
        );

        // No calm state ever leaks "stale" / "offline" / "error" to a homeowner.
        for status in ["active", "watching", "standby", "falling_through"] {
            let (_, word) = homeowner_status_word(status, true, true, false, false, None);
            let lower = word.to_lowercase();
            assert!(
                !lower.contains("stale") && !lower.contains("offline") && !lower.contains("error"),
                "{status} leaked a raw fault word: {word}"
            );
        }
    }

    #[test]
    fn watching_and_falling_through_render_equally_calm() {
        // CONGRUENCE (the acceptable divergence the cloud-status spec allows): for
        // the MRMS-quiet case the catalog yields `watching` while /api/health may
        // still yield `falling_through` via its prior-owner OBSERVATION history (a
        // source that WAS the owner and is still emitting). That is fine ONLY IF the
        // homeowner-facing WORD is equally calm for both, so the user never sees a
        // discrepancy. Both must render with the SAME neutral tone (different calm
        // wording is fine; a `watching` reading and a `falling_through` reading must
        // never look like one is a problem and the other is not).
        let (watching_slug, _) = homeowner_status_word("watching", true, true, false, false, None);
        let (falling_slug, _) =
            homeowner_status_word("falling_through", true, true, false, false, None);
        assert_eq!(
            watching_slug, falling_slug,
            "watching and falling_through must share the same calm slug so the two surfaces read equally calm"
        );
        assert_eq!(
            watching_slug, "neutral",
            "and that shared calm slug is the neutral (non-fault) tone"
        );
    }

    // ----- The LOCAL station chain inputs (spec 5) -----

    #[test]
    fn lan_station_kinds_are_the_real_stations_only() {
        // A LAN station the merge ranks at ~100; a cloud kind or a generic mapping
        // source is NOT a station and must not seed a station chain link.
        for k in [
            "tempest_udp",
            "tempest_ws",
            "ecowitt_local",
            "ecowitt_gw_poll",
            "davis_wll",
        ] {
            assert!(is_lan_station_kind(k), "{k} is a LAN station");
        }
        for k in [
            "open_meteo",
            "nws",
            "noaa_mrms",
            "pirate_weather",
            "mqtt",
            "ha_passthrough",
        ] {
            assert!(!is_lan_station_kind(k), "{k} is not a LAN station");
        }
    }

    #[test]
    fn station_field_keys_cover_the_station_capability_set() {
        // A full station carries the whole capability set; the Tempest/Ecowitt
        // families also carry lightning, while Davis omits it. Every key must be a
        // canonical WeatherField so a station chain link lands on a real field.
        let tempest = station_field_keys("tempest_udp");
        assert!(tempest.contains(&"wind_mph") && tempest.contains(&"rain_today_in"));
        assert!(
            tempest.contains(&"lightning_count"),
            "a Tempest carries lightning"
        );
        let davis = station_field_keys("davis_wll");
        assert!(davis.contains(&"wind_mph"));
        assert!(
            !davis.contains(&"lightning_count"),
            "Davis WLL has no lightning channel"
        );
        for kind in ["tempest_udp", "ecowitt_gw_poll", "davis_wll"] {
            for key in station_field_keys(kind) {
                assert!(
                    parse_field_name(key).is_some(),
                    "station field key '{key}' ({kind}) is a real WeatherField"
                );
            }
        }
        // An unknown kind reads empty (guarded by is_lan_station_kind in callers).
        assert!(station_field_keys("open_meteo").is_empty());
    }

    // ----- The position-aware backup chain (spec 5, the full fix) -----

    /// A terse station-entry builder for the chain tests.
    fn st(id: &str, priority: i32, fields: &[&str]) -> StationEntry {
        StationEntry {
            id: id.to_string(),
            friendly_name: format!("Station {id}"),
            priority,
            fields: fields.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// A cloud entry that emits a single field at a given region priority.
    fn cloud_for(kind: &str, field: &str, region_priority: i32, honesty_rank: i32) -> CloudEntry {
        let mut e = mk(kind, "forecast", false, true);
        e.live_current_fields = vec![field.to_string()];
        e.region_priority = region_priority;
        e.honesty_rank = honesty_rank;
        e
    }

    #[test]
    fn primary_station_leads_the_chain_for_every_field_it_covers() {
        // THE bug fix (spec 5): a PRIMARY station (priority 100) must read FIRST on
        // a field it carries, ahead of any cloud, even when it is NOT the live owner
        // this instant (a wind-shadowed Tempest whose wind is currently pinned to a
        // cloud). The merged candidate list sorts by TRUE priority, so the station
        // lands at index 0 (the head), never appended as a terminal link.
        let clouds = vec![
            cloud_for("noaa_mrms", "wind_mph", 75, 55),
            cloud_for("open_meteo", "wind_mph", 50, 20),
        ];
        let stations = vec![st("tempest_yard", 100, &["wind_mph"])];
        // owner is the cloud (the station does not live-own wind right now).
        let chain = merge_field_chain("wind_mph", &clouds, &stations, Some("open_meteo"));
        assert_eq!(chain.len(), 3, "station + two clouds all emit wind");
        assert!(chain[0].is_station, "the station leads at index 0");
        assert_eq!(chain[0].priority, 100);
        // Position-derived role: the head reads NO suffix even though it is a
        // station (the old is_station bug would have suffixed it).
        assert_eq!(chain_link_suffix(0, chain.len()), "");
        // The genuine terminal lowest link reads "(backstop)".
        assert_eq!(
            chain_link_suffix(chain.len() - 1, chain.len()),
            " (backstop)"
        );
        // The clouds follow in priority order behind the station.
        assert_eq!(chain[1].name, cloud_title("noaa_mrms"));
        assert_eq!(chain[2].name, cloud_title("open_meteo"));
    }

    #[test]
    fn live_owner_is_flagged_at_its_true_position() {
        // When the station IS the live owner, it is both the head AND bolded; no
        // suffix. When a cloud owns the field, the station still leads by priority
        // but is not bolded (is_owner false), and the cloud owner is bolded in place.
        let clouds = vec![cloud_for("open_meteo", "air_temp_f", 50, 20)];
        let stations = vec![st("tempest_yard", 100, &["air_temp_f"])];

        let owned_by_station =
            merge_field_chain("air_temp_f", &clouds, &stations, Some("tempest_yard"));
        assert!(owned_by_station[0].is_station && owned_by_station[0].is_owner);
        assert_eq!(chain_link_suffix(0, owned_by_station.len()), "");

        let owned_by_cloud =
            merge_field_chain("air_temp_f", &clouds, &stations, Some("open_meteo"));
        assert!(owned_by_cloud[0].is_station && !owned_by_cloud[0].is_owner);
        assert!(
            owned_by_cloud[1].is_owner,
            "the cloud owner is bolded in place"
        );
    }

    #[test]
    fn single_link_chain_has_no_backstop_suffix() {
        // A field with exactly one candidate (a lone cloud, no station) is both head
        // and only option: no "(backstop)" suffix, since there is nothing behind it.
        let clouds = vec![cloud_for("open_meteo", "uv_index", 50, 20)];
        let chain = merge_field_chain("uv_index", &clouds, &[], Some("open_meteo"));
        assert_eq!(chain.len(), 1);
        assert_eq!(chain_link_suffix(0, chain.len()), "");
    }

    #[test]
    fn chain_link_suffix_is_position_derived_not_station_derived() {
        // The role is POSITION-derived: only the terminal link of a multi-link chain
        // is the backstop; index 0 (even a station) and a single-link chain are not.
        assert_eq!(chain_link_suffix(0, 1), "");
        assert_eq!(chain_link_suffix(0, 3), "");
        assert_eq!(chain_link_suffix(1, 3), "");
        assert_eq!(chain_link_suffix(2, 3), " (backstop)");
    }

    #[test]
    fn station_only_field_reads_as_its_sole_head() {
        // A field only the station carries (e.g. lightning, no cloud emits it) is a
        // single-link chain headed by the station, no suffix, never "no backup".
        let stations = vec![st("tempest_yard", 100, &["lightning_count"])];
        let chain = merge_field_chain("lightning_count", &[], &stations, None);
        assert_eq!(chain.len(), 1);
        assert!(chain[0].is_station);
        assert_eq!(chain_link_suffix(0, chain.len()), "");
    }

    // ----- The wizard-draft catalog overlay (issue #7) -----

    #[test]
    fn draft_overlay_drives_rows_and_location_from_the_draft() {
        // Mid-wizard the catalog reflects the LIVE config (location 0,0,
        // nothing configured); the overlay must re-read both from the DRAFT
        // so the toggles and the location callout describe the config the
        // user is actually building.
        let mut catalog = CloudCatalog {
            lat: 0.0,
            lon: 0.0,
            cloud_sources: vec![
                mk("open_meteo", "forecast", true, false),
                // Live-configured, but ABSENT from the draft: draft truth wins.
                mk("nws", "observation", true, true),
                mk("pirate_weather", "forecast", false, false),
            ],
        };
        let draft = serde_json::json!({
            "current_step": "sources",
            "license_accepted": true,
            "last_updated_epoch": 123,
            "config": {
                "deployment": { "location": { "lat": 29.9, "lon": -81.3 } },
                "sources": [
                    { "id": "open_meteo", "kind": "open_meteo", "enabled": true, "config": {} },
                    { "id": "pw", "kind": "pirate_weather", "enabled": false,
                      "config": { "api_key": "k" } },
                ],
            },
        });
        overlay_draft_onto_catalog(&mut catalog, &draft);
        assert_eq!(catalog.lat, 29.9, "location overlays from the draft");
        assert_eq!(catalog.lon, -81.3);
        let get = |kind: &str| {
            catalog
                .cloud_sources
                .iter()
                .find(|e| e.kind == kind)
                .unwrap()
        };
        assert!(
            get("open_meteo").already_configured,
            "a draft-enabled kind reads ON"
        );
        assert!(
            !get("nws").already_configured,
            "live-configured but absent from the draft reads OFF"
        );
        assert!(
            !get("pirate_weather").already_configured,
            "a disabled draft entry reads OFF"
        );
        // Switched off, but its key is in the draft: it keeps its switch.
        assert!(get("pirate_weather").configured_present);
        assert!(!get("nws").configured_present);
    }

    #[test]
    fn setup_lists_what_can_be_used_at_the_picked_place() {
        let group = ProviderGroup::in_setup;
        // Free here, on or off: it stays where it is.
        assert!(group(&mk("nws", "observation", true, true)) == Some(ProviderGroup::Free));
        assert!(group(&mk("nws", "observation", true, false)) == Some(ProviderGroup::Free));
        // US only, elsewhere: not listed.
        assert!(group(&mk("noaa_mrms", "radar_qpe", false, false)).is_none());
        let mut metno = mk("met_norway", "forecast", false, false);
        metno.region_appropriate = false;
        assert!(group(&metno).is_none());
        // In use anyway, from a setup made before: it has to be reachable.
        metno.already_configured = true;
        assert!(group(&metno) == Some(ProviderGroup::Free));
        let pirate = mk("pirate_weather", "forecast", false, false);
        assert!(group(&pirate) == Some(ProviderGroup::NeedsKey));
    }

    #[test]
    fn the_place_comes_from_the_draft_once_it_is_picked() {
        let at = |lat: serde_json::Value, lon: serde_json::Value| {
            draft_place(&serde_json::json!({ "config": { "deployment": {
                "location": { "lat": lat, "lon": lon } } } }))
        };
        assert_eq!(at(59.9.into(), 10.75.into()), Some((59.9, 10.75)));
        // Greenwich and the equator are places; a blank draft is not.
        assert_eq!(at(51.5.into(), 0.0.into()), Some((51.5, 0.0)));
        assert_eq!(at(0.0.into(), 0.0.into()), None);
        assert_eq!(draft_place(&serde_json::json!({})), None);
    }

    #[test]
    fn draft_overlay_defaults_enabled_true_and_survives_missing_blocks() {
        // `enabled` absent on a draft entry reads true (the config schema
        // default), matching how the live station fetch reads it.
        let mut catalog = CloudCatalog {
            lat: 1.0,
            lon: 2.0,
            cloud_sources: vec![mk("open_meteo", "forecast", true, false)],
        };
        let draft = serde_json::json!({
            "config": {
                "sources": [ { "id": "open_meteo", "kind": "open_meteo", "config": {} } ],
            },
        });
        overlay_draft_onto_catalog(&mut catalog, &draft);
        assert!(catalog.cloud_sources[0].already_configured);
        // No location block in the draft: the catalog's coordinates stand.
        assert_eq!(catalog.lat, 1.0);
        assert_eq!(catalog.lon, 2.0);

        // A draft with no config at all (a brand-new default draft) reads as
        // nothing enabled, and still keeps every row listed.
        let mut fresh = CloudCatalog {
            lat: 0.0,
            lon: 0.0,
            cloud_sources: vec![mk("nws", "observation", true, true)],
        };
        overlay_draft_onto_catalog(&mut fresh, &serde_json::json!({}));
        assert!(!fresh.cloud_sources[0].already_configured);
        assert!(!fresh.cloud_sources[0].configured_present);
    }
}
