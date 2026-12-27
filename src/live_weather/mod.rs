// The live weather store: every current-conditions reading the
// dashboard, the engine and the HA entities share, arbitrated per field
// across every source on the bus. What a reading is, and who owns it, is
// in `crate::weather`, which the pages read too.
//
// Every source reaches the store the same way, through the snapshot
// bridge. It was named for the one station that first wrote it, and most
// of its callers still use that name.

pub mod arbitration;
pub mod rain_replay;
pub mod sky;
pub mod store;

pub use store::LiveWeatherStore;

pub type TempestStore = LiveWeatherStore;
