// "Send test notification" for one shared channel (ntfy or Slack) or for this
// device: the button, the reason beside it while it cannot be used, and the
// result on a line of its own directly below. The words of a failure come from
// the server (api::notifications, push::api); this file decides only where they
// go.

use leptos::prelude::*;

use crate::components::ui::{Button, Icon};
#[cfg(feature = "hydrate")]
use crate::push_client::{bounded, this_device};

/// How the browser holds a stored secret: GET /api/config shows this in its
/// place, and the server puts the stored value back.
pub(crate) const SAVED_SECRET: &str = "***redacted***";

/// A complete http or https address with a host. The server judges again; this
/// is for the field the user just left and for the button's reason.
pub(crate) fn is_web_address(value: &str) -> bool {
    let value = value.trim();
    let Some((scheme, rest)) = value.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
        && !host.is_empty()
        && !host.starts_with(':')
        && !value.contains(char::is_whitespace)
}

/// Whether two base URLs are one address to the ntfy channel, which drops a
/// slash at the end. A saved token belongs to the address it was saved with.
pub(crate) fn same_address(one: &str, other: &str) -> bool {
    one.trim().trim_end_matches('/') == other.trim().trim_end_matches('/')
}

/// The access token a save or a test carries: the typed one, else the saved
/// one as the server gave it (its placeholder), else none. `removing` is true
/// when the user removes the saved one, or has changed the address.
pub(crate) fn token_to_send(typed: &str, saved: Option<String>, removing: bool) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() {
        saved.filter(|_| !removing)
    } else {
        Some(typed.to_string())
    }
}

/// What the result line says about a test.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
enum Answer {
    Sent,
    /// Nothing went wrong: another test of this channel has no answer yet.
    Waiting(String),
    Failed(FailedTest),
}

/// A failed test as the result line shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
struct FailedTest {
    text: String,
    /// The diagnostic code, for a search in the guide or a bug report.
    code: Option<String>,
    /// The fix is in the guide's section on certificate authorities.
    certificate_guide: bool,
}

#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
impl FailedTest {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            code: None,
            certificate_guide: false,
        }
    }
}

/// Read an answer that is not a success.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn unsent(status: u16, body: &str) -> Answer {
    let answer = serde_json::from_str::<serde_json::Value>(body).unwrap_or_default();
    match answer["detail"].as_str() {
        Some(detail) if status == 429 && answer["error"] == "notification_test_running" => {
            Answer::Waiting(detail.to_string())
        }
        _ => Answer::Failed(failed_test(status, body)),
    }
}

/// Read a failure. The test routes word their own failures in
/// `detail`; anything else (signed out, the read-only demo, a proxy's page)
/// reads the way it does on every settings page.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
fn failed_test(status: u16, body: &str) -> FailedTest {
    let answer = serde_json::from_str::<serde_json::Value>(body).unwrap_or_default();
    let failure = &answer["diagnostic"]["failure"];
    match (status, answer["detail"].as_str()) {
        (400 | 404 | 503, Some(detail)) => FailedTest::plain(detail),
        (502, Some(detail)) if answer["error"] == "notification_test_failed" => {
            let code = failure["code"].as_str();
            let reason = failure["tls_reason"].as_str();
            FailedTest {
                text: detail.to_string(),
                code: code.map(|code| match reason {
                    Some(reason) => format!("{code} ({reason})"),
                    None => code.to_string(),
                }),
                certificate_guide: code == Some("LS_CONFIG_EXTRA_CA")
                    || reason == Some("unknown_issuer"),
            }
        }
        _ => FailedTest::plain(crate::components::settings_ui::load_error_message(
            status, body,
        )),
    }
}

#[cfg(feature = "hydrate")]
async fn send_test(route: &str, body: &serde_json::Value) -> Answer {
    use gloo_net::http::Request;
    let response = match Request::post(route).json(body) {
        Ok(request) => request.send().await.ok(),
        Err(_) => None,
    };
    let Some(response) = response else {
        let code = crate::failure::FailureCode::BrowserNetwork.as_str();
        return Answer::Failed(FailedTest {
            text: "Your browser could not reach LocalSky, so nothing was sent. \
                   Check your connection, then try again."
                .to_string(),
            code: Some(code.to_string()),
            certificate_guide: false,
        });
    };
    if response.ok() {
        return Answer::Sent;
    }
    let body = response.text().await.unwrap_or_default();
    unsent(response.status(), &body)
}

/// A disabled button drops the keyboard focus. Give it back once the button
/// works again, unless the user has moved on, and without scrolling.
#[cfg(feature = "hydrate")]
async fn return_focus(id: &str) {
    use wasm_bindgen::JsCast;
    gloo_timers::future::TimeoutFuture::new(0).await;
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let moved_on = document
        .active_element()
        .is_some_and(|active| active.tag_name() != "BODY");
    if moved_on {
        return;
    }
    if let Some(button) = document
        .get_element_by_id(id)
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        let _ = button.focus_with_options(&options);
    }
}

#[component]
pub fn NotificationTest(
    /// The channel as the API names it, "ntfy" or "slack", or "device".
    channel: &'static str,
    /// Where the user looks: "ntfy", "Slack" or this device's notifications.
    app: &'static str,
    /// Why the test cannot run yet; None enables the button.
    #[prop(into)]
    blocked: Signal<Option<&'static str>>,
    /// Bumped with every edit of this channel's fields: a result describes
    /// the values it was sent with, so an edit clears it.
    edits: RwSignal<u32>,
    /// The request body, from the fields as they are now. Without it the test
    /// goes to this device, and the browser names the subscription.
    #[prop(optional)]
    payload: Option<Callback<(), serde_json::Value>>,
) -> impl IntoView {
    let sending = RwSignal::new(false);
    let result = RwSignal::new(None::<Answer>);
    let id = format!("test-notification-{channel}");
    Effect::new(move |_| {
        edits.track();
        result.set(None);
    });

    #[cfg(feature = "hydrate")]
    let button_id = id.clone();
    let send = move |_| {
        // Set before the request starts, so a double click sends once.
        if sending.get_untracked() || blocked.get_untracked().is_some() {
            return;
        }
        sending.set(true);
        result.set(None);
        #[cfg(feature = "hydrate")]
        {
            let body = payload.map(|payload| payload.run(()));
            let sent_with = edits.get_untracked();
            let button_id = button_id.clone();
            leptos::task::spawn_local(async move {
                let answer = match body {
                    Some(body) => send_test("/api/v1/notifications/test", &body).await,
                    None => match bounded(this_device()).await {
                        Ok(Some(device)) => send_test("/api/v1/push/test", &device).await,
                        Ok(None) => Answer::Failed(FailedTest::plain(
                            "This browser is not connected any more, so nothing was sent. \
                             Press Disconnect, then connect this device again.",
                        )),
                        Err(problem) => Answer::Failed(FailedTest::plain(problem)),
                    },
                };
                let _ = sending.try_set(false);
                if edits.try_get_untracked() == Some(sent_with) {
                    let _ = result.try_set(Some(answer));
                }
                return_focus(&button_id).await;
            });
        }
        #[cfg(not(feature = "hydrate"))]
        {
            let _ = payload;
            sending.set(false);
        }
    };

    view! {
        <div class="notify-test">
            <div class="notify-test__row">
                <Button
                    id=id
                    variant="secondary"
                    disabled=Signal::derive(move || sending.get() || blocked.get().is_some())
                    on_click=Callback::new(send)
                >
                    // Both labels share one grid cell, so the button is as
                    // wide as the longer one in either state.
                    <span class="notify-test__labels">
                        <span class="notify-test__label" class:notify-test__label--shown=move || !sending.get()>
                            "Send test notification"
                        </span>
                        <span class="notify-test__label" class:notify-test__label--shown=move || sending.get()>
                            "Sending..."
                        </span>
                    </span>
                </Button>
                <Show when=move || blocked.get().is_some()>
                    <p class="notify-test__reason">{move || blocked.get()}</p>
                </Show>
            </div>
            // Always in the page, so a screen reader announces what appears in it.
            <div role="status">
                {move || result.get().map(|answer| match answer {
                    Answer::Sent => view! {
                        <div class="setup-result setup-result--ok notify-test__result">
                            <Icon name="check" class="notify-test__check"/>
                            <p>{format!("Sent. Look for \"LocalSky test\" in {app}.")}</p>
                        </div>
                    }.into_any(),
                    Answer::Waiting(text) => view! {
                        <p class="notify-test__reason">{text}</p>
                    }.into_any(),
                    Answer::Failed(failed) => view! {
                        <div class="setup-result setup-result--err notify-test__result">
                            <Icon name="alert-triangle"/>
                            <div>
                                <p>{failed.text}</p>
                                {failed.certificate_guide.then(|| view! {
                                    <p>
                                        <a
                                            href=format!(
                                                "{}#your-own-certificate-authority",
                                                crate::docs::doc_url("notifications"),
                                            )
                                            target="_blank"
                                            rel="noopener noreferrer"
                                        >
                                            "How to add your certificate authority"
                                        </a>
                                    </p>
                                })}
                                {failed.code.map(|code| view! { <p class="notify-test__code">{code}</p> })}
                            </div>
                        </div>
                    }.into_any(),
                })}
            </div>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_web_address_has_a_scheme_and_a_host() {
        for good in [
            "https://ntfy.sh",
            " http://10.0.0.5:8080/ ",
            "HTTPS://ntfy.example/base",
        ] {
            assert!(is_web_address(good), "{good}");
        }
        for bad in [
            "",
            "ntfy.sh",
            "https://",
            "https:///topic",
            "http://:80",
            "ftp://ntfy.sh",
            "https://ntfy .sh",
            SAVED_SECRET,
        ] {
            assert!(!is_web_address(bad), "{bad}");
        }
    }

    #[test]
    fn a_typed_token_wins_and_a_removed_one_is_not_sent() {
        let saved = || Some(SAVED_SECRET.to_string());
        assert_eq!(token_to_send("", None, false), None);
        assert_eq!(token_to_send("", saved(), false), saved());
        assert_eq!(token_to_send("", saved(), true), None);
        assert_eq!(
            token_to_send(" new ", saved(), true).as_deref(),
            Some("new")
        );
    }

    #[test]
    fn a_slash_at_the_end_is_not_another_address() {
        assert!(same_address(
            "https://ntfy.example/",
            " https://ntfy.example"
        ));
        assert!(same_address("", ""));
        for other in [
            "",
            "http://ntfy.example",
            "https://ntfy.example:8443",
            "https://ntfy.example/base",
            "https://ntfy.example.test",
        ] {
            assert!(!same_address("https://ntfy.example", other), "{other}");
        }
    }

    #[test]
    fn a_running_test_is_not_a_failure() {
        let running = r#"{"error":"notification_test_running","detail":"On its way."}"#;
        assert_eq!(unsent(429, running), Answer::Waiting("On its way.".into()));
        let proxy = unsent(429, "<html>Too many requests</html>");
        assert!(matches!(proxy, Answer::Failed(_)));
    }

    #[test]
    fn the_placeholder_is_the_one_the_server_restores() {
        assert_eq!(SAVED_SECRET, crate::api::config::SECRET_REDACTED_SENTINEL);
    }

    #[test]
    fn a_failure_keeps_the_servers_words_and_points_to_the_guide_when_it_helps() {
        let untrusted = serde_json::json!({
            "error": "notification_test_failed", "detail": "Not trusted.",
            "diagnostic": { "failure": { "code": "LS_TLS_CERTIFICATE", "tls_reason": "unknown_issuer" } }
        });
        assert_eq!(
            failed_test(502, &untrusted.to_string()),
            FailedTest {
                text: "Not trusted.".into(),
                code: Some("LS_TLS_CERTIFICATE (unknown_issuer)".into()),
                certificate_guide: true,
            }
        );
        let refused = serde_json::json!({
            "error": "notification_test_failed", "detail": "Refused.",
            "diagnostic": { "failure": { "code": "LS_HTTP_401", "http_status": 401 } }
        });
        let refused = failed_test(502, &refused.to_string());
        assert_eq!(refused.code.as_deref(), Some("LS_HTTP_401"));
        assert!(!refused.certificate_guide);
        let demo = failed_test(403, r#"{"error":"demo_read_only"}"#);
        assert!(demo.text.contains("read-only"), "{}", demo.text);
        let unknown = failed_test(
            404,
            r#"{"error":"device_not_connected","detail":"Connect."}"#,
        );
        assert_eq!(unknown, FailedTest::plain("Connect."));
        assert!(failed_test(502, "<html>").text.contains("502"));
    }
}
