// POST /notifications/test on the router the app serves, built by the boot
// phases in main's order. The gate matches a path string and the mount is
// another one, so a change of either alone would open or lose the route while
// the tests of each half still pass. In a process of its own because boot
// reads its paths from environment variables.
#![cfg(feature = "ssr")]

use std::net::SocketAddr;

use axum::body::{to_bytes, Body};
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use localsky::auth::AuthStore;
use localsky::boot;
use tower::ServiceExt;

/// A public address, so nothing about the caller's network vouches for it.
const PUBLIC: &str = "203.0.113.5:40000";

#[tokio::test]
async fn the_mounted_route_is_behind_the_privileged_gate() {
    let dir = std::env::temp_dir().join(format!("localsky-notify-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("CONFIG_PATH", dir.join("localsky.toml"));
    std::env::set_var("HISTORY_DB_PATH", dir.join("irrigation.db"));
    std::env::set_var("LOCALSKY_PHOTOS_DIR", dir.join("photos"));
    std::env::set_var("LEPTOS_OUTPUT_NAME", "localsky");
    std::env::remove_var("LOCALSKY_DEMO");

    let logging = boot::logging::init();
    let storage = boot::storage::open().unwrap();
    let config = boot::config::load(&storage).await.unwrap();
    let stores = boot::stores::build(&storage, &config).await;
    let control = boot::control::start(&storage, &config, &stores).await;
    let sources = boot::sources::start(&storage, &config, &stores).await;
    let app = boot::api::build(&storage, &config, &stores, &control, &sources, logging)
        .unwrap()
        .app;

    let accounts = AuthStore::new(storage.history_conn.clone().expect("a history database"));
    let user = accounts
        .create_user("owner", "example-password")
        .await
        .unwrap();
    let token = accounts.create_api_token(user, "test").await.unwrap();

    // Nothing is configured, so the handler has nothing to send and says so:
    // an answer no other part of the app gives.
    let post = |path: &'static str, token: Option<&str>| {
        let mut request = Request::post(path)
            .header(header::CONTENT_TYPE, "application/json")
            .extension(ConnectInfo(PUBLIC.parse::<SocketAddr>().unwrap()));
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let request = request.body(Body::from(r#"{"channel":"ntfy"}"#)).unwrap();
        let app = app.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            (
                status,
                body["error"].as_str().unwrap_or_default().to_owned(),
            )
        }
    };

    let refused = post("/api/v1/config/preview", None).await;
    assert_eq!(refused, (StatusCode::UNAUTHORIZED, "unauthorized".into()));
    let reached = (StatusCode::BAD_REQUEST, "channel_not_configured".into());
    let mut wrong = Vec::new();
    for path in ["/api/notifications/test", "/api/v1/notifications/test"] {
        let anonymous = post(path, None).await;
        if anonymous != refused {
            wrong.push(format!("{path} without a credential: {anonymous:?}"));
        }
        let owner = post(path, Some(&token)).await;
        if owner != reached {
            wrong.push(format!("{path} with a credential: {owner:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let _ = std::fs::remove_dir_all(&dir);
}
