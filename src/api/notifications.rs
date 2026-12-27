// POST /api/v1/notifications/test: send one message through ntfy or Slack
// now, with the values in the form, saved or not, and say what happened.
//
// It uses the same sinks as a real notification. Privileged like a config
// write (auth::middleware::is_privileged_path): the server sends a request
// to an address in the body and says how it ended. So the test follows the
// rule of the app's other probes, not of real deliveries: the client of
// net::build_notification_test_client refuses the addresses no notification
// server has and follows no redirect, and each channel runs one test at a time.
// A test sends a stored token, or a stored login in the address, only to the
// address stored beside it, as every write of the configuration does
// (api::secret_address).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Json, Response},
    routing::post,
    Router,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Mutex;

use crate::api::config::SECRET_REDACTED_SENTINEL;
use crate::api::secret_address;
use crate::config::schema::{Notifications, NtfyConfig, SlackConfig};
use crate::config_files::FileConfigStore;
use crate::failure::{Failure, FailureCode, FailureRecord};
use crate::net::extra_ca::{self, ExtraCa};
use crate::net::safe_fetch::SafeFetchError;
use crate::notifications::sinks::{
    ntfy::{self, Ntfy},
    slack::{self, Slack},
};
use crate::ports::config_store::ConfigStore;

/// What the lookup and the request may each take, as in a real delivery.
const TIMEOUT: Duration = Duration::from_secs(10);
const TITLE: &str = "LocalSky test";
const TEXT: &str =
    "This is a test from LocalSky. Notifications from this channel will arrive here.";

pub fn router(cfg_store: Arc<FileConfigStore>) -> Router {
    Router::new()
        .route("/test", post(post_test))
        .with_state(TestState {
            cfg_store,
            running: Arc::default(),
        })
}

#[derive(Clone)]
struct TestState {
    cfg_store: Arc<FileConfigStore>,
    running: Arc<Running>,
}

/// Held while a test of the channel is on its way. Dropped with the request,
/// so a caller that goes away does not keep the channel busy.
#[derive(Default)]
struct Running {
    ntfy: Mutex<()>,
    slack: Mutex<()>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "NotificationService"))]
#[serde(rename_all = "lowercase")]
enum Channel {
    Ntfy,
    Slack,
}

/// No Debug on purpose: the fields carry a token and a webhook.
#[derive(Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(rename = "NotificationTest"))]
pub(super) struct TestBody {
    /// Where to send it.
    channel: Channel,
    /// The settings to try for ntfy; the saved ones when left out.
    #[serde(default)]
    ntfy: Option<NtfyConfig>,
    /// The settings to try for Slack; the saved ones when left out.
    #[serde(default)]
    slack: Option<SlackConfig>,
}

/// A request that is refused before anything is sent.
#[derive(Debug, PartialEq, Eq)]
struct Refused {
    error: &'static str,
    detail: &'static str,
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": self.error, "detail": self.detail })),
        )
            .into_response()
    }
}

/// One message, ready to send.
enum Message {
    Ntfy(NtfyConfig),
    Slack(SlackConfig),
}

/// A test that did not arrive: the failure, and where the server wanted to
/// send LocalSky instead when it answered with a redirect.
struct Undelivered {
    failure: Box<Failure>,
    redirect: Option<reqwest::Url>,
}

impl From<Box<Failure>> for Undelivered {
    fn from(failure: Box<Failure>) -> Self {
        Self {
            failure,
            redirect: None,
        }
    }
}

impl Message {
    fn address(&self) -> String {
        match self {
            Self::Ntfy(cfg) => Ntfy::address(cfg),
            Self::Slack(cfg) => cfg.webhook_url.trim().to_string(),
        }
    }

    fn operation(&self) -> &'static str {
        match self {
            Self::Ntfy(_) => ntfy::OPERATION,
            Self::Slack(_) => slack::OPERATION,
        }
    }

    async fn send(self, client: reqwest::Client) -> Result<(), Undelivered> {
        let (response, verdict) = match self {
            Self::Ntfy(cfg) => {
                let sink = Ntfy::with_client(cfg, client);
                let response = sink.post(TITLE, TEXT).await?;
                let verdict = sink.accepted(&response);
                (response, verdict)
            }
            Self::Slack(cfg) => {
                let sink = Slack::with_client(cfg, client);
                let response = sink.post(TITLE, TEXT).await?;
                let verdict = sink.accepted(&response);
                (response, verdict)
            }
        };
        verdict.map_err(|failure| Undelivered {
            failure,
            redirect: redirect_target(&response),
        })
    }
}

/// The web address a redirect points to.
fn redirect_target(response: &reqwest::Response) -> Option<reqwest::Url> {
    if !response.status().is_redirection() {
        return None;
    }
    let location = response.headers().get(reqwest::header::LOCATION)?;
    let target = response.url().join(location.to_str().ok()?).ok()?;
    (matches!(target.scheme(), "http" | "https") && target.has_host()).then_some(target)
}

async fn post_test(State(state): State<TestState>, Json(body): Json<TestBody>) -> Response {
    // A config that cannot be read has nothing to restore a secret from; a
    // form that carries every value itself still works.
    let stored = state
        .cfg_store
        .load()
        .await
        .map(|cfg| cfg.notifications)
        .unwrap_or_default();
    let ready = match body.channel {
        Channel::Ntfy => {
            ntfy_config(body.ntfy, &stored).map(|(cfg, target)| (Message::Ntfy(cfg), target))
        }
        Channel::Slack => {
            slack_config(body.slack, &stored).map(|(cfg, target)| (Message::Slack(cfg), target))
        }
    };
    let (message, target) = match ready {
        Ok(ready) => ready,
        Err(refused) => return refused.into_response(),
    };
    let running = match body.channel {
        Channel::Ntfy => &state.running.ntfy,
        Channel::Slack => &state.running.slack,
    };
    let Ok(_running) = running.try_lock() else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "notification_test_running",
                "channel": body.channel,
                "detail": "A test is already on its way. Wait for its result, then send another.",
            })),
        )
            .into_response();
    };
    let address = message.address();
    let result = match crate::net::build_notification_test_client(&address, TIMEOUT).await {
        Ok((client, _)) => message.send(client).await,
        Err(SafeFetchError::BlockedTarget) => {
            return Refused {
                error: "blocked_address",
                detail: "LocalSky does not send a test to this address, because no notification server uses it: it is link-local, unspecified, multicast or broadcast, or a metadata address of Alibaba Cloud, AWS or Google Cloud. Enter your server's usual name or address.",
            }
            .into_response()
        }
        Err(error) => Err(Undelivered {
            failure: Box::new(crate::net::source_failure::from_safe(
                &error,
                message.operation(),
            )),
            redirect: None,
        }),
    };
    match result {
        Ok(()) => Json(json!({ "ok": true, "channel": body.channel })).into_response(),
        Err(Undelivered { failure, redirect }) => {
            let (detail, failure) = match redirect {
                Some(to) => (explain_redirect(&target, &address, &to), *failure),
                None => explain(&target, *failure, extra_ca::current()),
            };
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "error": "notification_test_failed",
                    "channel": body.channel,
                    "detail": detail,
                    "diagnostic": FailureRecord::now(failure),
                })),
            )
                .into_response()
        }
    }
}

/// Where a test goes, as far as a failure may repeat it: the host and port,
/// never the path (a Slack webhook's path is its credential) and never a
/// user name or password in the address.
struct Target {
    channel: Channel,
    authority: String,
    token_sent: bool,
}

/// The host and port of a complete http or https address.
fn authority(address: &str) -> Option<String> {
    let url = reqwest::Url::parse(address.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let port = url.port_or_known_default()?;
    url.host_str().map(|host| format!("{host}:{port}"))
}

fn ntfy_config(
    posted: Option<NtfyConfig>,
    stored: &Notifications,
) -> Result<(NtfyConfig, Target), Refused> {
    let mut cfg = posted.or_else(|| stored.ntfy.clone()).ok_or(Refused {
        error: "channel_not_configured",
        detail: "Enter a base URL and a topic to send a test.",
    })?;
    let Some(authority) = authority(&cfg.base_url) else {
        return Err(Refused {
            error: "invalid_address",
            detail: "The base URL is not a web address. Enter it in full, such as https://ntfy.sh.",
        });
    };
    if cfg.topic.trim().is_empty() {
        return Err(Refused {
            error: "topic_missing",
            detail: "Enter a topic to send a test.",
        });
    }
    let hidden_token = cfg.auth_token.as_deref() == Some(SECRET_REDACTED_SENTINEL);
    if let Some(saved) = &stored.ntfy {
        let mut typed = json!(cfg);
        let moved = secret_address::restore(
            "notifications.ntfy",
            &mut typed,
            &json!(saved),
            &HashMap::new(),
        );
        if !moved.is_empty() {
            return Err(Refused {
                error: "transport_field_mismatch",
                detail: if hidden_token {
                    "The saved access token is only sent to the saved base URL. Type the token again to test this address."
                } else {
                    "The saved user name and password are only sent to the saved base URL. Type them again to test this address."
                },
            });
        }
        cfg = serde_json::from_value(typed).unwrap_or(cfg);
    }
    let token_sent = cfg
        .auth_token
        .as_deref()
        .is_some_and(|t| !t.is_empty() && t != SECRET_REDACTED_SENTINEL);
    if hidden_token && !token_sent {
        return Err(Refused {
            error: "unmatched_redacted_secret",
            detail: "There is no saved access token to use. Type the token, then test again.",
        });
    }
    if secret_address::holds_placeholder(&cfg.base_url) {
        return Err(Refused {
            error: "unmatched_redacted_secret",
            detail: "There is no saved user name and password for this address. Type them, then test again.",
        });
    }
    Ok((
        cfg,
        Target {
            channel: Channel::Ntfy,
            authority,
            token_sent,
        },
    ))
}

/// The webhook URL is address and credential in one, so a redacted one can
/// only mean the stored one: there is no other address it could travel to.
fn slack_config(
    posted: Option<SlackConfig>,
    stored: &Notifications,
) -> Result<(SlackConfig, Target), Refused> {
    let cfg = match posted {
        Some(cfg) if cfg.webhook_url != SECRET_REDACTED_SENTINEL => cfg,
        _ => stored.slack.clone().ok_or(Refused {
            error: "channel_not_configured",
            detail: "Enter a webhook URL to send a test.",
        })?,
    };
    let Some(authority) = authority(&cfg.webhook_url) else {
        return Err(Refused {
            error: "invalid_address",
            detail: "The webhook URL is not a web address. Paste the whole URL from Slack.",
        });
    };
    Ok((
        cfg,
        Target {
            channel: Channel::Slack,
            authority,
            token_sent: false,
        },
    ))
}

/// Where the server sent LocalSky instead, and what to enter. When the target
/// still ends in the topic, the server has moved and the rest of the target is
/// its new base URL. Any other target (a login page, a step back from https to
/// http, another address under the base URL already entered) is named by its
/// server alone. Never a query, a user name, a password or a webhook's path.
fn explain_redirect(target: &Target, sent: &str, to: &reqwest::Url) -> String {
    let at = &target.authority;
    let server = to.origin().ascii_serialization();
    if target.channel == Channel::Slack {
        return format!(
            "{at} sent LocalSky on to {server} instead of accepting the message. Copy the webhook URL from Slack again and paste it here."
        );
    }
    let moved = reqwest::Url::parse(sent).ok().and_then(|sent| {
        let topic = sent.path().rsplit('/').next()?;
        let base_of = |url: &reqwest::Url| {
            let base = url.path().trim_end_matches('/').strip_suffix(topic)?;
            let base = base.strip_suffix('/')?;
            Some(format!("{}{base}", url.origin().ascii_serialization()))
        };
        let base = base_of(to)?;
        let entered = base_of(&sent).as_ref() == Some(&base);
        let downgrade = sent.scheme() == "https" && to.scheme() == "http";
        (!entered && !downgrade && base.len() <= 200).then_some(base)
    });
    match moved {
        Some(base) => format!(
            "{at} sent LocalSky on to another address, and a test does not follow. Enter {base} as the base URL, then test again."
        ),
        None => format!(
            "{at} sent LocalSky on to {server} instead of accepting the message. Check the base URL. If a login page stands in front of ntfy, let LocalSky pass it."
        ),
    }
}

/// What went wrong and what to change, in plain words, with the failure the
/// words describe. A refused certificate arrives as the cause of a failed
/// connection; it is the useful half, so it takes the front.
fn explain(target: &Target, failure: Failure, extra: &ExtraCa) -> (String, Failure) {
    use FailureCode::*;
    let failure = failure
        .causes
        .iter()
        .find(|cause| matches!(cause.code, TlsCertificate | TlsProtocol))
        .cloned()
        .unwrap_or(failure);
    let at = &target.authority;
    let status = failure
        .http_status
        .map(|status| format!(" (HTTP {status})"))
        .unwrap_or_default();
    let ntfy = target.channel == Channel::Ntfy;
    let app = if ntfy { "ntfy" } else { "Slack" };

    let detail = match failure.code {
        TlsCertificate => match failure.tls_reason {
            Some("unknown_issuer") => {
                if let Some((sentence, problem)) = extra.problem() {
                    let mut problem = problem.clone();
                    problem.causes.push(failure);
                    return (
                        format!("The server's certificate is not trusted. {sentence}"),
                        problem,
                    );
                }
                if let Some((path, count)) = extra.loaded() {
                    let plural = if count == 1 { "" } else { "s" };
                    let detail = format!(
                        "The server's certificate is not signed by an authority this LocalSky trusts, although {path} is loaded ({count} certificate{plural}). Check that the file holds the authority that issued the server's certificate, and that the server sends its intermediate certificates."
                    );
                    return (detail, failure);
                }
                format!(
                    "The server's certificate is not signed by an authority this LocalSky trusts. If you run your own authority, mount its root certificate and set {}.",
                    extra_ca::VARIABLE
                )
            }
            Some("expired") => {
                "The server's certificate has expired. Renew it on the server.".into()
            }
            Some("not_valid_yet") => {
                "The server's certificate is not valid yet. Check the date and time on both machines.".into()
            }
            Some("hostname_mismatch") => format!(
                "The server's certificate is for another name than {at}. Use the name in the certificate, or issue one for this name."
            ),
            _ => format!(
                "The server's certificate cannot be used. If it is self-signed, replace it with one issued by your own authority, and name that authority in {}.",
                extra_ca::VARIABLE
            ),
        },
        TlsProtocol => format!(
            "{at} did not complete a secure connection. Check that this port answers https."
        ),
        Dns => format!(
            "LocalSky found no address for {at}. Check the name, and that the LocalSky host can look it up."
        ),
        Timeout | Connection => format!(
            "{at} did not answer. Check the address, and that the LocalSky host can reach it."
        ),
        HttpUnauthorized | HttpForbidden if ntfy && target.token_sent => {
            "ntfy refused the access token. Enter a token that may write to this topic.".into()
        }
        HttpUnauthorized | HttpForbidden if ntfy => {
            "ntfy asks for an access token for this topic. Enter one, then test again.".into()
        }
        HttpNotFound if ntfy => {
            format!("{at} does not accept ntfy messages at this address{status}. Check the base URL and the topic.")
        }
        HttpRedirect if ntfy => format!(
            "{at} sent LocalSky to another page instead of accepting the message. Enter the server's final address, with https if it uses it."
        ),
        HttpRateLimited => {
            format!("{app} is limiting messages from this address{status}. Wait a few minutes, then test again.")
        }
        HttpServer => {
            format!("{app} answered with an error of its own{status}. Try again later, or check the server's log.")
        }
        _ if ntfy => {
            format!("{at} did not accept the message{status}. Check the base URL and the topic.")
        }
        _ => format!(
            "Slack did not accept this webhook{status}. Create a new incoming webhook in Slack and paste its URL here."
        ),
    };
    (detail, failure)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::schema::Config;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use tower::ServiceExt;
    use wiremock::matchers::{any, body_string, header, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const TOKEN: &str = "tk_example-token";

    /// A store that holds one saved ntfy entry, or nothing.
    async fn store(tag: &str, ntfy: Option<NtfyConfig>) -> Arc<FileConfigStore> {
        let dir = std::env::temp_dir().join(format!(
            "localsky-notify-test-{}-{tag}-{:08x}",
            std::process::id(),
            rand::random::<u32>()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Arc::new(FileConfigStore::new(dir.join("localsky.toml")));
        let mut cfg = Config::default();
        cfg.notifications.ntfy = ntfy;
        store.save(&cfg).await.unwrap();
        store
    }

    fn saved(base_url: String) -> Option<NtfyConfig> {
        Some(NtfyConfig {
            base_url,
            topic: "lawn".into(),
            auth_token: Some(TOKEN.into()),
        })
    }

    async fn press(
        store: Arc<FileConfigStore>,
        body: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        press_on(router(store), body).await
    }

    async fn press_on(app: Router, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/test")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    /// Saved values are not needed: the form's are used, and the message is
    /// the one the operator is told to look for.
    #[tokio::test]
    async fn a_test_sends_one_message_with_the_values_in_the_form() {
        let server = MockServer::start().await;
        Mock::given(path("/lawn"))
            .and(header("Title", TITLE))
            .and(header("Authorization", "Bearer typed-token"))
            .and(body_string(TEXT))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let (status, body) = press(
            store("form", None).await,
            json!({ "channel": "ntfy", "ntfy": {
                "base_url": server.uri(), "topic": "lawn", "auth_token": "typed-token" } }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, json!({ "ok": true, "channel": "ntfy" }));
        server.verify().await;
    }

    #[tokio::test]
    async fn a_redacted_token_is_the_stored_one_at_its_own_address() {
        let server = MockServer::start().await;
        Mock::given(header("Authorization", format!("Bearer {TOKEN}").as_str()))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let (status, body) = press(
            store("stored", saved(server.uri())).await,
            json!({ "channel": "ntfy", "ntfy": {
                "base_url": server.uri(), "topic": "lawn",
                "auth_token": SECRET_REDACTED_SENTINEL } }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        server.verify().await;
    }

    /// SECURITY: a changed address with a redacted token is refused, and
    /// nothing at all reaches that address.
    #[tokio::test]
    async fn a_stored_token_never_travels_to_a_changed_address() {
        let elsewhere = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&elsewhere)
            .await;
        // With the reference expanded, the second address names the saved
        // server. The test sends to what is written.
        std::env::set_var("LOCALSKY_TEST_NTFY_PATH", "/x");
        let written = "://ntfy.example${LOCALSKY_TEST_NTFY_PATH}@";
        for address in [elsewhere.uri(), elsewhere.uri().replace("://", written)] {
            let (status, body) = press(
                store("changed", saved("http://ntfy.example".into())).await,
                json!({ "channel": "ntfy", "ntfy": {
                    "base_url": address, "topic": "lawn",
                    "auth_token": SECRET_REDACTED_SENTINEL } }),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{address}");
            assert_eq!(body["error"], "transport_field_mismatch", "{address}");
        }
        elsewhere.verify().await;
    }

    /// The login in a base URL is hidden like the token, and goes out only at
    /// the server it was saved with.
    #[tokio::test]
    async fn a_hidden_login_is_the_stored_one_at_its_own_address() {
        let hidden = |uri: &str| {
            json!({ "channel": "ntfy", "ntfy": {
                "base_url": uri.replace("://", &format!("://{SECRET_REDACTED_SENTINEL}@")),
                "topic": "lawn" } })
        };
        let with_login = |uri: &str| {
            Some(NtfyConfig {
                auth_token: None,
                ..saved(uri.replace("://", "://me:password@")).unwrap()
            })
        };
        let server = MockServer::start().await;
        Mock::given(header("Authorization", "Basic bWU6cGFzc3dvcmQ="))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let (status, body) = press(
            store("login", with_login(&server.uri())).await,
            hidden(&server.uri()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        server.verify().await;

        for (stored, error) in [
            (
                with_login("https://ntfy.example"),
                "transport_field_mismatch",
            ),
            (None, "unmatched_redacted_secret"),
        ] {
            let (status, body) = press(
                store(error, stored).await,
                hidden("https://elsewhere.example"),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(body["error"], error);
        }
    }

    #[tokio::test]
    async fn a_refused_token_answers_502_with_the_diagnostic_and_no_secret() {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(401).set_body_string("private upstream text"))
            .expect(1)
            .mount(&server)
            .await;
        let (status, body) = press(
            store("refused", None).await,
            json!({ "channel": "ntfy", "ntfy": {
                "base_url": server.uri(), "topic": "lawn", "auth_token": TOKEN } }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["error"], "notification_test_failed");
        assert_eq!(body["channel"], "ntfy");
        assert!(body["detail"]
            .as_str()
            .unwrap()
            .starts_with("ntfy refused the access token."));
        let failure = &body["diagnostic"]["failure"];
        assert_eq!(failure["code"], "LS_HTTP_401");
        assert_eq!(failure["http_status"], 401);
        assert_eq!(failure["operation"], "ntfy notification delivery");
        let text = body.to_string();
        assert!(!text.contains(TOKEN) && !text.contains("private"), "{text}");
        server.verify().await;
    }

    #[tokio::test]
    async fn a_refused_slack_webhook_is_explained_without_its_url() {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(404).set_body_string("no_service"))
            .expect(1)
            .mount(&server)
            .await;
        let (status, body) = press(
            store("slack", None).await,
            json!({ "channel": "slack", "slack": {
                "webhook_url": format!("{}/services/T0/B0/hook", server.uri()) } }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["diagnostic"]["failure"]["http_status"], 404);
        let text = body.to_string();
        assert!(
            !text.contains("services") && !text.contains("no_service"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_silent_address_is_named_by_host_and_port() {
        // Bound and closed again, so nothing listens there.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let (status, body) = press(
            store("silent", None).await,
            json!({ "channel": "ntfy", "ntfy": {
                "base_url": format!("http://user:pass@127.0.0.1:{port}"), "topic": "lawn" } }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        let detail = body["detail"].as_str().unwrap();
        assert!(
            detail.starts_with(&format!("127.0.0.1:{port} did not answer.")),
            "{detail}"
        );
        assert!(!body.to_string().contains("pass@"));
    }

    #[tokio::test]
    async fn a_name_that_does_not_resolve_is_named() {
        let (status, body) = press(
            store("unresolved", None).await,
            ntfy_form("http://ntfy.invalid"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(body["diagnostic"]["failure"]["code"], "LS_NET_DNS");
        let detail = body["detail"].as_str().unwrap();
        assert!(detail.contains("ntfy.invalid:80"), "{detail}");
    }

    #[tokio::test]
    async fn an_incomplete_form_is_refused_before_anything_is_sent() {
        let store = store("incomplete", None).await;
        for (body, error) in [
            (json!({ "channel": "ntfy" }), "channel_not_configured"),
            (json!({ "channel": "slack" }), "channel_not_configured"),
            (
                json!({ "channel": "ntfy", "ntfy": { "base_url": "ntfy.sh", "topic": "lawn" } }),
                "invalid_address",
            ),
            (
                json!({ "channel": "ntfy", "ntfy": { "base_url": "https://ntfy.sh", "topic": " " } }),
                "topic_missing",
            ),
            (
                json!({ "channel": "ntfy", "ntfy": { "base_url": "https://ntfy.example",
                    "topic": "lawn", "auth_token": SECRET_REDACTED_SENTINEL } }),
                "unmatched_redacted_secret",
            ),
            (
                json!({ "channel": "slack", "slack": { "webhook_url": "file:///etc/hosts" } }),
                "invalid_address",
            ),
        ] {
            let (status, answer) = press(store.clone(), body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
            assert_eq!(answer["error"], error);
        }
    }

    /// SECURITY: the test follows the rule of the app's other probes. These
    /// addresses are refused before anything is sent. On Linux 0.0.0.0
    /// reaches a server on this host, so the mock proves the silence.
    #[tokio::test]
    async fn a_link_local_or_metadata_address_is_refused_with_nothing_sent() {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;
        let store = store("blocked", None).await;
        for address in [
            format!("http://0.0.0.0:{}", server.address().port()),
            "http://169.254.169.254".into(),
            "http://169.254.10.20:8080".into(),
            "http://[fe80::1]".into(),
            "http://[::ffff:169.254.169.254]".into(),
            "http://[fd00:ec2::254]".into(),
            "http://100.100.100.200".into(),
            "http://224.0.0.1".into(),
        ] {
            for body in [
                json!({ "channel": "ntfy", "ntfy": {
                    "base_url": address, "topic": "lawn", "auth_token": TOKEN } }),
                json!({ "channel": "slack", "slack": {
                    "webhook_url": format!("{address}/services/T0/B0/hook") } }),
            ] {
                let (status, answer) = press(store.clone(), body).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{address}: {answer}");
                assert_eq!(answer["error"], "blocked_address", "{address}");
            }
        }
        server.verify().await;
    }

    fn ntfy_form(base_url: &str) -> serde_json::Value {
        json!({ "channel": "ntfy", "ntfy": {
            "base_url": base_url, "topic": "lawn", "auth_token": TOKEN } })
    }

    async fn redirecting(status: u16, location: &str) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(status).insert_header("Location", location))
            .expect(1)
            .mount(&server)
            .await;
        server
    }

    /// SECURITY: a redirect is reported, not followed. The answer names the
    /// address for the field and nothing else of the target: no topic, no
    /// query, no user name.
    #[tokio::test]
    async fn a_redirect_is_not_followed_and_names_the_address_to_enter() {
        let elsewhere = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&elsewhere)
            .await;
        let base = format!("http://{}/base", elsewhere.address());
        let target = format!(
            "http://someone:private-word@{}/base/lawn?key=private-query",
            elsewhere.address()
        );
        let store = store("redirect", None).await;
        for status in [301, 302, 307, 308] {
            let server = redirecting(status, &target).await;
            let form = ntfy_form(&server.uri());
            let (code, body) = press(store.clone(), form).await;
            assert_eq!(code, StatusCode::BAD_GATEWAY, "{status}: {body}");
            let failure = &body["diagnostic"]["failure"];
            assert_eq!(failure["code"], "LS_HTTP_REDIRECT", "{status}");
            assert_eq!(failure["http_status"], status);
            let detail = body["detail"].as_str().unwrap();
            let advice = format!("{base} as the base URL");
            assert!(detail.contains(&advice), "{detail}");
            assert!(!body.to_string().contains("private"), "{body}");
            server.verify().await;
        }
        elsewhere.verify().await;
    }

    /// From http to https the token used to be dropped on the way, and the
    /// 401 that followed was reported as a refused token.
    #[tokio::test]
    async fn a_token_lost_to_a_redirect_is_not_reported_as_refused() {
        let secure = MockServer::start().await;
        Mock::given(any())
            .respond_with(ResponseTemplate::new(401))
            .mount(&secure)
            .await;
        let store = store("lost-token", None).await;
        for base in [secure.uri(), "https://ntfy.example".to_string()] {
            let server = redirecting(308, &format!("{base}/lawn")).await;
            let (_, body) = press(store.clone(), ntfy_form(&server.uri())).await;
            let detail = body["detail"].as_str().unwrap();
            assert!(!detail.contains("token"), "{detail}");
            assert!(detail.contains(&base), "{detail}");
            let code = &body["diagnostic"]["failure"]["code"];
            assert_eq!(code, "LS_HTTP_REDIRECT");
        }
    }

    /// A slash at the end of the topic, or a query, leaves the base URL as it
    /// was entered: naming it again would send the reader in a circle.
    #[tokio::test]
    async fn a_redirect_under_the_same_base_url_does_not_ask_for_it_again() {
        let store = store("same-base", None).await;
        for (base, location) in [
            ("", "/lawn/"),
            ("/base", "/base/lawn/"),
            ("/base/", "/base/lawn?back=1"),
        ] {
            let server = redirecting(308, location).await;
            let form = ntfy_form(&format!("{}{base}", server.uri()));
            let (code, body) = press(store.clone(), form).await;
            assert_eq!(code, StatusCode::BAD_GATEWAY, "{location}: {body}");
            let detail = body["detail"].as_str().unwrap();
            assert!(!detail.contains("as the base URL"), "{location}: {detail}");
            assert!(detail.contains("Check the base URL."), "{detail}");
            assert_eq!(body["diagnostic"]["failure"]["code"], "LS_HTTP_REDIRECT");
        }
    }

    /// A login page, or a step back from https, is not an address to enter.
    #[tokio::test]
    async fn a_redirect_to_another_page_names_only_its_server() {
        let server = redirecting(302, "https://login.example/start?back=private-path").await;
        let store = store("login", None).await;
        let (_, body) = press(store.clone(), ntfy_form(&server.uri())).await;
        let detail = body["detail"].as_str().unwrap();
        assert!(detail.contains("https://login.example "), "{detail}");
        assert!(!detail.contains("as the base URL"), "{detail}");
        assert!(!body.to_string().contains("private"), "{body}");

        let server = redirecting(307, "https://hooks.example/services/T0/B0/private").await;
        let webhook = format!("{}/services/T0/B0/private", server.uri());
        let form = json!({ "channel": "slack", "slack": { "webhook_url": webhook } });
        let (_, body) = press(store, form).await;
        let detail = body["detail"].as_str().unwrap();
        assert!(detail.contains("https://hooks.example "), "{detail}");
        assert_eq!(body["diagnostic"]["failure"]["code"], "LS_HTTP_REDIRECT");
        assert!(!body.to_string().contains("private"), "{body}");
    }

    /// One test at a time for each channel, whoever asks: a second one gets
    /// 429 and sends nothing, the other channel is free, and the next test
    /// works once the first has its answer.
    #[tokio::test]
    async fn a_second_test_waits_for_the_first() {
        let server = MockServer::start().await;
        Mock::given(path("/lawn"))
            .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(2)))
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(path("/hook"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount(&server)
            .await;
        let app = router(store("busy", None).await);
        let form = ntfy_form(&server.uri());
        let first = tokio::spawn(press_on(app.clone(), form.clone()));
        while server.received_requests().await.unwrap().is_empty() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let (status, body) = press_on(app.clone(), form.clone()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
        assert_eq!(body["error"], "notification_test_running");
        assert_eq!(body["channel"], "ntfy");
        let webhook = format!("{}/hook", server.uri());
        let slack = json!({ "channel": "slack", "slack": { "webhook_url": webhook } });
        assert_eq!(press_on(app.clone(), slack).await.0, StatusCode::OK);
        assert_eq!(first.await.unwrap().0, StatusCode::OK);
        assert_eq!(press_on(app, form).await.0, StatusCode::OK);
        server.verify().await;
    }

    /// The file is loaded and does not cover this server: setting the
    /// variable is not the fix.
    #[test]
    fn an_untrusted_certificate_with_a_loaded_file_names_the_file() {
        let target = Target {
            channel: Channel::Ntfy,
            authority: "ntfy.example:443".into(),
            token_sent: false,
        };
        let mut tls = Failure::new(FailureCode::TlsCertificate, "ntfy notification delivery");
        tls.tls_reason = Some("unknown_issuer");
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tls/private-ca.crt");
        let file = file.to_str().unwrap();
        let (detail, failure) = explain(&target, tls, &ExtraCa::load(file));
        assert!(detail.contains(file), "{detail}");
        assert!(detail.contains("1 certificate)"), "{detail}");
        assert!(detail.contains("intermediate certificates"), "{detail}");
        assert!(!detail.contains(extra_ca::VARIABLE), "{detail}");
        assert_eq!(failure.code, FailureCode::TlsCertificate);
        assert_eq!(failure.tls_reason, Some("unknown_issuer"));
    }

    /// An untrusted certificate names the variable; when the variable is set
    /// but its file is unusable, the sentence names that file instead.
    #[test]
    fn an_untrusted_certificate_names_what_to_change() {
        let target = Target {
            channel: Channel::Ntfy,
            authority: "ntfy.example:443".into(),
            token_sent: false,
        };
        let refused = || {
            let mut tls = Failure::new(FailureCode::TlsCertificate, "ntfy notification delivery");
            tls.tls_reason = Some("unknown_issuer");
            let mut failure = Failure::new(FailureCode::Connection, "ntfy notification delivery");
            failure.causes.push(tls);
            failure
        };
        let (detail, failure) = explain(&target, refused(), &ExtraCa::default());
        assert!(detail.starts_with(
            "The server's certificate is not signed by an authority this LocalSky trusts."
        ));
        assert!(detail.contains("LOCALSKY_EXTRA_CA_CERTS"));
        assert_eq!(failure.code, FailureCode::TlsCertificate);
        assert_eq!(failure.tls_reason, Some("unknown_issuer"));

        let extra = ExtraCa::load("/no/such/root.crt");
        let (detail, failure) = explain(&target, refused(), &extra);
        assert!(detail.contains("/no/such/root.crt"), "{detail}");
        assert_eq!(failure.code, FailureCode::ExtraCaCerts);
        assert_eq!(failure.causes[0].tls_reason, Some("unknown_issuer"));
    }
}
