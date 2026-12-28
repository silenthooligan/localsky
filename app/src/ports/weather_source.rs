// WeatherSource port. Every weather data adapter (Tempest UDP, Tempest WS,
// Open-Meteo, Ecowitt LAN, NWS, Blitzortung, etc.) implements this trait.
//
// Adapters own their own polling/listener task and publish into a shared
// SourceBus. The engine merges across sources using per-field priority().
// There is one ingress: a station on the LAN and a cloud API publish the
// same events and the same arbiter ranks them.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::broadcast;

pub use crate::weather::field::WeatherField;

#[derive(Debug, Clone, Default)]
pub struct SourceCaps {
    pub live_current: bool,
    pub hourly_forecast_hours: u32,
    pub daily_forecast_days: u32,
    pub radar_tiles: bool,
    pub et0_native: bool,
    pub fields: HashSet<WeatherField>,
}

#[derive(Debug, Clone)]
pub enum SourceEvent {
    /// A declared model's result, consumed only by the track bridge. It cannot
    /// become the merged forecast or a current observation. Generation rejects
    /// late replies from removed/reconfigured tracks.
    ForecastTrack {
        track_id: String,
        generation: u64,
        result: Result<crate::forecast::snapshot::ForecastSnapshot, Box<crate::failure::Failure>>,
    },
    /// Live observation update. The engine fans this into MergedSnapshot.
    Observation {
        source_id: String,
        fields: Vec<(WeatherField, f64)>,
        at_epoch: i64,
    },
    /// A zone-qualified channel reading that is NOT a global WeatherField:
    /// a per-zone soil-moisture probe. The merge bus is typed by
    /// WeatherField, which cannot disambiguate "the back yard's soil" from
    /// "the front yard's soil" (both would be `RhPct`), so a zone-bound soil
    /// subscription emits this instead. The bus recorder persists it to
    /// sensor_history verbatim under `key`, making it a discoverable soil
    /// channel that a zone binds via `source:<source_id>:<key>` exactly like
    /// a native Ecowitt `soilmoisture<N>` channel. `key` is the canonical
    /// soil-channel key (e.g. `soilmoisture_<zone_slug>`).
    KeyedReading {
        source_id: String,
        key: String,
        value: f64,
        at_epoch: i64,
    },
    /// A full forecast snapshot from a forecast-capable source (Open-Meteo,
    /// NWS, OpenWeather, PirateWeather, Met.no). The `forecast_bridge` merges
    /// these into the shared ForecastStore using per-source priority, so the
    /// user's CHOSEN forecast source drives the forecast instead of a single
    /// hardcoded provider. Carries the whole snapshot (daily + hourly +
    /// past_daily + timezone) the source built from its own API response.
    Forecast {
        source_id: String,
        snapshot: crate::forecast::snapshot::ForecastSnapshot,
        at_epoch: i64,
    },
    /// Reachability change. The engine surfaces this in per-source status badges.
    Reachability { source_id: String, reachable: bool },
    /// Current poll failure, or a successful poll clearing it. Measurement
    /// freshness is independent; this event never refreshes observations.
    Diagnostic {
        source_id: String,
        failure: Option<Box<super::source_error::SourceFailure>>,
        at_epoch: i64,
    },
    /// Lightning strikes a detection network reported: the station's own
    /// detector one at a time, the community network in batches. The
    /// live store keeps the last hour in a ring for the dashboard and the
    /// radar layer; nothing in the engine gates on a strike.
    Strikes {
        source_id: String,
        strikes: Vec<crate::tempest::packets::StrikeEvent>,
    },
    /// Which hardware is talking: the station and hub serials a LAN
    /// station reports in every packet. Published on the first packet and
    /// whenever either changes; the footer shows them and "a station is
    /// present" reads off them.
    Identity {
        source_id: String,
        station_serial: String,
        hub_serial: String,
    },
}

pub type SourceBus = broadcast::Sender<SourceEvent>;

/// Cooperative shutdown for spawned source tasks. Receivers await this and
/// drop their loops; the runtime aborts any task still alive 5s after.
pub type ShutdownSignal = tokio::sync::watch::Receiver<bool>;

#[async_trait]
pub trait WeatherSource: Send + Sync {
    fn id(&self) -> &str;
    fn capabilities(&self) -> SourceCaps;
    /// Per-field merge priority. Higher wins. Sources unable to produce the
    /// field return i32::MIN.
    fn priority(&self, field: WeatherField) -> i32;
    async fn run(self: Arc<Self>, bus: SourceBus, shutdown: ShutdownSignal) -> anyhow::Result<()>;
}
