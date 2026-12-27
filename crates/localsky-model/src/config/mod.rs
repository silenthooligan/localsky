// Config layer: the shape of /data/localsky.toml, its catalogs and its check.
//
// Everything here is pure data or pure computation. It compiles for the
// browser too, so the settings UI names the same types, reads the same catalogs
// and runs the same validator the engine does, instead of carrying its
// own copy of each and pinning the copies together with a test. A
// validator that disagrees with dispatch is worse than no validator, and
// the same is true of a form placeholder that disagrees with the engine.
// What reads and writes the file is `config` in the program.
pub mod kind_labels;
pub mod put_back;
pub mod region;
pub mod schema;
pub mod soil;

/// The header that names a revision of the settings. Every answer that carries
/// the settings has it. A write that replaces them may name the one it was
/// made from, and is refused when they are at another one by then.
pub const REVISION_HEADER: &str = "x-localsky-config-revision";

// Server-gated for a reason, not by habit. `validate` parses timezones and
// CIDR blocks, which would drag the whole tz database and an IP-parsing
// crate into the browser bundle for a check the server already performs
// on save, and `field_overrides` is asked by it and by the server alone.
#[cfg(feature = "ssr")]
pub mod field_overrides;
#[cfg(feature = "ssr")]
pub mod validate;

pub use schema::*;
