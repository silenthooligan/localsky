//! One request correlation and error envelope at the HTTP boundary.
use crate::api::radar_tiles::RESULT_HEADER;
use crate::auth::middleware::SignedOut;
use crate::failure::{Failure, FailureCode, FailureRecord};
use axum::{
    body::to_bytes,
    extract::{MatchedPath, Request},
    http::{header, HeaderMap, HeaderValue},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use std::sync::atomic::{AtomicU64, Ordering};
use tracing::Instrument;
static SEQUENCE: AtomicU64 = AtomicU64::new(1);

/// Refusals of the kept radar pictures (src/api/radar_tiles.rs) that say all
/// is well: 429 for a tile is the request budget doing its work, dozens of
/// times a minute while a loop fills, and 404 for the status says that this
/// server keeps none. As warnings they would push everything else out of the
/// log lines the diagnostics bundle sends. `/metrics` counts the refused
/// tiles. A 404 marked `off` is a server that keeps no pictures for now: the
/// module logged that once, and a map asks here again every few minutes.
fn is_expected(path: &str, status: u16, headers: &HeaderMap) -> bool {
    match status {
        429 => path.starts_with("/api/v1/radar/tiles/"),
        404 => {
            path == "/api/v1/radar/tiles" || headers.get(RESULT_HEADER).is_some_and(|v| v == "off")
        }
        _ => false,
    }
}

pub async fn envelope(req: Request, next: Next) -> Response {
    if !req.uri().path().starts_with("/api/") {
        return next.run(req).await;
    }
    let request_id = format!(
        "{:x}-{:x}-{:x}",
        chrono::Utc::now().timestamp_millis(),
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let method = req.method().to_string();
    let path = req.uri().path().to_owned();
    // Matched route patterns contain no query strings, credentials or path values.
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "unmatched API route".into());
    let span = tracing::info_span!("api_request", %request_id, %method, %route);
    let mut response = next.run(req).instrument(span).await;
    response.headers_mut().insert(
        "x-localsky-request-id",
        HeaderValue::from_str(&request_id).expect("generated ASCII request ID"),
    );
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let bytes = to_bytes(body, 64 * 1024).await;
    let mut value = match bytes {
        Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or_else(
                || serde_json::json!({"error": String::from_utf8_lossy(&bytes).trim()}),
            ),
        Err(_) => {
            serde_json::json!({"error": "Error response exceeded the 64 KiB diagnostic limit"})
        }
    };
    if value.get("diagnostic").is_none_or(|v| v.is_null()) {
        let mut failure = Failure::new(
            if status.is_server_error() {
                FailureCode::ApiServer
            } else {
                FailureCode::ApiRejected
            },
            "LocalSky HTTP API",
        );
        failure.http_status = Some(status.as_u16());
        value["diagnostic"] =
            serde_json::to_value(FailureRecord::now(failure)).expect("serializable diagnostic");
    }
    value["request"] = serde_json::json!({"id": request_id, "method": method, "route": route});
    if parts.extensions.get::<SignedOut>().is_some() {
        tracing::debug!(%request_id, %method, %route, "API request refused, nobody is signed in");
    } else if !is_expected(&path, status.as_u16(), &parts.headers) {
        tracing::warn!(%request_id, %method, %route, status = status.as_u16(), code = value.pointer("/diagnostic/failure/code").and_then(|v| v.as_str()).unwrap_or("unknown"), "API request failed");
    }
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let (_, body) = Json(value).into_response().into_parts();
    Response::from_parts(parts, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::StatusCode, routing::post, Router};
    use tower::ServiceExt;
    #[tokio::test]
    async fn malformed_request_has_code_route_and_matching_correlation_header() {
        let app = Router::new()
            .route(
                "/api/test",
                post(|Json(_): Json<serde_json::Value>| async { StatusCode::OK }),
            )
            .layer(axum::middleware::from_fn(envelope));
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/test?token=private")
                    .header("content-type", "application/json")
                    .body(Body::from("{"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let id = response.headers()["x-localsky-request-id"]
            .to_str()
            .unwrap()
            .to_owned();
        let value: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(value["request"]["id"], id);
        assert_eq!(value["request"]["route"], "/api/test");
        assert_eq!(value["diagnostic"]["failure"]["code"], "LS_API_REJECTED");
        assert!(!value.to_string().contains("token=private"));
    }
    #[tokio::test]
    async fn boundary_retains_upstream_cause_and_auth_headers() {
        let app = Router::new().route("/api/test", post(|| async {
            (StatusCode::FAILED_DEPENDENCY, [(header::WWW_AUTHENTICATE, "test")], Json(serde_json::json!({"error":"controller rejected credential", "diagnostic": FailureRecord::now(Failure::http(403, None, "controller status"))})))
        })).layer(axum::middleware::from_fn(envelope));
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/test")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FAILED_DEPENDENCY);
        assert_eq!(response.headers()[header::WWW_AUTHENTICATE], "test");
        let value: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
        assert_eq!(value["diagnostic"]["failure"]["http_status"], 403);
        assert_eq!(
            value["diagnostic"]["failure"]["operation"],
            "controller status"
        );
    }

    #[tokio::test]
    async fn a_page_nobody_is_signed_in_to_is_no_warning_and_a_refused_credential_is() {
        use axum::routing::get;
        use tracing_subscriber::prelude::*;
        let app = Router::new()
            .route(
                "/api/signed-out",
                get(|| async {
                    let mut refusal = StatusCode::UNAUTHORIZED.into_response();
                    refusal.extensions_mut().insert(SignedOut);
                    refusal
                }),
            )
            .route("/api/refused", get(|| async { StatusCode::UNAUTHORIZED }))
            .layer(axum::middleware::from_fn(envelope));
        let (layer, ring) = crate::logring::layer();
        let _listening =
            tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));
        // While only one subscriber exists, a test on another thread that
        // reaches this line first settles for all that nobody listens.
        let _second = tracing::dispatcher::Dispatch::new(tracing_subscriber::registry());
        let ask = |path: &'static str| {
            app.clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        };
        let warnings = || {
            let lines = ring.recent(500);
            lines
                .iter()
                .filter(|line| line.contains("API request failed"))
                .count()
        };

        let quiet = ask("/api/signed-out").await.unwrap();
        assert_eq!(quiet.status(), StatusCode::UNAUTHORIZED);
        assert!(quiet.headers().contains_key("x-localsky-request-id"));
        assert_eq!(warnings(), 0);
        assert_eq!(ask("/api/refused").await.unwrap().status(), 401);
        assert_eq!(warnings(), 1);
    }
}
