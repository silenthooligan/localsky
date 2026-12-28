// Sensor discovery. The point: nothing LocalSky could use should be
// invisible, and it shouldn't matter where a device was onboarded. Most
// people add devices to Home Assistant first, so we discover straight from
// HA by device_class (plus any local-POST channels in sensor_history).
//
//   GET /api/v1/sensors/soil      , soil-moisture channels (zone picker)
//   GET /api/v1/sensors/discovered, every relevant HA entity, grouped by
//                                    role, so the Sensors hub can show the
//                                    full picture.
//   GET /api/v1/sensors/inventory , unified Sensors-UI view: soil probes
//                                    (from data sources) + flow meters
//                                    (from controllers), enriched with
//                                    origin, live reading, battery, and the
//                                    zone each is bound to.
//
// Each entry's `id` is the canonical address the engine resolves:
// `ha:<entity_id>` for HA entities, `source:<src>:<key>` for local POSTs.

use std::collections::HashMap;
use std::sync::Arc;

use axum::{
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use rusqlite::Connection;
use serde::Serialize;
use tokio::sync::Mutex;

use crate::config::schema::SourceKind;
use crate::config::Config;
use crate::config_files::FileConfigStore;
use crate::controllers::registry::ControllerRegistry;
use crate::persistence::sensor_history::SensorHistoryStore;
use crate::persistence::Database;
use crate::ports::config_store::ConfigStore;
use crate::sources::ecowitt_gw_mgmt::Gateway;

/// What GET /sensors/inventory reads beyond the database: the config
/// store (zone bindings + source labels) and the controller registry
/// (flow-meter capability + live GPM). Absent (demo mode) the inventory
/// falls back to soil-only with no zone bindings and no flow entries.
#[derive(Clone)]
pub struct InventoryState {
    pub cfg_store: Arc<FileConfigStore>,
    pub controllers: ControllerRegistry,
}

/// The sensors routes' state: the history database, the inventory handles and
/// the removals that can still be undone.
#[derive(Clone)]
pub struct SensorsState {
    pub db: Database,
    pub inventory: Option<InventoryState>,
    removals: Removals,
}

impl axum::extract::FromRef<SensorsState> for Arc<Mutex<Connection>> {
    fn from_ref(st: &SensorsState) -> Self {
        st.db.writer()
    }
}

pub fn router(db: Database, inv: Option<InventoryState>) -> Router {
    Router::new()
        .route("/soil", get(soil))
        .route("/discovered", get(discovered))
        .route("/inventory", get(inventory))
        .route("/soil/remove", axum::routing::post(remove_soil))
        .with_state(SensorsState {
            db,
            inventory: inv,
            removals: Removals::default(),
        })
}

#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "FoundSensor"))]
pub(super) struct DiscoveredSensor {
    /// Canonical address the engine resolves (`ha:<entity>` or `source:..`).
    id: String,
    /// Friendly label for pickers / lists.
    label: String,
    /// Role bucket: soil | temperature | humidity | rain | wind | pressure | light.
    role: String,
    /// Where it came from: a source id, or "home_assistant".
    source: String,
    /// Latest value, if numeric and available.
    current_pct: Option<f64>,
    /// Unit of measurement, if known.
    unit: String,
    /// Seconds since the latest reading (0 for HA live reads).
    age_s: i64,
}

/// Classify an HA entity into a LocalSky role by device_class, falling back
/// to the entity id. Returns None for entities LocalSky has no use for, so
/// the hub shows weather/soil-relevant sensors rather than every battery %.
fn classify(entity_id: &str, device_class: &str) -> Option<&'static str> {
    // Only numeric `sensor.*` entities. Leak detectors are
    // `binary_sensor.*` with device_class=moisture, explicitly NOT soil.
    if !entity_id.starts_with("sensor.") {
        return None;
    }
    let by_class = match device_class {
        "moisture" => Some("soil"),
        "temperature" => Some("temperature"),
        "humidity" => Some("humidity"),
        "precipitation" | "precipitation_intensity" => Some("rain"),
        "wind_speed" => Some("wind"),
        "pressure" | "atmospheric_pressure" => Some("pressure"),
        "illuminance" | "irradiance" => Some("light"),
        _ => None,
    };
    if by_class.is_some() {
        return by_class;
    }
    // Name-based fallback for sensors that don't set a device_class.
    let e = entity_id;
    if e.contains("soil") && e.contains("moist") {
        Some("soil")
    } else if e.contains("rain") || e.contains("precip") {
        Some("rain")
    } else if e.contains("wind") && e.contains("speed") {
        Some("wind")
    } else {
        None
    }
}

/// Friendly label for an Ecowitt/raw local channel key.
fn pretty_key(key: &str) -> String {
    if let Some(label) = crate::config::soil::probe_label(key) {
        return label;
    }
    if let Some(rest) = key.strip_prefix("soilmoisture") {
        // Zone-bound MQTT soil channels are keyed `soilmoisture_<zone_slug>`;
        // numbered native channels are `soilmoisture<N>`. Render the slug form
        // as the zone name instead of "ch_back_yard".
        if let Some(zone) = rest.strip_prefix('_') {
            return format!("Soil ({})", zone.replace('_', " "));
        }
        return format!("Soil ch{rest}");
    }
    key.replace('_', " ")
}

/// Query HA once and return every relevant entity, classified by role.
/// Excludes LocalSky's own `localsky_*` outputs and `*_raw_pct` debug
/// entities. Empty when HA isn't configured/reachable.
async fn discover_ha() -> Vec<DiscoveredSensor> {
    let Ok(client) = crate::integrations::home_assistant::rest::HaClient::from_env() else {
        return Vec::new();
    };
    let Ok(states) = client.states().await else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for s in states {
        let eid = s.get("entity_id").and_then(|v| v.as_str()).unwrap_or("");
        if eid.starts_with("sensor.localsky_") || eid.ends_with("_raw_pct") {
            continue;
        }
        let dc = s
            .get("attributes")
            .and_then(|a| a.get("device_class"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let Some(role) = classify(eid, dc) else {
            continue;
        };
        let attrs = s.get("attributes");
        let friendly = attrs
            .and_then(|a| a.get("friendly_name"))
            .and_then(|v| v.as_str())
            .unwrap_or(eid)
            .to_string();
        let unit = attrs
            .and_then(|a| a.get("unit_of_measurement"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let current_pct = s
            .get("state")
            .and_then(|v| v.as_str())
            .and_then(|v| v.parse::<f64>().ok());
        out.push(DiscoveredSensor {
            id: format!("ha:{eid}"),
            label: format!("{friendly} (HA)"),
            role: role.to_string(),
            source: "home_assistant".into(),
            current_pct,
            unit,
            age_s: s
                .get("last_reported")
                .or_else(|| s.get("last_updated"))
                .and_then(|v| v.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|t| chrono::Utc::now().timestamp() - t.timestamp())
                .unwrap_or(-1),
        });
    }
    out
}

/// Local soil channels recorded in sensor_history (e.g. an Ecowitt gateway
/// posting straight to /ingest/ecowitt, bypassing HA).
async fn discover_local_soil(
    db: Database,
    cfg: Option<&crate::config::Config>,
) -> Vec<DiscoveredSensor> {
    let store = SensorHistoryStore::new(db);
    let now = chrono::Utc::now().timestamp();
    let mut out: Vec<_> = store
        .soil_channels()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            !cfg.is_some_and(|c| crate::config::soil::legacy_mapped_key(c, &r.source_id, &r.key))
        })
        .map(|r| DiscoveredSensor {
            id: format!("source:{}:{}", r.source_id, r.key),
            label: format!(
                "{} · {}",
                crate::config::kind_labels::friendly_source_name(&r.source_id),
                pretty_key(&r.key)
            ),
            role: "soil".into(),
            source: r.source_id,
            current_pct: Some(r.value),
            unit: "%".into(),
            age_s: now - r.epoch,
        })
        .collect();
    if let Some(cfg) = cfg {
        for source in &cfg.sources {
            for (_, key) in crate::config::soil::mapped_probes(&source.source) {
                let id = format!("source:{}:{key}", source.id);
                if out.iter().any(|p| p.id == id) {
                    continue;
                }
                out.push(DiscoveredSensor {
                    id,
                    label: format!(
                        "{} · {}",
                        crate::config::kind_labels::friendly_source_name(&source.id),
                        pretty_key(&key)
                    ),
                    role: "soil".into(),
                    source: source.id.clone(),
                    current_pct: None,
                    unit: "%".into(),
                    age_s: -1,
                });
            }
        }
    }
    out
}

/// Soil channels only, powers the zone soil-sensor picker.
async fn soil(
    axum::extract::State(state): axum::extract::State<SensorsState>,
) -> Json<Vec<DiscoveredSensor>> {
    let cfg = match &state.inventory {
        Some(h) => h.cfg_store.load().await.ok(),
        None => None,
    };
    let mut out: Vec<DiscoveredSensor> = discover_ha()
        .await
        .into_iter()
        .filter(|d| d.role == "soil")
        .collect();
    out.extend(discover_local_soil(state.db, cfg.as_ref()).await);
    if let Some(cfg) = cfg.as_ref() {
        out.retain(|d| !crate::config::soil::is_hidden(cfg, &d.id));
    }
    Json(out)
}

/// Everything LocalSky could use, grouped by role, the hub's full picture.
async fn discovered(
    axum::extract::State(state): axum::extract::State<SensorsState>,
) -> Json<std::collections::BTreeMap<String, Vec<DiscoveredSensor>>> {
    let cfg = match &state.inventory {
        Some(h) => h.cfg_store.load().await.ok(),
        None => None,
    };
    let mut all = discover_ha().await;
    all.extend(discover_local_soil(state.db, cfg.as_ref()).await);
    if let Some(cfg) = cfg.as_ref() {
        all.retain(|d| d.role != "soil" || !crate::config::soil::is_hidden(cfg, &d.id));
    }
    let mut grouped: std::collections::BTreeMap<String, Vec<DiscoveredSensor>> =
        std::collections::BTreeMap::new();
    for d in all {
        grouped.entry(d.role.clone()).or_default().push(d);
    }
    Json(grouped)
}

// ----- Unified sensor inventory (Sensors UI) -----
//
// One call that the Sensors page renders directly: every soil-moisture
// channel (native `source:` channels + any HA/MQTT soil the soil endpoint
// knows) enriched with origin + live reading + battery/temp/EC + the zone it
// is bound to, every source that hosts a soil channel (group helper), and
// every controller that advertises a flow meter with its live GPM.

#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "SensorInventory"))]
pub(super) struct InventoryResponse {
    gateways: Vec<GatewayEntry>,
    soil: Vec<SoilSensor>,
    flow: Vec<FlowSensor>,
}

#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "SensorGateway"))]
struct GatewayEntry {
    /// Source id that hosts the soil channel(s).
    source_id: String,
    /// Friendly label (the source's configured id; no separate display name
    /// exists in the schema). `"home_assistant"` for HA-hosted soil.
    label: String,
    /// Source kind tag (`ecowitt_gw_poll`, `mqtt`, ...), or
    /// `home_assistant` for HA-discovered soil.
    kind: String,
    /// Source freshness: false only when the config + history say this
    /// source has produced nothing recently; true when unknown.
    online: bool,
    /// How many soil-moisture channels this source provides.
    soil_count: usize,
}

#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
struct SoilSensor {
    /// Canonical engine address; byte-identical to the soil endpoint / zone
    /// binding so a `bound_zone_slug` round-trips.
    id: String,
    /// Friendly channel label (e.g. "Soil ch1").
    channel_label: String,
    source_id: String,
    source_label: String,
    source_kind: String,
    /// Live moisture %, if available.
    moisture_pct: Option<f64>,
    /// Seconds since the live reading (0 for HA live reads).
    age_s: i64,
    /// Optional sibling channels, native `source:` only; null for HA.
    battery_pct: Option<f64>,
    temp_f: Option<f64>,
    ec: Option<f64>,
    /// Zone this sensor is bound to (scanning ZoneConfig.soil_sensor_id),
    /// or null when unbound.
    bound_zone_slug: Option<String>,
    bound_zone_name: Option<String>,
    excluded_from_decisions: bool,
    stale_after_s: u64,
    usable_for_decisions: bool,
}

#[derive(Serialize, Clone)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
struct FlowSensor {
    /// Stable id: `controller:<controller_id>`.
    id: String,
    controller_id: String,
    controller_label: String,
    controller_kind: String,
    /// CAPABLE: the controller type supports flow metering
    /// (`ControllerCaps.flow_meter`). True for every OpenSprinkler whether or
    /// not a sensor is wired in.
    supported: bool,
    /// CONNECTED: a flow sensor is actually wired to this specific device,
    /// read from the controller's own configuration
    /// (`ControllerStatus.flow_connected`). False when nothing is connected,
    /// so a user with no meter never sees a phantom sensor. Replaces the old
    /// `detected` field, which conflated capability with presence.
    connected: bool,
    /// LIVE: latest valid measured flow, null when unavailable. Zero is a
    /// real idle reading and requires the same connected-meter evidence.
    gpm: Option<f64>,
    /// Seconds since the reading, when known (live controller read = 0).
    age_s: Option<i64>,
}

/// Source kind tag for the inventory (mirrors health's source_kind_label
/// but local so the modules stay decoupled).
use crate::config::kind_labels::source_kind_label as source_kind_tag;

use crate::config::kind_labels::controller_kind_label as controller_kind_tag;

/// Map a soil-channel `key` to a friendly channel label.
fn channel_label(key: &str) -> String {
    if let Some(label) = crate::config::soil::probe_label(key) {
        return label;
    }
    if let Some(rest) = key.strip_prefix("soilmoisture") {
        // `soilmoisture_<zone_slug>` (zone-bound MQTT) vs `soilmoisture<N>`.
        if let Some(zone) = rest.strip_prefix('_') {
            return zone.replace('_', " ");
        }
        return format!("Channel {rest}");
    }
    pretty_key(key)
}

/// Swap a `soilmoisture<N>` key for a sibling channel (battery/temp/EC).
/// Returns None for non-numbered soil keys (e.g. HA `*_soil_moisture`).
fn sibling_key(key: &str, suffix_fmt: impl Fn(&str) -> String) -> Option<String> {
    key.strip_prefix("soilmoisture").map(suffix_fmt)
}

/// Unified Sensors-UI inventory. Soil from the same discovery the soil
/// endpoint uses (HA soil + native channels), enriched with battery/temp/EC
/// + zone binding; flow from controllers advertising a flow meter.
async fn inventory(
    axum::extract::State(st): axum::extract::State<SensorsState>,
) -> Json<InventoryResponse> {
    let cfg = match st.inventory.as_ref() {
        Some(h) => h.cfg_store.load().await.ok(),
        None => None,
    };
    let controllers = st.inventory.as_ref().map(|h| h.controllers.clone());
    Json(build_inventory(SensorHistoryStore::new(st.db), cfg, controllers.as_ref()).await)
}

/// How long a removed probe can still come back with its readings and its place
/// on the gateway. The notice with Undo is gone well before, unless a pointer
/// or the keyboard rests on it.
const UNDO_FOR: std::time::Duration = std::time::Duration::from_secs(120);

/// The removals that wait for [`UNDO_FOR`], by probe.
type Removals = Arc<std::sync::Mutex<HashMap<String, tokio::task::AbortHandle>>>;

#[derive(serde::Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "SoilProbeRemoval"))]
pub(super) struct RemoveSoilReq {
    /// The probe spec, e.g. "source:ecowitt_gw:soilmoisture2".
    probe_id: String,
    #[serde(default)]
    also_gateway: bool,
}

#[derive(Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "SoilProbeRemoved"))]
pub(super) struct RemoveSoilResp {
    /// Number of zones whose binding to this probe was cleared (usually 0 or 1).
    zones_unbound: usize,
    /// later | unavailable | skipped
    gateway: &'static str,
    /// What to say about the gateway, empty when there is nothing to say.
    detail: &'static str,
}

/// POST /sensors/soil/remove: retire a soil probe. At once it leaves every zone
/// (which also ends the offline warning there) and the lists. What cannot be
/// taken back waits for [`UNDO_FOR`], see [`finish_removal`]: until then
/// POST /config/put_back brings the probe back whole.
///
/// After a restart in between, the probe stays hidden, its readings age out and
/// the gateway keeps it.
async fn remove_soil(
    axum::extract::State(st): axum::extract::State<SensorsState>,
    Json(req): Json<RemoveSoilReq>,
) -> Response {
    let Some(inv) = st.inventory else {
        let why = "LocalSky has no configuration to change.";
        return not_removed(StatusCode::SERVICE_UNAVAILABLE, why.into());
    };
    let spec = req.probe_id;
    // Shared with every other writer of the configuration, so that none of
    // them is overwritten between this load and the save.
    let write_guard = inv.cfg_store.begin_write().await;
    let mut cfg = match inv.cfg_store.load().await {
        Ok(cfg) => cfg,
        Err(e) => return not_removed(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let mut zones_unbound = 0usize;
    for z in cfg.zones.values_mut() {
        if z.soil_bindings().iter().any(|p| p.sensor_id == spec) {
            z.soil_probes.retain(|p| p.sensor_id != spec);
            z.soil_sensor_id = None;
            zones_unbound += 1;
        }
    }
    let hidden = &mut cfg.ui.hidden_soil_probes;
    if !hidden.contains(&spec) {
        hidden.push(spec.clone());
    }
    if let Err(e) = inv.cfg_store.save(&cfg).await {
        return not_removed(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
    }
    let (db, probe, store) = (st.db, spec.clone(), inv.clone());
    let waiting = tokio::spawn(async move {
        tokio::time::sleep(UNDO_FOR).await;
        finish_removal(&store, db, &probe, req.also_gateway).await;
    });
    // Removed again after an undo: the time starts over.
    let earlier = st.removals.lock().map(|mut all| {
        all.retain(|_, waiting| !waiting.is_finished());
        all.insert(spec.clone(), waiting.abort_handle())
    });
    if let Ok(Some(earlier)) = earlier {
        earlier.abort();
    }
    drop(write_guard);

    let (gateway, detail) = match gateway_channel(&cfg, &spec).filter(|_| req.also_gateway) {
        Some(GatewayChannel { login: Some(_), .. }) => {
            ("later", "LocalSky takes it off the gateway in 2 minutes.")
        }
        Some(_) => (
            "unavailable",
            "It stays on the gateway: LocalSky has no login for it.",
        ),
        None => ("skipped", ""),
    };
    Json(RemoveSoilResp {
        zones_unbound,
        gateway,
        detail,
    })
    .into_response()
}

fn not_removed(status: StatusCode, detail: String) -> Response {
    let body = serde_json::json!({ "error": "probe_not_removed", "detail": detail });
    (status, Json(body)).into_response()
}

/// A probe's channel on an Ecowitt gateway, and the gateway when LocalSky has
/// its login.
struct GatewayChannel {
    login: Option<Gateway>,
    channel: u32,
}

fn gateway_channel(cfg: &Config, spec: &str) -> Option<GatewayChannel> {
    let (id, _) = spec.strip_prefix("source:")?.split_once(':')?;
    let channel = crate::sources::ecowitt_gw_mgmt::soil_channel_of(spec)?;
    match &cfg.sources.iter().find(|s| s.id == id)?.source {
        SourceKind::EcowittGwPoll(gw) => Some(GatewayChannel {
            login: gw
                .username
                .clone()
                .zip(gw.password.clone())
                .map(|(username, password)| Gateway {
                    host: gw.host.clone(),
                    username,
                    password,
                }),
            channel,
        }),
        _ => None,
    }
}

/// The part of a removal that cannot be taken back: the gateway lets go of the
/// probe, and its readings are deleted with those of its battery, temperature
/// and EC. Without the deletion it would stay in the lists, which come from the
/// readings. A probe that came back, or that a zone uses again, keeps all.
async fn finish_removal(inv: &InventoryState, db: Database, spec: &str, also_gateway: bool) {
    use crate::config::soil::{is_hidden, remove_must_hide};
    use crate::sources::ecowitt_gw_mgmt as gateways;
    let store = &inv.cfg_store;
    let stays = |error: anyhow::Error| {
        tracing::warn!(probe = %spec, %error, "removed soil probe stays on the gateway");
    };
    let on_gateway = match store.load().await {
        Ok(cfg) if is_hidden(&cfg, spec) => gateway_channel(&cfg, spec),
        Ok(_) => return,
        Err(error) => {
            tracing::warn!(probe = %spec, %error, "removed soil probe keeps its readings");
            return;
        }
    };
    let mut gone_at_gateway = false;
    let mut at_gateway = None;
    if let Some(GatewayChannel {
        login: Some(gateway),
        channel,
    }) = on_gateway.filter(|_| also_gateway)
    {
        match gateways::registered_slot(&gateway, channel).await {
            Ok(Some(slot)) => at_gateway = Some((gateway, slot)),
            Ok(None) => gone_at_gateway = true,
            Err(error) => stays(error),
        }
    }

    // The gateway can take its time to look, and the probe can come back
    // meanwhile. From here on it cannot: nobody else writes until this is done.
    let _write_guard = store.begin_write().await;
    let Ok(mut cfg) = store.load().await else {
        return;
    };
    if !is_hidden(&cfg, spec) {
        return;
    }
    if let Some((gateway, slot)) = at_gateway {
        match gateways::disable(&gateway, &slot).await {
            Ok(()) => gone_at_gateway = true,
            Err(error) => stays(error),
        }
    }
    // An `ha:` probe has no readings here.
    if let Some((source, key)) = spec.strip_prefix("source:").and_then(|r| r.split_once(':')) {
        let history = SensorHistoryStore::new(db);
        let siblings = [
            |n: &str| format!("soilbatt{n}"),
            |n: &str| format!("soiltemp{n}f"),
            |n: &str| format!("soilec{n}"),
        ];
        let keys = siblings.into_iter().filter_map(|f| sibling_key(key, f));
        for key in keys.chain([key.to_string()]) {
            if let Err(error) = history.delete_channel(source.to_string(), key).await {
                tracing::warn!(probe = %spec, %error, "readings of a removed soil probe stay");
            }
        }
    }
    // One that nothing can list again needs no place among the hidden ones.
    if !remove_must_hide(&cfg, spec, gone_at_gateway) {
        cfg.ui.hidden_soil_probes.retain(|id| id != spec);
        if let Err(error) = store.save(&cfg).await {
            tracing::warn!(probe = %spec, %error, "removed soil probe stays in the hidden list");
        }
    }
}

/// Core inventory builder, parameterized for testability (the handler
/// passes globals; tests pass explicit fixtures). Soil from sensor_history
/// + HA discovery, gateways grouped per soil-hosting source, flow from
/// controllers advertising a meter.
async fn build_inventory(
    store: SensorHistoryStore,
    cfg: Option<crate::config::Config>,
    controllers: Option<&ControllerRegistry>,
) -> InventoryResponse {
    let now = chrono::Utc::now().timestamp();

    // ----- Soil channels -----
    // Native channels straight from sensor_history (id-identical to the soil
    // endpoint), plus HA soil entities classified by the shared discovery.
    let mut soil: Vec<SoilSensor> = Vec::new();

    // Native `source:` channels.
    let native = store.soil_channels().await.unwrap_or_default();
    for r in &native {
        if cfg
            .as_ref()
            .is_some_and(|c| crate::config::soil::legacy_mapped_key(c, &r.source_id, &r.key))
        {
            continue;
        }
        let id = format!("source:{}:{}", r.source_id, r.key);
        if cfg
            .as_ref()
            .is_some_and(|c| crate::config::soil::is_hidden(c, &id))
        {
            continue;
        }
        // Battery/temp/EC siblings live in the same source under a swapped
        // key suffix; reachable only for numbered `soilmoisture<N>` channels.
        let battery_pct = match sibling_key(&r.key, |n| format!("soilbatt{n}")) {
            Some(k) => store
                .last_value(r.source_id.clone(), k)
                .await
                .ok()
                .flatten()
                .map(|x| x.value),
            None => None,
        };
        let temp_f = match sibling_key(&r.key, |n| format!("soiltemp{n}f")) {
            Some(k) => store
                .last_value(r.source_id.clone(), k)
                .await
                .ok()
                .flatten()
                .map(|x| x.value),
            None => None,
        };
        let ec = match sibling_key(&r.key, |n| format!("soilec{n}")) {
            Some(k) => store
                .last_value(r.source_id.clone(), k)
                .await
                .ok()
                .flatten()
                .map(|x| x.value),
            None => None,
        };
        let (source_label, source_kind) = source_meta(cfg.as_ref(), &r.source_id);
        soil.push(SoilSensor {
            id,
            channel_label: channel_label(&r.key),
            source_id: r.source_id.clone(),
            source_label,
            source_kind,
            moisture_pct: Some(r.value),
            age_s: now - r.epoch,
            battery_pct,
            temp_f,
            ec,
            bound_zone_slug: None,
            bound_zone_name: None,
            excluded_from_decisions: false,
            stale_after_s: crate::config::soil::DEFAULT_STALE_AFTER_S,
            usable_for_decisions: false,
        });
    }

    // HA soil entities (no native siblings; `ha:` ids).
    for d in discover_ha().await.into_iter().filter(|d| d.role == "soil") {
        if cfg
            .as_ref()
            .is_some_and(|c| crate::config::soil::is_hidden(c, &d.id))
        {
            continue;
        }
        soil.push(SoilSensor {
            id: d.id,
            channel_label: d.label.clone(),
            source_id: "home_assistant".into(),
            source_label: "Home Assistant".into(),
            source_kind: "home_assistant".into(),
            moisture_pct: d.current_pct,
            age_s: d.age_s,
            battery_pct: None,
            temp_f: None,
            ec: None,
            bound_zone_slug: None,
            bound_zone_name: None,
            excluded_from_decisions: false,
            stale_after_s: crate::config::soil::DEFAULT_STALE_AFTER_S,
            usable_for_decisions: false,
        });
    }

    // Include configured probes even if they never reported. Each probe's
    // own timeout and exclusion state remains visible when peers are healthy.
    if let Some(cfg) = cfg.as_ref() {
        for (slug, zone) in &cfg.zones {
            for probe in zone.soil_bindings() {
                if !soil.iter().any(|s| s.id == probe.sensor_id) {
                    let (source_id, key) = probe
                        .sensor_id
                        .strip_prefix("source:")
                        .and_then(|s| s.split_once(':'))
                        .unwrap_or(("home_assistant", probe.sensor_id.as_str()));
                    let (source_label, source_kind) = source_meta(Some(cfg), source_id);
                    soil.push(SoilSensor {
                        id: probe.sensor_id.clone(),
                        channel_label: channel_label(key),
                        source_id: source_id.into(),
                        source_label,
                        source_kind,
                        moisture_pct: None,
                        age_s: 0,
                        battery_pct: None,
                        temp_f: None,
                        ec: None,
                        bound_zone_slug: None,
                        bound_zone_name: None,
                        excluded_from_decisions: false,
                        stale_after_s: probe.stale_after_s,
                        usable_for_decisions: false,
                    });
                }
                if let Some(sensor) = soil.iter_mut().find(|s| s.id == probe.sensor_id) {
                    sensor.bound_zone_slug = Some(slug.clone());
                    sensor.bound_zone_name = Some(zone.display_name.clone());
                    sensor.excluded_from_decisions = probe.excluded_from_decisions;
                    sensor.stale_after_s = probe.stale_after_s;
                    sensor.usable_for_decisions = !probe.excluded_from_decisions
                        && sensor
                            .moisture_pct
                            .is_some_and(|v| v.is_finite() && v > 0.0 && v <= 100.0)
                        && sensor.age_s >= 0
                        && (sensor.age_s as u64) < probe.stale_after_s;
                }
            }
        }
    }

    // ----- Gateways: one per source hosting >=1 soil channel -----
    let mut gateways: Vec<GatewayEntry> = Vec::new();
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for s in &soil {
        *counts.entry(s.source_id.clone()).or_default() += 1;
    }
    // Source freshness (online) for non-HA sources, keyed by id.
    let last_seen = if let Some(cfg) = cfg.as_ref() {
        let ids: Vec<String> = cfg.sources.iter().map(|s| s.id.clone()).collect();
        store.last_seen_per_source(ids).await.unwrap_or_default()
    } else {
        std::collections::HashMap::new()
    };
    for (source_id, soil_count) in counts {
        let (label, kind) = source_meta(cfg.as_ref(), &source_id);
        // online: false only when we positively know it is stale (>1h since
        // last reading); true when fresh or unknown (HA, no history yet).
        let online = if source_id == "home_assistant" {
            true
        } else {
            match last_seen.get(&source_id) {
                Some(epoch) => (now - epoch) < 3600,
                None => true,
            }
        };
        gateways.push(GatewayEntry {
            source_id,
            label,
            kind,
            online,
            soil_count,
        });
    }

    // ----- Flow: one per controller advertising a flow meter -----
    let mut flow: Vec<FlowSensor> = Vec::new();
    if let Some(registry) = controllers {
        for id in registry.ids() {
            let Some(c) = registry.get(&id) else {
                continue;
            };
            // supported (CAPABLE) is the type-level capability.
            if !c.supports().flow_meter {
                continue;
            }
            // One best-effort status read yields both the presence signal
            // (CONNECTED) and the live reading (LIVE GPM). A flaky controller
            // contributes connected=false, gpm=null rather than erroring, so a
            // supported-but-unreachable controller reads as "supported, none
            // connected" instead of a phantom sensor.
            // Some cloud adapters return their last known status inside Ok
            // with reachable=false. That cache cannot certify meter presence
            // or publish yesterday's flow as a live measurement.
            let st = c.status().await.ok().filter(|s| s.reachable);
            let (connected, gpm) = st
                .as_ref()
                .map(|s| {
                    crate::controllers::flow::current_flow(
                        s,
                        chrono::Utc::now().timestamp(),
                        c.status_poll_interval_s(),
                    )
                })
                .unwrap_or((false, None));
            // How old the reading really is: a cloud controller is polled on
            // the interval it declares, so its flow figure can be a minute
            // old even though this handler just asked for it.
            let observed_epoch = st.as_ref().and_then(|s| s.observed_epoch);
            let kind = cfg
                .as_ref()
                .and_then(|cfg| cfg.controllers.iter().find(|e| e.id == id))
                .map(|e| controller_kind_tag(&e.controller).to_string())
                .unwrap_or_else(|| "unknown".to_string());
            flow.push(FlowSensor {
                id: format!("controller:{id}"),
                controller_id: id.clone(),
                controller_label: id.clone(),
                controller_kind: kind,
                supported: true,
                connected,
                gpm,
                // The age of the reading itself: zero for a controller read
                // on demand, the real lag for one served from the status
                // cache, and null when there is no value to age.
                age_s: gpm.map(|_| {
                    observed_epoch
                        .map(|e| (chrono::Utc::now().timestamp() - e).max(0))
                        .unwrap_or(0)
                }),
            });
        }
    }

    InventoryResponse {
        gateways,
        soil,
        flow,
    }
}

/// Resolve a source id to its (display name, kind tag), with "unknown" as the
/// kind when the source is not in the loaded config (e.g. a channel recorded
/// by a since-removed source).
fn source_meta(cfg: Option<&crate::config::Config>, source_id: &str) -> (String, String) {
    if source_id == "home_assistant" {
        return ("Home Assistant".into(), "home_assistant".into());
    }
    let name = crate::config::kind_labels::friendly_source_name(source_id);
    match cfg.and_then(|c| c.sources.iter().find(|s| s.id == source_id)) {
        Some(e) => (name, source_kind_tag(&e.source).to_string()),
        None => (name, "unknown".to_string()),
    }
}

#[cfg(test)]
mod inventory_tests {
    use super::*;
    use crate::config::schema::{
        Config, ControllerEntry, ControllerKind, EcowittGwPollConfig, GrassSpecies,
        OpenSprinklerDirectConfig, SoilTexture, SourceEntry, SourceKind, SprinklerType, ZoneConfig,
    };
    use crate::persistence::runner;
    use crate::persistence::sensor_history::Reading;
    use crate::ports::irrigation_controller::{
        ControllerCaps, ControllerResult, ControllerStatus, IrrigationController, RunHandle,
        RunRecord,
    };
    use async_trait::async_trait;

    /// Minimal flow-metered controller fixture: advertises flow_meter
    /// (CAPABLE), reports whether a sensor is wired in (`connected`), and a
    /// fixed live GPM, with no network. Stands in for an OpenSprinkler at the
    /// registry layer so the test stays hermetic; the controller_kind tag still
    /// resolves to opensprinkler_direct from the config entry.
    struct FlowFake {
        id: String,
        reachable: bool,
        connected: bool,
        gpm: Option<f64>,
    }

    #[async_trait]
    impl IrrigationController for FlowFake {
        fn id(&self) -> &str {
            &self.id
        }
        fn supports(&self) -> ControllerCaps {
            ControllerCaps {
                flow_meter: true,
                rain_sensor: false,
                master_valve: false,
                multi_zone_parallel: false,
                history_query: false,
                remote_program_upload: false,
                water_level: true,
                per_zone_stop: true,
                duration_quantum_s: 1,
            }
        }
        async fn run_zone(&self, _slug: &str, _d: u32) -> ControllerResult<RunHandle> {
            unimplemented!()
        }
        async fn stop_zone(&self, _slug: &str) -> ControllerResult<()> {
            Ok(())
        }
        async fn stop_all(&self) -> ControllerResult<()> {
            Ok(())
        }
        async fn status(&self) -> ControllerResult<ControllerStatus> {
            Ok(ControllerStatus {
                observed_epoch: None,
                reachable: self.reachable,
                master_enabled: Some(true),
                water_level_pct: Some(100.0),
                rain_sensor_tripped: Some(false),
                current_program: None,
                zone_states: Vec::new(),
                flow_gpm: self.gpm,
                flow_connected: self.connected,
                firmware: None,
            })
        }
        async fn run_history(&self, _since: i64) -> ControllerResult<Vec<RunRecord>> {
            Ok(Vec::new())
        }
    }

    async fn fresh_store() -> SensorHistoryStore {
        let mut c = Connection::open_in_memory().unwrap();
        runner::run(&mut c).unwrap();
        SensorHistoryStore::new(Arc::new(Mutex::new(c)))
    }

    fn zone(name: &str, soil_sensor_id: Option<&str>) -> ZoneConfig {
        ZoneConfig {
            scheduling_model: None,
            display_name: name.to_string(),
            area_sqft: 1000.0,
            species: GrassSpecies::StAugustine,
            soil_texture: SoilTexture::SandyLoam,
            slope_pct: 0.0,
            sun_exposure: Default::default(),
            sprinkler_type: SprinklerType::Rotor,
            precip_rate_mm_hr: None,
            precip_rate_source: Default::default(),
            root_depth_mm: None,
            mad_pct_override: None,
            controller_id: "opensprinkler".to_string(),
            controller_station: "1".to_string(),
            controller_zone_name: None,
            soil_sensor_id: soil_sensor_id.map(|s| s.to_string()),
            soil_probes: Default::default(),
            soil_aggregation: Default::default(),
            target_min_pct_soil: 30.0,
            saturation_pct_soil: 70.0,
            photo_url: None,
            weekly_budget_in: None,
            sessions_per_week: None,
            rain_credit_cap_in: None,
            max_run_minutes: None,
        }
    }

    fn test_config() -> Config {
        let mut cfg = Config::default();
        cfg.sources.push(SourceEntry {
            id: "ecowitt_gw".to_string(),
            priority: 100,
            enabled: true,
            max_age_s: None,
            source: SourceKind::EcowittGwPoll(EcowittGwPollConfig {
                host: "192.0.2.10".to_string(),
                poll_interval_s: 30,
                soil_calibration: Default::default(),
                username: None,
                password: None,
            }),
        });
        cfg.controllers.push(ControllerEntry {
            id: "opensprinkler".to_string(),
            default: true,
            enabled: true,
            controller: ControllerKind::OpensprinklerDirect(OpenSprinklerDirectConfig {
                host: "192.0.2.11".to_string(),
                port: 80,
                password_md5: "x".to_string(),
                poll_interval_s: 10,
            }),
        });
        // Bind back_yard to soil channel 1; leave front_yard unbound.
        cfg.zones.insert(
            "back_yard".to_string(),
            zone("Back Yard", Some("source:ecowitt_gw:soilmoisture1")),
        );
        cfg.zones
            .insert("front_yard".to_string(), zone("Front Yard", None));
        cfg
    }

    #[tokio::test]
    async fn inventory_unifies_soil_flow_and_resolves_binding() {
        let store = fresh_store().await;
        let now = chrono::Utc::now().timestamp();
        // Two Ecowitt soil channels with battery/temp/EC siblings on ch1.
        for r in [
            Reading {
                epoch: now,
                source_id: "ecowitt_gw".into(),
                key: "soilmoisture1".into(),
                value: 42.0,
            },
            Reading {
                epoch: now,
                source_id: "ecowitt_gw".into(),
                key: "soilmoisture2".into(),
                value: 55.0,
            },
            Reading {
                epoch: now,
                source_id: "ecowitt_gw".into(),
                key: "soilbatt1".into(),
                value: 90.0,
            },
            Reading {
                epoch: now,
                source_id: "ecowitt_gw".into(),
                key: "soiltemp1f".into(),
                value: 71.2,
            },
            Reading {
                epoch: now,
                source_id: "ecowitt_gw".into(),
                key: "soilec1".into(),
                value: 120.0,
            },
            // A non-soil key on the same source must not become a soil entry.
            Reading {
                epoch: now,
                source_id: "ecowitt_gw".into(),
                key: "tempf".into(),
                value: 70.0,
            },
        ] {
            store.insert(r).await.unwrap();
        }

        let registry = ControllerRegistry::new();
        registry.set(vec![(
            Arc::new(FlowFake {
                id: "opensprinkler".into(),
                reachable: true,
                connected: true,
                gpm: Some(8.4),
            }) as Arc<dyn IrrigationController>,
            true,
        )]);

        let inv = build_inventory(store, Some(test_config()), Some(&registry)).await;

        // ----- soil -----
        assert_eq!(inv.soil.len(), 2, "two soil channels, no non-soil keys");
        let ch1 = inv
            .soil
            .iter()
            .find(|s| s.id == "source:ecowitt_gw:soilmoisture1")
            .expect("ch1 present with canonical id");
        assert_eq!(ch1.channel_label, "Channel 1");
        assert_eq!(ch1.source_id, "ecowitt_gw");
        assert_eq!(ch1.source_kind, "ecowitt_gw_poll");
        assert_eq!(ch1.moisture_pct, Some(42.0));
        assert_eq!(ch1.battery_pct, Some(90.0));
        assert_eq!(ch1.temp_f, Some(71.2));
        assert_eq!(ch1.ec, Some(120.0));
        assert!(ch1.age_s >= 0);
        // Binding resolves by id match against ZoneConfig.soil_sensor_id.
        assert_eq!(ch1.bound_zone_slug.as_deref(), Some("back_yard"));
        assert_eq!(ch1.bound_zone_name.as_deref(), Some("Back Yard"));

        let ch2 = inv
            .soil
            .iter()
            .find(|s| s.id == "source:ecowitt_gw:soilmoisture2")
            .expect("ch2 present");
        // ch2 has no siblings and no zone binding.
        assert_eq!(ch2.battery_pct, None);
        assert_eq!(ch2.temp_f, None);
        assert_eq!(ch2.ec, None);
        assert_eq!(ch2.bound_zone_slug, None);
        assert_eq!(ch2.bound_zone_name, None);

        // ----- gateways -----
        assert_eq!(inv.gateways.len(), 1, "one source hosts soil");
        let gw = &inv.gateways[0];
        assert_eq!(gw.source_id, "ecowitt_gw");
        assert_eq!(gw.kind, "ecowitt_gw_poll");
        assert_eq!(gw.soil_count, 2);
        assert!(gw.online, "fresh reading -> online");

        // ----- flow -----
        // A controller that is CAPABLE (supported), has a sensor CONNECTED,
        // and is reading LIVE flow.
        assert_eq!(inv.flow.len(), 1, "one flow-metered controller");
        let f = &inv.flow[0];
        assert_eq!(f.id, "controller:opensprinkler");
        assert_eq!(f.controller_id, "opensprinkler");
        assert_eq!(f.controller_kind, "opensprinkler_direct");
        assert!(f.supported, "OpenSprinkler type supports flow");
        assert!(f.connected, "fixture reports a flow sensor wired in");
        assert_eq!(f.gpm, Some(8.4));
        assert_eq!(f.age_s, Some(0));
    }

    #[tokio::test]
    async fn inventory_leaves_out_a_removed_probe_but_never_a_bound_one() {
        let store = fresh_store().await;
        let now = chrono::Utc::now().timestamp();
        for key in ["soilmoisture1", "soilmoisture2"] {
            store
                .insert(Reading {
                    epoch: now,
                    source_id: "ecowitt_gw".into(),
                    key: key.into(),
                    value: 40.0,
                })
                .await
                .unwrap();
        }
        let mut cfg = test_config();
        // Channel 2 is unbound and removed. Channel 1 is bound to back_yard,
        // so its entry in the list must not hide it.
        cfg.ui.hidden_soil_probes = vec![
            "source:ecowitt_gw:soilmoisture2".into(),
            "source:ecowitt_gw:soilmoisture1".into(),
        ];
        let inv = build_inventory(store, Some(cfg), None).await;
        let ids: Vec<&str> = inv.soil.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["source:ecowitt_gw:soilmoisture1"]);
        assert_eq!(inv.gateways[0].soil_count, 1);
    }

    #[tokio::test]
    async fn inventory_keeps_missing_stale_and_excluded_peers_visible() {
        let store = fresh_store().await;
        let now = chrono::Utc::now().timestamp();
        let mut cfg = test_config();
        let zone = cfg.zones.get_mut("back_yard").unwrap();
        zone.soil_sensor_id = None;
        zone.soil_probes = (1..=4)
            .map(|n| crate::config::SoilProbeConfig {
                sensor_id: format!("source:ecowitt_gw:soilmoisture{n}"),
                excluded_from_decisions: n == 3,
                stale_after_s: 900,
            })
            .collect();
        for (n, epoch) in [(1, now), (2, now - 1000), (3, now)] {
            store
                .insert(Reading {
                    source_id: "ecowitt_gw".into(),
                    key: format!("soilmoisture{n}"),
                    value: 36.0,
                    epoch,
                })
                .await
                .unwrap();
        }
        let inventory = build_inventory(store, Some(cfg), None).await;
        assert_eq!(inventory.soil.len(), 4);
        let find = |n| {
            inventory
                .soil
                .iter()
                .find(|p| p.id == format!("source:ecowitt_gw:soilmoisture{n}"))
                .unwrap()
        };
        assert!(find(1).usable_for_decisions);
        assert!(!find(2).usable_for_decisions);
        assert!(find(3).excluded_from_decisions);
        assert!(!find(3).usable_for_decisions);
        assert!(find(4).moisture_pct.is_none());
        assert!(!find(4).usable_for_decisions);
        assert!(inventory
            .soil
            .iter()
            .all(|p| p.bound_zone_slug.as_deref() == Some("back_yard")));
    }

    #[tokio::test]
    async fn inventory_flow_supported_but_not_connected() {
        // The bug case: a controller that SUPPORTS flow but has no sensor
        // wired in must read supported:true, connected:false, gpm:null, so the
        // UI shows "supported, none connected" instead of a phantom idle meter.
        let store = fresh_store().await;
        let registry = ControllerRegistry::new();
        registry.set(vec![(
            Arc::new(FlowFake {
                id: "opensprinkler".into(),
                reachable: true,
                connected: false,
                gpm: None,
            }) as Arc<dyn IrrigationController>,
            true,
        )]);

        let inv = build_inventory(store, Some(test_config()), Some(&registry)).await;

        assert_eq!(inv.flow.len(), 1, "still listed: the type is capable");
        let f = &inv.flow[0];
        assert!(f.supported, "type supports flow");
        assert!(!f.connected, "no sensor wired -> not connected");
        assert_eq!(f.gpm, None, "no live reading");
        assert_eq!(f.age_s, None, "no reading -> no age");
    }

    const PROBE: &str = "source:ecowitt_gw:soilmoisture1";

    /// A LocalSky with the gateway above, readings of two of its probes and
    /// their batteries, and the routes a page uses.
    async fn with_probes(tag: &str) -> (SensorsState, Router) {
        let dir = std::env::temp_dir().join(format!("localsky-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cfg_store = Arc::new(FileConfigStore::new(dir.join("localsky.toml")));
        let mut cfg = test_config();
        cfg.deployment.location.lat = 51.5;
        cfg.deployment.location.lon = -0.1;
        cfg.zones.get_mut("front_yard").unwrap().controller_station = "2".into();
        cfg_store.save(&cfg).await.unwrap();
        let mut c = Connection::open_in_memory().unwrap();
        runner::run(&mut c).unwrap();
        let state = SensorsState {
            db: Arc::new(Mutex::new(c)).into(),
            inventory: Some(InventoryState {
                cfg_store: cfg_store.clone(),
                controllers: ControllerRegistry::new(),
            }),
            removals: Removals::default(),
        };
        let history = SensorHistoryStore::new(state.db.clone());
        for key in ["soilmoisture1", "soilbatt1", "soilmoisture2", "soilbatt2"] {
            let reading = Reading {
                epoch: chrono::Utc::now().timestamp(),
                source_id: "ecowitt_gw".into(),
                key: key.into(),
                value: 42.0,
            };
            history.insert(reading).await.unwrap();
        }
        let app = Router::new()
            .route("/soil/remove", axum::routing::post(remove_soil))
            .with_state(state.clone())
            .nest(
                "/config",
                crate::api::config::router(crate::api::config::ConfigApiState::store_only(
                    cfg_store,
                )),
            );
        (state, app)
    }

    async fn ask(
        app: &Router,
        path: &str,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let ask = axum::http::Request::post(path)
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let answer = tower::ServiceExt::oneshot(app.clone(), ask).await.unwrap();
        let status = answer.status();
        let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    async fn config_of(state: &SensorsState) -> Config {
        let inv = state.inventory.as_ref().unwrap();
        inv.cfg_store.load().await.unwrap()
    }

    /// The soil channels with readings, by number, and their batteries.
    async fn recorded(state: &SensorsState) -> Vec<String> {
        let history = SensorHistoryStore::new(state.db.clone());
        let mut keys = Vec::new();
        for key in ["soilmoisture1", "soilbatt1", "soilmoisture2", "soilbatt2"] {
            let last = history.last_value("ecowitt_gw".into(), key.into()).await;
            if last.unwrap().is_some() {
                keys.push(key.to_string());
            }
        }
        keys
    }

    async fn time_is_up(state: &SensorsState) {
        let inv = state.inventory.as_ref().unwrap();
        finish_removal(inv, state.db.clone(), PROBE, true).await;
    }

    #[tokio::test]
    async fn a_removed_probe_comes_back_with_its_zone_and_its_readings() {
        let (state, app) = with_probes("probe-undo").await;
        let before = serde_json::to_value(config_of(&state).await).unwrap();
        let remove = serde_json::json!({ "probe_id": PROBE, "also_gateway": true });
        let (status, answer) = ask(&app, "/soil/remove", remove.clone()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["zones_unbound"], 1);
        // No login for the gateway is set.
        assert_eq!(answer["gateway"], "unavailable");
        let cfg = config_of(&state).await;
        assert!(cfg.zones["back_yard"].soil_bindings().is_empty());
        assert_eq!(cfg.ui.hidden_soil_probes, [PROBE]);
        assert_eq!(recorded(&state).await.len(), 4, "nothing is deleted yet");

        let undo = serde_json::json!({ "kind": "probe", "id": PROBE });
        let (status, answer) = ask(&app, "/config/put_back", undo).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        time_is_up(&state).await;
        assert_eq!(recorded(&state).await.len(), 4, "it is in use again");
        let now = serde_json::to_value(config_of(&state).await).unwrap();
        assert_eq!(now, before);

        // Removed once more: only the last removal still waits.
        for _ in 0..2 {
            ask(&app, "/soil/remove", remove.clone()).await;
        }
        assert_eq!(state.removals.lock().unwrap().len(), 1);
        time_is_up(&state).await;
        assert_eq!(recorded(&state).await, ["soilmoisture2", "soilbatt2"]);
        // The gateway still has it, so it stays hidden.
        assert_eq!(config_of(&state).await.ui.hidden_soil_probes, [PROBE]);
    }

    /// The gateway it came from is gone, so nothing can list it again.
    #[tokio::test]
    async fn a_removed_probe_without_its_source_leaves_nothing_behind() {
        let (state, app) = with_probes("probe-no-source").await;
        let remove = serde_json::json!({ "probe_id": PROBE });
        let (_, answer) = ask(&app, "/soil/remove", remove).await;
        assert_eq!(answer["gateway"], "skipped");
        let mut cfg = config_of(&state).await;
        cfg.sources.clear();
        let store = &state.inventory.as_ref().unwrap().cfg_store;
        store.save(&cfg).await.unwrap();
        time_is_up(&state).await;
        assert!(config_of(&state).await.ui.hidden_soil_probes.is_empty());
        assert_eq!(recorded(&state).await, ["soilmoisture2", "soilbatt2"]);
    }

    #[tokio::test]
    async fn inventory_empty_without_handles() {
        // No config, no controllers, no readings -> all-empty, never panics.
        let store = fresh_store().await;
        let inv = build_inventory(store, None, None).await;
        assert!(inv.soil.is_empty());
        assert!(inv.gateways.is_empty());
        assert!(inv.flow.is_empty());
    }

    #[tokio::test]
    async fn inventory_requires_reachable_connected_and_valid_flow_evidence() {
        for (reachable, connected, gpm, expected_connected, expected_gpm) in [
            (false, true, Some(8.4), false, None),
            (true, false, Some(8.4), false, None),
            (true, true, Some(f64::NAN), true, None),
            (true, true, Some(f64::INFINITY), true, None),
            (true, true, Some(-1.0), true, None),
            (true, true, Some(0.0), true, Some(0.0)),
        ] {
            let registry = ControllerRegistry::new();
            registry.set(vec![(
                Arc::new(FlowFake {
                    id: "opensprinkler".into(),
                    reachable,
                    connected,
                    gpm,
                }),
                true,
            )]);
            let inventory =
                build_inventory(fresh_store().await, Some(test_config()), Some(&registry)).await;
            let meter = &inventory.flow[0];
            assert!(meter.supported);
            assert_eq!(meter.connected, expected_connected);
            assert_eq!(meter.gpm, expected_gpm);
            assert_eq!(meter.age_s.is_some(), expected_gpm.is_some());
        }
    }
}
