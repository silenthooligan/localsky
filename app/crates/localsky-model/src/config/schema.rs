// Config schema. The single source of truth for /data/localsky.toml.
//
// Every field is serde-typed and JsonSchema-derivable so the settings UI
// can fetch /api/config/schema and render form widgets without hand-rolled
// TS interfaces. Polymorphic adapter blocks (sources, controllers, llm)
// use #[serde(tag = "kind", content = "config")] for clean TOML shape:
//
//   [[sources]]
//   id = "tempest_lan"
//   priority = 100
//   kind = "tempest_udp"
//   [sources.config]
//   bind_addr = "0.0.0.0:50222"

use std::collections::BTreeMap;

#[cfg(feature = "ssr")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const CURRENT_SCHEMA_VERSION: u32 = 3;

fn default_schema_version() -> u32 {
    CURRENT_SCHEMA_VERSION
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct Config {
    /// Bumped by a recorded migration (`config::migrate`); defaults to
    /// CURRENT_SCHEMA_VERSION when a hand-edited TOML omits it (so a
    /// missing key does not fail the whole parse). v2 (0.9.0) moved the
    /// server-owned records into `localsky.ledger.toml`. v3 adds soil probe lists.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub deployment: Deployment,
    #[serde(default)]
    pub features: Features,
    #[serde(default)]
    pub sources: Vec<SourceEntry>,
    /// Per-field weather-source overrides: a `WeatherField` snake_case name
    /// (see `field_source_overrides::field_name`, e.g. `wind_mph`,
    /// `rain_today_in`, `pressure_in_hg`) -> the `id` of the configured source
    /// that should OWN that field's live merge. The user picks, per reading,
    /// which station drives it ("wind from my Tempest, rain from a cloud
    /// service") regardless of the priority ranking. ADDITIVE: an empty map
    /// (the default) leaves the per-field priority merge exactly as it was, so
    /// a deployment that never sets an override behaves byte-identically.
    ///
    /// Safety fallback: an override only wins while its chosen source has a
    /// RECENT value for the field. If that source goes stale/offline the merge
    /// falls back to the normal priority arbitration, so a preferred-but-down
    /// source never blanks a reading. The override key is the source `id` as it
    /// appears in `[[sources]]`; a TempestUdp source is keyed by its own id and
    /// resolved to its writer label ("Tempest") at install time.
    #[serde(default)]
    pub field_source_overrides: BTreeMap<String, String>,
    /// Per-field weather-source PRIORITY CHAINS: a `WeatherField` snake_case name
    /// (the same keys as `field_source_overrides`, e.g. `wind_mph`,
    /// `rain_today_in`) -> the ORDERED list of source `id`s that should own that
    /// field's live merge, primary first. The generalization of
    /// `field_source_overrides` from a single pin to a backup chain: the FIRST
    /// source in the list that is currently FRESH owns the field, and if it goes
    /// quiet the next-fresh entry takes over (ordered failover), so an operator
    /// can express "rain from MRMS, but fall back to NWS, then Open-Meteo" instead
    /// of a single hard pin.
    ///
    /// ADDITIVE: an empty map (the default) leaves the per-field priority merge
    /// exactly as it was, so a deployment that never sets a chain behaves
    /// byte-identically. A ONE-element chain behaves byte-for-byte like the
    /// equivalent single `field_source_overrides` pin. When a field has NO chain
    /// here but DOES have a legacy `field_source_overrides` pin, the pin is used
    /// as a one-element chain (both mechanisms keep working).
    ///
    /// Safety fallback (never blank): a chain only wins while SOME entry has a
    /// RECENT value for the field. When the ENTIRE chain is stale/absent the merge
    /// falls back to the normal priority arbitration, so a preferred-but-down chain
    /// never blanks a reading (a non-chain source can still win via priority). The
    /// list values are source `id`s as they appear in `[[sources]]`; a TempestUdp
    /// source is keyed by its own id and resolved to its writer label ("Tempest")
    /// at install time. Soil is out of scope here (governed per-zone in the zone
    /// editor via `soil_sensor_id`, a different axis).
    #[serde(default)]
    pub field_source_chains: BTreeMap<String, Vec<String>>,
    /// The forecast/cloud source the user wants to drive the forecast pipeline
    /// (daily/hourly arrays, ET0, rain-tomorrow). The value is a source `id` as
    /// it appears in `[[sources]]` for a forecast-capable kind (open_meteo, nws,
    /// met_norway, openweather, pirate_weather, weatherkit). The forecast is
    /// arbitrated whole-snapshot by per-source priority in `forecast_bridge`;
    /// naming a provider here pins it to the WINNING priority so it owns the
    /// forecast regardless of the configured priority ranking.
    ///
    /// ADDITIVE: `None` (the default) leaves the forecast priority arbitration
    /// exactly as it was (each forecast source's own `priority`, Open-Meteo the
    /// lowest-priority failover), so a deployment that never sets this behaves
    /// byte-identically. If the named id is absent or its source is disabled the
    /// preference is silently ignored and the unchanged priority order applies,
    /// so a pin never blanks the forecast.
    #[serde(default)]
    pub forecast_provider: Option<String>,
    /// Extra model forecasts for API consumers. They never enter irrigation arbitration.
    #[serde(default)]
    pub forecast_tracks: Vec<ForecastTrack>,
    #[serde(default)]
    pub controllers: Vec<ControllerEntry>,
    #[serde(default)]
    pub zones: BTreeMap<String, ZoneConfig>,
    #[serde(default)]
    pub llm: Option<LlmConfig>,
    #[serde(default)]
    pub notifications: Notifications,
    #[serde(default)]
    pub engine: EngineParams,
    /// Operator-defined cron-style schedules that fire zone runs at
    /// fixed weekdays + times, optionally overriding the smart engine
    /// for the matching zone. See `ManualSchedule` for semantics.
    #[serde(default)]
    pub manual_schedules: Vec<ManualSchedule>,
    /// User-defined Rhai skip rules (augment-only). See `ScriptingConfig`.
    #[serde(default)]
    pub scripting: ScriptingConfig,
    /// Structured, user-configurable per-zone trigger rules (augment-only).
    /// A no-code complement to `scripting`. See `ConditionsConfig`.
    #[serde(default)]
    pub conditions: ConditionsConfig,
    /// Built-in authentication policy. Identity (accounts, sessions,
    /// API tokens) lives in SQLite; this block is policy only. Absent
    /// on existing configs -> Disabled -> behavior unchanged.
    #[serde(default)]
    pub auth: AuthConfig,
    /// LAN presence (mDNS announce). Default on; announce-only.
    #[serde(default)]
    pub network: NetworkConfig,
    /// Opt-in update check (GitHub releases poll, off by default).
    #[serde(default)]
    pub updates: UpdatesConfig,
    /// Local history retention knobs (SQLite sensor_history pruning).
    #[serde(default)]
    pub persistence: PersistenceConfig,
    /// UI presentation defaults (radar layer set today). Server-side
    /// defaults only; per-browser overrides persist in localStorage.
    #[serde(default)]
    pub ui: UiConfig,
}

impl Config {
    /// Whether anything here can water: at least one controller or zone. The
    /// one definition the menu, `/api/v1/info` and the summaries share.
    pub fn has_irrigation(&self) -> bool {
        !self.controllers.is_empty() || !self.zones.is_empty()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            deployment: Deployment::default(),
            features: Features::default(),
            sources: Vec::new(),
            field_source_overrides: BTreeMap::new(),
            field_source_chains: BTreeMap::new(),
            forecast_provider: None,
            forecast_tracks: Vec::new(),
            controllers: Vec::new(),
            zones: BTreeMap::new(),
            llm: None,
            notifications: Notifications::default(),
            engine: EngineParams::default(),
            manual_schedules: Vec::new(),
            scripting: ScriptingConfig::default(),
            conditions: ConditionsConfig::default(),
            auth: AuthConfig::default(),
            network: NetworkConfig::default(),
            updates: UpdatesConfig::default(),
            persistence: PersistenceConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

/// A declared forecast model, refreshed independently of the merged forecast.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct ForecastTrack {
    pub id: String,
    pub model: String,
}

impl ForecastTrack {
    pub fn validate_all(tracks: &[Self]) -> Result<(), String> {
        if tracks.len() > 4 {
            return Err("forecast_tracks: at most four extra models are supported".into());
        }
        let mut seen = std::collections::HashSet::new();
        for (index, track) in tracks.iter().enumerate() {
            if track.id.is_empty()
                || track.id.len() > 40
                || !track.id.starts_with(|c: char| c.is_ascii_lowercase())
                || !track
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
                || track.id == "merged"
            {
                return Err(format!("forecast_tracks[{index}].id: use a lowercase slug, starting with a letter; 'merged' is reserved"));
            }
            if !seen.insert(&track.id) {
                return Err(format!(
                    "forecast_tracks[{index}].id: duplicate '{}'",
                    track.id
                ));
            }
            if crate::forecast::model_catalog::model_by_id(&track.model).is_none() {
                return Err(format!(
                    "forecast_tracks[{index}].model: unknown model '{}'",
                    track.model
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod forecast_track_tests {
    use super::*;
    #[test]
    fn declared_models_round_trip_and_invalid_entries_name_their_field() {
        let track = ForecastTrack {
            id: "nbm".into(),
            model: "ncep_nbm_conus".into(),
        };
        let config = Config {
            forecast_tracks: vec![track.clone()],
            ..Default::default()
        };
        let restored: Config = toml::from_str(&toml::to_string(&config).unwrap()).unwrap();
        assert_eq!(restored.forecast_tracks, vec![track.clone()]);
        assert!(ForecastTrack::validate_all(&restored.forecast_tracks).is_ok());
        for id in ["", "merged", "Not-a-slug", "../escape", "1model"] {
            let invalid = ForecastTrack {
                id: id.into(),
                ..track.clone()
            };
            assert!(ForecastTrack::validate_all(&[invalid])
                .unwrap_err()
                .contains("[0].id"));
        }
        assert!(ForecastTrack::validate_all(&[track.clone(), track.clone()])
            .unwrap_err()
            .contains("[1].id"));
        assert!(ForecastTrack::validate_all(&vec![track.clone(); 5]).is_err());
        let invalid = ForecastTrack {
            model: "unknown_model".into(),
            ..track
        };
        assert!(ForecastTrack::validate_all(&[invalid])
            .unwrap_err()
            .contains("[0].model"));
    }
}

// ----- UI preferences -----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct UiConfig {
    #[serde(default)]
    pub radar: RadarUiConfig,
    /// Soil probes removed from the sensor lists that LocalSky can still
    /// see: a Home Assistant entity, or a channel its source keeps
    /// reporting. Ids as a zone binds them (`ha:<entity>` or
    /// `source:<id>:<key>`). A probe bound to a zone is always listed.
    #[serde(default)]
    pub hidden_soil_probes: Vec<String>,
    /// The theme a browser starts in until somebody picks one there. The setup
    /// wizard writes `field` for a new installation. Absent on an installation
    /// from before that theme, which stays in Classic Blue and is asked once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_style: Option<UiStyle>,
}

/// The themes a browser can wear (`components::settings::theme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum UiStyle {
    Field,
    Slate,
    Classic,
}

impl UiStyle {
    /// The value `<html data-style>` and the browser's own storage use.
    pub fn id(self) -> &'static str {
        match self {
            Self::Field => "field",
            Self::Slate => "slate",
            Self::Classic => "classic",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct RadarUiConfig {
    /// Radar tile providers offered in the layer menu, by catalog id
    /// (see radar_catalog::providers()). Empty (the default) means
    /// Auto: the region-smart recommended set for the configured
    /// station location. Non-empty means exactly this menu, in this
    /// order; ANY catalog provider is allowed anywhere, so a user in
    /// Europe can deliberately switch on a US source to compare.
    #[serde(default)]
    pub providers: Vec<String>,
    /// Radar overlays enabled by default for a browser with no stored
    /// preference. Accepts provider ids AND feature ids from
    /// radar_catalog (legacy precip/nexrad/lightning ids are still
    /// accepted and normalized to their catalog successors). Once a
    /// user toggles layers, their choice persists per-browser in
    /// localStorage and wins over this list.
    #[serde(default = "default_radar_layers")]
    pub default_layers: Vec<String>,
    /// Keep the pictures of the animated radar on this server: each one is
    /// fetched from its source once and served to every device. Off, every
    /// browser fetches them from the source itself.
    #[serde(default = "default_true")]
    pub keep_tiles: bool,
}

impl Default for RadarUiConfig {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            default_layers: default_radar_layers(),
            keep_tiles: true,
        }
    }
}

fn default_radar_layers() -> Vec<String> {
    // Catalog successors of the old hardcoded precip + NEXRAD +
    // strikes trio; sourced from the catalog so the radar panel's
    // non-ssr fallback can never drift from the config default.
    crate::radar_catalog::default_layer_ids()
        .iter()
        .map(|s| s.to_string())
        .collect()
}

// ----- Persistence retention -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct PersistenceConfig {
    /// Days of sensor_history readings to keep. Rows older than this are
    /// pruned opportunistically as new readings are ingested. 0 disables
    /// pruning (keep everything forever).
    #[serde(default = "default_retention_days")]
    pub retention_days: u32,
    /// Days of run/skip/decision history to keep. 0 (the default) keeps
    /// everything forever, which is what makes year-over-year trends in
    /// History possible. Set a cap only if disk is genuinely tight.
    #[serde(default)]
    pub runs_retention_days: u32,
    /// The backups LocalSky makes by itself.
    #[serde(default)]
    pub backup: BackupConfig,
}

impl Default for PersistenceConfig {
    fn default() -> Self {
        Self {
            retention_days: default_retention_days(),
            runs_retention_days: 0,
            backup: BackupConfig::default(),
        }
    }
}

/// One backup a night, on unless somebody turns it off.
/// `LOCALSKY_AUTO_BACKUP_HOURS` and `LOCALSKY_BACKUP_KEEP`, where they are set,
/// decide in place of this (`scheduler::backup`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(default)]
pub struct BackupConfig {
    pub enabled: bool,
    /// The hour of the day it is made in, 0 to 23, in the deployment's time.
    /// 1 by default: the day before is complete, and watering before sunrise
    /// has not begun.
    pub hour: u32,
    /// How many are kept, 1 to 30; the oldest goes when a new one is complete.
    /// 3 by default. A backup is about a tenth of the history file, so three
    /// take little room, and a mistake that is noticed two days later is still
    /// to be undone.
    pub keep: u32,
}

impl BackupConfig {
    pub const MOST_KEPT: u32 = 30;
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hour: 1,
            keep: 3,
        }
    }
}

pub fn default_retention_days() -> u32 {
    90
}

// ----- Update check -----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct UpdatesConfig {
    /// When true, poll https://localsky.io/latest.json daily and surface
    /// "update available" in the UI. Plain GET (version in the User-Agent,
    /// nothing per-install attached); off by default so fresh installs
    /// phone nowhere.
    #[serde(default)]
    pub check_enabled: bool,
}

// ----- LAN presence -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct NetworkConfig {
    /// Announce _localsky._tcp via mDNS so clients (HACS zeroconf)
    /// discover this instance. Announce-only; requires host networking
    /// under Docker to be visible beyond the container.
    #[serde(default = "default_true_network")]
    pub mdns_enabled: bool,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self { mdns_enabled: true }
    }
}

fn default_true_network() -> bool {
    true
}

// ----- Authentication policy -----

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    /// No authentication. The pre-auth behavior; right for deployments
    /// already gated by a reverse proxy or an isolated trusted LAN.
    #[default]
    Disabled,
    /// Login required for the UI + API. Static assets, /api/v1/info,
    /// ingest receivers, and liveness stay public; see auth::middleware.
    Required,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct AuthConfig {
    #[serde(default)]
    pub mode: AuthMode,
    /// Browser session lifetime. Rolling: activity extends it.
    #[serde(default = "default_session_ttl_days")]
    pub session_ttl_days: u32,
    /// CIDRs that skip auth while mode = required, e.g. "10.0.0.0/24".
    /// Lets an operator require login from the WAN/VPN side while the
    /// home LAN stays frictionless.
    #[serde(default)]
    pub trusted_networks: Vec<String>,
    /// CIDRs of reverse proxies whose X-Forwarded-For is believed,
    /// e.g. "172.18.0.0/16". When the socket peer is NOT in this list
    /// the peer address itself is the client IP and X-Forwarded-For is
    /// ignored (it is trivially spoofable). Empty = never trust XFF.
    #[serde(default)]
    pub trusted_proxies: Vec<String>,
    /// Extra Origins allowed to make state-changing API calls, e.g.
    /// "https://dash.example.com". Same-origin requests (Origin host
    /// matching the request Host) always pass; this list is for
    /// deliberate cross-origin frontends.
    #[serde(default)]
    pub trusted_origins: Vec<String>,
    /// Identity header an authenticating reverse proxy stamps on requests
    /// it has already logged in, e.g. "X-Auth-Request-Email" (oauth2-proxy).
    /// Honored ONLY when the socket peer is inside `trusted_proxies`; a
    /// non-empty value then vouches the caller as an authenticated operator
    /// on the privileged config/backup surface, in both auth modes. The
    /// proxy MUST strip or overwrite this header on client traffic. Unset
    /// (the default) = the header is never consulted.
    #[serde(default)]
    pub proxy_auth_header: Option<String>,
    /// Allowed values for `proxy_auth_header`, compared case-insensitively
    /// (header values are typically emails). Empty = any non-empty value
    /// the trusted proxy stamps is accepted.
    #[serde(default)]
    pub proxy_auth_allow: Vec<String>,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            mode: AuthMode::Disabled,
            session_ttl_days: default_session_ttl_days(),
            trusted_networks: Vec::new(),
            trusted_proxies: Vec::new(),
            trusted_origins: Vec::new(),
            proxy_auth_header: None,
            proxy_auth_allow: Vec::new(),
        }
    }
}

fn default_session_ttl_days() -> u32 {
    30
}

// ----- Structured trigger rules (no-code) -----
//
// A complement to Rhai `scripting`: the same augment-only safety boundary,
// expressed as serde data the UI builds with dropdowns. The rule model +
// evaluator live in `crate::engine::conditions`; this is just the config
// container so every existing localsky.toml (which has no `[conditions]`
// block) still parses via `#[serde(default)]`.

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct ConditionsConfig {
    #[serde(default)]
    pub rules: Vec<crate::engine::conditions::ConditionRule>,
}

// ----- User scripting (Rhai) -----
//
// Augment-only custom skip rules. The engine computes a script hold even
// when a built-in gate wins, so a manual weather waiver cannot waive it.
// A script never clears another gate. True or a non-empty string adds a
// hold; false or an empty string is a no-op. Compilation/evaluation errors
// and unsupported results hold watering. Scripts are sandboxed: no I/O,
// imports, or unbounded operation count. Changes require a restart.

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct ScriptingConfig {
    #[serde(default)]
    pub skip_rules: Vec<ScriptRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct ScriptRule {
    /// snake_case id; shows in the Rule Lab trace.
    pub id: String,
    /// Display label (defaults to `id` if blank).
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Rhai script. Reads the current decision inputs as variables:
    /// temp_now_f, wind_now_mph, rain_today_in, rain_intensity_now_in_hr,
    /// humidity_now_pct, forecast_in, rain_tomorrow_prob_pct,
    /// rain_next_4h_in, wind_max_today_mph, temp_min_24h_f, temp_max_3day_f,
    /// days_since_significant_rain. Return `true` to skip, or a non-empty
    /// string for a custom skip reason.
    pub script: String,
}

// ----- Manual schedules -----
//
// Smart-irrigation auto-mode is the default, but operators can also
// define explicit per-zone schedules that fire at fixed weekday-and-
// time slots. Schedules respect Phase C watering restrictions exactly
// like smart-irrigation runs do: if a restriction would block the
// dispatch (wrong weekday, forbidden hour), the run is skipped with a
// reason logged to the runs table.
//
// They respect two more things, and the split between them is the point.
// The operator's own holds bind unconditionally -- Rain delay, the vacation
// pause, the Skip overrides, the hold-all switch. The engine's WEATHER
// SAFETY gates -- freeze, overnight freeze, wind now, wind forecast, rain
// falling now, and the live-data fail-safe -- bind too, but they are the
// ones `ignore_weather_safety` can waive per schedule. What a schedule
// never consults, waiver or not, is the rain-forecast and soil gates: a
// schedule exists because the owner wants water at a time of their
// choosing, and holding it because the soil model thinks the zone is
// already fine would defeat the whole point of setting one.
//
// `ManualMode::Override` is the default: smart-irrigation dispatch is
// suppressed for any zone with an enabled override schedule today.
// Smart math still computes for nerd visibility. `Floor` runs both
// useful for "minimum coverage" patterns where smart adds extra when
// the deficit grows large.

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct ManualSchedule {
    /// Operator-set unique identifier (snake_case). Used by the
    /// scheduler dedupe key + the runs table source column.
    pub id: String,
    /// Display label. Defaults to `id` if blank.
    #[serde(default)]
    pub name: String,
    /// Zone slug this schedule fires. References a key in `Config.zones`.
    pub zone_slug: String,
    /// Disable to retain the entry but skip evaluation.
    #[serde(default = "default_true_schedule")]
    pub enabled: bool,
    /// Weekdays the schedule fires (`chrono::Weekday::num_days_from_sunday`:
    /// 0=Sun..6=Sat). Empty = never (effectively disabled).
    #[serde(default)]
    pub weekdays: Vec<u8>,
    /// Local-time hour (0..23) the schedule fires.
    pub start_hour: u8,
    /// Local-time minute (0..59) the schedule fires.
    pub start_minute: u8,
    /// Per-dispatch duration in whole minutes. Tightened further if a
    /// Phase C restriction caps run length for the zone.
    pub duration_minutes: u32,
    /// Override vs Floor; see module-level note above.
    #[serde(default)]
    pub mode: ManualMode,
    /// Water this schedule even when the weather says it is unsafe to.
    /// Default `false`, and it belongs there unless you have a reason.
    ///
    /// THE RISK, plainly. With this on, the schedule opens valves in a hard
    /// freeze. Water on plants and standing in lines at freezing temperatures
    /// kills the plants and bursts the pipes, and a burst line floods whatever
    /// it runs through until someone notices. It also sprays into high wind,
    /// which puts the water on the street instead of the yard, and it waters
    /// through rain that is falling right now. Worst of all, it waters when
    /// LocalSky has NO live weather at all, which means it cannot tell you
    /// which of those is happening while it does it.
    ///
    /// WHAT IT TURNS OFF, and nothing beyond this list: the freeze-now,
    /// overnight-freeze, wind-now, wind-forecast and rain-now gates, the
    /// live-data fail-safe, and the stale-snapshot hold that stands in for the
    /// fail-safe when the engine has published no verdict at all. Each of those
    /// is a gate the smart morning would stop on.
    ///
    /// WHAT IT DOES NOT TOUCH. It never beats an operator hold. Rain delay, the
    /// vacation pause (timed or toggle), a per-zone or global Skip override and
    /// the hold-all switch all still stop this schedule with the flag on. Those
    /// are you saying stop NOW; this flag is something you set weeks ago, and a
    /// weeks-old setting must not beat a live instruction. It does not touch
    /// watering restrictions either, which are law, not weather. And it has
    /// nothing to say about the rain-forecast and soil gates: a manual schedule
    /// never consulted those to begin with, because it exists to put water down
    /// at a time you chose.
    ///
    /// Every dispatch this flag actually rescues writes a History row naming the
    /// gate it overrode. A waiver that leaves no trace is how someone forgets it
    /// is on.
    #[serde(default)]
    pub ignore_weather_safety: bool,
}

fn default_true_schedule() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ManualMode {
    /// Default: smart-irrigation dispatch for this zone is suppressed
    /// whenever an enabled Override schedule applies today. The smart
    /// engine's daily verdict + math still compute for visibility.
    #[default]
    Override,
    /// Schedule fires AND smart-irrigation may add additional runs if
    /// its deficit math justifies it. Useful for minimum-coverage
    /// patterns; risks overwatering if the smart deficit is already
    /// satisfied by the scheduled run.
    Floor,
}

// ----- Deployment -----

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct Deployment {
    pub location: Location,
    #[serde(default)]
    pub units: Units,
    /// IANA TZ name. None = derive from lat/lon at boot.
    pub timezone: Option<String>,
    #[serde(default = "default_display_name")]
    pub display_name: String,
    /// House-address parity for jurisdictions that gate watering days
    /// by odd vs even address (e.g. St. Johns River WMD in Florida, or
    /// the odd/even day schemes used by Australian and Spanish water
    /// utilities). Defaults to `NotApplicable`, which makes
    /// weekday-restriction gates a no-op even when configured.
    #[serde(default)]
    pub address_parity: AddressParity,
    /// Where the irrigation snapshot is sourced from. `Auto` (default)
    /// uses Home Assistant when HA env is configured, else builds the
    /// snapshot natively (standalone). `HomeAssistant`/`Standalone` force
    /// a path. See `resolve_snapshot_source`.
    #[serde(default)]
    pub mode: DeploymentMode,
    /// DEPRECATED (0.9.0): read by nothing. Shadow-native mode (build the
    /// native snapshot beside the HA one and diff them) is gone; the field
    /// stays so existing files still parse.
    #[serde(default)]
    pub shadow_native: bool,
    /// HA-mode only: the entity-id prefix of the OpenSprinkler (or other)
    /// controller integration in Home Assistant. The snapshot builder reads
    /// `switch.<prefix>_enabled`, `sensor.<prefix>_water_level`, and
    /// `binary_sensor.<prefix>_<zone>_station_running` from it. Set this to
    /// match how the controller's device is named in your HA. Standalone
    /// mode ignores it (controllers are read directly).
    #[serde(default = "default_ha_sprinkler_prefix")]
    pub ha_sprinkler_prefix: String,
}

fn default_ha_sprinkler_prefix() -> String {
    "opensprinkler".to_string()
}

/// Snapshot-source mode. Standalone needs no Home Assistant; HA is one
/// optional source among many.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    /// Native when no HA env is configured, otherwise Home Assistant.
    #[default]
    Auto,
    /// Always build the snapshot from Home Assistant (legacy path).
    HomeAssistant,
    /// Always build the snapshot natively (no HA required).
    Standalone,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum AddressParity {
    #[default]
    NotApplicable,
    Odd,
    Even,
}

fn default_display_name() -> String {
    "LocalSky".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct Location {
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub elevation_m: Option<f64>,
}

impl Location {
    /// Whether a real place has been entered. Exactly (0, 0) is the
    /// unset marker: a point in the Gulf of Guinea nobody irrigates, and
    /// the value every legacy path left behind when nothing was set.
    /// Nothing in LocalSky fetches weather for it.
    pub fn is_set(&self) -> bool {
        !(self.lat == 0.0 && self.lon == 0.0)
    }
}

// `Units` is defined in the both-features `crate::model` module (so the hydrate
// client can deserialize it off the irrigation snapshot) and re-exported here so
// `deployment.units`, the wizard, and the settings UI keep their existing
// `config::schema::Units` path.
pub use crate::model::Units;

// ----- Feature toggles -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct Features {
    /// True on a demo install. A readout, not a switch: demo mode is
    /// enabled with `LOCALSKY_DEMO=1`, and the seeded demo config sets
    /// this so the Advanced page's status line says so.
    #[serde(default)]
    pub demo_mode: bool,
    #[serde(default = "default_true")]
    pub enable_mqtt_publish: bool,
    #[serde(default = "default_true")]
    pub enable_advisor: bool,
    #[serde(default = "default_true")]
    pub enable_push: bool,
    #[serde(default)]
    pub nerd_mode_default: bool,
    /// Anonymous telemetry (version, OS family, controller types). Off by
    /// default; opt-in only.
    #[serde(default)]
    pub telemetry: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            demo_mode: false,
            enable_mqtt_publish: true,
            enable_advisor: true,
            enable_push: true,
            nerd_mode_default: false,
            telemetry: false,
        }
    }
}

fn default_true() -> bool {
    true
}

// ----- Weather sources -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct SourceEntry {
    /// Stable identifier the engine + UI use to reference this source.
    pub id: String,
    /// Higher priority wins per-field merge. Conventional ranges:
    /// 100 = LAN station (truth), 50 = forecast model, 10 = fallback.
    #[serde(default = "default_source_priority")]
    pub priority: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Maximum age (seconds) an observation from this source may have
    /// before it is considered stale: /api/health caps its status at
    /// "stale" and the merge layer excludes it from candidate values.
    /// None (default) keeps the kind-default freshness windows only.
    #[serde(default)]
    pub max_age_s: Option<u64>,
    #[serde(flatten)]
    pub source: SourceKind,
}

/// Merge priority a source entry gets when it states none. Public
/// because the Cloud and Weather chain view resolves the same missing
/// value, and it used to assume 100 while the config assumes this, so a
/// station with no explicit priority sat in a different place on screen
/// than it did in the merge.
pub const DEFAULT_SOURCE_PRIORITY: i32 = 50;

fn default_source_priority() -> i32 {
    DEFAULT_SOURCE_PRIORITY
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(tag = "kind", content = "config", rename_all = "snake_case")]
pub enum SourceKind {
    TempestUdp(TempestUdpConfig),
    TempestWs(TempestWsConfig),
    OpenMeteo(OpenMeteoConfig),
    EcowittLocal(EcowittLocalConfig),
    /// Ecowitt gateway local-API poller (E1). Reads /get_livedata_info on
    /// the LAN; coexists with HA's push integration.
    EcowittGwPoll(EcowittGwPollConfig),
    DavisWll(DavisWllConfig),
    Nws(NwsConfig),
    // The whole codebase (kind_options, default_config_text, kind_pretty,
    // kind_icon, source_fields, health/sensors kind labels) keys on the string
    // `openweather`; the auto snake_case tag `open_weather` was the odd one out.
    // Serialize as `openweather` so a persisted source round-trips into the same
    // string every UI consumer expects (the labeled Connection form, icons, the
    // segmented picker). Keep `open_weather` as a deserialize alias for any
    // older on-disk config or engine-emitted value that used the snake_case tag.
    #[serde(rename = "openweather", alias = "open_weather")]
    OpenWeather(OpenWeatherConfig),
    PirateWeather(PirateWeatherConfig),
    MetNorway(MetNorwayConfig),
    /// Synoptic Data / MesoWest real-station observation network
    /// (api.synopticdata.com). A free API token pulls the LATEST observation
    /// from the nearest reporting station (wind, pressure, temp/humidity): a
    /// real instrument report, like NWS, but from Synoptic's much denser mesonet
    /// coverage. Emits only CURRENT scalars into the merge (not a forecast
    /// snapshot), so it is excluded from `is_forecast()`.
    #[serde(rename = "synoptic")]
    Synoptic(SynopticConfig),
    /// NOAA MRMS (Multi-Radar Multi-Sensor): the US national gauge-corrected
    /// radar QPE grid. Keyless, US-only, observation-grade radar rain (it sees
    /// the rain on your block, not just a distant airport). Refreshed about
    /// every 2 minutes. Emits only the CURRENT rain scalars (rate + today total)
    /// into the merge; it is NOT a forecast snapshot provider, so it is excluded
    /// from `is_forecast()`. Auto-seeded in the US exactly like NWS (keyless
    /// regional authority).
    #[serde(rename = "noaa_mrms")]
    NoaaMrms(NoaaMrmsConfig),
    AmbientWeather(AmbientWeatherConfig),
    Netatmo(NetatmoConfig),
    Yolink(YolinkConfig),
    Lacrosse(LacrosseConfig),
    TuyaCloud(TuyaCloudConfig),
    HaPassthrough(HaPassthroughConfig),
    /// Subscribe to MQTT topics from any publisher (Tasmota, ESPHome,
    /// Zigbee2MQTT, raw MQTT publishers). Works standalone (no HA
    /// required) when paired with a broker like Mosquitto.
    Mqtt(MqttSourceConfig),
    /// Generic HTTP webhook receiver. Any device that can POST JSON
    /// (Arduino, Pi script, custom commercial gateway) feeds LocalSky
    /// without needing MQTT or HA.
    HttpWebhook(HttpWebhookConfig),
    /// Generic OUTBOUND REST poller: fetch any JSON HTTP API on an interval and
    /// map JSON paths -> WeatherFields / per-zone soil. The counterpart to the
    /// HTTP webhook receiver, for APIs LocalSky must pull. One adapter covers
    /// WeatherUnderground PWS, Tomorrow.io, Aeris/Xweather, AcuRite cloud, Davis
    /// WeatherLink cloud, RainMachine-as-source, and any other JSON weather API.
    RestPoll(RestPollConfig),
    /// Prometheus instant-query source: pull weather/soil readings a self-hoster
    /// already scrapes into Prometheus (a station exporter, an ESPHome/MQTT
    /// exporter, node_exporter with a sensor textfile, etc.) via PromQL. Each
    /// query maps to a WeatherField or a per-zone soil channel.
    Prometheus(PrometheusConfig),
    /// InfluxDB source: pull weather/soil readings a self-hoster already stores
    /// in InfluxDB via InfluxQL (`GET /query`, JSON results). Works against v1
    /// (db + optional basic-auth) and v2 (org + token, v1-compat /query). Each
    /// query maps to a WeatherField or a per-zone soil channel.
    #[serde(rename = "influxdb")]
    InfluxDb(InfluxDbConfig),
    /// Apple WeatherKit REST forecast + current source. Needs an Apple Developer
    /// WeatherKit key (team id, key id, service id, and the .p8 private key); the
    /// adapter mints the ES256 JWT itself. Uses the app's configured location.
    #[serde(rename = "weatherkit")]
    WeatherKit(WeatherKitConfig),
    /// Blitzortung.org community lightning network (display-only map/
    /// dashboard layer). Opt-in, default OFF: see BlitzortungConfig.
    Blitzortung(BlitzortungConfig),
    DemoReplay(DemoReplayConfig),
}

impl SourceKind {
    /// Sources that fetch for the deployment's coordinates. With no
    /// location set they are not polled at all: the alternative was a
    /// forecast for open ocean presented as the yard's.
    pub fn needs_location(&self) -> bool {
        matches!(
            self,
            SourceKind::Nws(_)
                | SourceKind::MetNorway(_)
                | SourceKind::NoaaMrms(_)
                | SourceKind::OpenWeather(_)
                | SourceKind::PirateWeather(_)
                | SourceKind::Synoptic(_)
                | SourceKind::WeatherKit(_)
                | SourceKind::OpenMeteo(_)
        )
    }
}

impl SourceKind {
    /// True for the forecast-model cloud kinds that emit a whole
    /// `SourceEvent::Forecast` snapshot (daily/hourly arrays) into the
    /// forecast pipeline: Open-Meteo, NWS, MET Norway, OpenWeather, Pirate
    /// Weather, Apple WeatherKit. These are arbitrated whole-snapshot by the
    /// `forecast_bridge`, and are the candidates the "Forecast source" picker
    /// and the `forecast_provider` pin select among. The single source of truth
    /// for "which kinds drive the forecast" so main.rs and the config API agree.
    pub fn is_forecast(&self) -> bool {
        use SourceKind::*;
        matches!(
            self,
            OpenMeteo(_)
                | Nws(_)
                | OpenWeather(_)
                | PirateWeather(_)
                | MetNorway(_)
                | WeatherKit(_)
        )
    }

    /// True for a source that reads this home's own station or sensors, on the
    /// network or through the vendor's cloud. False for a weather service.
    pub fn reads_own_hardware(&self) -> bool {
        use SourceKind::*;
        matches!(
            self,
            TempestUdp(_)
                | TempestWs(_)
                | EcowittLocal(_)
                | EcowittGwPoll(_)
                | DavisWll(_)
                | AmbientWeather(_)
                | Netatmo(_)
                | Yolink(_)
                | Lacrosse(_)
                | TuyaCloud(_)
                | HaPassthrough(_)
                | Mqtt(_)
                | HttpWebhook(_)
                | RestPoll(_)
                | Prometheus(_)
                | InfluxDb(_)
        )
    }

    /// True for a source that can supply radar map tiles. Today that is an
    /// Open-Meteo source with `include_radar` enabled: it powers the radar
    /// map's precipitation nowcast overlay (`/api/v1/radar/precip`). The radar
    /// settings page surfaces a "no radar source" banner when no enabled source
    /// satisfies this.
    pub fn provides_radar_tiles(&self) -> bool {
        matches!(self, SourceKind::OpenMeteo(c) if c.include_radar)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct TempestUdpConfig {
    #[serde(default = "default_tempest_bind")]
    pub bind_addr: String,
    /// Optional: filter to a specific Tempest hub serial (`HB-00012345`).
    /// Null = accept any hub broadcasting on the LAN.
    #[serde(default)]
    pub hub_serial: Option<String>,
}

fn default_tempest_bind() -> String {
    "0.0.0.0:50222".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct TempestWsConfig {
    pub access_token: String,
    pub station_id: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct OpenMeteoConfig {
    #[serde(default = "default_open_meteo_forecast_days")]
    pub forecast_days: u32,
    #[serde(default = "default_open_meteo_forecast_hours")]
    pub forecast_hours: u32,
    /// Past days of daily model data to fetch alongside the forecast
    /// (the model archive rung of the observed-rain ladder + the
    /// days-since-rain backstop). Honored by the fetch since 1.21.0
    /// (earlier builds hardcoded 3), clamped to 1..=7 at use. Default 3.
    #[serde(default = "default_open_meteo_past_days")]
    pub past_days: u32,
    /// Whether this Open-Meteo source advertises itself as a radar-capable
    /// source (`provides_radar_tiles`). On by default so a fresh install's
    /// default Open-Meteo source powers the Live Radar map's precipitation
    /// nowcast overlay with no manual step. It gates only the settings
    /// "no radar source" banner and the precip overlay's on-demand fetch;
    /// it adds no per-refresh server load (the `/api/v1/radar/precip` call
    /// happens client-side only when the user opens that layer). Configs
    /// that omit the field inherit true so radar works out of the box.
    #[serde(default = "default_open_meteo_include_radar")]
    pub include_radar: bool,
    /// Open-Meteo weather model id (`&models=` parameter), from the
    /// forecast::model_catalog. The default "best_match" keeps the
    /// fetch URL byte-identical to the pre-model-selection one, so
    /// configs written before this field existed behave unchanged.
    #[serde(default = "default_open_meteo_model")]
    pub model: String,
    /// Base URL of a SELF-HOSTED Open-Meteo instance (the open-meteo
    /// Docker image serving /v1/forecast from locally synced model data),
    /// e.g. "http://192.0.2.10:8080". When set it becomes the FIRST
    /// rung of the endpoint ladder; the hosted api.open-meteo.com and its
    /// verified mirrors remain behind it as automatic fallback, so a down
    /// self-hosted instance degrades to the hosted service instead of a
    /// dead forecast. None (the default) keeps the hosted ladder exactly
    /// as before. Scheme + host [+ port]; no trailing path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
}

fn default_open_meteo_forecast_days() -> u32 {
    7
}
fn default_open_meteo_forecast_hours() -> u32 {
    48
}
fn default_open_meteo_past_days() -> u32 {
    3
}
fn default_open_meteo_include_radar() -> bool {
    true
}
fn default_open_meteo_model() -> String {
    crate::forecast::model_catalog::DEFAULT_MODEL.to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct EcowittLocalConfig {
    /// HTTP endpoint LocalSky exposes for the Ecowitt gateway to POST to.
    /// Default = /ingest/ecowitt under the main listener.
    #[serde(default = "default_ecowitt_path")]
    pub path: String,
    /// Optional shared secret in the GW URL config (`?key=...`).
    #[serde(default)]
    pub shared_secret: Option<String>,
}

fn default_ecowitt_path() -> String {
    "/ingest/ecowitt".to_string()
}

/// Native Ecowitt gateway POLLER (E1). Unlike `EcowittLocal` (which receives
/// the gateway's push), this polls the gateway's local HTTP API
/// `GET http://<host>/get_livedata_info` on the LAN and records every
/// reading (soil channels, temp/humidity, rain, wind) into sensor_history,
/// keyed the same way the push path keys them (soilmoisture1.., tempf, ...).
/// It coexists with Home Assistant's own Ecowitt integration because polling
/// the local API doesn't contend for the gateway's single push destination.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct EcowittGwPollConfig {
    /// Gateway IP or hostname on the LAN (e.g. "192.0.2.12"). Found via
    /// native discovery (Phase E2) or entered manually.
    pub host: String,
    /// Poll cadence in seconds. The gateway samples roughly every 16s; 30s
    /// is plenty for irrigation and easy on the device.
    #[serde(default = "default_ecowitt_poll_s")]
    pub poll_interval_s: u32,
    /// Per-channel raw-AD soil calibration, keyed by channel ("1".."N"). When
    /// present, the poller reads /get_cli_soilad and computes moisture from the
    /// raw AD via (ad - ad_dry) / (ad_wet - ad_dry) * 100, clamped 0..100
    /// matching whatever dry/wet endpoints you captured rather than the
    /// gateway's own (often unset) % value. Lets LocalSky own calibrated soil
    /// natively instead of leaning on a Home Assistant template sensor.
    /// BTreeMap, not HashMap: two HashMap instances with identical contents
    /// can serialize their keys in different orders (per-instance hasher
    /// seeds), which made the restart-required source fingerprint compare a
    /// TOML-loaded config against a JSON round-tripped one and report a
    /// phantom source change on every untouched-sources config write.
    #[serde(default)]
    pub soil_calibration: std::collections::BTreeMap<String, SoilAdCalibration>,
    /// Gateway web-UI login, used ONLY for management writes (unregistering a
    /// sensor via `set_sensors_info`). The read/poll endpoints (get_livedata_info,
    /// get_cli_soilad) are unauthenticated on the LAN and never use these, so a
    /// config without credentials polls exactly as before. Set them to let
    /// LocalSky remove a sensor from the gateway (Tier 1 device management)
    /// instead of the operator doing it by hand in the Ecowitt UI. Absent =
    /// management writes are unavailable (the remove flow clears the LocalSky
    /// binding only and tells the operator to delete it on the gateway).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

/// Dry (probe in air) and wet (probe in water/saturated) raw-AD endpoints for
/// one soil channel. moisture% = (ad - ad_dry) / (ad_wet - ad_dry) * 100.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct SoilAdCalibration {
    pub ad_dry: f64,
    pub ad_wet: f64,
}

fn default_ecowitt_poll_s() -> u32 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct NwsConfig {
    /// Identity sent to api.weather.gov (plain ASCII). Empty or omitted =
    /// LocalSky derives a real per-install identity at request time
    /// (`sources::resolve_outbound_user_agent`); set it only to hand the
    /// agency your own contact string.
    #[serde(default)]
    pub user_agent: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct OpenWeatherConfig {
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct PirateWeatherConfig {
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct MetNorwayConfig {
    /// Identity sent to api.met.no (their terms require one). Empty or
    /// omitted = LocalSky derives a real per-install identity at request
    /// time; set it only to hand the agency your own contact string.
    #[serde(default)]
    pub user_agent: String,
}

/// Synoptic Data (MesoWest) real-station observation source config. A free
/// public API token from synopticdata.com pulls the latest observation from the
/// nearest reporting station via `/v2/stations/nearesttime`. Mirrors the keyed
/// pattern of `OpenWeatherConfig` (one required credential) plus an optional
/// station pin + search radius; a config that omits either optional inherits its
/// default (nearest station within the default radius), so older on-disk configs
/// round-trip unchanged.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct SynopticConfig {
    /// Synoptic public API token from your synopticdata.com account. Treat like
    /// a password (Synoptic bills against it). The adapter passes it as the
    /// `token` query parameter.
    pub token: String,
    /// Optional station id to pin (STID, e.g. "KSLC"). When set the adapter
    /// requests that exact station instead of the nearest to the deployment
    /// location. Blank/None = nearest station.
    #[serde(default)]
    pub station_id: Option<String>,
    /// Nearest-station search radius in miles used with the deployment lat/lon
    /// when `station_id` is not pinned. Defaults to 25 miles; Synoptic's
    /// `radius` param takes the value in miles.
    #[serde(default = "default_synoptic_radius_mi")]
    pub radius_mi: f64,
}

fn default_synoptic_radius_mi() -> f64 {
    25.0
}

/// NOAA MRMS radar QPE source config. Keyless (no API key, no account): the
/// MRMS grids are public NOAA data. US-only coverage. Reads TWO product grids
/// each cycle: the gauge-corrected hourly QPE accumulation (`product`, the
/// accurate but ~1 to 1.5 hr lagged rainfall total) and an instantaneous radar
/// rain RATE (`rate_product`, valid ~now, refreshed every couple minutes). A
/// config that omits either field inherits its default, so older on-disk
/// configs and the keyless region auto-seed both round-trip unchanged.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct NoaaMrmsConfig {
    /// MRMS ACCUMULATION product grid id. Defaults to the gauge-corrected
    /// pass-2 1 hour QPE grid, the observation-grade gauge-corrected rainfall
    /// total. This is the accurate (but inherently ~1 to 1.5 hr lagged) read of
    /// how much rain actually fell. Kept a plain string so a future window (a
    /// different accumulation product) is a config edit, not a schema change.
    #[serde(default = "default_noaa_mrms_product")]
    pub product: String,
    /// MRMS instantaneous-RATE product grid id. Defaults to `PrecipRate`, the
    /// radar rain rate in mm/hr, updated about every 2 minutes and valid ~now.
    /// Read alongside `product` each cycle so MRMS provides BOTH a fresh
    /// current rain rate and the accurate (lagged) accumulation. A plain string
    /// for the same reason as `product`.
    #[serde(default = "default_noaa_mrms_rate_product")]
    pub rate_product: String,
}

fn default_noaa_mrms_product() -> String {
    "MultiSensor_QPE_01H_Pass2".to_string()
}

fn default_noaa_mrms_rate_product() -> String {
    "PrecipRate".to_string()
}

impl Default for NoaaMrmsConfig {
    fn default() -> Self {
        Self {
            product: default_noaa_mrms_product(),
            rate_product: default_noaa_mrms_rate_product(),
        }
    }
}

/// Davis WeatherLink Live (WLL) LAN gateway. Polls the WLL's local
/// HTTP endpoint `http://{host}/v1/current_conditions` (no auth) on
/// the configured interval. Compatible with Vantage Pro 2 + Vantage
/// Vue + EnviroMonitor connected to a WLL hub.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct DavisWllConfig {
    /// IP or hostname of the WLL device on the LAN.
    pub host: String,
    /// Transmitter ID (txid) of the ISS to read. Defaults to 1
    /// (the most common single-ISS install). Multi-station households
    /// should set this to the appropriate transmitter id.
    #[serde(default = "default_davis_wll_txid")]
    pub txid: u32,
    /// Map of WLL soil sensor CHANNEL number (1-4, from the type-2 soil/leaf
    /// record's `moist_soil_1..4`) -> zone_slug. The channels measure tension,
    /// which is no moisture percent, so the adapter only names the zone in its
    /// log and publishes no reading. Leaf wetness needs no mapping; it is
    /// emitted as the global LeafWetness reading.
    #[serde(default, deserialize_with = "channel_numbers")]
    pub soil_zone_map: BTreeMap<u32, String>,
}

/// The keys of a map are text in a file and in JSON. Inside an entry serde
/// reads them before it knows the `kind`, and does not turn them into numbers
/// afterwards.
fn channel_numbers<'de, D>(map: D) -> Result<BTreeMap<u32, String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut out = BTreeMap::new();
    for (channel, zone) in BTreeMap::<String, String>::deserialize(map)? {
        let Ok(number) = channel.trim().parse() else {
            let why = format!("soil_zone_map: \"{channel}\" is not a channel number");
            return Err(serde::de::Error::custom(why));
        };
        out.insert(number, zone);
    }
    Ok(out)
}

fn default_davis_wll_txid() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct AmbientWeatherConfig {
    pub app_key: String,
    pub api_key: String,
    pub mac_address: String,
}

/// YoLink (YoSmart) cloud sensor ecosystem at api.yosmart.com.
/// YoLink ships LoRa-based sensors that report via a B-LAN/M-LAN hub
/// up to YoSmart cloud. Auth is OAuth2 client_credentials (`UAID` +
/// `Secret Key` from the YoLink app developer portal).
///
/// Each entry in `device_field_map` maps a (LocalSky WeatherField name)
/// -> (yolink device_id + device_type + json path into its state). The
/// adapter polls each mapped device's state at the configured cadence
/// and emits an Observation per mapped field.
///
/// Most-relevant YoLink device types for LocalSky:
///   - THSensor (YS8003-UC outdoor temp/RH)
///   - LeakSensor (YS7903-UC), binary; map to a custom field via HA bridge if needed
///   - WaterMeterController, flow + total volume reads via state.waterFlow / state.waterReading
///   - GarageDoor / Hub / Switch, not weather/irrigation, skip
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct YolinkConfig {
    /// UAID from the YoLink app developer settings.
    pub client_id: String,
    /// Secret key paired with the UAID. Treat like a password.
    pub client_secret: String,
    /// Map LocalSky WeatherField name -> YoLink device + state path.
    #[serde(default)]
    pub device_field_map: Vec<YolinkFieldMap>,
    /// Optional base URL override; default api.yosmart.com.
    #[serde(default = "default_yolink_base_url")]
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct YolinkFieldMap {
    /// WeatherField variant name (CamelCase or snake_case accepted). Ignored
    /// when `zone_slug` is set (then this maps a per-zone soil channel).
    #[serde(default)]
    pub field: String,
    /// Mark this mapping as a soil probe associated with a zone. Each
    /// topic/entity/path has its own channel, independent of the zone name.
    /// Bind the discovered probe ID in the zone's soil_probes list.
    #[serde(default)]
    pub zone_slug: Option<String>,
    /// YoLink device id (deviceId from /api Home.getDeviceList).
    pub device_id: String,
    /// YoLink device type, used to compose the {Type}.getState method.
    /// Examples: "THSensor", "WaterMeterController", "LeakSensor".
    pub device_type: String,
    /// Dot-separated JSON path into the device's state object. The path
    /// is rooted at `data.state` of the API response. e.g. for THSensor
    /// the live temperature lives at `temperature`. For WaterMeter the
    /// rate lives at `waterFlow`, totalizer at `waterReading`.
    pub state_path: String,
    /// Linear scaling: out = raw * scale + offset. Defaults to identity.
    #[serde(default = "default_one")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
}

fn default_yolink_base_url() -> String {
    "https://api.yosmart.com".to_string()
}

fn default_one() -> f64 {
    1.0
}

/// Tuya cloud (openapi.tuya{us|eu|cn|in}.com), the OEM ecosystem behind
/// RainPoint, Smart Life-branded irrigation timers, dozens of consumer
/// soil moisture / leak / temperature sensors, and most cheap WiFi
/// flow meters. Auth is HMAC-SHA256 signed requests with an access_id
/// (client_id) + access_secret obtained from the Tuya IoT Platform.
///
/// User must:
///   1. Create a Cloud project at iot.tuya.com (free tier OK)
///   2. Link their Tuya/Smart Life app account ("Link Tuya App Account")
///   3. Copy access_id + access_secret into the wizard
///   4. Grab device_ids from the project's "Devices" tab
///
/// Same per-device-mapping shape as YoLink: list of WeatherField ->
/// (device_id + status code) pairs with linear scale + offset.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct TuyaCloudConfig {
    pub client_id: String,
    pub client_secret: String,
    /// Regional base URL. Defaults to US (openapi.tuyaus.com); EU users
    /// switch to openapi.tuyaeu.com, China to openapi.tuyacn.com, India
    /// to openapi.tuyain.com.
    #[serde(default = "default_tuya_base_url")]
    pub base_url: String,
    /// Map LocalSky WeatherField -> Tuya (device_id, status_code) pair.
    #[serde(default)]
    pub device_field_map: Vec<TuyaFieldMap>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct TuyaFieldMap {
    /// WeatherField variant name. Ignored when `zone_slug` is set (then this
    /// maps a per-zone soil channel).
    #[serde(default)]
    pub field: String,
    /// Mark this mapping as a soil probe associated with a zone. Each
    /// topic/entity/path has its own channel, independent of the zone name.
    /// Bind the discovered probe ID in the zone's soil_probes list.
    #[serde(default)]
    pub zone_slug: Option<String>,
    pub device_id: String,
    /// Tuya status code (DP code). Examples: "temp_current", "humi_current",
    /// "water_total", "water_current", "battery_percentage".
    pub status_code: String,
    #[serde(default = "default_one_tuya")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
}

fn default_tuya_base_url() -> String {
    "https://openapi.tuyaus.com".to_string()
}
fn default_one_tuya() -> f64 {
    1.0
}

/// LaCrosse "View" cloud (lacrossealerts.com / lacrosseview.com).
/// LaCrosse stations with the Gateway / View hub upload to the LaCrosse
/// cloud; the mobile + web apps read from a documented REST endpoint
/// (community-mapped by ha-lacrosseview and homeassistant-lacrosseview).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct LacrosseConfig {
    pub email: String,
    pub password: String,
    /// Optional device id ("LTV-WSDTH04" etc). When set, only the
    /// matching device's sensors are emitted. When None, the first
    /// active device under the account is used.
    #[serde(default)]
    pub device_id: Option<String>,
}

/// Netatmo Weather Station cloud. Uses the OAuth2 refresh_token grant
/// (one-time browser auth + paste the refresh_token in the wizard;
/// the adapter handles access_token rotation internally). Each MAC
/// addresses a single station; the adapter walks all modules under
/// that station and merges their readings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct NetatmoConfig {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
    /// MAC of the main station (e.g. "70:ee:50:00:11:22"). Required;
    /// the GET /api/getstationsdata response is filtered to this MAC.
    pub device_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct HaPassthroughConfig {
    pub base_url: String,
    pub bearer_token: String,
    /// Map of LocalSky WeatherField name -> HA entity_id. Lets users
    /// stitch sensors from arbitrary HA integrations into the engine.
    #[serde(default)]
    pub field_map: BTreeMap<String, String>,
    /// Map of HA entity_id -> zone_slug for soil probes. Each entity emits
    /// an independent KeyedReading. Bind its discovered ID in soil_probes.
    /// Additive to field_map.
    #[serde(default)]
    pub soil_zone_map: BTreeMap<String, String>,
    /// When the entity mapped to rain today resets its daily total, "HH:MM"
    /// on the deployment's clock. Absent means midnight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rain_resets_at: Option<String>,
}

/// MQTT sensor subscription. Each topic maps to a (WeatherField, optional
/// JSON path) pair. Standalone-friendly: works against any MQTT broker
/// (Mosquitto, EMQX, HiveMQ, the HA broker if you have HA, anything that
/// speaks MQTT 3.1.1 or 5.0). No HA required.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct MqttSourceConfig {
    pub broker_host: String,
    #[serde(default = "default_mqtt_broker_port")]
    pub broker_port: u16,
    /// Encrypt the connection. The broker's certificate must be signed by a
    /// public authority or one named in LOCALSKY_EXTRA_CA_CERTS.
    #[serde(default)]
    pub tls: bool,
    pub username: Option<String>,
    pub password: Option<String>,
    /// MQTT client id. Defaults to "localsky-source-<id>".
    #[serde(default)]
    pub client_id: Option<String>,
    /// One entry per (topic, field) mapping. The adapter subscribes to
    /// every topic and emits an Observation per matching message.
    pub subscriptions: Vec<MqttSubscription>,
}

fn default_mqtt_broker_port() -> u16 {
    1883
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct MqttSubscription {
    /// MQTT topic. Wildcards supported per MQTT spec (+/# segments).
    pub topic: String,
    /// Which weather field this topic publishes.
    pub field: String, // serialized as snake_case of WeatherField variant
    /// Optional JSON path into the payload (e.g. "soil_moisture",
    /// "0.value"). When unset, the entire payload is parsed as a number.
    #[serde(default)]
    pub json_path: Option<String>,
    /// Mark this mapping as a soil probe associated with a zone. Each
    /// topic/entity/path has its own channel, independent of the zone name.
    /// Bind the discovered probe ID in the zone's soil_probes list.
    #[serde(default)]
    pub zone_slug: Option<String>,
    /// Optional linear transform: published_value * scale + offset.
    /// Useful when a sensor reports raw ADC and you need percent, or
    /// when units don't match (e.g. C -> F: scale=1.8, offset=32).
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
    /// When this gauge resets its daily total, "HH:MM" on the deployment's
    /// clock. Only for a mapping to rain today. Absent means midnight; at any
    /// other time LocalSky rebuilds the calendar-day total from the gauge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

fn default_scale() -> f64 {
    1.0
}

/// Generic HTTP webhook receiver. POSTs land at /ingest/<path>; field
/// mappings drill into the payload per the same json_path scheme MQTT
/// subscribe uses. Optional token gate.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct HttpWebhookConfig {
    /// Path under /ingest/ where the device POSTs. e.g. "/ingest/lawn"
    /// or "/ingest/my-gateway". Must start with /.
    pub path: String,
    /// Optional shared secret. Devices include it via the
    /// X-LocalSky-Token header or ?token=<value> query parameter.
    #[serde(default)]
    pub token: Option<String>,
    /// Field mappings. Each entry: which WeatherField, optional JSON
    /// path drill-in, scale + offset for unit conversion.
    pub fields: Vec<HttpWebhookField>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct HttpWebhookField {
    /// WeatherField variant name. Ignored when `zone_slug` is set (then this
    /// maps a per-zone soil channel for a DIY gateway).
    #[serde(default)]
    pub field: String,
    /// Mark this mapping as a soil probe associated with a zone. Each
    /// topic/entity/path has its own channel, independent of the zone name.
    /// Bind the discovered probe ID in the zone's soil_probes list.
    #[serde(default)]
    pub zone_slug: Option<String>,
    #[serde(default)]
    pub json_path: Option<String>,
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
    /// When this gauge resets its daily total, "HH:MM" on the deployment's
    /// clock. Only for a mapping to rain today. Absent means midnight; at any
    /// other time LocalSky rebuilds the calendar-day total from the gauge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

/// Generic outbound REST poller. Fetches a JSON HTTP API on an interval and maps
/// JSON paths to WeatherFields / per-zone soil. Reuses the HTTP-webhook field
/// shape; the only extra config is the request (url, method, headers, body) and
/// the poll interval. Put query-param API keys in `url`; put header/bearer keys
/// in `headers`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct RestPollConfig {
    /// Full URL to poll. HTTPS recommended. Query-param API keys go here.
    pub url: String,
    /// HTTP method: "GET" (default) or "POST".
    #[serde(default = "default_rest_method")]
    pub method: String,
    /// Poll interval (seconds). Clamped to a 10s floor to stay API-friendly.
    #[serde(default = "default_rest_interval_s")]
    pub poll_interval_s: u64,
    /// Extra request headers, e.g. {"Authorization": "Bearer XYZ"} or an
    /// API-key header. Static values (no templating).
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// Optional request body (used when method = "POST").
    #[serde(default)]
    pub body: Option<String>,
    /// Field mappings (same shape as the HTTP webhook): each picks a
    /// WeatherField (or a per-zone soil channel via `zone_slug`), a JSON path
    /// into the response, and a scale + offset for unit conversion.
    pub fields: Vec<HttpWebhookField>,
}

fn default_rest_method() -> String {
    "GET".to_string()
}
fn default_rest_interval_s() -> u64 {
    300
}

/// Prometheus instant-query source. Polls `{url}/api/v1/query` once per query on
/// the interval and maps each PromQL result to a WeatherField or per-zone soil
/// channel. For self-hosters who already scrape weather/soil metrics into
/// Prometheus (a PWS exporter, ESPHome-via-prometheus, node_exporter textfile).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct PrometheusConfig {
    /// Base URL of the Prometheus server (e.g. http://prometheus.lan:9090).
    pub url: String,
    /// Poll interval (seconds). Clamped to a 10s floor.
    #[serde(default = "default_rest_interval_s")]
    pub poll_interval_s: u64,
    /// Optional HTTP basic-auth username (e.g. behind a reverse proxy).
    #[serde(default)]
    pub username: Option<String>,
    /// Optional HTTP basic-auth password.
    #[serde(default)]
    pub password: Option<String>,
    /// Each query maps one PromQL instant query to a reading.
    #[serde(default)]
    pub queries: Vec<PrometheusQuery>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct PrometheusQuery {
    /// WeatherField variant name (snake_case). Ignored when `zone_slug` is set
    /// (then this maps a per-zone soil channel instead of a global field).
    #[serde(default)]
    pub field: String,
    /// Mark this mapping as a soil probe associated with a zone. Each
    /// topic/entity/path has its own channel, independent of the zone name.
    /// Bind the discovered probe ID in the zone's soil_probes list.
    #[serde(default)]
    pub zone_slug: Option<String>,
    /// PromQL instant query that must evaluate to a single scalar/first-vector
    /// sample, e.g. `weather_temp_f{station="backyard"}`.
    pub query: String,
    /// Linear scaling: out = raw * scale + offset.
    #[serde(default = "default_one")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
}

/// InfluxDB source. Polls `{url}/query` (InfluxQL, JSON results) once per query.
/// Auth is a v2 token (Authorization: Token) when `token` is set, else v1 HTTP
/// basic-auth from `username`/`password` (both optional for an open instance).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct InfluxDbConfig {
    /// Base URL of the InfluxDB server (e.g. http://influxdb.lan:8086).
    pub url: String,
    /// Database (v1) or v1-compat bucket mapping (v2) passed as the `db` param.
    pub database: String,
    /// v2 organization, passed as the `org` param when set.
    #[serde(default)]
    pub org: Option<String>,
    /// v2 API token (sent as `Authorization: Token <token>`). Takes precedence
    /// over basic-auth when present.
    #[serde(default)]
    pub token: Option<String>,
    /// v1 HTTP basic-auth username (optional).
    #[serde(default)]
    pub username: Option<String>,
    /// v1 HTTP basic-auth password (optional).
    #[serde(default)]
    pub password: Option<String>,
    /// Poll interval (seconds). Clamped to a 10s floor.
    #[serde(default = "default_rest_interval_s")]
    pub poll_interval_s: u64,
    /// Each query maps one InfluxQL query to a reading.
    #[serde(default)]
    pub queries: Vec<InfluxQuery>,
}

/// Apple WeatherKit credentials. From the Apple Developer portal: a WeatherKit
/// service id, your team id, the key id, and the PKCS#8 .p8 private key contents.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct WeatherKitConfig {
    /// Key ID of the WeatherKit key (the `kid` JWT header).
    pub key_id: String,
    /// Apple Developer Team ID (the JWT `iss`).
    pub team_id: String,
    /// WeatherKit service identifier (the JWT `sub`; combined with the team id
    /// as `<team>.<service>` for the JWT `id` header).
    pub service_id: String,
    /// Contents of the downloaded `.p8` private key (PKCS#8 PEM). Treat like a
    /// password. The adapter signs ES256 JWTs with it locally.
    pub private_key_pem: String,
    /// BCP-47 language for textual fields (default "en").
    #[serde(default = "default_wk_language")]
    pub language: String,
}

fn default_wk_language() -> String {
    "en".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct InfluxQuery {
    /// WeatherField variant name (snake_case). Ignored when `zone_slug` is set.
    #[serde(default)]
    pub field: String,
    /// Mark this mapping as a soil probe associated with a zone. Each
    /// topic/entity/path has its own channel, independent of the zone name.
    /// Bind the discovered probe ID in the zone's soil_probes list.
    #[serde(default)]
    pub zone_slug: Option<String>,
    /// InfluxQL that returns one field, e.g.
    /// `SELECT last("temp_f") FROM "weather" WHERE "station"='backyard'`.
    pub query: String,
    /// Linear scaling: out = raw * scale + offset.
    #[serde(default = "default_one")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
}

/// Blitzortung.org community lightning feed: the volunteer-run global
/// detection network behind map.blitzortung.org. LocalSky connects to
/// the same public websocket firehose their map uses, keeps strikes
/// near the station, and renders them as a map/dashboard layer.
///
/// This is a DISPLAY-ONLY layer with hard boundaries set by the
/// project's terms (blitzortung.org contact page, captured 2026-06-12):
/// non-commercial private use, mandatory visible attribution
/// ("Lightning data: Blitzortung.org contributors, CC BY-SA 4.0"), and
/// explicitly NEVER a storm-warning/safety feature; LocalSky also never
/// feeds these strikes into irrigation or automation logic, and never
/// rebroadcasts them from project infrastructure.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct BlitzortungConfig {
    /// Explicit opt-in, default FALSE, on top of the entry-level
    /// `enabled` flag (which defaults true for every source kind).
    /// Merely adding a blitzortung entry must not open a connection to
    /// the volunteer-run servers; the operator flips this consciously
    /// after reading the terms (config validation surfaces them).
    #[serde(default)]
    pub enabled: bool,
    /// Keep only strikes within this distance of the station, in miles.
    /// The feed is a global firehose with no server-side geo filter, so
    /// the radius is applied locally before buffering.
    #[serde(default = "default_blitzortung_radius_mi")]
    pub radius_mi: f64,
    /// Transport. `websocket` (default) is the legacy public web-map
    /// firehose (ws1/ws2/ws7/ws8); `mqtt` is the dedicated Blitzortung
    /// broker (a sanctioned, credentialed endpoint that takes LocalSky
    /// off the public web-map servers). The decoded strike shape is the
    /// same on both, so only the connection differs.
    #[serde(default)]
    pub transport: BlitzortungTransport,
    /// WebSocket endpoints, rotated on failure. User-editable config
    /// rather than constants because the active host subset churns
    /// across Blitzortung web-client releases (the protocol is
    /// unversioned and serves their own map app first). An empty list
    /// falls back to these same defaults. Used only by the `websocket`
    /// transport.
    #[serde(default = "default_blitzortung_hosts")]
    pub hosts: Vec<String>,
    /// MQTT broker settings. Used only by the `mqtt` transport. The
    /// credential is intentionally NOT baked in: a shared credential in
    /// a self-hosted app that ships public source is effectively public,
    /// so the operator supplies the values Blitzortung issued them.
    #[serde(default)]
    pub mqtt: BlitzortungMqtt,
}

/// Which Blitzortung endpoint LocalSky connects to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum BlitzortungTransport {
    /// Public web-map WebSocket firehose (ws1/ws2/ws7/ws8), the legacy
    /// path. Anonymous handshake, LZW frames.
    #[default]
    WebSocket,
    /// Dedicated Blitzortung MQTT broker: a credentialed, sanctioned
    /// endpoint. Subscribe-only for LocalSky.
    Mqtt,
}

/// Connection settings for the `mqtt` Blitzortung transport.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct BlitzortungMqtt {
    /// Broker hostname.
    #[serde(default = "default_blitzortung_mqtt_host")]
    pub host: String,
    /// Broker port (plain MQTT).
    #[serde(default = "default_blitzortung_mqtt_port")]
    pub port: u16,
    /// Topic base (the strike "kind"). `strikes/core` is the lightweight
    /// per-strike record (time/lat/lon, ~126 B) and is lossless for
    /// LocalSky, which reads only those fields; `strikes/lzw_complete` is
    /// the LZW-compressed full record (byte-identical to the WebSocket
    /// feed). A base containing `lzw` is LZW-decoded before parsing. When
    /// `geohash` is true this is the prefix under which the per-tile
    /// subscriptions are built; when false it is the exact topic.
    #[serde(default = "default_blitzortung_mqtt_topic")]
    pub topic: String,
    /// Subscribe only to the geohash tiles overlapping the station radius
    /// instead of the whole firehose. The broker publishes each strike to
    /// a 10-level geohash topic (`<base>/<b0>/../<b9>`), so with this on
    /// LocalSky pulls a small slice near the station rather than every
    /// global strike. Default true (the broker is geohashed); set false
    /// only for a broker that publishes to the flat `<base>` topic.
    #[serde(default = "default_true")]
    pub geohash: bool,
    /// Broker username (issued by Blitzortung). Empty means connect
    /// anonymously (the broker will reject it if it requires auth).
    #[serde(default)]
    pub username: String,
    /// Broker password (issued by Blitzortung).
    #[serde(default)]
    pub password: String,
}

impl Default for BlitzortungMqtt {
    fn default() -> Self {
        Self {
            host: default_blitzortung_mqtt_host(),
            port: default_blitzortung_mqtt_port(),
            topic: default_blitzortung_mqtt_topic(),
            geohash: true,
            username: String::new(),
            password: String::new(),
        }
    }
}

fn default_blitzortung_mqtt_host() -> String {
    "mqtt.blitzortung.org".to_string()
}

fn default_blitzortung_mqtt_port() -> u16 {
    1883
}

fn default_blitzortung_mqtt_topic() -> String {
    "strikes/core".to_string()
}

impl Default for BlitzortungConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            radius_mi: default_blitzortung_radius_mi(),
            transport: BlitzortungTransport::default(),
            hosts: default_blitzortung_hosts(),
            mqtt: BlitzortungMqtt::default(),
        }
    }
}

fn default_blitzortung_radius_mi() -> f64 {
    100.0
}

/// The four hosts the blitzortung.org web client (V5.4) actually uses,
/// verified live 2026-06-12. ws1-ws8 all resolve in DNS but only this
/// subset is active in the current client release.
pub fn default_blitzortung_hosts() -> Vec<String> {
    [
        "wss://ws1.blitzortung.org/",
        "wss://ws2.blitzortung.org/",
        "wss://ws7.blitzortung.org/",
        "wss://ws8.blitzortung.org/",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct DemoReplayConfig {
    /// Replay rate. 1.0 = real-time; 10.0 = 10x; 60.0 = 1 hour per minute.
    #[serde(default = "default_demo_rate")]
    pub rate: f64,
    /// Optional path to a recorded JSONL packet stream. None = use the
    /// bundled assets/demo/tempest_replay.jsonl.
    #[serde(default)]
    pub replay_path: Option<String>,
}

fn default_demo_rate() -> f64 {
    10.0
}

// ----- Irrigation controllers -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct ControllerEntry {
    pub id: String,
    /// When true, this controller is the default target for zones whose
    /// `controller_id` is unset. Exactly one controller should be default.
    #[serde(default)]
    pub default: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(flatten)]
    pub controller: ControllerKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(tag = "kind", content = "config", rename_all = "snake_case")]
pub enum ControllerKind {
    OpensprinklerDirect(OpenSprinklerDirectConfig),
    HaServiceCall(HaServiceCallConfig),
    EsphomeNative(EsphomeNativeConfig),
    Rachio(RachioConfig),
    Hydrawise(HydrawiseConfig),
    Bhyve(BhyveConfig),
    Rainbird(RainbirdConfig),
    MqttCommand(MqttCommandConfig),
    HttpGeneric(HttpGenericConfig),
    DryRun(DryRunConfig),
}

impl ControllerKind {
    /// The serde tag for this variant, i.e. the `kind` string on the wire
    /// and in TOML.
    ///
    /// Lets server-side code hand a kind to the shared, ungated helpers in
    /// `crate::station_id`, which are keyed by that string because the
    /// browser only ever sees the JSON form. The
    /// `kind_str_matches_the_serde_tag` test round-trips every variant so
    /// the two can never drift.
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::OpensprinklerDirect(_) => "opensprinkler_direct",
            Self::HaServiceCall(_) => "ha_service_call",
            Self::EsphomeNative(_) => "esphome_native",
            Self::Rachio(_) => "rachio",
            Self::Hydrawise(_) => "hydrawise",
            Self::Bhyve(_) => "bhyve",
            Self::Rainbird(_) => "rainbird",
            Self::MqttCommand(_) => "mqtt_command",
            Self::HttpGeneric(_) => "http_generic",
            Self::DryRun(_) => "dry_run",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct OpenSprinklerDirectConfig {
    pub host: String,
    #[serde(default = "default_os_port")]
    pub port: u16,
    /// OpenSprinkler uses md5(plaintext) lowercased as the URL `?pw=`
    /// parameter. The wizard computes this client-side; users never see
    /// the plaintext after first entry.
    pub password_md5: String,
    /// Status poll interval (seconds). Default matches v0.1.
    #[serde(default = "default_controller_poll")]
    pub poll_interval_s: u32,
}

fn default_os_port() -> u16 {
    80
}
fn default_controller_poll() -> u32 {
    10
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct HaServiceCallConfig {
    pub base_url: String,
    pub bearer_token: String,
    /// Service to call to start a zone. Defaults to
    /// `script.os_zone_toggle`; users with stock Irrigation Unlimited
    /// setup may use `irrigation_unlimited.run_now`.
    #[serde(default = "default_ha_start_service")]
    pub start_service: String,
    /// Service to call to stop a zone. Default `opensprinkler.stop`.
    #[serde(default = "default_ha_stop_service")]
    pub stop_service: String,
    /// Map LocalSky zone slug -> HA station/entity. Slug = key.
    #[serde(default)]
    pub zone_entity_map: BTreeMap<String, String>,
}

fn default_ha_start_service() -> String {
    "script.os_zone_toggle".to_string()
}
fn default_ha_stop_service() -> String {
    "opensprinkler.stop".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct EsphomeNativeConfig {
    pub host: String,
    #[serde(default = "default_esphome_port")]
    pub port: u16,
    /// The device's `api: encryption: key:`, Base64. Absent for a device that
    /// does not encrypt.
    #[serde(default)]
    pub encryption_key: Option<String>,
    /// Map LocalSky zone slug -> `switch.<object id>` or `valve.<object id>`.
    #[serde(default)]
    pub zone_entity_map: BTreeMap<String, String>,
}

fn default_esphome_port() -> u16 {
    6053
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct RachioConfig {
    pub api_token: String,
    pub device_id: String,
    /// Map LocalSky zone slug -> Rachio zone UUID.
    #[serde(default)]
    pub zone_uuid_map: BTreeMap<String, String>,
    /// Minimum seconds between live status polls against the Rachio cloud.
    /// The adapter serves its cached snapshot inside this window so the
    /// refresher's fast tick never translates 1:1 into cloud calls (Rachio
    /// allows roughly 1700 requests per day per token). `None` = the 120s
    /// default; values below 60 are clamped up to 60 at use and rejected by
    /// the validator. Each poll costs two API calls (device + current
    /// schedule), so the 120s default spends about 1440 calls per day.
    #[serde(default)]
    pub poll_interval_s: Option<u32>,
    /// Optional API base URL override. Defaults to the public production
    /// endpoint; exists as a test seam (Rain Bird precedent) and is not
    /// surfaced in the editor form.
    #[serde(default)]
    pub base_url: Option<String>,
}

/// Hunter Hydrawise cloud controller. The HC v3 / HPC v6 / Pro-C
/// upgrade module all report through app.hydrawise.com. Auth is a
/// per-account API key (Account > Settings > API in the customer
/// portal). The "Restful API" docs at app.hydrawise.com/config/api
/// are the source of truth.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct HydrawiseConfig {
    pub api_key: String,
    /// Controller serial / id. Used to scope status + commands when an
    /// account has multiple controllers.
    pub controller_id: i64,
    /// Map LocalSky zone slug -> Hydrawise relay_id.
    #[serde(default)]
    pub zone_relay_map: BTreeMap<String, i64>,
}

/// Orbit B-hyve cloud controller. WiFi Timer / Smart Indoor Timer /
/// XR + XD models. Uses the orbit API at api.orbitbhyve.com with a
/// token-based auth (email + password -> session token). The session
/// token is rotated by the adapter; users provide email + password.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct BhyveConfig {
    pub email: String,
    pub password: String,
    /// Device id from /v1/devices response. Required to scope commands.
    pub device_id: String,
    /// Map LocalSky zone slug -> B-hyve station number (1-based).
    #[serde(default)]
    pub zone_station_map: BTreeMap<String, u32>,
}

/// Rain Bird LNK2 controller via cloud REST. The LNK2 is the WiFi
/// module bolted onto ESP-Me / ARC8 / ESP-RZXe controllers; this
/// adapter targets the rdz-rest.rainbird.com cloud (the same endpoint
/// the official Rain Bird mobile app uses).
///
/// The LAN-direct path (AES-encrypted JSON-RPC on port 80, documented
/// by the pyrainbird community) is a future wave, requires bringing in
/// aes + cbc + pbkdf2 deps. Until then, HA users can wire HA's existing
/// RainBird LAN integration through `ha_service_call` instead.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct RainbirdConfig {
    /// Account email registered with the Rain Bird app.
    pub email: String,
    pub password: String,
    /// Controller serial / id. Pulled from /v1/userControllers.
    pub controller_id: String,
    /// Map LocalSky zone slug -> Rain Bird station number (1-based).
    #[serde(default)]
    pub zone_station_map: BTreeMap<String, u32>,
    /// Optional base URL override. Defaults to the production endpoint;
    /// useful if Rain Bird ever rotates hosts again.
    #[serde(default = "default_rainbird_base_url")]
    pub base_url: String,
}

fn default_rainbird_base_url() -> String {
    "https://rdz-rest.rainbird.com".to_string()
}

/// Generic MQTT controller. Publishes start/stop messages to per-zone
/// topics, and OPTIONALLY subscribes to state/availability/flow topics to
/// read zone status back. Compatible with ESPHome `mqtt:` switches, Tasmota
/// relays, Sonoff/Shelly devices in MQTT mode, OpenSprinkler MQTT plug-in,
/// and any DIY relay board that subscribes to MQTT.
///
/// Command-only (no `state_topic`), the broker's acknowledgment is all there
/// is: LocalSky owns the shutoff timer and reports running state from its own
/// run log. Add a
/// `state_topic` per zone (and optionally an `availability_topic` /
/// `flow_topic`) and the board's reported state flows back into status() and
/// the snapshot, the HA-native MQTT convention most ESP32 firmware speaks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct MqttCommandConfig {
    pub broker_host: String,
    #[serde(default = "default_mqtt_broker_port")]
    pub broker_port: u16,
    /// Encrypt the connection. The broker's certificate must be signed by a
    /// public authority or one named in LOCALSKY_EXTRA_CA_CERTS.
    #[serde(default)]
    pub tls: bool,
    pub username: Option<String>,
    pub password: Option<String>,
    /// MQTT client id. Defaults to "localsky-controller-<id>".
    #[serde(default)]
    pub client_id: Option<String>,
    /// Optional controller-level availability (LWT) topic. When the board
    /// publishes `payload_available` here, status().reachable is true; the
    /// not-available payload (or a broker disconnect) marks it offline.
    #[serde(default)]
    pub availability_topic: Option<String>,
    /// Payload that means "online" on `availability_topic`. Defaults to
    /// "online" (the ESPHome/Tasmota convention).
    #[serde(default = "default_mqtt_payload_available")]
    pub payload_available: String,
    /// Payload that means "offline" on `availability_topic`. Defaults to
    /// "offline". Any payload that is neither this nor `payload_available` is
    /// treated as indeterminate and leaves the last known state unchanged.
    #[serde(default = "default_mqtt_payload_not_available")]
    pub payload_not_available: String,
    /// Optional topic carrying a numeric flow rate (gallons/min) for the
    /// whole controller. The payload is parsed as a float into status().flow_gpm.
    #[serde(default)]
    pub flow_topic: Option<String>,
    /// Map LocalSky zone slug -> command spec. Each entry specifies the
    /// command topic and the on/off payloads to publish.
    #[serde(default)]
    pub zone_command_map: BTreeMap<String, MqttZoneCommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct MqttZoneCommand {
    /// Topic to publish the on/off command to.
    pub topic: String,
    /// Payload to publish to start the zone. Defaults to "ON".
    #[serde(default = "default_mqtt_on_payload")]
    pub on_payload: String,
    /// Payload to publish to stop the zone. Defaults to "OFF".
    #[serde(default = "default_mqtt_off_payload")]
    pub off_payload: String,
    /// Optional retain flag on published messages.
    #[serde(default)]
    pub retain: bool,
    /// Optional topic the board reports this zone's running state on. When
    /// set, LocalSky subscribes and the reported value drives status(). From
    /// the first state it can read, a stop counts once the zone reads off.
    /// A retained state topic means LocalSky learns the current state the
    /// instant it (re)connects.
    #[serde(default)]
    pub state_topic: Option<String>,
    /// Payload on `state_topic` that means "running". Defaults to this zone's
    /// `on_payload`. Trimmed and case-insensitive; `on`, `1`, `true` and `open`
    /// count as the same word.
    #[serde(default)]
    pub state_on_payload: Option<String>,
    /// The field that holds the state when `state_topic` carries JSON, as a
    /// dotted path (`state`, `outputs.0.on`). A command that is JSON is read the
    /// same way, for the word to look for. Unset, the whole payload is the state.
    #[serde(default)]
    pub state_json_path: Option<String>,
}

impl MqttZoneCommand {
    /// The topic the zone's state is read from. An emptied one is none.
    pub fn reports_on(&self) -> Option<&str> {
        self.state_topic.as_deref().filter(|t| !t.trim().is_empty())
    }
}

fn default_mqtt_on_payload() -> String {
    "ON".to_string()
}
fn default_mqtt_off_payload() -> String {
    "OFF".to_string()
}
fn default_mqtt_payload_available() -> String {
    "online".to_string()
}
fn default_mqtt_payload_not_available() -> String {
    "offline".to_string()
}

/// Generic HTTP/REST controller for DIY / ESP32 boards. LocalSky drives the
/// board over a tiny, documented REST contract (see the DIY controllers doc):
///
///   GET  {base}/status         -> {firmware?, zones:[{id,running,remaining_s?}], flow_gpm?, rain?}
///   GET  {base}/zones          -> {zones:[{id,name}]}            (wizard "scan zones")
///   POST {base}/zone/{id}/run    body {"seconds": N}
///   POST {base}/zone/{id}/stop
///   POST {base}/stop_all
///
/// Unlike `mqtt_command`, this is pollable: full status readback, zone
/// discovery, and the wizard "test connection" all work. The board's station
/// id comes from `zones[*].controller_station` (any string the board uses,
/// e.g. "1" or "back_yard"). An optional bearer token is sent on every request.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct HttpGenericConfig {
    /// Base URL of the board, e.g. `http://192.0.2.50` or `http://board.local:8080`.
    pub base_url: String,
    /// Optional `Authorization: Bearer <token>` sent on every request. Leave
    /// unset for an open board on a trusted LAN.
    #[serde(default)]
    pub bearer_token: Option<String>,
    /// Status poll interval (seconds).
    #[serde(default = "default_controller_poll")]
    pub poll_interval_s: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct DryRunConfig {
    /// When true, every `run_zone` call ALSO writes a synthetic ran-X-min
    /// row into the runs table so the dashboard shows activity. Used by
    /// demo mode.
    #[serde(default)]
    pub simulate_runs: bool,
}

// ----- Zones -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct ZoneConfig {
    pub display_name: String,
    pub area_sqft: f64,
    pub species: GrassSpecies,
    pub soil_texture: SoilTexture,
    #[serde(default)]
    pub slope_pct: f64,
    #[serde(default)]
    pub sun_exposure: SunExposure,
    pub sprinkler_type: SprinklerType,
    /// Measured precipitation rate (mm/hr) via catch-cup, or catalog
    /// default for `sprinkler_type`. The engine prefers measured.
    #[serde(default)]
    pub precip_rate_mm_hr: Option<f64>,
    #[serde(default)]
    pub precip_rate_source: PrecipRateSource,
    /// Root zone depth override (mm). None = use species default.
    #[serde(default)]
    pub root_depth_mm: Option<f64>,
    /// MAD percent override. None = use species default.
    #[serde(default)]
    pub mad_pct_override: Option<f64>,
    /// Which controller fires this zone.
    pub controller_id: String,
    /// The controller's own id for this zone, and the binding LocalSky
    /// dispatches on. OpenSprinkler = 1-based station number; DIY HTTP board
    /// = the board's station string; Rachio = zone UUID; Hydrawise = relay
    /// id; B-hyve and Rain Bird = station number; Home Assistant = the
    /// entity_id of the valve. MQTT is the one exception: its per-zone value
    /// is a command struct (topic plus payloads), so an MQTT zone binds in
    /// the controller's `zone_command_map` and this field is ignored.
    ///
    /// Empty means unbound, unless the controller's own zone map still holds
    /// an entry under this zone's slug. That map stays a live fallback; the
    /// loader copies a matching entry in here on load so the binding becomes
    /// visible and portable (`loader::backfill_zone_stations`).
    #[serde(default)]
    pub controller_station: String,
    /// The controller's NAME for the bound zone ("Front Lawn"), captured
    /// when the binding was made from a controller scan. A display label
    /// only: nothing dispatches on it, nothing keys on it, and a stale value
    /// cannot mis-actuate. `None` when the binding was typed by hand or
    /// predates the picker.
    #[serde(default)]
    pub controller_zone_name: Option<String>,
    /// Legacy single-probe address. Used only when soil_probes is empty.
    #[serde(default)]
    pub soil_sensor_id: Option<String>,
    /// Independent probes. When nonempty, takes precedence over soil_sensor_id.
    #[serde(default)]
    pub soil_probes: Vec<SoilProbeConfig>,
    /// How fresh, valid, included probes combine into the zone reading.
    #[serde(default)]
    pub soil_aggregation: SoilAggregation,
    /// Phase E soil-status band low edge (%).
    #[serde(default = "default_target_min_pct")]
    pub target_min_pct_soil: f64,
    /// Saturation threshold (%). At-or-above means skip irrigation.
    #[serde(default = "default_saturation_pct")]
    pub saturation_pct_soil: f64,
    /// Optional photo URL for the zone card (Phase 10 wizard upload).
    #[serde(default)]
    pub photo_url: Option<String>,
    /// Weekly water target (inches) for the budget allocator. `None` = use
    /// the agronomic default inferred from the zone slug (turf 1.0",
    /// shrub/garden/bed 0.5"). This is the source on every deployment
    /// path: a Home Assistant `input_number` helper used to outrank it and
    /// no longer participates.
    #[serde(default)]
    pub weekly_budget_in: Option<f64>,
    /// Irrigation sessions per week for the budget allocator. `None` = use
    /// the agronomic default (turf 2, shrub/garden/bed 1). Same rule as
    /// `weekly_budget_in`: config, then the slug default, no entity.
    #[serde(default)]
    pub sessions_per_week: Option<u32>,
    /// The most rain (inches) one DAY may credit against this zone's
    /// weekly target. Rain beyond it in a single day drains past the
    /// root zone and never becomes plant-available, so it must not
    /// settle the week. `None` = derived from the zone's soil texture
    /// and root depth (TAW = (field capacity - wilting point) x root
    /// depth): about 0.35 in on sand and 1.30 in on loam at default turf
    /// roots. Valid range 0.05..=5.0; out-of-band values on disk are
    /// clamped at load (`loader::normalize_legacy_values`).
    #[serde(default)]
    pub rain_credit_cap_in: Option<f64>,
    /// Longest single dispatch the engine will queue for this zone
    /// (minutes). `None` = the historical 60 minute default. Valid range
    /// 5..=360; an active watering restriction's per-zone cap still wins
    /// via min() at both compute sites. Unit-in-name convention follows
    /// `soak_minutes`; the engine's internal `ZoneRuntime` stays seconds.
    #[serde(default)]
    pub max_run_minutes: Option<u32>,
    /// Per-zone scheduling-model override. `None` = the engine default
    /// (`EngineParams::scheduling_model`); `Some(Weekly)` pins this zone
    /// to the weekly balance while the engine runs the soil bucket, and
    /// `Some(Soil)` the reverse. Same enum-parse validation as the
    /// sibling enums (`soil_texture` et al): the TOML load, the config
    /// PUT, and the per-field apply all refuse an unknown variant.
    #[serde(default)]
    pub scheduling_model: Option<SchedulingModel>,
}

/// The zone moisture band a zone gets when it states none: dry floor and
/// saturation ceiling, in probe percent. Public because the engine's
/// SkipCheck rebuild and the legacy zone builder both need the same two
/// numbers, and each used to carry its own copy.
pub const DEFAULT_TARGET_MIN_PCT: f64 = 30.0;
pub const DEFAULT_SATURATION_PCT: f64 = 70.0;

fn default_target_min_pct() -> f64 {
    DEFAULT_TARGET_MIN_PCT
}
fn default_saturation_pct() -> f64 {
    DEFAULT_SATURATION_PCT
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum PrecipRateSource {
    Measured,
    #[default]
    Catalog,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SunExposure {
    #[default]
    Full,
    Partial,
    Shade,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SprinklerType {
    Rotor,
    Spray,
    MpRotator,
    Drip,
    Bubbler,
    #[default]
    Other,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum GrassSpecies {
    StAugustine,
    Bermuda,
    Zoysia,
    Bahia,
    Centipede,
    KentuckyBluegrass,
    TallFescue,
    PerennialRyegrass,
    Kikuyu,
    OrnamentalShrubs,
    VegetableGarden,
    DripXeriscape,
    Other,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SoilTexture {
    Sand,
    LoamySand,
    SandyLoam,
    Loam,
    SiltLoam,
    ClayLoam,
    Clay,
}

/// The longest single dispatch a zone gets when its `max_run_minutes` is
/// unset. The field is an Option with no serde default, so this value is
/// what every `unwrap_or` around the codebase was restating: the policy
/// build, the tuning report's cap check, the zone editor's pending-cap
/// display and the confirm dialog all resolve it here now, so raising the
/// unset default is one edit rather than nine.
pub const DEFAULT_MAX_RUN_MINUTES: u32 = 60;

impl SoilTexture {
    /// The texture a config slug names. The inverse of the serde
    /// representation, pinned to it by `soil_texture_slug_round_trips`,
    /// so a form that holds its picker as a string can hand the engine a
    /// real texture instead of re-deriving what the engine would do with
    /// it. An unknown slug takes sandy loam, the same middle-of-the-road
    /// default the zone form loads for an unset texture.
    pub fn from_slug(slug: &str) -> Self {
        match slug {
            "sand" => SoilTexture::Sand,
            "loamy_sand" => SoilTexture::LoamySand,
            "loam" => SoilTexture::Loam,
            "silt_loam" => SoilTexture::SiltLoam,
            "clay_loam" => SoilTexture::ClayLoam,
            "clay" => SoilTexture::Clay,
            _ => SoilTexture::SandyLoam,
        }
    }
}

// ----- LLM advisor -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct LlmConfig {
    #[serde(flatten)]
    pub provider: LlmProviderKind,
    #[serde(default = "default_llm_timeout")]
    pub timeout_s: u32,
    /// TTL for the explanation cache (seconds).
    #[serde(default = "default_explanation_ttl")]
    pub explanation_ttl_s: i64,
    /// TTL for the anomaly cache (seconds).
    #[serde(default = "default_anomaly_ttl")]
    pub anomaly_ttl_s: i64,
}

fn default_llm_timeout() -> u32 {
    20
}
fn default_explanation_ttl() -> i64 {
    300
}
fn default_anomaly_ttl() -> i64 {
    3600
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(tag = "provider", content = "config", rename_all = "snake_case")]
pub enum LlmProviderKind {
    /// Probe localhost:11434 / :8080 / :1234 at boot; first reachable wins.
    Auto(AutoProviderConfig),
    Ollama(OllamaProviderConfig),
    Llamacpp(LlamacppProviderConfig),
    /// Generic OpenAI-compatible endpoint. Covers OpenAI, Anthropic-compat
    /// shims, vLLM, LM Studio, llama.cpp's /v1 endpoint, and any internal
    /// gateway that speaks /v1/chat/completions.
    OpenaiCompat(OpenaiCompatConfig),
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct AutoProviderConfig {
    /// Override the default probe order. Each entry is a base URL.
    #[serde(default)]
    pub probe_order: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct OllamaProviderConfig {
    pub base_url: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct LlamacppProviderConfig {
    pub base_url: String,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct OpenaiCompatConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
}

// ----- Notifications -----

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct Notifications {
    #[serde(default = "default_true")]
    pub web_push_enabled: bool,
    #[serde(default)]
    pub daily_outlook: DailyOutlook,
    #[serde(default)]
    pub web_push: Option<WebPushConfig>,
    #[serde(default)]
    pub mqtt: Option<MqttConfig>,
    #[serde(default)]
    pub ntfy: Option<NtfyConfig>,
    #[serde(default)]
    pub slack: Option<SlackConfig>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            web_push_enabled: true,
            daily_outlook: Default::default(),
            web_push: None,
            mqtt: None,
            ntfy: None,
            slack: None,
        }
    }
}

/// Routine forecasts are opt-in; watering and equipment alerts are independent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(default)]
pub struct DailyOutlook {
    pub enabled: bool,
    pub time: String,
}

impl Default for DailyOutlook {
    fn default() -> Self {
        Self {
            enabled: false,
            time: "09:00".into(),
        }
    }
}

impl DailyOutlook {
    pub fn minute_of_day(&self) -> Option<u32> {
        crate::text::hhmm_minute(&self.time)
    }

    /// No late catch-up after downtime, and no spill into another local date.
    pub fn due_at(&self, minute: u32) -> bool {
        self.enabled
            && self
                .minute_of_day()
                .is_some_and(|start| minute >= start && minute < start + 15)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct WebPushConfig {
    pub vapid_public: String,
    pub vapid_private_path: String,
    pub vapid_subject: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct MqttConfig {
    pub host: String,
    #[serde(default = "default_mqtt_port")]
    pub port: u16,
    /// Encrypt the connection. The broker's certificate must be signed by a
    /// public authority or one named in LOCALSKY_EXTRA_CA_CERTS.
    #[serde(default)]
    pub tls: bool,
    pub username: Option<String>,
    pub password: Option<String>,
    #[serde(default = "default_mqtt_discovery_prefix")]
    pub discovery_prefix: String,
    #[serde(default = "default_true")]
    pub publish_enabled: bool,
    #[serde(default)]
    pub subscribe_enabled: bool,
}

fn default_mqtt_port() -> u16 {
    1883
}
fn default_mqtt_discovery_prefix() -> String {
    "homeassistant".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct NtfyConfig {
    pub base_url: String,
    pub topic: String,
    pub auth_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct SlackConfig {
    pub webhook_url: String,
}

// ----- Engine parameters -----
//
// Every threshold the engine decides on is a typed config field with a
// documented default rather than a constant compiled into the decision.
// Operators rarely tune these, but the option is there.

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct EngineParams {
    #[serde(default)]
    pub skip_rules: SkipRuleParams,
    /// Effective rain capture (gross_rain * capture_eff = soil intake).
    ///
    /// READ BY THE SOIL MODEL: the depletion replay credits rain and
    /// applied irrigation through it, defer-by-deficit weights forecast
    /// rain by it, and each refill to field capacity divides by it, so
    /// on soil-governed zones editing it changes watering decisions and
    /// run lengths, and the zone math panel there shows this configured
    /// value. Weekly-governed sizing does not read it (the weekly
    /// target is gross; sizing stopped dividing by it in 0.7.17), and
    /// the soil projection plus the math panel on weekly zones keep the
    /// fixed 0.70. The tuning report's precipitation-rate back-out
    /// (src/tuning.rs) also divides a probe's measured rise by it.
    /// Non-positive values fall back to the 0.70 default and values
    /// above 1.0 clamp on the applied conversion (see
    /// WateringPolicy::effective_capture_efficiency).
    #[serde(default = "default_capture_eff")]
    pub capture_efficiency: f64,
    /// Rain-defer threshold per session (inches). The weekly water balance
    /// defers today's session for a zone when the next 24 forecast hours,
    /// weighted by precipitation probability, reach this depth.
    #[serde(default = "default_session_rain_defer_in")]
    pub session_rain_defer_in: f64,
    /// Shortest soak between a zone's cycles, in minutes.
    ///
    /// The soak itself is derived per zone from how much water a cycle
    /// leaves standing and how fast that soil drains it
    /// (`engine::cycle_soak`). This is a floor on it, for an operator who
    /// knows their surface needs longer than the catalog says. It used to
    /// be the soak, one number for every soil, and the default of 30 was
    /// clay's answer applied to sand.
    #[serde(default = "default_soak_minutes")]
    pub soak_minutes: u32,
    /// Interleave cycle-and-soak across zones in the smart-morning sequence:
    /// during one zone's soak gap another zone's cycle may run (still one
    /// valve at a time), shortening the sequence's total wall time. Default
    /// true: most supplies are pressurized and the shorter sequence is
    /// strictly better there. Turn it off on a well or other low-recovery
    /// supply, where the serial plan's idle soak gaps double as recovery
    /// time. Soaks are treated as minimums (they may stretch, never
    /// shrink). Hot-reloaded via the watering policy, like soak_minutes.
    #[serde(default = "default_true")]
    pub interleave_cycles: bool,
    /// ET0 method. Auto = prefer Penman-Monteith when sources provide
    /// the inputs; fall back to ASCE simplified, then Hargreaves-Samani.
    ///
    /// NOT READ ANYWHERE. The live ET0 path passes `Et0Method::Auto`
    /// unconditionally, and no screen reports the method, so editing this
    /// changes nothing at all. Left in place rather than removed so an
    /// existing config still parses.
    #[serde(default)]
    pub et0_method: Et0Method,
    /// Jurisdictional watering restrictions (e.g. St. Johns River WMD).
    /// Empty = no restrictions enforced. Evaluated in engine::restrictions
    /// and gated inside skip_rules::decide() before weather checks.
    #[serde(default)]
    pub watering_restrictions: Vec<WateringRestriction>,
    /// Seasonal water-budget adjustment ("trust dial"), percent of the computed
    /// run depth. 100 = engine math as-is; clamped to [50, 150]. Lets an operator
    /// dial every run shorter in a wet stretch or longer in a heat wave without
    /// re-deriving per-zone math. Applied to run depth BEFORE the force-run floor
    /// and the max-duration cap, so the snapshot's planned minutes already reflect
    /// it (display + dispatch agree).
    #[serde(default = "default_seasonal_adjust_pct")]
    pub seasonal_adjust_pct: u32,
    /// Which model sizes and schedules smart-morning runs: the weekly
    /// water balance or the FAO-56 soil bucket. `null`/absent means the
    /// operator never chose and the install follows the shipped default
    /// (`soil` since 0.9.0; `weekly` before it), resolved at read time by
    /// `effective_scheduling_model`; a value present in the file is a
    /// deliberate choice and persists as one. An install that wants the
    /// weekly allocator pins it here or per zone, and nothing about the
    /// allocator changed: its golden rows are the same. The field skips
    /// serializing when unset so a GET-PUT round trip (or any unrelated
    /// save) cannot stamp the default in as if the operator picked it,
    /// which would strand every install off a later default flip.
    /// Per-zone `ZoneConfig::scheduling_model` overrides this (the same
    /// Option shape); the wizard writes `soil` for NEW installs at apply
    /// time, and existing configs keep whatever they hold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduling_model: Option<SchedulingModel>,
}

fn default_seasonal_adjust_pct() -> u32 {
    100
}

impl EngineParams {
    /// The engine-default scheduling model, resolved at read time:
    /// `None` (the operator never chose) follows the shipped default,
    /// so round-tripped configs still follow a future default flip.
    pub fn effective_scheduling_model(&self) -> SchedulingModel {
        self.scheduling_model.unwrap_or_default()
    }
}

impl Default for EngineParams {
    fn default() -> Self {
        Self {
            skip_rules: SkipRuleParams::default(),
            capture_efficiency: default_capture_eff(),
            session_rain_defer_in: default_session_rain_defer_in(),
            soak_minutes: default_soak_minutes(),
            interleave_cycles: true,
            et0_method: Et0Method::default(),
            watering_restrictions: Vec::new(),
            seasonal_adjust_pct: default_seasonal_adjust_pct(),
            scheduling_model: None,
        }
    }
}

/// A single regulatory or HOA watering restriction. Multiple may stack;
/// the engine ANDs every enabled, in-effective-window restriction.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct WateringRestriction {
    /// Stable id (`sjrwmd_dst`, `sjrwmd_est`, `hoa`, ...). Used for
    /// dedupe and as a primary key in the settings UI.
    pub id: String,
    /// Human label shown in skip reasons and the settings list.
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Which dates this restriction applies on. The engine evaluates the
    /// window against `now.date_naive()`.
    pub effective: EffectiveWindow,
    /// Weekdays the operator is allowed to water when their address is
    /// odd-numbered. `0 = Sun .. 6 = Sat` (chrono's `num_days_from_sunday`).
    /// Empty = no parity restriction.
    #[serde(default)]
    pub allowed_weekdays_odd: Vec<u8>,
    /// Same for even-numbered addresses.
    #[serde(default)]
    pub allowed_weekdays_even: Vec<u8>,
    /// Inclusive start hour (0..23) of the forbidden window. `None` =
    /// no hour gate. SJRWMD uses 10 (10am).
    #[serde(default)]
    pub forbidden_hour_start: Option<u8>,
    /// Exclusive end hour. SJRWMD uses 16 (4pm).
    #[serde(default)]
    pub forbidden_hour_end: Option<u8>,
    /// Hard cap per zone per session (minutes). Min-of-active wins when
    /// multiple restrictions specify a cap.
    #[serde(default)]
    pub max_minutes_per_zone: Option<u32>,
    /// Weekdays allowed for EVERY address, `0 = Sun .. 6 = Sat`, for a
    /// rule that does not depend on parity. Empty = no such gate.
    #[serde(default)]
    pub allowed_weekdays: Vec<u8>,
    /// Calendar-date rotation. Some jurisdictions rotate by the DATE
    /// rather than the weekday: odd addresses on odd-numbered dates, even
    /// on even, and usually nobody on the 31st so the rotation stays fair
    /// across a 31-day month followed by the 1st.
    #[serde(default)]
    pub date_parity: DateParity,
    /// Nobody waters on the 31st. Usually paired with a date-parity rule
    /// but honored on its own.
    #[serde(default)]
    pub skip_31st: bool,
    /// At most this many days in a Sunday-to-Saturday week may have a
    /// run. Judged against the days that already watered this week.
    #[serde(default)]
    pub max_days_per_week: Option<u8>,
    /// Heads this rule does not apply to. Drip and bubbler exemptions
    /// are common: low-volume irrigation is usually outside a schedule.
    #[serde(default)]
    pub exempt_sprinklers: Vec<SprinklerType>,
    /// Zones this rule applies to, by slug. Empty = every zone.
    #[serde(default)]
    pub zones: Vec<String>,
}

impl Default for WateringRestriction {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            effective: EffectiveWindow::AllYear,
            allowed_weekdays_odd: Vec::new(),
            allowed_weekdays_even: Vec::new(),
            forbidden_hour_start: None,
            forbidden_hour_end: None,
            max_minutes_per_zone: None,
            allowed_weekdays: Vec::new(),
            date_parity: DateParity::Off,
            skip_31st: false,
            max_days_per_week: None,
            exempt_sprinklers: Vec::new(),
            zones: Vec::new(),
        }
    }
}

/// How a restriction rotates by calendar date, if it does.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DateParity {
    #[default]
    Off,
    /// Odd addresses on odd-numbered dates, even addresses on even.
    MatchAddress,
    /// Everyone on odd-numbered dates.
    OddDates,
    /// Everyone on even-numbered dates.
    EvenDates,
}

/// When a `WateringRestriction` applies. DST/Standard windows handle
/// seasonal summer/winter restriction splits (e.g. Florida districts
/// switch rules with daylight saving). `DateRange` lets local authority,
/// council, or HOA rules name an arbitrary MM-DD..MM-DD range, including
/// wraparound (e.g. Nov-15..Feb-28).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EffectiveWindow {
    AllYear,
    /// 2nd Sunday of March → 1st Sunday of November.
    ///
    /// Those are the UNITED STATES daylight saving dates, in code, for
    /// everyone. A district in New South Wales whose summer rule runs
    /// October to April gets a window that is very nearly the inverse of
    /// its own summer. Kept as a variant so existing configs keep
    /// parsing byte for byte, but it now delegates to `FloatingRange`
    /// rather than carrying its own copy of the arithmetic.
    DstOnly,
    /// Complement of `DstOnly`, and the same caveat.
    StandardOnly,
    DateRange {
        start_month: u8,
        start_day: u8,
        end_month: u8,
        end_day: u8,
    },
    /// A window between two floating dates, each named the way ordinances
    /// and timezone rules actually name them: "the first Sunday in
    /// October", "the last Sunday in March".
    ///
    /// This is what `DstOnly` should always have been. A jurisdiction
    /// states its own dates instead of inheriting Washington's, so a
    /// southern-hemisphere summer window works, and so does the European
    /// rule, which `DateRange` cannot express because its edges float and
    /// `DstOnly` cannot express because it is not the US.
    FloatingRange {
        start: NthWeekday,
        end: NthWeekday,
        /// True when the window WRAPS the new year, which is what a
        /// southern-hemisphere summer does.
        #[serde(default)]
        wraps_year: bool,
    },
}

/// A floating date: "the second Sunday in March", "the last Sunday in
/// October".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct NthWeekday {
    /// 1-12.
    pub month: u8,
    /// 0 = Sunday, matching the weekday numbering the allowed-days lists
    /// already use.
    pub weekday: u8,
    pub nth: Nth,
}

/// Which occurrence of a weekday in a month.
///
/// `Last` is not a convenience. A count cannot express it: March has four
/// Sundays in some years and five in others, so "the last Sunday in
/// March", which is when Europe changes its clocks, has no fixed
/// ordinal.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Nth {
    First,
    Second,
    Third,
    Fourth,
    Last,
}

fn default_capture_eff() -> f64 {
    0.70
}
fn default_session_rain_defer_in() -> f64 {
    0.10
}
fn default_soak_minutes() -> u32 {
    // Low enough never to bind on its own: the texture floor and the
    // derived drain time govern unless the operator raises this.
    5
}

/// Which model sizes and schedules smart-morning runs. `Weekly` is the
/// shipped weekly water balance (gross target settled against trailing
/// rain, applied irrigation, and a bias-corrected forecast credit).
/// `Soil` is the FAO-56 depletion bucket (`engine::soil_schedule`):
/// trailing evidence replays into a per-zone soil deficit, the zone
/// triggers when depletion crosses RAW, and each run refills to field
/// capacity. Cadence is then emergent from texture and roots instead of
/// `sessions_per_week`. The engine default applies to every zone that
/// carries no per-zone `ZoneConfig::scheduling_model` override; zones
/// with no agronomy config at all (env-var installs) stay on the weekly
/// model regardless, because the bucket has no texture or species to
/// derive from. Hot-swapped like every engine knob: a settings save
/// applies on the next tick.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum SchedulingModel {
    /// The weekly water balance: a target depth split into sessions,
    /// rain counted against it. The original model, kept for installs
    /// that pin it, with its golden rows intact.
    Weekly,
    /// The FAO-56 soil bucket: water when the zone's own deficit crosses
    /// its trigger, refill what is missing. The default since 0.9.0.
    #[default]
    Soil,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Et0Method {
    #[default]
    Auto,
    PenmanMonteith,
    AsceSimplified,
    HargreavesSamani,
    /// Defer to the configured source's native ET0 field.
    SourceNative,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct SkipRuleParams {
    /// Considered "already wet" if rain_today >= this (in).
    #[serde(default = "default_already_wet_in")]
    pub already_wet_in: f64,
    /// "Raining now" if intensity > this (in/hr).
    #[serde(default = "default_rain_now_in_hr")]
    pub rain_now_in_hr: f64,
    /// Skip if forecast rain in next 4 hours >= this (in).
    #[serde(default = "default_rain_next_4h_skip_in")]
    pub rain_next_4h_skip_in: f64,
    /// 3-day rain rollup multiplier applied to user rain_skip_in.
    #[serde(default = "default_rain_3day_factor")]
    pub rain_3day_factor: f64,
    /// Heat advisory gate (temp F).
    #[serde(default = "default_heat_advisory_temp_f")]
    pub heat_advisory_temp_f: f64,
    /// Heat advisory gate (RH %).
    #[serde(default = "default_heat_advisory_humidity_pct")]
    pub heat_advisory_humidity_pct: f64,
    /// Heat advisory gate (consecutive dry days).
    #[serde(default = "default_heat_advisory_dry_days")]
    pub heat_advisory_dry_days: u32,
    /// Wind slack (mph) added to user max_wind_mph for forecast checks.
    #[serde(default = "default_wind_forecast_slack")]
    pub wind_forecast_slack_mph: f64,
    /// Soil-probe QUARANTINE: enable distrusting a zone's soil probe when it is
    /// offline (null) or a wild outlier versus its siblings, and inferring that
    /// zone's effective soil from the trustworthy sibling median for the soil
    /// gates (saturation + soil_floor). Catches a physically bad probe (e.g. one
    /// reading 28% while siblings read 71-76% after the same rain) with no rain
    /// trigger to cover it. Default true; set false for the exact pre-quarantine
    /// behavior. Only the soil gates ever see the inferred value; global /
    /// weather / safety / observed-rain gates and per-zone condition rules are
    /// unchanged.
    #[serde(default = "default_true")]
    pub soil_quarantine_enabled: bool,
    /// A present soil reading is a WILD OUTLIER (its probe distrusted) when it
    /// deviates from the median of all present readings by more than this many
    /// percentage points, AND at least 3 zones report (enough to judge an
    /// outlier reliably). Operator-tunable; default 35.0 (loose enough to leave
    /// real microclimate variation alone, tight enough to catch a bad probe).
    /// Only consulted when `soil_quarantine_enabled` is true.
    #[serde(default = "default_soil_outlier_threshold_pct")]
    pub soil_outlier_threshold_pct: f64,
    /// OBSERVED-recent-rain skip backstop: number of PAST days of measured
    /// rain to add to today's observed total. Default 1 includes yesterday,
    /// so the window is "today + yesterday". The gate fires (a hard skip that
    /// binds every zone and beats the soil_floor override) when that observed
    /// total reaches `rain_skip_in`. Sensor-independent: it does not rely on
    /// any soil probe. 0 = today only.
    #[serde(default = "default_rain_observed_window_days")]
    pub rain_observed_window_days: u32,
    /// User-tunable defaults (also editable in HA helpers for legacy mode).
    #[serde(default = "default_max_wind_mph")]
    pub max_wind_mph: f64,
    #[serde(default = "default_min_temp_f")]
    pub min_temp_f: f64,
    #[serde(default = "default_rain_skip_in")]
    pub rain_skip_in: f64,
    #[serde(default = "default_frost_skip_soil_f")]
    pub frost_skip_soil_f: f64,
    /// Built-in engine rules the operator has switched off, by rule id
    /// (see `engine::skip_rules::builtin_rule_catalog()` for the full
    /// catalog: "rain_now", "freeze_now", "already_wet", ...). Disabled
    /// rules still appear in the decision trace for transparency but
    /// never decide. Operator-control and compliance gates ("override",
    /// "pause_until", "paused", "restrictions", "dry_run") are protected:
    /// the engine hard-enforces them and ignores them if listed here.
    #[serde(default)]
    pub disabled_rules: Vec<String>,
}

impl Default for SkipRuleParams {
    fn default() -> Self {
        Self {
            already_wet_in: default_already_wet_in(),
            rain_now_in_hr: default_rain_now_in_hr(),
            rain_next_4h_skip_in: default_rain_next_4h_skip_in(),
            rain_3day_factor: default_rain_3day_factor(),
            heat_advisory_temp_f: default_heat_advisory_temp_f(),
            heat_advisory_humidity_pct: default_heat_advisory_humidity_pct(),
            heat_advisory_dry_days: default_heat_advisory_dry_days(),
            wind_forecast_slack_mph: default_wind_forecast_slack(),
            soil_quarantine_enabled: default_true(),
            soil_outlier_threshold_pct: default_soil_outlier_threshold_pct(),
            rain_observed_window_days: default_rain_observed_window_days(),
            max_wind_mph: default_max_wind_mph(),
            min_temp_f: default_min_temp_f(),
            rain_skip_in: default_rain_skip_in(),
            frost_skip_soil_f: default_frost_skip_soil_f(),
            disabled_rules: Vec::new(),
        }
    }
}

fn default_already_wet_in() -> f64 {
    crate::engine::WET_DAY_IN
}
fn default_rain_now_in_hr() -> f64 {
    0.01
}
fn default_rain_next_4h_skip_in() -> f64 {
    0.10
}
fn default_rain_3day_factor() -> f64 {
    1.5
}
fn default_heat_advisory_temp_f() -> f64 {
    95.0
}
fn default_heat_advisory_humidity_pct() -> f64 {
    60.0
}
fn default_heat_advisory_dry_days() -> u32 {
    2
}
fn default_wind_forecast_slack() -> f64 {
    5.0
}
fn default_soil_outlier_threshold_pct() -> f64 {
    // 35pp, not 25pp: it must catch a genuinely bad probe (the 2026-06 incident was a
    // ~45pp outlier: back_yard 28% vs a ~73% yard) while leaving headroom for LEGITIMATE
    // microclimate variation (shade/slope/sandy-vs-clay routinely spread 25-40pp). At 25pp
    // a real dry zone at the soil-floor (~30%) among siblings >=55% would be quarantined and
    // inferred wet, silently neutralizing the soil-floor moat that exists to run dry zones.
    // 35pp keeps the moat's "genuinely dry zones always run" guarantee intact. Operator-tunable.
    35.0
}
fn default_rain_observed_window_days() -> u32 {
    1
}
fn default_max_wind_mph() -> f64 {
    10.0
}
fn default_min_temp_f() -> f64 {
    38.0
}
fn default_rain_skip_in() -> f64 {
    0.25
}
fn default_frost_skip_soil_f() -> f64 {
    35.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radar_ui_default_layers_lead_with_librewxr() {
        // LibreWXR leads (the region-aware default radar), then the
        // catalog successors of the old precip + NEXRAD + strikes trio.
        assert_eq!(
            RadarUiConfig::default().default_layers,
            [
                "librewxr",
                "rainviewer",
                "bom",
                "nexrad_iem",
                "lightning_tempest"
            ]
        );
    }

    #[test]
    fn ui_block_deserializes_from_empty_toml() {
        // Everything under [ui] is serde-defaulted, so a config written
        // before the block existed must keep parsing unchanged.
        let ui: UiConfig = toml::from_str("").unwrap();
        assert_eq!(
            ui.radar.default_layers,
            [
                "librewxr",
                "rainviewer",
                "bom",
                "nexrad_iem",
                "lightning_tempest"
            ]
        );
        // Absent providers list means Auto (region-recommended set).
        assert!(ui.radar.providers.is_empty());
        // Nobody chose a theme for this installation, and writing the block
        // back does not choose one.
        assert_eq!(ui.default_style, None);
        assert!(!toml::to_string(&ui).unwrap().contains("default_style"));
        let ui: UiConfig = toml::from_str("default_style = \"field\"").unwrap();
        assert_eq!(ui.default_style.map(UiStyle::id), Some("field"));
    }

    /// Its soil channels are numbers, and the keys of a map are text.
    #[test]
    fn a_davis_source_with_soil_channels_loads_and_comes_back_equal() {
        let text = |channel: &str| {
            format!(
                "id = \"davis\"\nkind = \"davis_wll\"\n[config]\nhost = \"192.0.2.10\"\n\
                 [config.soil_zone_map]\n1 = \"front\"\n{channel} = \"back\"\n"
            )
        };
        let from_file: SourceEntry = toml::from_str(&text("2")).unwrap();
        let json = serde_json::to_string(&from_file).unwrap();
        let from_json: SourceEntry = serde_json::from_str(&json).unwrap();
        let written = toml::to_string(&from_json).unwrap();
        let again: SourceEntry = toml::from_str(&written).unwrap();
        for entry in [from_file, from_json, again] {
            assert_eq!(serde_json::to_string(&entry).unwrap(), json);
            let SourceKind::DavisWll(davis) = entry.source else {
                panic!("{written}");
            };
            let zones = [(1, "front".to_string()), (2, "back".to_string())];
            assert_eq!(davis.soil_zone_map, zones.into());
        }
        let refused = toml::from_str::<SourceEntry>(&text("two")).unwrap_err();
        let why = "\"two\" is not a channel number";
        assert!(refused.to_string().contains(why), "{refused}");
    }

    #[test]
    fn config_without_ui_block_gets_radar_defaults() {
        let cfg: Config = toml::from_str(
            r#"
            schema_version = 1
            [deployment.location]
            lat = 28.5
            lon = -81.4
            "#,
        )
        .unwrap();
        assert_eq!(
            cfg.ui.radar.default_layers,
            [
                "librewxr",
                "rainviewer",
                "bom",
                "nexrad_iem",
                "lightning_tempest"
            ]
        );
        assert!(cfg.ui.radar.providers.is_empty());
    }

    /// The engine scheduling model preserves absent-vs-chosen across a
    /// save round trip (the 0.7.9 GET-PUT lesson): an unset field
    /// serializes NO key (TOML and JSON both), parses back to None, and
    /// resolves to the shipped default at read time, so an untouched
    /// install still follows a later default flip. An explicit choice,
    /// weekly included, persists as explicit.
    #[test]
    fn engine_scheduling_model_round_trips_absent_vs_chosen() {
        let cfg = Config::default();
        assert_eq!(cfg.engine.scheduling_model, None);
        // The shipped default is the soil bucket since 0.9.0; this is
        // exactly the flip the absent-vs-chosen distinction was kept for.
        assert_eq!(
            cfg.engine.effective_scheduling_model(),
            SchedulingModel::Soil
        );
        let toml_str = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            !toml_str.contains("scheduling_model"),
            "unset writes no key:\n{toml_str}"
        );
        let back: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(back.engine.scheduling_model, None, "absent stays absent");
        // The GET /api/config JSON shape omits the unset key too, so a
        // PUT of a fetched body cannot stamp the default back in.
        let json = serde_json::to_value(&cfg).unwrap();
        assert!(json["engine"].get("scheduling_model").is_none());
        // An explicit weekly choice is NOT the same as unset: it
        // persists through both formats.
        let mut chosen = Config::default();
        chosen.engine.scheduling_model = Some(SchedulingModel::Weekly);
        let toml_str = toml::to_string_pretty(&chosen).unwrap();
        assert!(
            toml_str.contains("scheduling_model = \"weekly\""),
            "{toml_str}"
        );
        let back: Config = toml::from_str(&toml_str).unwrap();
        assert_eq!(back.engine.scheduling_model, Some(SchedulingModel::Weekly));
        let json = serde_json::to_string(&chosen).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.engine.scheduling_model, Some(SchedulingModel::Weekly));
    }

    #[test]
    fn open_meteo_model_defaults_to_best_match() {
        // Every OpenMeteoConfig field is serde-defaulted, so an empty
        // table yields the catalog default model.
        let om: OpenMeteoConfig = toml::from_str("").unwrap();
        assert_eq!(om.model, "best_match");
    }

    #[test]
    fn open_meteo_radar_defaults_on() {
        // Radar is on by default: an empty Open-Meteo table provides radar
        // tiles so a fresh install's default source powers the radar map
        // with no manual step. Configs that omit include_radar inherit true.
        let om: OpenMeteoConfig = toml::from_str("").unwrap();
        assert!(om.include_radar, "include_radar must default to true");
        assert!(
            SourceKind::OpenMeteo(om).provides_radar_tiles(),
            "the default Open-Meteo source must provide radar tiles"
        );
    }

    #[test]
    fn pre_model_config_loads_with_best_match() {
        // A config written before the `model` field existed must keep
        // parsing and land on best_match (identical fetch behavior).
        let cfg: Config = toml::from_str(
            r#"
            schema_version = 1
            [deployment.location]
            lat = 28.5
            lon = -81.4
            [[sources]]
            id = "open_meteo"
            kind = "open_meteo"
            [sources.config]
            forecast_days = 7
            "#,
        )
        .unwrap();
        let SourceKind::OpenMeteo(om) = &cfg.sources[0].source else {
            panic!("expected an open_meteo source");
        };
        assert_eq!(om.model, "best_match");
        // A config predating the include_radar field still gets radar: the
        // serde default fills it in as true, so old installs gain the radar
        // map on upgrade without editing their config.
        assert!(om.include_radar, "omitted include_radar must inherit true");
    }

    #[test]
    fn explicit_open_meteo_model_round_trips() {
        let cfg: Config = toml::from_str(
            r#"
            schema_version = 1
            [deployment.location]
            lat = 48.14
            lon = 11.58
            [[sources]]
            id = "open_meteo"
            kind = "open_meteo"
            [sources.config]
            model = "icon_seamless"
            "#,
        )
        .unwrap();
        let SourceKind::OpenMeteo(om) = &cfg.sources[0].source else {
            panic!("expected an open_meteo source");
        };
        assert_eq!(om.model, "icon_seamless");
    }

    #[test]
    fn radar_ui_explicit_providers_parse_in_order() {
        let ui: UiConfig = toml::from_str(
            r#"
            [radar]
            providers = ["geomet_ca", "rainviewer"]
            default_layers = ["rainviewer", "warnings_us"]
            "#,
        )
        .unwrap();
        assert_eq!(ui.radar.providers, ["geomet_ca", "rainviewer"]);
        assert_eq!(ui.radar.default_layers, ["rainviewer", "warnings_us"]);
    }
    /// `kind_str()` must equal the serde tag for every variant, because
    /// server code uses it to look up the shared, string-keyed station
    /// helpers the browser also calls. A variant that fell through to a
    /// wrong string would silently report a controller as "does not read
    /// the station field" and the config check would stop judging it.
    ///
    /// Both directions, from serde itself rather than a second hand-written
    /// list: the tag deserializes INTO the variant, and the variant
    /// serializes back OUT to the tag.
    #[test]
    fn kind_str_matches_the_serde_tag() {
        let cases = [
            (
                "opensprinkler_direct",
                serde_json::json!({ "host": "192.0.2.10", "password_md5": "" }),
            ),
            (
                "ha_service_call",
                serde_json::json!({ "base_url": "http://ha.example:8123", "bearer_token": "t" }),
            ),
            (
                "esphome_native",
                serde_json::json!({ "host": "192.0.2.60" }),
            ),
            (
                "rachio",
                serde_json::json!({ "api_token": "t", "device_id": "d" }),
            ),
            (
                "hydrawise",
                serde_json::json!({ "api_key": "k", "controller_id": 7 }),
            ),
            (
                "bhyve",
                serde_json::json!({ "email": "e@example.com", "password": "p", "device_id": "d" }),
            ),
            (
                "rainbird",
                serde_json::json!({ "email": "e@example.com", "password": "p", "controller_id": "c" }),
            ),
            ("mqtt_command", serde_json::json!({ "broker_host": "b" })),
            (
                "http_generic",
                serde_json::json!({ "base_url": "http://192.0.2.50" }),
            ),
            ("dry_run", serde_json::json!({ "simulate_runs": false })),
        ];
        for (tag, config) in &cases {
            let k: ControllerKind =
                serde_json::from_value(serde_json::json!({ "kind": tag, "config": config }))
                    .unwrap_or_else(|e| panic!("{tag} must deserialize: {e}"));
            assert_eq!(k.kind_str(), *tag, "kind_str() disagrees for {tag}");
            let back = serde_json::to_value(&k).expect("serializes");
            assert_eq!(
                back.get("kind").and_then(|t| t.as_str()),
                Some(*tag),
                "round trip disagrees for {tag}"
            );
        }
        // Every variant is covered. The match is exhaustive, so adding a
        // variant fails to compile here until it is added to `cases` too.
        for (tag, config) in &cases {
            let k: ControllerKind =
                serde_json::from_value(serde_json::json!({ "kind": tag, "config": config }))
                    .unwrap();
            match k {
                ControllerKind::OpensprinklerDirect(_)
                | ControllerKind::HaServiceCall(_)
                | ControllerKind::EsphomeNative(_)
                | ControllerKind::Rachio(_)
                | ControllerKind::Hydrawise(_)
                | ControllerKind::Bhyve(_)
                | ControllerKind::Rainbird(_)
                | ControllerKind::MqttCommand(_)
                | ControllerKind::HttpGeneric(_)
                | ControllerKind::DryRun(_) => {}
            }
        }
        assert_eq!(cases.len(), 10, "every ControllerKind variant is covered");
    }
}

#[cfg(test)]
mod scheduling_model_default_tests {
    use super::*;

    /// A config with no scheduling_model loads as Soil. The key stays
    /// absent on the way back out, so a round trip cannot stamp the
    /// default in as a choice.
    #[test]
    fn an_install_that_never_chose_runs_the_soil_model() {
        let cfg: Config = toml::from_str("").expect("an empty config loads");
        assert_eq!(cfg.engine.scheduling_model, None);
        assert_eq!(
            cfg.engine.effective_scheduling_model(),
            SchedulingModel::Soil
        );
        let back = toml::to_string(&cfg).expect("serializes");
        assert!(
            !back.contains("scheduling_model"),
            "an unset model must not be written as if chosen:\n{back}"
        );
        // A pinned weekly install stays weekly.
        let pinned: Config = toml::from_str("[engine]\nscheduling_model = \"weekly\"\n").unwrap();
        assert_eq!(
            pinned.engine.effective_scheduling_model(),
            SchedulingModel::Weekly
        );
    }
}

/// One independently monitored soil probe. Exclusion keeps the binding and history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub struct SoilProbeConfig {
    pub sensor_id: String,
    #[serde(default)]
    pub excluded_from_decisions: bool,
    #[serde(default = "crate::config::soil::default_stale_after_s")]
    pub stale_after_s: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ssr", derive(JsonSchema))]
pub enum SoilAggregation {
    #[default]
    Median,
    Average,
    Minimum,
}

impl SoilAggregation {
    pub fn combine(self, mut values: Vec<f64>) -> Option<f64> {
        values.retain(|v| v.is_finite());
        if values.is_empty() {
            return None;
        }
        values.sort_by(f64::total_cmp);
        Some(match self {
            Self::Minimum => values[0],
            Self::Average => values.iter().sum::<f64>() / values.len() as f64,
            Self::Median => {
                let middle = values.len() / 2;
                if values.len().is_multiple_of(2) {
                    (values[middle - 1] + values[middle]) / 2.0
                } else {
                    values[middle]
                }
            }
        })
    }
}
