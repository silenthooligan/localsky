// Watching the runs and writing them down: the run-edge observer that turns
// "the zone stopped reporting running" into a row, and the runs read back from
// a controller's own log. What a run looks like to a reader is in
// `crate::history`.

pub mod ingest;
pub mod read_back;

pub use ingest::IngestState;
