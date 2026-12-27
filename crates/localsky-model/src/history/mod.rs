// What a run and a verdict LOOK like to a reader.
//
// The tables these describe belong to `crate::persistence`; this is the
// shape /api/v1/irrigation/history answers with, and the rollups the
// dashboard draws from it. The observer that writes the rows is in
// `crate::run_history`.

pub mod rollup;
pub mod types;
