// The forecast's own poller and what it keeps: the Open-Meteo REST API read
// every 30 minutes, the store that serves the current forecast with a watch
// channel beside it, the extra models side by side, and the archive. What a
// forecast is, and what is worked out from one, is in `crate::forecast`.

pub mod archive;
pub mod open_meteo;
pub mod store;
pub mod tracks;

pub use open_meteo::spawn_forecast_refresher;
pub use store::ForecastStore;
