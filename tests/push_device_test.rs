// POST /push/test on the router the app serves: one message to the device
// that asks, over a real push service's protocol, and nothing to any other. In
// a process of its own because the server's key and its paths come from
// environment variables.
#![cfg(feature = "ssr")]

use std::net::SocketAddr;

use axum::body::{to_bytes, Body};
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use localsky::boot;
use localsky::notification_preferences::PushPreferences;
use localsky::push::dispatcher::generate_vapid_keypair;
use localsky::push::store::{self, StoredSubscription};
use serde_json::{json, Value};
use tower::ServiceExt;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};

const LAN: &str = "10.0.0.50:40000";
/// A public address, so nothing about the caller's network vouches for it.
const PUBLIC: &str = "203.0.113.5:40000";
/// The secret half of every device here, as a browser gives it out.
const DEVICE_SECRET: &str = "MDEyMzQ1Njc4OWFiY2RlZg";

async fn post_from(app: &Router, peer: &str, path: &str, body: &Value) -> (StatusCode, Value) {
    let request = Request::post(path)
        .header(header::CONTENT_TYPE, "application/json")
        .extension(ConnectInfo(peer.parse::<SocketAddr>().unwrap()))
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn a_test_reaches_the_device_that_asks_and_says_what_became_of_it() {
    let dir = std::env::temp_dir().join(format!("localsky-push-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server_key = dir.join("vapid.pem");
    let public_key = generate_vapid_keypair(&server_key).unwrap();
    // The device's half is a point on the same curve.
    let device_key = generate_vapid_keypair(&dir.join("device.pem")).unwrap();
    std::env::set_var("CONFIG_PATH", dir.join("localsky.toml"));
    std::env::set_var("HISTORY_DB_PATH", dir.join("irrigation.db"));
    std::env::set_var("LOCALSKY_PHOTOS_DIR", dir.join("photos"));
    std::env::set_var("LEPTOS_OUTPUT_NAME", "localsky");
    std::env::set_var("VAPID_PRIVATE_KEY_PATH", &server_key);
    std::env::set_var("VAPID_PUBLIC_KEY", &public_key);
    std::env::remove_var("LOCALSKY_DEMO");

    let service = MockServer::start().await;
    let device = |name: &str| {
        json!({
            "endpoint": format!("{}{name}", service.uri()),
            "keys": { "p256dh": device_key, "auth": DEVICE_SECRET },
        })
    };
    let logging = boot::logging::init();
    let storage = boot::storage::open().unwrap();
    for (name, status) in [
        ("/phone", 201),
        ("/tablet", 201),
        ("/gone", 410),
        ("/stale", 403),
    ] {
        Mock::given(path(name))
            .respond_with(ResponseTemplate::new(status))
            .mount(&service)
            .await;
        // Every device is paused before the app starts, so whatever the app
        // has to say of its own does not arrive among the tests.
        let conn = storage.history_conn.clone().unwrap();
        let paused = PushPreferences {
            enabled: false,
            ..Default::default()
        };
        let endpoint = format!("{}{name}", service.uri());
        let subscription = StoredSubscription {
            endpoint: endpoint.clone(),
            p256dh: device_key.clone(),
            auth: DEVICE_SECRET.into(),
            preferences: PushPreferences::default(),
        };
        store::upsert(conn.clone(), subscription).await.unwrap();
        let (key, secret) = (device_key.clone(), DEVICE_SECRET.to_string());
        let kept = store::preferences(conn, endpoint, key, secret, Some(paused)).await;
        assert!(kept.unwrap().is_some(), "{name}");
    }
    let config = boot::config::load(&storage).await.unwrap();
    let stores = boot::stores::build(&storage, &config).await;
    let control = boot::control::start(&storage, &config, &stores).await;
    let sources = boot::sources::start(&storage, &config, &stores).await;
    let app = boot::api::build(&storage, &config, &stores, &control, &sources, logging)
        .unwrap()
        .app;

    let arrived = || async {
        let requests = service.received_requests().await.unwrap();
        requests
            .iter()
            .map(|request| request.url.path().to_string())
            .collect::<Vec<_>>()
    };

    // Both prefixes, and nobody but the device that asks hears of it, also
    // while it is paused.
    for prefix in ["/api", "/api/v1"] {
        let answer = post_from(&app, LAN, &format!("{prefix}/push/test"), &device("/phone")).await;
        assert_eq!(answer, (StatusCode::OK, json!({ "ok": true })), "{prefix}");
    }
    assert_eq!(arrived().await, ["/phone", "/phone"]);

    // The same bar as subscribing: a stranger does not get to send, and the
    // address of a device is not enough without its keys.
    let (status, _) = post_from(&app, PUBLIC, "/api/v1/push/test", &device("/phone")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let mut other = device("/tablet");
    other["keys"]["auth"] = json!("ZmVkY2JhOTg3NjU0MzIxMA");
    let (status, answer) = post_from(&app, LAN, "/api/v1/push/test", &other).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["error"], "device_not_connected");
    assert_eq!(arrived().await.len(), 2);

    // The service does not accept the message: its answer, and what to do.
    let (status, answer) = post_from(&app, LAN, "/api/v1/push/test", &device("/stale")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(answer["error"], "notification_test_failed");
    assert_eq!(answer["diagnostic"]["failure"]["code"], "LS_HTTP_403");
    let detail = answer["detail"].as_str().unwrap();
    assert!(detail.contains("connect this device again"), "{detail}");

    // A browser that has given the subscription up is forgotten, as after any
    // other notification.
    let (status, answer) = post_from(&app, LAN, "/api/v1/push/test", &device("/gone")).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(answer["diagnostic"]["failure"]["http_status"], 410);
    let (status, _) = post_from(&app, LAN, "/api/v1/push/test", &device("/gone")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        arrived().await,
        ["/phone", "/phone", "/stale", "/gone"],
        "one message each, and the tablet none"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
