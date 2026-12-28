// ntfy: one HTTP POST per notification to `<base_url>/<topic>`, the
// title in the Title header, an optional bearer token.

use async_trait::async_trait;

use crate::config::schema::NtfyConfig;
use crate::failure::{Failure, FailureCode};
use crate::notifications::fanout_headline;
use crate::ports::notification_sink::{NotificationError, NotificationEvent, NotificationSink};

/// The operation every failure of this sink names.
pub const OPERATION: &str = "ntfy notification delivery";

pub struct Ntfy {
    cfg: NtfyConfig,
    client: reqwest::Client,
}

impl Ntfy {
    pub fn new(cfg: NtfyConfig) -> Self {
        // Shared outbound client: 10s timeout, derived per-install
        // User-Agent; `net::client` cannot fail (it falls back to reqwest
        // defaults), which is what `unwrap_or_default` used to cover.
        let client = crate::net::client(std::time::Duration::from_secs(10));
        Self::with_client(cfg, client)
    }

    /// The sink with a client of the caller's: the notification test sends
    /// through one that follows no redirect (`api::notifications`).
    pub fn with_client(cfg: NtfyConfig, client: reqwest::Client) -> Self {
        Self { cfg, client }
    }

    /// Where a message of this configuration is posted.
    pub fn address(cfg: &NtfyConfig) -> String {
        format!(
            "{}/{}",
            cfg.base_url.trim_end_matches('/'),
            cfg.topic.trim_matches('/')
        )
    }

    /// Publish one message. The failure carries the status or the transport
    /// evidence, never the token or the response body.
    pub async fn send(&self, title: &str, body: &str) -> Result<(), Box<Failure>> {
        let resp = self.post(title, body).await?;
        self.accepted(&resp)
    }

    /// Post one message and return the server's answer, unjudged.
    pub async fn post(&self, title: &str, body: &str) -> Result<reqwest::Response, Box<Failure>> {
        let mut req = self
            .client
            .post(Self::address(&self.cfg))
            .header("Title", title)
            .body(body.to_string());
        if let Some(t) = self.cfg.auth_token.as_ref().filter(|t| !t.is_empty()) {
            req = req.bearer_auth(t);
        }
        req.send()
            .await
            .map_err(|e| Box::new(crate::net::source_failure::from_reqwest(&e, OPERATION)))
    }

    /// Whether the server's answer means the message was published.
    pub fn accepted(&self, resp: &reqwest::Response) -> Result<(), Box<Failure>> {
        if resp.status().is_success() {
            // A redirect turns the POST into a GET, and the page it ends on
            // answers 200: the message was never published. ntfy itself
            // answers a publish with JSON.
            let same_page = reqwest::Url::parse(&Self::address(&self.cfg)).is_ok_and(|sent| {
                let to = resp.url();
                (sent.scheme(), sent.host(), sent.path()) == (to.scheme(), to.host(), to.path())
            });
            if same_page || crate::net::source_failure::response_format(resp) == "JSON" {
                Ok(())
            } else {
                Err(Box::new(Failure::new(FailureCode::HttpRedirect, OPERATION)))
            }
        } else {
            Err(Box::new(Failure::http(
                resp.status().as_u16(),
                Some(crate::net::source_failure::response_format(resp)),
                OPERATION,
            )))
        }
    }
}

#[async_trait]
impl NotificationSink for Ntfy {
    fn id(&self) -> &str {
        "ntfy"
    }
    fn handles(&self, _event: &NotificationEvent) -> bool {
        true
    }
    async fn emit(&self, event: &NotificationEvent) -> Result<(), NotificationError> {
        let (title, body) = fanout_headline(event);
        self.send(&title, &body)
            .await
            .map_err(NotificationError::Transport)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn failed_delivery_retains_http_status_without_body_or_token() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429).set_body_string("secret upstream text"))
            .expect(1)
            .mount(&server)
            .await;
        let sink = Ntfy::new(NtfyConfig {
            base_url: server.uri(),
            topic: "test".into(),
            auth_token: Some("secret-token".into()),
        });
        let event = NotificationEvent::SourceOffline {
            source_id: "test".into(),
            at_epoch: 100,
        };
        let error = sink.emit(&event).await.unwrap_err();
        let failure = crate::diagnostics::from_error(&error, "notification");
        assert_eq!(failure.http_status, Some(429));
        assert_eq!(failure.operation, "ntfy notification delivery");
        assert!(!failure.to_string().contains("secret"));
    }

    /// An http address that redirects to https loses the message and still
    /// ends on a 200 page; that is a failure, not a delivery.
    #[tokio::test]
    async fn a_redirect_to_a_page_is_not_a_delivery() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(301).insert_header("Location", "/app"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("<html></html>", "text/html"))
            .mount(&server)
            .await;
        let sink = Ntfy::new(NtfyConfig {
            base_url: server.uri(),
            topic: "test".into(),
            auth_token: None,
        });
        let failure = sink.send("Title", "Text").await.unwrap_err();
        assert_eq!(failure.code, FailureCode::HttpRedirect);
    }
}
