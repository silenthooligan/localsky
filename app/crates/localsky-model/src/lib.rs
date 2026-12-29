// What the page and the server both compute with: the engine, the settings and
// their check, the forecast and the live reading as shared facts, the history
// of a day, and the words and units they are shown in. Everything here is
// plain data or arithmetic. Nothing opens a file or a socket or knows the web
// framework, so it compiles for the browser too. The `ssr` feature adds what
// only the server asks: the check of the settings and their schema.

pub mod agronomy;
// Config types, catalogs and the validator. What reads and writes the file is
// `config` in the program.
pub mod config;
// The engine is pure arithmetic: no IO, no async, no database, in any of
// its modules. It is shared so the UI can CALL it rather than carry a
// second copy of what it computes.
pub mod engine;
pub mod explain;
pub mod failure;
pub mod forecast;
pub mod gates_catalog;
pub mod history;
pub mod measure;
pub mod model;
pub mod notification_preferences;
mod plan_words;
pub mod radar_catalog;
pub mod reason_render;
// The controller-station shapes. Ungated on purpose: dispatch (runtime),
// the config check (config::validate) and the zone editor all judge the
// same values, and a validator that disagrees with dispatch is worse than
// no validator.
pub mod station_id;
pub mod tempest;
pub mod text;
pub mod units;
pub mod voice;
pub mod weather;
