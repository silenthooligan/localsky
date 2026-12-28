// GET /openapi.json: what this server answers, in the OpenAPI format.
//
// The answer is docs/src/openapi-full.json, compiled in. It is not written by
// hand: `build` makes it from the route table (`routes`) and from the types the
// handlers answer with, and a test fails when the file says something else, with
// the way to refresh it. The parts that build it are compiled for the tests
// only, so the program carries the finished text and nothing more.
// tests/api_description.rs holds the file against a running server.

use axum::http::header::CONTENT_TYPE;
use axum::routing::get;
use axum::Router;

#[cfg(test)]
mod answers;
#[cfg(test)]
mod build;
#[cfg(test)]
mod routes;
#[cfg(test)]
mod words;

pub const DESCRIPTION: &str = include_str!("../../../docs/src/openapi-full.json");

pub fn router() -> Router {
    Router::new().route(
        "/openapi.json",
        get(|| async { ([(CONTENT_TYPE, "application/json")], DESCRIPTION) }),
    )
}
