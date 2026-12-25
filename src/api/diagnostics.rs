// GET /api/v1/diagnostics: the bundle the bug template asks for, in one
// request. Health, info, the last few hundred log lines, the config with
// its secrets redacted, and the current decision trace. The ntfy topic, the
// sign-in allow list and a login or key written into an address go too: the
// settings pages show those, a public issue must not. Everything in it is
// scrubbed against those values, log lines included, so it can be pasted
// into an issue. Privileged like the config surface.
// GET .../summary is the short form for a public issue (diagnostics_summary).

use std::sync::Arc;

use axum::{extract::State, response::Json, routing::get, Router};

use crate::config::FileConfigStore;
use crate::refresher::IrrigationStore;

#[derive(Clone)]
pub struct DiagnosticsState {
    pub cfg_store: Arc<FileConfigStore>,
    pub irrigation_store: Option<Arc<IrrigationStore>>,
    pub health: crate::api::health::HealthState,
    /// The in-memory tail of the log.
    pub logs: crate::logring::Ring,
}

pub fn router(state: DiagnosticsState) -> Router {
    Router::new()
        .route("/", get(diagnostics).head(access))
        .route("/summary", get(summary))
        .with_state(state)
}

/// How many log lines ride in the bundle.
pub const LOG_LINES: usize = 300;

/// Replace every occurrence of a secret value with the redaction sentinel.
pub fn scrub(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for s in secrets {
        if !s.is_empty() {
            out = out.replace(s, crate::api::config::SECRET_REDACTED_SENTINEL);
        }
    }
    out
}

/// Every text in `v`, in place.
fn each_text(v: &mut serde_json::Value, f: &mut impl FnMut(&mut String)) {
    use serde_json::Value;
    match v {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter_mut().for_each(|x| each_text(x, f)),
        Value::Object(o) => o.values_mut().for_each(|x| each_text(x, f)),
        _ => {}
    }
}

/// Where the login of an address ends, for the text after its `://`. A
/// password typed with a bare `/`, `?` or `#` breaks the address, and that
/// is when a report is written: what follows the colon is then no port, and
/// the login runs to the last `@`.
fn login_end(rest: &str) -> Option<usize> {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    authority.rfind('@').or_else(|| {
        let (_, port) = authority.rsplit_once(':')?;
        port.parse::<u16>().is_err().then(|| rest.rfind('@'))?
    })
}

/// `text` with the `user:password` of every address in it replaced, or None
/// when it has none. The replaced parts are added to `found`.
fn without_logins(text: &str, found: &mut Vec<String>) -> Option<String> {
    let mut hide = |rest: &str, end: usize| {
        let login = &rest[..end];
        found.push(login.to_string());
        if let Some((user, password)) = login.split_once(':') {
            found.extend([user.to_string(), password.to_string()]);
        }
    };
    const REDACTED: &str = crate::api::config::SECRET_REDACTED_SENTINEL;
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    if !text.contains("://") {
        // A host typed as `user:password@host`. A plain e-mail address has
        // no colon, and a contact may be a mailto.
        let end = text.rfind('@')?;
        if text.starts_with("mailto:")
            || text.contains(char::is_whitespace)
            || !text[..end].contains(':')
        {
            return None;
        }
        hide(text, end);
        return Some(format!("{REDACTED}{}", &text[end..]));
    }
    while let Some(i) = rest.find("://") {
        let (before, after) = rest.split_at(i + 3);
        out.push_str(before);
        rest = after;
        if let Some(end) = login_end(rest) {
            hide(rest, end);
            out.push_str(REDACTED);
            rest = &rest[end..];
            changed = true;
        }
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// `text` with the query of an address in it, and all that follows, replaced
/// when that query carries a key, or None when it does not. The host and the
/// path stay. The replaced parts are added to `found`.
fn without_key_query(text: &str, found: &mut Vec<String>) -> Option<String> {
    use crate::api::config::{query_carries_secret, SECRET_REDACTED_SENTINEL};
    let start = match text.find("://") {
        Some(i) => i + 3,
        // An address typed without its scheme, or a path alone.
        None if !text.contains(char::is_whitespace) => 0,
        None => return None,
    };
    let query_at = start + text[start..].find('?')? + 1;
    let query = &text[query_at..];
    // `?(` is a filter in a JSON path.
    if query.starts_with('(') || !query_carries_secret(query) {
        return None;
    }
    found.push(query.to_string());
    for pair in query.split('&').filter(|p| query_carries_secret(p)) {
        if let Some((_, value)) = pair.split_once('=') {
            // With the fragment, in case a key was typed with a bare `#`.
            let sent = value.split('#').next().unwrap_or("");
            found.extend([value.to_string(), sent.to_string()]);
        }
    }
    Some(format!("{}{SECRET_REDACTED_SENTINEL}", &text[..query_at]))
}

/// Remove from a configuration what the settings pages may show and a
/// public issue may not: the ntfy topic, which is all a reader needs to
/// follow and send this home's alerts on a public server, the entries of
/// the sign-in allow list (their number stays), and the login and the key in
/// any address. Returns what it removed, for the scrub by value.
///
/// Its own pass, not part of `redact_secrets`: the settings pages read and
/// save through that one.
fn redact_private(config: &mut serde_json::Value) -> Vec<String> {
    let mut found = Vec::new();
    for path in ["/notifications/ntfy/topic", "/auth/proxy_auth_allow"] {
        if let Some(v) = config.pointer_mut(path) {
            each_text(v, &mut |s| {
                // The slashes around a topic are not part of what is sent.
                found.push(s.trim().trim_matches('/').to_string());
                *s = crate::api::config::SECRET_REDACTED_SENTINEL.to_string();
            });
        }
    }
    each_text(config, &mut |s| {
        if let Some(clean) = without_logins(s, &mut found) {
            *s = clean;
        }
        if let Some(clean) = without_key_query(s, &mut found) {
            *s = clean;
        }
    });
    // As short as `secret_values` goes: less would blank half the log.
    found.retain(|s| s.len() >= 4);
    found
}

/// The bundle, as JSON. `log_lines` is injected so the assembly is
/// testable with a known log; the handler passes the ring buffer.
pub async fn build_bundle(
    state: &DiagnosticsState,
    log_lines: Vec<String>,
    auth_required: bool,
) -> serde_json::Value {
    use crate::ports::config_store::ConfigStore;
    // Secrets come from the raw document first, so a config that fails to
    // load (the case a bug report is most likely about) still scrubs, and
    // from the typed config too, whose `${VAR}` references are expanded.
    let mut secrets = Vec::new();
    let mut private = Vec::new();
    let raw_doc: Option<serde_json::Value> = tokio::fs::read_to_string(state.cfg_store.path())
        .await
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .and_then(|t| serde_json::to_value(t).ok());
    if let Some(raw) = raw_doc.as_ref() {
        secrets.extend(crate::api::config::secret_values(raw));
        private.extend(redact_private(&mut raw.clone()));
    }
    let config = match state.cfg_store.load().await {
        Ok(cfg) => {
            let mut v = serde_json::to_value(&cfg).unwrap_or(serde_json::Value::Null);
            secrets.extend(crate::api::config::secret_values(&v));
            private.extend(redact_private(&mut v.clone()));
            // The shared pass first: it judges an address as it was typed.
            crate::api::config::redact_secrets(&mut v);
            redact_private(&mut v);
            v
        }
        Err(e) => {
            let mut v = raw_doc.unwrap_or(serde_json::Value::Null);
            crate::api::config::redact_secrets(&mut v);
            redact_private(&mut v);
            serde_json::json!({ "load_error": e.to_string(), "document": v })
        }
    };
    secrets.sort();
    secrets.dedup();
    // The longest first, so a value inside another leaves no rest behind.
    private.extend(secrets.iter().cloned());
    private.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let health = crate::api::health::health_report(state.health.clone(), true).await;
    let info = crate::api::info::build_info(auth_required).await;
    let snapshot = state.irrigation_store.as_ref().map(|s| s.snapshot());
    let decision_trace = snapshot
        .as_ref()
        .and_then(|s| s.decision_trace.clone())
        .map(|t| serde_json::to_value(t).unwrap_or(serde_json::Value::Null));
    let mut bundle = serde_json::json!({
        "generated_at_epoch": chrono::Utc::now().timestamp(),
        "info": info,
        "health": health,
        "config": config,
        "extra_ca_certs": crate::net::extra_ca::current().report(),
        "decision_trace": decision_trace,
        "logs": log_lines,
    });
    // The texts only, never the names of the fields: a topic can be a plain
    // word such as "irrigation".
    each_text(&mut bundle, &mut |s| *s = scrub(s, &private));
    // Belt and braces: whatever else carried a secret string (a health
    // note, a trace reason) is scrubbed as text too.
    if !secrets.is_empty() {
        let text = scrub(&bundle.to_string(), &secrets);
        bundle = serde_json::from_str(&text).unwrap_or(bundle);
    }
    bundle
}

async fn diagnostics(
    State(state): State<DiagnosticsState>,
    req: axum::http::Request<axum::body::Body>,
) -> Json<serde_json::Value> {
    let auth_required = req
        .extensions()
        .get::<crate::auth::middleware::AuthRequired>()
        .map(|a| a.0)
        .unwrap_or(false);
    Json(build_bundle(&state, state.logs.recent(LOG_LINES), auth_required).await)
}

/// HEAD answers one question: may this caller read diagnostics? The refusal
/// is the access rule's (auth::middleware), so arriving here is the yes, and
/// the feedback sheet can ask without anything being collected.
async fn access() -> axum::http::StatusCode {
    axum::http::StatusCode::NO_CONTENT
}

async fn summary(
    State(state): State<DiagnosticsState>,
    req: axum::http::Request<axum::body::Body>,
) -> Json<crate::api::diagnostics_summary::Summary> {
    let auth_required = req
        .extensions()
        .get::<crate::auth::middleware::AuthRequired>()
        .is_some_and(|a| a.0);
    Json(crate::api::diagnostics_summary::build_summary(&state, auth_required).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The routes as the app serves them: the summary is read from the
    /// saved configuration, and HEAD answers without a body.
    #[tokio::test]
    async fn the_summary_route_reads_the_configuration_and_head_only_answers() {
        use axum::http::{Method, Request, StatusCode};
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("localsky-summary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("localsky.toml");
        std::fs::write(
            &path,
            include_str!("../../tests/fixtures/real_shaped_config.toml"),
        )
        .unwrap();
        let cfg_store = Arc::new(FileConfigStore::new(&path));
        let app = router(DiagnosticsState {
            logs: crate::logring::Ring::new(),
            cfg_store: cfg_store.clone(),
            irrigation_store: None,
            health: crate::api::health::HealthState {
                started_at: std::time::Instant::now(),
                config_store: Some(cfg_store),
                sensor_history: None,
                tempest_store: None,
                forecast_store: None,
                irrigation_store: None,
                source_last_seen: None,
                source_reachable: None,
                active_runs: None,
            },
        });
        let ask = |method: Method, uri: &str| {
            let req = Request::builder().method(method).uri(uri);
            app.clone()
                .oneshot(req.body(axum::body::Body::empty()).unwrap())
        };
        let head = ask(Method::HEAD, "/").await.unwrap();
        assert_eq!(head.status(), StatusCode::NO_CONTENT);
        let resp = ask(Method::GET, "/summary").await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let text = v["text"].as_str().unwrap();
        assert!(text.contains("- Zones: 4\n"), "{text}");
        assert!(
            text.contains("- Controllers: opensprinkler_direct 1\n"),
            "{text}"
        );
        for typed in ["Back Yard", "192.0.2.10", "39.0997", "America/", "Example"] {
            assert!(!text.contains(typed), "{typed} is in:\n{text}");
        }
        assert_eq!(
            v["lines"].as_array().map(Vec::len),
            Some(text.lines().count())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A config full of secrets, a log line that leaked one: the bundle
    /// carries none of them, and says so where each was.
    #[tokio::test]
    async fn the_bundle_contains_no_secret_from_the_redaction_list() {
        let dir = std::env::temp_dir().join(format!("localsky-diag-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("localsky.toml");
        std::fs::write(
            &path,
            r#"
schema_version = 2
[deployment.location]
lat = 29.65
lon = -82.32

[[sources]]
id = "ha_bridge"
kind = "ha_passthrough"
[sources.config]
base_url = "http://10.0.0.10:8123"
bearer_token = "eyJ-bearer-SECRET-token-1234"

[[sources]]
id = "pirate"
kind = "pirate_weather"
[sources.config]
api_key = "pirate-API-KEY-5678"

[notifications.ntfy]
base_url = "https://ntfy.sh"
topic = "yard"
token = "tk_ntfy-SECRET-9012"
"#,
        )
        .unwrap();
        let cfg_store = Arc::new(FileConfigStore::new(&path));
        let state = DiagnosticsState {
            logs: crate::logring::Ring::new(),
            cfg_store: cfg_store.clone(),
            irrigation_store: None,
            health: crate::api::health::HealthState {
                started_at: std::time::Instant::now(),
                config_store: Some(cfg_store),
                sensor_history: None,
                tempest_store: None,
                forecast_store: None,
                irrigation_store: None,
                source_last_seen: None,
                source_reachable: None,
                active_runs: None,
            },
        };
        let logs = vec![
            "2026-09-07T04:00:00Z  INFO localsky: fetch http://10.0.0.10:8123/api/states bearer eyJ-bearer-SECRET-token-1234".to_string(),
            "2026-09-07T04:00:01Z  WARN localsky: key pirate-API-KEY-5678 rejected".to_string(),
        ];
        let bundle = build_bundle(&state, logs, false).await;
        let text = bundle.to_string();
        for secret in [
            "eyJ-bearer-SECRET-token-1234",
            "pirate-API-KEY-5678",
            "tk_ntfy-SECRET-9012",
        ] {
            assert!(!text.contains(secret), "{secret} leaked:\n{text}");
        }
        assert!(text.contains(crate::api::config::SECRET_REDACTED_SENTINEL));
        assert_eq!(bundle["logs"].as_array().map(Vec::len), Some(2));
        assert!(bundle["health"]["status"].is_string());
        assert_eq!(bundle["info"]["service"], "localsky");
        assert!(
            bundle
                .get("extra_ca_certs")
                .is_some_and(serde_json::Value::is_null),
            "present, and null while the variable is unset"
        );
        assert!(
            bundle["config"]["deployment"]["location"]["lat"].is_number(),
            "the config loaded: {}",
            bundle["config"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A config that does not load (here: an unset `${VAR}` reference) is
    /// the one a bug report is about; its secrets are still scrubbed, from
    /// the raw document.
    #[tokio::test]
    async fn a_broken_config_still_scrubs() {
        let dir = std::env::temp_dir().join(format!("localsky-diag-broken-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("localsky.toml");
        std::fs::write(
            &path,
            "schema_version = 2
[[sources]]
id = \"x\"
kind = \"ha_passthrough\"
[sources.config]
base_url = \"${LOCALSKY_DIAG_UNSET_VAR}\"
bearer_token = \"broken-SECRET-4321\"
",
        )
        .unwrap();
        let cfg_store = Arc::new(FileConfigStore::new(&path));
        let state = DiagnosticsState {
            logs: crate::logring::Ring::new(),
            cfg_store: cfg_store.clone(),
            irrigation_store: None,
            health: crate::api::health::HealthState {
                started_at: std::time::Instant::now(),
                config_store: Some(cfg_store),
                sensor_history: None,
                tempest_store: None,
                forecast_store: None,
                irrigation_store: None,
                source_last_seen: None,
                source_reachable: None,
                active_runs: None,
            },
        };
        let bundle =
            build_bundle(&state, vec!["token broken-SECRET-4321 seen".into()], false).await;
        let text = bundle.to_string();
        assert!(!text.contains("broken-SECRET-4321"), "{text}");
        assert!(bundle["config"]["load_error"].is_string());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn state_of(cfg_store: Arc<FileConfigStore>) -> DiagnosticsState {
        DiagnosticsState {
            logs: crate::logring::Ring::new(),
            cfg_store: cfg_store.clone(),
            irrigation_store: None,
            health: crate::api::health::HealthState {
                started_at: std::time::Instant::now(),
                config_store: Some(cfg_store),
                sensor_history: None,
                tempest_store: None,
                forecast_store: None,
                irrigation_store: None,
                source_last_seen: None,
                source_reachable: None,
                active_runs: None,
            },
        }
    }

    /// The file may be attached to a public issue, so what the settings
    /// pages show and a stranger could use is not in it, in a configuration
    /// that loads and in one that does not. The settings still get it all.
    #[tokio::test]
    async fn the_bundle_holds_no_topic_allow_list_or_login_in_an_address() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("localsky-diag-priv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("localsky.toml");
        let text = r#"
schema_version = 2
[deployment.location]
lat = 29.65
lon = -82.32

[auth]
proxy_auth_allow = ["LEAK-one@example.com", "LEAK-two@example.com"]

[[sources]]
id = "ha_bridge"
kind = "ha_passthrough"
[sources.config]
base_url = "http://LEAK-user:LEAK-pass@10.0.0.10:8123/ha?units=us&token=LEAK-query#LEAK-end"
bearer_token = "LEAK-bearer"

[llm]
provider = "auto"
[llm.config]
probe_order = ["http://10.0.0.11:8080", "http://llm:LEAK-probe#1@10.0.0.12:1234/v1", "http://10.0.0.13:1234/v1?api_key=LEAK-list"]

[notifications.ntfy]
base_url = "https://ntfy.sh"
topic = "LEAK-topic"
"#;
        let logs = [
            "WARN localsky: post https://ntfy.sh/LEAK-topic failed for LEAK-one@example.com",
            "WARN localsky: login LEAK-user with LEAK-pass refused",
            "WARN localsky: get /ha?units=us&token=LEAK-query and LEAK-list refused",
        ]
        .map(String::from);
        for loads in [true, false] {
            let broken = text.replace("LEAK-bearer", "${LOCALSKY_DIAG_UNSET_VAR}");
            std::fs::write(&path, if loads { text } else { &broken }).unwrap();
            let cfg_store = Arc::new(FileConfigStore::new(&path));
            let bundle = build_bundle(&state_of(cfg_store.clone()), logs.to_vec(), false).await;
            let shown = bundle.to_string();
            assert!(!shown.contains("LEAK"), "loads: {loads}\n{shown}");
            let config = if loads {
                &bundle["config"]
            } else {
                assert!(bundle["config"]["load_error"].is_string());
                &bundle["config"]["document"]
            };
            assert_eq!(
                config["auth"]["proxy_auth_allow"].as_array().map(Vec::len),
                Some(2),
                "how many there are stays"
            );
            assert_eq!(
                config["sources"][0]["config"]["base_url"],
                "http://***redacted***@10.0.0.10:8123/ha?***redacted***"
            );
            assert_eq!(
                config["llm"]["config"]["probe_order"],
                serde_json::json!([
                    "http://10.0.0.11:8080",
                    "http://***redacted***@10.0.0.12:1234/v1",
                    "http://10.0.0.13:1234/v1?***redacted***"
                ])
            );
            assert_eq!(
                bundle["logs"][0],
                "WARN localsky: post https://ntfy.sh/***redacted*** failed for ***redacted***"
            );
            assert_eq!(
                bundle["logs"][2],
                "WARN localsky: get /ha?units=us&token=***redacted*** and ***redacted*** refused"
            );
            if loads {
                let app = crate::api::config::router(
                    crate::api::config::ConfigApiState::store_only(cfg_store),
                );
                let req = axum::http::Request::get("/").body(axum::body::Body::empty());
                let resp = app.oneshot(req.unwrap()).await.unwrap();
                let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                    .await
                    .unwrap();
                let settings: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(settings["notifications"]["ntfy"]["topic"], "LEAK-topic");
                assert_eq!(
                    settings["sources"][0]["config"]["base_url"],
                    "http://LEAK-user:LEAK-pass@10.0.0.10:8123/ha?units=us&token=LEAK-query#LEAK-end"
                );
                assert_eq!(
                    settings["llm"]["config"]["probe_order"][2],
                    "http://10.0.0.13:1234/v1?api_key=LEAK-list"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_login_of_an_address_is_replaced() {
        for (text, clean) in [
            ("http://u:p@h:80/x", Some("http://***redacted***@h:80/x")),
            ("mqtt://token@h", Some("mqtt://***redacted***@h")),
            ("u:p@h", Some("***redacted***@h")),
            ("http://u:p/q?r#s@h/x", Some("http://***redacted***@h/x")),
            (
                "http://a:b@h, http://c:d@i",
                Some("http://***redacted***@h, http://***redacted***@i"),
            ),
            ("http://10.0.0.5:8123/@home", None),
            ("https://example.com/@home", None),
            ("http://[2001:db8::1]:8123/x", None),
            ("mailto:me@example.com", None),
            ("me@example.com", None),
            ("Back yard", None),
        ] {
            let got = without_logins(text, &mut Vec::new());
            assert_eq!(got.as_deref(), clean, "{text}");
        }
    }

    #[test]
    fn only_a_query_that_carries_a_key_is_replaced() {
        for (text, clean) in [
            ("http://h/x?a=1&key=k#f", Some("http://h/x?***redacted***")),
            ("h:80/x?token=k", Some("h:80/x?***redacted***")),
            ("http://h/x?units=us#f", None),
            ("http://h/token", None),
            ("$.rows[?(@.key==1)].v", None),
            ("Is the token set?", None),
        ] {
            let got = without_key_query(text, &mut Vec::new());
            assert_eq!(got.as_deref(), clean, "{text}");
        }
    }
}
