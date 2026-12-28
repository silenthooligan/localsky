// The engine is the shared crate's. The one module that genuinely cannot
// cross to the browser stays here: it embeds the Rhai interpreter for
// operator condition scripts.
pub use localsky_model::engine::*;

#[cfg(feature = "ssr")]
pub mod scripting;
