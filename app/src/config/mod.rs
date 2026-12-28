// Config layer. The single source of truth for /data/localsky.toml.
//
// The types, the catalogs and the check are the shared crate's; here is what
// reads and writes the one file. The store over it, the restore and the setup
// draft are in `crate::config_files`.
pub use localsky_model::config::*;

pub mod env_compat;

// The disk. TOML reads and atomic writes. Server only.
#[cfg(feature = "ssr")]
pub mod durable;
pub mod ledger;
#[cfg(feature = "ssr")]
pub mod loader;
#[cfg(feature = "ssr")]
pub mod migrate;
