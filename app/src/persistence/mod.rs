// SQLite persistence. Phase 4 wires migrations + config snapshots first;
// Phase 4B+ wires the new runs schema, sensor_history, verdict_history,
// and the DB-backed edge detector.
//
//   runner.rs          - hand-rolled migration runner (M0001..)
//   migrations/*.sql   - baked into the binary via include_str!
//   config_snapshots.rs - last 20 config versions for rollback (M0002)
//
//   pool.rs            - the connection that writes, the readers beside it,
//                        and which read takes which
//   bundle.rs          - a backup file: its room, contents and checks
//   update_copy.rs     - the copy from before an update changes the file
//
// Future modules (Phase 4B+):
//   runs.rs            - run history CRUD
//   sensor_history.rs  - generic source/field/value time series
//   verdict_history.rs - daily decision log with inputs_json for replay
//   push_subscriptions.rs - moved from src/push/store.rs
//   edge_detector.rs   - DB-backed zone-edge state (no in-memory loss on restart)

pub mod active_runs;
pub mod backup_record;
pub mod bundle;
pub mod config_snapshots;
pub mod daily_irrigation;
pub mod forecast_archive;
pub mod forecast_observations;
pub mod history_db;
pub mod irrigation_control;
pub mod morning_plan;
pub mod pool;
pub(crate) mod restore_probe;
pub mod runner;
pub mod runs;
pub mod sensor_history;
pub mod soil_decisions;
pub mod tuning_dismissals;
pub mod tuning_report;
pub mod update_copy;
pub mod upstream_cache;
pub mod verdict_history;

pub use active_runs::{ActiveRun, ActiveRunsError, ActiveRunsStore, OwedStop};
pub use config_snapshots::ConfigSnapshotStore;
pub use forecast_observations::{
    Et0LedgerDay, ForecastObservationsError, ForecastObservationsStore, ObservedRainDay,
    ObservedRainWindow,
};
pub use history_db::HistoryDb;
pub use irrigation_control::IrrigationControlStore;
pub use morning_plan::MorningPlanStore;
pub use pool::{copy_for_backup, prepare_writer, Database};
pub use runner::{run as run_migrations, Migration, MigrationError, MIGRATIONS};
pub use runs::{NewRun, RunRow, RunsError, RunsStore};
pub use sensor_history::{Reading, SensorHistoryError, SensorHistoryStore};
pub use tuning_dismissals::{
    DismissalRow, InviteState, TuningDismissalsError, TuningDismissalsStore, INSTALL_SCOPE,
    SNOOZE_DAYS, SOIL_INVITE_FIELD,
};
pub use tuning_report::{TuningReportStateError, TuningReportStateStore};
pub use upstream_cache::UpstreamCacheStore;
pub use verdict_history::{NewVerdict, VerdictHistoryError, VerdictHistoryStore, VerdictRow};

pub mod watering_commands;
