//! The answers that a handler puts together by hand, as types. They are read
//! here only; tests/api_description.rs holds the real answers against them.

use schemars::JsonSchema;

/// A refused or failed request.
#[derive(JsonSchema)]
#[allow(dead_code)]
#[schemars(extend("additionalProperties" = true))]
pub struct Error {
    /// What went wrong, as a sentence or a short name.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// More about it, as a sentence, where `error` is a short name.
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    /// A stable name to test for, where the route has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    /// Where and why it failed, as far as the server can tell.
    diagnostic: crate::failure::FailureRecord,
    /// The request as the log names it.
    request: FailedRequest,
}

/// The state of a server that is not well, as `strict=1` gets it.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct HealthRefusal {
    #[serde(flatten)]
    health: crate::api::health::HealthResponse,
    /// The refusal itself; what is wrong is in the other fields.
    diagnostic: crate::failure::FailureRecord,
    /// The request as the log names it.
    request: FailedRequest,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct FailedRequest {
    /// The same as the header `X-LocalSky-Request-Id`.
    id: String,
    method: String,
    /// The address as a pattern, without the values in it.
    route: String,
}

/// An OpenAPI document.
#[derive(JsonSchema)]
#[allow(dead_code)]
#[schemars(extend("additionalProperties" = true))]
pub struct OpenApi {
    openapi: String,
    info: serde_json::Value,
    paths: serde_json::Value,
    components: serde_json::Value,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Diagnostics {
    generated_at_epoch: i64,
    info: crate::api::info::Info,
    health: crate::api::health::HealthResponse,
    /// The settings without their secrets; when they cannot be read, `load_error` says why and `document` is the file as far as it reads.
    config: serde_json::Value,
    /// Your own certificate authorities; null when none are set.
    extra_ca_certs: Option<ExtraCaCerts>,
    /// How the last watering decision came about; null before the first.
    decision_trace: Option<crate::model::DecisionTrace>,
    /// The newest lines of the log, oldest first.
    logs: Vec<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ExtraCaCerts {
    path: String,
    /// How many certificates the file holds.
    certificates: u64,
    /// Why the file cannot be used; null when it can.
    failure: Option<crate::failure::Failure>,
}

/// A list of radar pictures, in the form of RainViewer's list.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct RadarFrames {
    version: String,
    /// When the source made the list.
    generated: i64,
    /// Where the tiles are. Put `path` and the tile behind it.
    host: String,
    radar: RadarFrameLists,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct RadarFrameLists {
    /// What was measured, oldest first.
    past: Vec<RadarFrame>,
    /// What the source expects next; empty where it gives none.
    nowcast: Vec<RadarFrame>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct RadarFrame {
    time: i64,
    path: String,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct RadarStore {
    /// This server keeps radar pictures for the devices at home.
    keep: bool,
    /// How much it has kept; null where it has no folder for them.
    kept_bytes: Option<u64>,
}

/// The storms as a GeoJSON collection.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Storms {
    #[serde(rename = "type")]
    kind: String,
    features: Vec<crate::api::tropical::Feature>,
    /// Whether each agency answered; no storms and `ok` false means unknown.
    sources: Vec<crate::api::tropical::SourceStatus>,
    /// ISO 8601.
    generated_at: String,
}

/// A page of kept forecasts, ordered by the hour they are for and then by when
/// they were read.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ArchivePage {
    rows: Vec<ArchiveRow>,
    /// For the next page; null on the last one.
    next_cursor: Option<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ArchiveRow {
    track: String,
    /// Where the forecast came from, as people read it.
    provider: String,
    model: Option<String>,
    /// The hour the forecast is for.
    target_epoch: i64,
    /// How many hours ahead it was made.
    lead_h: u32,
    /// The chance of rain.
    pop_pct: Option<u32>,
    precip_in: Option<f64>,
    /// When it was read.
    fetched_at: i64,
}

/// The watering actions answer with what was done; only the fields that fit
/// the action are there.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct WateringDone {
    /// Always true; a failure has another status.
    ok: bool,
    /// Where a setting was saved: `config` or `native`.
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    /// The limit or switch that was changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    on: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pause_until_epoch: Option<i64>,
    /// The pause is over.
    #[serde(skip_serializing_if = "Option::is_none")]
    cleared: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zone: Option<String>,
    /// How long the zone will run; less than was asked when the limit of the day is near.
    #[serde(skip_serializing_if = "Option::is_none")]
    seconds: Option<u32>,
    /// The controller that took the command, as `controller:` and its id.
    #[serde(skip_serializing_if = "Option::is_none")]
    dispatched: Option<String>,
    /// The Home Assistant service that was called instead, on an installation without a controller.
    #[serde(skip_serializing_if = "Option::is_none")]
    fired: Option<String>,
    /// How soon the controller is asked whether it did it.
    #[serde(skip_serializing_if = "Option::is_none")]
    confirm_within_s: Option<u32>,
    /// The zone that was stopped, or `all`.
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<String>,
    /// `device` when the controller can only stop everything at once, else `zone`.
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    /// What else to know about a stop: that the controller stopped every zone, or that it could not be saved for a restart.
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    /// The controllers that confirmed the stop.
    #[serde(skip_serializing_if = "Option::is_none")]
    confirmed: Option<Vec<String>>,
    /// The controllers that did not; LocalSky goes on trying.
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<Vec<String>>,
}

/// The stop was sent.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct NotificationStopped {
    ok: bool,
    /// `device` when the controller can only stop everything at once, else `zone`.
    scope: String,
    message: String,
}

/// Shadow mode is gone.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Shadow {
    /// Always `disabled`.
    shadow: String,
}

/// Whether to offer watering by soil moisture, and what to say about it.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct SoilInvite {
    /// False when there is nothing to offer; then the other fields are absent.
    eligible: bool,
    /// `open`, `snoozed` or `dismissed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    /// When a snoozed offer comes back.
    #[serde(skip_serializing_if = "Option::is_none")]
    until_epoch: Option<i64>,
    /// Zones the soil plan could already water.
    #[serde(skip_serializing_if = "Option::is_none")]
    shadow_zones: Option<u32>,
    /// Those that lack water now.
    #[serde(skip_serializing_if = "Option::is_none")]
    deficit_zones: Option<u32>,
    /// Those where the two plans differ today.
    #[serde(skip_serializing_if = "Option::is_none")]
    differs_today: Option<u32>,
}

/// Where the offer stands now.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct SoilInviteState {
    state: String,
    until_epoch: Option<i64>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct TuningDismissed {
    dismissed: bool,
    kind: String,
    /// When a snoozed suggestion comes back; null when it does not.
    until_epoch: Option<i64>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct TuningReminded {
    /// How many dismissals were taken back.
    removed: u64,
}

/// Runs and decisions together.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct HistoryExport {
    from_epoch: i64,
    to_epoch: i64,
    runs: Vec<crate::history::types::RunRecord>,
    decisions: Vec<crate::history::types::DecisionRecord>,
}

/// The configuration, whose fields are in the guide and, for a program, at `/config/schema`.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Configuration(serde_json::Map<String, serde_json::Value>);

/// The JSON Schema of the configuration.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ConfigSchema(serde_json::Map<String, serde_json::Value>);

/// The configuration was saved.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ConfigSaved {
    /// What was saved; null when it was there already.
    saved: Option<crate::ports::config_store::ConfigVersion>,
    /// The configuration as it was stored, when the save named a revision.
    #[serde(skip_serializing_if = "Option::is_none")]
    config: Option<Configuration>,
    validation: crate::config::validate::ValidationReport,
    /// Some of it works only after a restart.
    restart_required: bool,
    /// What that is, as sentences.
    restart_reasons: Vec<String>,
}

/// The configuration was saved from its text.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ConfigTextSaved {
    ok: bool,
    validation: crate::config::validate::ValidationReport,
    /// Some of it works only after a restart.
    restart_required: bool,
    /// What that is, as sentences.
    restart_reasons: Vec<String>,
}

/// The setting of the zone was changed.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct TuningApplied {
    applied: bool,
    zone: String,
    field: String,
    old_value: serde_json::Value,
    new_value: serde_json::Value,
    #[serde(flatten)]
    saved: ConfigSaved,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ConfigCheck {
    validation: crate::config::validate::ValidationReport,
    /// Only before setup: that there is no configuration yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct KeptConfigs {
    /// Newest first.
    snapshots: Vec<KeptConfig>,
}

/// A configuration that was in use before.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct KeptConfig {
    /// Its name for a rollback.
    ts: u32,
    /// When it was saved.
    applied_at_epoch: i64,
    schema_version: u32,
    note: Option<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct RolledBack {
    ok: bool,
    restored_ts: u32,
    /// The configuration that is in use now, without its secrets.
    config: Configuration,
    /// Some of it works only after a restart.
    restart_required: bool,
    /// What that is, as sentences.
    restart_reasons: Vec<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct TimezoneAt {
    /// The IANA name, such as `Europe/Paris`; null in a place without one.
    timezone: Option<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ElevationAt {
    /// Height above the sea in meters.
    elevation_m: f64,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct NotificationTested {
    ok: bool,
    /// `ntfy` or `slack`.
    channel: String,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct PushReady {
    /// This server can send to browsers.
    ready: bool,
    /// The setting is on.
    enabled: bool,
    /// The time zone of the quiet hours.
    timezone: String,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct PushKey {
    /// For `applicationServerKey` when a browser subscribes.
    public_key: String,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Done {
    ok: bool,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct PushRemoved {
    ok: bool,
    /// How many devices had this address.
    removed: u64,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct PushChoices {
    preferences: crate::notification_preferences::PushPreferences,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct SetupState {
    config_present: bool,
    draft_present: bool,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct SetupApplied {
    saved: crate::ports::config_store::ConfigVersion,
    /// There was no configuration before.
    first_setup: bool,
    /// Some of it works only after a restart.
    restart_required: bool,
    /// What that is, as sentences.
    restart_reasons: Vec<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct ControllerTested {
    ok: bool,
    /// It answered.
    reachable: bool,
    /// It is switched on; null when it does not say.
    master_enabled: Option<bool>,
    /// Its seasonal adjustment; 100 changes nothing.
    water_level_pct: Option<f64>,
    zone_count: u32,
    firmware: Option<String>,
    /// Only for Rachio without a `device_id`: the controller of the account.
    #[serde(skip_serializing_if = "Option::is_none")]
    discovered_device: Option<FoundRachio>,
    /// Only for Rachio: how many requests its service still allows today.
    #[serde(skip_serializing_if = "Option::is_none")]
    rate_limit_remaining: Option<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct FoundRachio {
    /// For `device_id` in the configuration.
    device_id: String,
    name: String,
    /// How many controllers the account has; this is the first.
    device_count: usize,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct AiServiceTested {
    /// It answered.
    ok: bool,
    provider: String,
    model_loaded: Option<bool>,
    provider_version: Option<String>,
    /// Why it did not work.
    detail: Option<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct FoundStations {
    zones: Vec<crate::ports::irrigation_controller::DiscoveredZone>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct FoundSoilProbes {
    ok: bool,
    channels: Vec<crate::api::wizard::ProbeChannel>,
}

/// What was found on the home network.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct FoundDevices {
    tempest: FoundTempest,
    ecowitt: Vec<crate::discovery::ecowitt::DiscoveredGateway>,
    opensprinkler: Vec<crate::discovery::opensprinkler::DiscoveredController>,
    /// The networks that were searched; empty when this caller may not search.
    searched: Vec<String>,
    /// LocalSky can hear devices that announce themselves. In a Docker network of its own it cannot.
    hears_broadcasts: bool,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct FoundTempest {
    /// A station was heard lately.
    detected: bool,
    hub_serial: Option<String>,
    /// When; 0 when never.
    last_seen_epoch: i64,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct SignInStatus {
    /// `required`, or `disabled` when sign-in is off.
    mode: String,
    /// There is an account.
    setup_complete: bool,
    /// This caller may use the API.
    authenticated: bool,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct AccountMade {
    ok: bool,
    user_id: i64,
}

/// Who asks.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Session {
    /// Null for a caller who needs no account.
    user: Option<SessionUser>,
    /// Allowed because of the network the request came from.
    #[serde(skip_serializing_if = "Option::is_none")]
    trusted_network: Option<bool>,
    /// Allowed because sign-in is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_disabled: Option<bool>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct SessionUser {
    id: i64,
    username: String,
    role: String,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Tokens {
    tokens: Vec<crate::auth::store::ApiTokenRow>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct TokenMade {
    /// The token, which is shown this once.
    token: String,
    note: String,
}

/// The backup was accepted.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct Restored {
    ok: bool,
    /// The configuration is in use.
    config_applied: bool,
    /// The configuration comes into use with the next start.
    config_staged: bool,
    /// The database comes into use with the next start.
    db_staged: bool,
    restart_required: bool,
    /// Why, as sentences.
    restart_reasons: Vec<String>,
    /// What the backup says about itself; null in an old one.
    bundle_manifest: Option<BackupManifest>,
    /// What to do next, as a sentence.
    note: String,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
#[schemars(extend("additionalProperties" = true))]
pub struct BackupManifest {
    service: String,
    version: String,
    created_at_epoch: i64,
    includes_db: bool,
    includes_config: bool,
    config_secrets_redacted: bool,
}

/// The watering a notification told of.
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct NotifiedRun {
    /// The slug of the zone.
    zone: String,
    /// The name of the run, from the notification.
    run_id: String,
}
