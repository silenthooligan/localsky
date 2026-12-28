// HTTP API for /api/push (also mounted under /api/v1/push):
//
//   GET  /api/push/vapid-key   -> { public_key: "<base64url>" } or 503
//   POST /api/push/subscribe   -> { ok: true } (idempotent upsert)
//   POST /api/push/unsubscribe -> { ok: true, removed: <n> }
//   GET  /api/push/status      -> delivery readiness, enabled, timezone
//   POST /api/push/preferences/read -> this subscription's choices
//   POST /api/push/preferences -> validated replacement choices
//   POST /api/push/test        -> one message to this subscription, now
//
// Push subscriptions are stored alongside the irrigation history in the
// same SQLite file. If the history db wasn't openable at startup, the
// endpoints respond 503; the rest of the app stays up.
//
// GATING: the state-changing subscribe/unsubscribe POSTs are in
// the PRIVILEGED set (auth::middleware::is_privileged_path), so in the
// shipped Disabled default an anonymous internet caller cannot seed
// subscriptions; an IP-vouched LAN/loopback caller (or an authenticated
// owner) still reaches them. The vapid-key GET stays public (the frontend
// needs it before any subscription exists). The gate runs in the middleware
// layer, not here, mirroring how POST /irrigation/action is gated.

use crate::failure::{Failure, FailureCode, FailureRecord};
use crate::push::dispatcher::{self, SendErr};
use crate::push::store::{self, StoredSubscription};
use axum::{
    extract::State,
    http::StatusCode,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct PushState {
    pub history_conn: Option<Arc<Mutex<Connection>>>,
}

pub fn router(state: PushState) -> Router {
    let test = Router::new()
        .route("/test", post(send_test))
        .with_state(TestState {
            push: state.clone(),
            running: Arc::default(),
        });
    Router::new()
        .route("/vapid-key", get(get_vapid_key))
        .route("/subscribe", post(subscribe))
        .route("/unsubscribe", post(unsubscribe))
        .route("/status", get(status))
        .route("/preferences/read", post(read_preferences))
        .route("/preferences", post(save_preferences))
        .with_state(state)
        .merge(test)
}

async fn get_vapid_key() -> impl IntoResponse {
    let key = crate::push::dispatcher::vapid_public_key();
    match key {
        Some(k) => (StatusCode::OK, Json(json!({ "public_key": k }))),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "vapid not configured" })),
        ),
    }
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "PushDevice"))]
pub(crate) struct SubscribeBody {
    endpoint: String,
    keys: SubscribeKeys,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "PushKeys"))]
struct SubscribeKeys {
    p256dh: String,
    auth: String,
}

async fn subscribe(
    State(state): State<PushState>,
    Json(body): Json<SubscribeBody>,
) -> impl IntoResponse {
    let Some(conn) = state.history_conn else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "history db not configured" })),
        );
    };
    let sub = StoredSubscription {
        endpoint: body.endpoint,
        p256dh: body.keys.p256dh,
        auth: body.keys.auth,
        preferences: Default::default(),
    };
    match store::upsert(conn, sub).await {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

async fn status(State(state): State<PushState>) -> impl IntoResponse {
    Json(json!({
        "ready": state.history_conn.is_some() && crate::push::dispatcher::vapid_public_key().is_some(),
        "enabled": crate::push::dispatcher::sinks_config().web_push_enabled,
        "timezone": crate::timeutil::timezone_label(),
    }))
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "PushDeviceChoices"))]
pub(crate) struct PreferencesBody {
    endpoint: String,
    keys: SubscribeKeys,
    preferences: crate::notification_preferences::PushPreferences,
}

async fn read_preferences(
    State(state): State<PushState>,
    Json(body): Json<SubscribeBody>,
) -> impl IntoResponse {
    preferences_response(state, body, None).await
}

async fn save_preferences(
    State(state): State<PushState>,
    Json(body): Json<PreferencesBody>,
) -> impl IntoResponse {
    if let Err(error) = body.preferences.validate() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": error })),
        );
    }
    preferences_response(
        state,
        SubscribeBody {
            endpoint: body.endpoint,
            keys: body.keys,
        },
        Some(body.preferences),
    )
    .await
}

async fn preferences_response(
    state: PushState,
    body: SubscribeBody,
    update: Option<crate::notification_preferences::PushPreferences>,
) -> (StatusCode, Json<serde_json::Value>) {
    let Some(conn) = state.history_conn else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "Notification storage is unavailable." })),
        );
    };
    match store::preferences(
        conn,
        body.endpoint,
        body.keys.p256dh,
        body.keys.auth,
        update,
    )
    .await
    {
        Ok(Some(prefs)) => (StatusCode::OK, Json(json!({ "preferences": prefs }))),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Reconnect this device to manage its notifications." })),
        ),
        Err(error) => {
            tracing::warn!(%error, "could not read or save push preferences");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "Could not save or load notification choices. Try again." })),
            )
        }
    }
}

/// What the lookup and the push service may each take.
const TEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone)]
struct TestState {
    push: PushState,
    /// Held while a test is on its way, so one runs at a time. Dropped with
    /// the request: a caller that goes away does not keep it busy.
    running: Arc<Mutex<()>>,
}

/// Send this device a message now and say what became of it. The caller
/// proves with the subscription's keys that it is the device: a test reaches
/// the one who asks and nobody else. The answers have the shape of
/// `POST /notifications/test`.
async fn send_test(
    State(state): State<TestState>,
    Json(body): Json<SubscribeBody>,
) -> (StatusCode, Json<serde_json::Value>) {
    let refused = |status, error: &str, detail: &str| {
        (status, Json(json!({ "error": error, "detail": detail })))
    };
    let conn =
        match state.push.history_conn {
            Some(conn) if dispatcher::vapid_public_key().is_some() => conn,
            _ => return refused(
                StatusCode::SERVICE_UNAVAILABLE,
                "web_push_unavailable",
                "This LocalSky has no key for push alerts that it can use. Its log names the file.",
            ),
        };
    if !dispatcher::sinks_config().web_push_enabled {
        return refused(
            StatusCode::SERVICE_UNAVAILABLE,
            "web_push_off",
            "Server delivery is off. Turn on Send push alerts, save, then test again.",
        );
    }
    let sub = StoredSubscription {
        endpoint: body.endpoint,
        p256dh: body.keys.p256dh,
        auth: body.keys.auth,
        preferences: Default::default(),
    };
    let known = store::preferences(
        conn.clone(),
        sub.endpoint.clone(),
        sub.p256dh.clone(),
        sub.auth.clone(),
        None,
    );
    match known.await {
        Ok(Some(_)) => {}
        Ok(None) => return refused(
            StatusCode::NOT_FOUND,
            "device_not_connected",
            "LocalSky does not know this device any more. Press Disconnect, then connect it again.",
        ),
        Err(error) => {
            tracing::warn!(%error, "could not read the device for a test notification");
            return refused(
                StatusCode::SERVICE_UNAVAILABLE,
                "device_not_read",
                "LocalSky could not read its list of devices. Try again.",
            );
        }
    }
    let Ok(_running) = state.running.try_lock() else {
        return refused(
            StatusCode::TOO_MANY_REQUESTS,
            "notification_test_running",
            "A test is already on its way. Wait for its result, then send another.",
        );
    };

    // The rule of the other test: an address no push service has is refused.
    // The client built for it is not used, because the message takes the way
    // of a real notification.
    let reachable = crate::net::build_notification_test_client(&sub.endpoint, TEST_TIMEOUT)
        .await
        .map_err(|error| {
            let failure = crate::net::source_failure::from_safe(&error, dispatcher::OPERATION);
            SendErr::Failed {
                why: failure.to_string(),
                failure: Box::new(failure),
            }
        });
    let sent = match reachable {
        Ok(_) => dispatcher::send_test(&sub, TEST_TIMEOUT).await,
        Err(error) => Err(error),
    };
    let failure = match sent {
        Ok(()) => return (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(gone @ (SendErr::Gone | SendErr::NotFound)) => {
            // As after a real notification: nothing will arrive here again.
            let _ = store::delete_endpoint(conn, sub.endpoint.clone()).await;
            let status = if matches!(gone, SendErr::Gone) {
                410
            } else {
                404
            };
            Failure::http(status, None, dispatcher::OPERATION)
        }
        Err(SendErr::Failed { failure, why }) => {
            tracing::warn!(
                "push: test to {} failed: {why}",
                dispatcher::mask_endpoint(&sub.endpoint)
            );
            *failure
        }
    };
    (
        StatusCode::BAD_GATEWAY,
        Json(json!({
            "error": "notification_test_failed",
            "detail": explain(&sub.endpoint, &failure),
            "diagnostic": FailureRecord::now(failure),
        })),
    )
}

/// What went wrong and what to do, in plain words. Of the endpoint only the
/// host is named: the rest of it is the device's own address.
fn explain(endpoint: &str, failure: &Failure) -> String {
    use FailureCode::*;
    let host = reqwest::Url::parse(endpoint)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| "The push service".to_string());
    let status = failure
        .http_status
        .map(|status| format!(" (HTTP {status})"))
        .unwrap_or_default();
    let again = "Press Disconnect, then connect this device again.";
    match failure.code {
        _ if matches!(failure.http_status, Some(404 | 410)) => {
            format!("{host} no longer delivers to this browser{status}. {again}")
        }
        HttpUnauthorized | HttpForbidden => format!(
            "{host} refused the message{status}. The device was probably connected with an earlier key of this LocalSky. {again}"
        ),
        HttpRateLimited => format!(
            "{host} is limiting messages from this address{status}. Wait a few minutes, then test again."
        ),
        HttpServer => format!(
            "{host} answered with an error of its own{status}. Try again in a few minutes."
        ),
        Dns => format!(
            "LocalSky found no address for {host}, the push service of this browser. Check that the LocalSky host can look up names and reach the internet."
        ),
        Timeout | Connection | TlsCertificate | TlsProtocol => format!(
            "LocalSky could not reach {host}, the push service of this browser. Check that the LocalSky host can reach the internet."
        ),
        BlockedTarget | InvalidUrl | UnsupportedScheme => {
            format!("This device's address is not one of a push service. {again}")
        }
        _ => format!("{host} did not accept the message{status}. {again}"),
    }
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "PushAddress"))]
pub(crate) struct UnsubscribeBody {
    endpoint: String,
}

async fn unsubscribe(
    State(state): State<PushState>,
    Json(body): Json<UnsubscribeBody>,
) -> impl IntoResponse {
    let Some(conn) = state.history_conn else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "error": "history db not configured" })),
        );
    };
    match store::delete_endpoint(conn, body.endpoint).await {
        Ok(n) => (StatusCode::OK, Json(json!({ "ok": true, "removed": n }))),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{to_bytes, Body},
        http::Request,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn preferences_require_matching_device_keys_and_validate_before_save() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut db).unwrap();
        let app = router(PushState {
            history_conn: Some(Arc::new(Mutex::new(db))),
        });
        let body = json!({ "endpoint": "https://push.example/phone", "keys": { "p256dh": "key", "auth": "secret" } });
        let request = |path: &str, value: &serde_json::Value| {
            Request::builder()
                .method("POST")
                .uri(path)
                .header("Content-Type", "application/json")
                .body(Body::from(value.to_string()))
                .unwrap()
        };
        assert_eq!(
            app.clone()
                .oneshot(request("/subscribe", &body))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let mut wrong = body.clone();
        wrong["keys"]["auth"] = json!("wrong");
        assert_eq!(
            app.clone()
                .oneshot(request("/preferences/read", &wrong))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let mut update = body.clone();
        update["preferences"] =
            serde_json::to_value(crate::notification_preferences::PushPreferences::default())
                .unwrap();
        update["preferences"]["daily_outlook"] = json!({ "enabled": true, "time": "00:00" });
        assert_eq!(
            app.clone()
                .oneshot(request("/preferences", &update))
                .await
                .unwrap()
                .status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        update["preferences"]["daily_outlook"]["time"] = json!("09:30");
        assert_eq!(
            app.clone()
                .oneshot(request("/preferences", &update))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.clone()
                .oneshot(request("/subscribe", &body))
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let response = app
            .oneshot(request("/preferences/read", &body))
            .await
            .unwrap();
        let value: serde_json::Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
        assert_eq!(
            value["preferences"]["daily_outlook"],
            update["preferences"]["daily_outlook"]
        );
        assert!(
            value.get("endpoint").is_none(),
            "preferences responses must not list subscriptions"
        );
    }

    #[test]
    fn a_failed_test_names_the_service_and_the_next_step_never_the_devices_address() {
        let endpoint = "https://push.example/send/secret-device-id";
        let told = |failure: &Failure| explain(endpoint, failure);
        let http = |status| told(&Failure::http(status, None, dispatcher::OPERATION));
        let code = |code| told(&Failure::new(code, dispatcher::OPERATION));
        for status in [404, 410, 401, 403, 400, 413] {
            let text = http(status);
            assert!(text.starts_with("push.example "), "{text}");
            assert!(text.contains("connect this device again"), "{text}");
            assert!(text.contains(&format!("HTTP {status}")), "{text}");
        }
        assert!(http(410).contains("no longer delivers"));
        assert!(http(403).contains("earlier key"));
        // Connecting again would not help here.
        for text in [
            http(429),
            http(503),
            code(FailureCode::Dns),
            code(FailureCode::Timeout),
            code(FailureCode::Connection),
        ] {
            assert!(text.contains("push.example"), "{text}");
            assert!(!text.contains("Disconnect"), "{text}");
        }
        for text in [
            http(410),
            http(500),
            code(FailureCode::Dns),
            code(FailureCode::BlockedTarget),
        ] {
            assert!(!text.contains("secret-device-id"), "{text}");
        }
    }
}
