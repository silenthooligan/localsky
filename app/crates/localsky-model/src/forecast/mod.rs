// What a forecast is: 7 days and 48 hours, the values worked out from them, and
// the catalog of models. Decoupled from the HA `irrigation::ha::Forecast` struct
// because they have different shapes (irrigation cares about ET₀ + skip-check
// inputs; the weather page cares about hour-by-hour conditions + WMO codes for
// iconography). The poller, the store and the archive are in
// `crate::forecast_feed`.

pub mod model_catalog;
pub mod precip;
pub mod snapshot;
pub mod window;

#[cfg(test)]
mod et0_evidence_tests;
