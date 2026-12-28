// Slack: one incoming-webhook POST per notification, `{"text": ...}`.

use async_trait::async_trait;

use crate::config::schema::SlackConfig;
use crate::failure::Failure;
use crate::notifications::fanout_headline;
use crate::ports::notification_sink::{NotificationError, NotificationEvent, NotificationSink};

/// The operation every failure of this sink names.
pub const OPERATION: &str = "Slack notification delivery";

pub struct Slack {
    cfg: SlackConfig,
    client: reqwest::Client,
}

impl Slack {
    pub fn new(cfg: SlackConfig) -> Self {
        // Timeout + derived per-install User-Agent; `net::client` cannot
        // fail (it falls back to reqwest defaults), so no unwrap here.
        let client = crate::net::client(std::time::Duration::from_secs(10));
        Self::with_client(cfg, client)
    }

    /// The sink with a client of the caller's: the notification test sends
    /// through one that follows no redirect (`api::notifications`).
    pub fn with_client(cfg: SlackConfig, client: reqwest::Client) -> Self {
        Self { cfg, client }
    }

    /// Post one message. The webhook URL is itself the credential, so the
    /// failure carries the status or the transport evidence and never the URL
    /// or the response body.
    pub async fn send(&self, title: &str, body: &str) -> Result<(), Box<Failure>> {
        let resp = self.post(title, body).await?;
        self.accepted(&resp)
    }

    /// Post one message and return Slack's answer, unjudged.
    pub async fn post(&self, title: &str, body: &str) -> Result<reqwest::Response, Box<Failure>> {
        let payload = serde_json::json!({ "text": format!("*{title}*\n{body}") });
        self.client
            .post(&self.cfg.webhook_url)
            .json(&payload)
            .send()
            .await
            .map_err(|e| Box::new(crate::net::source_failure::from_reqwest(&e, OPERATION)))
    }

    /// Whether Slack's answer means the message was posted.
    pub fn accepted(&self, resp: &reqwest::Response) -> Result<(), Box<Failure>> {
        if resp.status().is_success() {
            Ok(())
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
impl NotificationSink for Slack {
    fn id(&self) -> &str {
        "slack"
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
    async fn failed_delivery_retains_http_status_without_body_or_webhook() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(403).set_body_string("private upstream text"))
            .expect(1)
            .mount(&server)
            .await;
        let sink = Slack::new(SlackConfig {
            webhook_url: format!("{}/services/private-hook", server.uri()),
        });
        let failure = sink.send("Title", "Text").await.unwrap_err();
        assert_eq!(failure.http_status, Some(403));
        assert_eq!(failure.operation, "Slack notification delivery");
        let said = format!("{failure} {}", serde_json::to_string(&failure).unwrap());
        assert!(!said.contains("private"), "{said}");
    }
}
