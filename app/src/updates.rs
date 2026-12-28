// Opt-in update check. When [updates].check_enabled is true, a
// background task polls the project's version manifest at
// https://localsky.io/latest.json daily (with jitter) and keeps the
// newest version, in the database too, so a restart the same day asks
// nothing; GET /api/v1/updates serves the comparison. The request
// is a plain GET whose only identifier is the User-Agent (localsky/<ver>),
// so the manifest host sees aggregate version counts but nothing
// per-install rides along. Nothing self-updates: docker pull stays the
// upgrade mechanism. The manifest mirrors the GitHub release shape
// (tag_name + html_url) so the comparison logic is source-agnostic.

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::sync::RwLock;

use crate::metrics::{upstream_cache as count_kept, UpstreamCacheResult};
use crate::persistence::upstream_cache::{now_epoch, UpstreamCacheStore, UPDATE_MANIFEST};
use crate::tasks::{Tasks, STALE_AFTER};

const RELEASES_URL: &str = "https://localsky.io/latest.json";

/// The only identifier that rides along: package + version, deliberately
/// NOT `sources::derived_user_agent` (which carries the per-install
/// instance id) so the manifest host sees aggregate version counts and
/// nothing per-install.
const USER_AGENT: &str = concat!("localsky/", env!("CARGO_PKG_VERSION"));

/// There is one manifest, so one key.
const KEPT_KEY: &str = "latest";

#[derive(Debug, Clone, Serialize, Default)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub release_url: Option<String>,
    pub checked_at_epoch: Option<i64>,
    pub check_enabled: bool,
    pub attempted_at_epoch: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<crate::failure::FailureRecord>,
}

/// The cached comparison, shared by the checker task and the handler.
#[derive(Clone)]
pub struct Updates {
    cache: Arc<RwLock<UpdateStatus>>,
}

impl Default for Updates {
    fn default() -> Self {
        Self::new()
    }
}

impl Updates {
    pub fn new() -> Self {
        Self {
            cache: Arc::new(RwLock::new(UpdateStatus {
                current: env!("CARGO_PKG_VERSION").to_string(),
                ..Default::default()
            })),
        }
    }

    pub async fn status(&self) -> UpdateStatus {
        self.cache.read().await.clone()
    }
}

fn newer(latest: &str, current: &str) -> bool {
    let parse = |s: &str| semver::Version::parse(s.trim_start_matches('v'));
    match (parse(latest), parse(current)) {
        (Ok(l), Ok(c)) => l > c,
        _ => false,
    }
}

async fn fetch_manifest(
    client: &reqwest::Client,
    url: &str,
) -> anyhow::Result<(String, Option<String>)> {
    use crate::failure::Failure;
    let response = client
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| crate::net::source_failure::from_reqwest(&e, "updates fetch manifest"))?;
    if !response.status().is_success() {
        return Err(Failure::http(
            response.status().as_u16(),
            Some(crate::net::source_failure::response_format(&response)),
            "updates fetch manifest",
        )
        .into());
    }
    let value: serde_json::Value = crate::net::safe_fetch::read_json_capped(response)
        .await
        .map_err(|e| crate::net::source_failure::from_safe(&e, "updates decode manifest"))?;
    read_manifest(&value)
}

/// The newest version and its release page, checked. A kept manifest passes
/// the same checks as a fetched one.
fn read_manifest(value: &serde_json::Value) -> anyhow::Result<(String, Option<String>)> {
    use crate::failure::{Failure, FailureCode as Code};
    let tag = value
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| {
            Failure::new(Code::UpdateManifest, "updates validate manifest").with_field("tag_name")
        })?;
    semver::Version::parse(tag.strip_prefix('v').unwrap_or(tag)).map_err(|_| {
        Failure::new(Code::UpdateManifest, "updates validate version").with_field("tag_name")
    })?;
    let release_url = value.get("html_url").and_then(|v| v.as_str());
    if let Some(url) = release_url {
        let parsed = reqwest::Url::parse(url).map_err(|_| {
            Failure::new(Code::UpdateManifest, "updates validate release link")
                .with_field("html_url")
        })?;
        if parsed.scheme() != "https"
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(
                Failure::new(Code::UpdateManifest, "updates validate release link")
                    .with_field("html_url")
                    .into(),
            );
        }
    }
    Ok((tag.to_owned(), release_url.map(str::to_owned)))
}

impl UpdateStatus {
    fn checked(&mut self, at_epoch: i64, (tag, release_url): (String, Option<String>)) {
        self.attempted_at_epoch = Some(at_epoch);
        self.checked_at_epoch = Some(at_epoch);
        self.update_available = newer(&tag, &self.current);
        self.latest = Some(tag);
        self.release_url = release_url;
        self.diagnostic = None;
    }
}

async fn check_at(
    cache: &RwLock<UpdateStatus>,
    kept: Option<&UpstreamCacheStore>,
    client: &reqwest::Client,
    url: &str,
) {
    let result = fetch_manifest(client, url).await;
    let now = now_epoch();
    match result {
        Ok(manifest) => {
            count_kept(UPDATE_MANIFEST.name, UpstreamCacheResult::Fetched);
            if let Some(kept) = kept {
                let body = serde_json::json!({"tag_name": manifest.0, "html_url": manifest.1});
                kept.put(&UPDATE_MANIFEST, KEPT_KEY, now, &body.to_string())
                    .await;
            }
            cache.write().await.checked(now, manifest);
        }
        Err(error) => {
            count_kept(UPDATE_MANIFEST.name, UpstreamCacheResult::Error);
            let mut status = cache.write().await;
            status.attempted_at_epoch = Some(now);
            let failure = crate::diagnostics::from_anyhow(&error, "updates check");
            tracing::warn!(error_code = failure.code.as_str(), error = %failure, "update check failed");
            status.diagnostic = Some(crate::failure::FailureRecord {
                at_epoch: now,
                failure,
            });
        }
    }
}

/// Answer from the manifest kept by an earlier run, compared with the version
/// running now. Returns when it was read, None when a check is due.
async fn use_kept(cache: &RwLock<UpdateStatus>, kept: Option<&UpstreamCacheStore>) -> Option<i64> {
    let row = kept?.get(&UPDATE_MANIFEST, KEPT_KEY, now_epoch()).await?;
    let value: serde_json::Value = serde_json::from_str(&row.body).ok()?;
    let manifest = read_manifest(&value).ok()?;
    count_kept(UPDATE_MANIFEST.name, UpstreamCacheResult::Kept);
    cache.write().await.checked(row.fetched_epoch, manifest);
    Some(row.fetched_epoch)
}

/// Check daily, the first time after `startup_delay`, or a day after the
/// kept answer when an earlier run left one.
async fn run_daily(
    cache: &RwLock<UpdateStatus>,
    kept: Option<&UpstreamCacheStore>,
    client: &reqwest::Client,
    url: &str,
    startup_delay: Duration,
) {
    // PID-seeded jitter, so a fleet doesn't thundering-herd the host.
    let day = UPDATE_MANIFEST.hard_s as u64 + u64::from(std::process::id() % 1800);
    let mut wait = match use_kept(cache, kept).await {
        Some(at) => {
            let age = now_epoch().saturating_sub(at).max(0) as u64;
            Duration::from_secs(day.saturating_sub(age)).max(startup_delay)
        }
        None => startup_delay,
    };
    loop {
        tokio::time::sleep(wait).await;
        check_at(cache, kept, client, url).await;
        wait = Duration::from_secs(day);
    }
}

/// Start the daily check. Only called when `[updates].check_enabled`;
/// the handle answers "check disabled" until then.
pub fn spawn(tasks: &Tasks, updates: &Updates, kept: Option<UpstreamCacheStore>) {
    let own = (updates.cache.clone(), kept);
    tasks.supervise("update_check", STALE_AFTER, own, |beat, own| async move {
        let (cache, kept) = own;
        {
            cache.write().await.check_enabled = true;
        }
        // client_with, not client: the derived identity would leak the
        // instance id to the manifest host (see USER_AGENT).
        let client = crate::net::client_with(Duration::from_secs(15), USER_AGENT);
        let startup_delay = Duration::from_secs(60);
        // Nearly all of it is the wait for the next day.
        let daily = run_daily(&cache, kept.as_ref(), &client, RELEASES_URL, startup_delay);
        beat.while_waiting(daily).await;
    });
}

/// GET /api/v1/updates handler.
pub async fn updates_handler(
    axum::extract::State(updates): axum::extract::State<Updates>,
) -> axum::Json<UpdateStatus> {
    axum::Json(updates.status().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn failed_check_keeps_last_success_and_clears_diagnostic_only_after_recovery() {
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        let updates = Updates::new();
        {
            let mut status = updates.cache.write().await;
            status.latest = Some("v0.9.1".into());
            status.checked_at_epoch = Some(100);
        }
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(502).set_body_string("secret proxy response"))
            .mount(&server)
            .await;
        let client = crate::net::client(std::time::Duration::from_secs(2));
        check_at(&updates.cache, None, &client, &server.uri()).await;
        let failed = updates.status().await;
        assert_eq!(failed.checked_at_epoch, Some(100));
        assert_eq!(failed.latest.as_deref(), Some("v0.9.1"));
        assert_eq!(failed.diagnostic.unwrap().failure.http_status, Some(502));
        server.reset().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"tag_name":"invalid-secret-version"})),
            )
            .mount(&server)
            .await;
        check_at(&updates.cache, None, &client, &server.uri()).await;
        let failed = updates.status().await;
        assert_eq!(
            failed.diagnostic.as_ref().unwrap().failure.code,
            crate::failure::FailureCode::UpdateManifest
        );
        assert_eq!(failed.checked_at_epoch, Some(100));
        assert!(!serde_json::to_string(&failed).unwrap().contains("secret"));
        server.reset().await;
        Mock::given(method("GET")).respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({"tag_name":"v0.9.2","html_url":"https://github.com/silenthooligan/localsky/releases/tag/v0.9.2"})))
            .mount(&server).await;
        check_at(&updates.cache, None, &client, &server.uri()).await;
        let healthy = updates.status().await;
        assert_eq!(healthy.latest.as_deref(), Some("v0.9.2"));
        assert!(healthy.diagnostic.is_none());
        assert_eq!(healthy.checked_at_epoch, healthy.attempted_at_epoch);
    }

    #[tokio::test]
    async fn a_restart_the_same_day_asks_nothing() {
        use crate::persistence::upstream_cache::test_support;
        use wiremock::{matchers::method, Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tag_name": "v9999.0.0",
                "html_url": "https://github.com/silenthooligan/localsky/releases/tag/v9999.0.0"
            })))
            .mount(&server)
            .await;
        let kept = test_support::store();
        let patience = Duration::from_secs(30);
        let client = crate::net::client(patience);
        // Each call is one run of the program, ended once it has an answer. A
        // fetched one is in the table before the status shows it.
        let run = || async {
            let updates = Updates::new();
            let url = server.uri();
            let daily = run_daily(&updates.cache, Some(&kept), &client, &url, Duration::ZERO);
            let mut daily = std::pin::pin!(daily);
            let answered = async {
                while updates.status().await.checked_at_epoch.is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::select! {
                _ = &mut daily => panic!("the check runs for good"),
                done = tokio::time::timeout(patience, answered) => done.expect("an answer"),
            }
            // Room for a request that should not come.
            let more = tokio::time::timeout(Duration::from_millis(100), daily).await;
            assert!(more.is_err(), "the check runs for good");
            (
                updates.status().await,
                server.received_requests().await.unwrap().len(),
            )
        };

        let (first, asked) = run().await;
        assert_eq!(asked, 1);
        let (second, asked) = run().await;
        assert_eq!(asked, 1, "the kept manifest answers");
        assert_eq!(second.latest.as_deref(), Some("v9999.0.0"));
        assert_eq!(second.release_url, first.release_url);
        assert_eq!(second.checked_at_epoch, first.checked_at_epoch);
        assert!(second.update_available);

        test_support::age(&kept, &UPDATE_MANIFEST, 86_400).await;
        let (_, asked) = run().await;
        assert_eq!(asked, 2, "a day later it asks again");
    }

    #[test]
    fn version_comparison() {
        assert!(newer("v0.3.0", "0.2.0"));
        assert!(newer("0.2.1", "0.2.0"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("v0.1.9", "0.2.0"));
        // Prerelease -> release counts as newer.
        assert!(newer("0.2.0", "0.2.0-alpha.1"));
        assert!(!newer("garbage", "0.2.0"));
    }
}
