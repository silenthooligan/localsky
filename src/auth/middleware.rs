// The request gate. Layered over the entire router (Leptos pages, /api,
// /api/v1, static assets via the fallback) when auth is wired in main.
//
// Exemption table (the load-bearing part):
//   - /pkg/* and /sw.js: ALWAYS public. Leptos HydrationScripts emits
//     crossorigin script/link tags, so browsers fetch these without
//     credentials; gating them kills hydration. Compiled assets only.
//   - Static asset files at the site root (favicon, brand mark, PWA
//     manifest) and the ones under /icons, /fonts and /vendor: public.
//     Browsers fetch manifests without credentials, and the sign-in page
//     needs its typefaces. User photos under /site/photos stay protected.
//   - /api/v1/info + /api/info: public. The HACS probe + pairing
//     precheck; carries auth_required so clients know to ask for a token.
//   - /api/*/auth/status|login|setup: public (setup only honored while
//     zero users exist; enforced in the handler). NOTE the token-admin
//     routes (POST /auth/tokens, DELETE /auth/tokens/{id}) are the
//     opposite: ALWAYS authenticated-owner-only, even in Disabled mode
//     and never via a trusted-network match (LS-API-06).
//   - /login page: public (it hosts the form).
//   - /ingest/*: public. Ecowitt consoles + webhook hardware cannot
//     authenticate; per-source path secrets remain the mitigation.
//   - /api/health + /api/v1/health: middleware lets them through but
//     marks the request, and the handler trims to a liveness-only body
//     for anonymous callers (Docker healthchecks keep working).
//   - /setup pages + wizard APIs: public until the first user exists,
//     so docker run -> browser -> wizard works; locked after.
//
// Acceptance order: Authorization Bearer (lsk_ API tokens) -> session
// cookie -> ?access_token=lsk_... but only on paths ending in /stream
// (EventSource cannot set headers).
//
// Unauthenticated outcomes: HTML GETs 302 to /login; API calls get 401
// JSON with WWW-Authenticate: Bearer.

use std::net::IpAddr;
use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderValue, Method, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
};
use tokio::sync::Mutex;

use crate::config::schema::AuthMode;
use crate::config_files::FileConfigStore;
use crate::ports::config_store::ConfigStore;
use crate::tasks::{Tasks, STALE_AFTER};

use super::AuthStore;

/// Whether auth is currently required (request extension on every
/// request). /api/v1/info reports it so integration clients know to
/// prompt for a token; the health handler uses it for body trimming.
#[derive(Clone, Copy, Debug)]
pub struct AuthRequired(pub bool);

/// Response extension on a 401 that only means nobody is signed in: a read
/// with no credential, or with a session that has ended. A page left open past
/// its session asks for these, so the log does not call them failures
/// (`api::error_boundary`). A refused API token, a refused write and a failed
/// sign-in never carry it.
#[derive(Clone, Copy, Debug)]
pub struct SignedOut;

/// Identity attached to authenticated requests (request extension).
/// Handlers that care (health trimming, token CRUD) read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestIdentity {
    /// Auth disabled or path exempt: nobody asked.
    Anonymous,
    /// A valid session or API token for this user id.
    User(i64),
    /// Allowed through by a trusted_networks CIDR match.
    TrustedNetwork,
}

/// Hot policy snapshot. Rebuilt by a small refresh task whenever the
/// config file changes (10s cadence), so PUT /api/config flips take
/// effect without a restart.
#[derive(Clone, Debug, Default)]
pub struct AuthPolicy {
    pub required: bool,
    pub session_ttl_days: u32,
    pub trusted: Vec<ipnet::IpNet>,
    /// Reverse proxies whose X-Forwarded-For is believed (see client_ip).
    pub trusted_proxies: Vec<ipnet::IpNet>,
    /// Extra Origins allowed to make state-changing calls cross-origin.
    pub trusted_origins: Vec<String>,
    /// Identity header an authenticating reverse proxy stamps (e.g.
    /// oauth2-proxy's X-Auth-Request-Email). Consulted ONLY when the socket
    /// peer is inside trusted_proxies; see proxy_identity_vouched.
    pub proxy_auth_header: Option<String>,
    /// Allowed values for proxy_auth_header (case-insensitive). Empty =
    /// any non-empty value from a trusted proxy.
    pub proxy_auth_allow: Vec<String>,
}

pub struct AuthRuntime {
    pub store: AuthStore,
    /// Supervisor capability is process-local, never inferred from a request.
    supervised: bool,
    pub policy: arc_swap::ArcSwap<AuthPolicy>,
    /// users-exist flag, cached; refreshed alongside policy + flipped
    /// true immediately by the setup handler.
    pub setup_complete: std::sync::atomic::AtomicBool,
    /// Per-IP fixed-window limiter for login/setup.
    pub login_attempts: Mutex<std::collections::HashMap<IpAddr, (u32, i64)>>,
}

impl AuthRuntime {
    pub fn new(store: AuthStore) -> Self {
        Self {
            store,
            supervised: supervisor_present(),
            policy: arc_swap::ArcSwap::from_pointee(AuthPolicy::default()),
            setup_complete: std::sync::atomic::AtomicBool::new(false),
            login_attempts: Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn policy_from_cfg(cfg: &crate::config::schema::AuthConfig) -> AuthPolicy {
        AuthPolicy {
            required: cfg.mode == AuthMode::Required,
            session_ttl_days: cfg.session_ttl_days.max(1),
            trusted: cfg
                .trusted_networks
                .iter()
                .filter_map(|s| s.parse::<ipnet::IpNet>().ok())
                .collect(),
            trusted_proxies: cfg
                .trusted_proxies
                .iter()
                .filter_map(|s| s.parse::<ipnet::IpNet>().ok())
                .collect(),
            trusted_origins: cfg.trusted_origins.clone(),
            proxy_auth_header: cfg
                .proxy_auth_header
                .as_ref()
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty()),
            proxy_auth_allow: cfg.proxy_auth_allow.clone(),
        }
    }

    /// Decide the next AuthPolicy from a config load result (ACCT-02).
    /// `Some(p)` means store `p`; `None` means keep the current policy.
    ///   - Ok(cfg)        -> policy from cfg.auth
    ///   - Err(NotFound)  -> disabled (explicit revert: no on-disk config
    ///                       can back a required policy, so an in-memory
    ///                       required must not persist past the file's
    ///                       disappearance)
    ///   - Err(other)     -> None (transient Io/parse: keep last good so a
    ///                       flaky read never silently drops auth)
    pub fn policy_for_load_result(
        load: Result<crate::config::schema::Config, crate::ports::config_store::ConfigStoreError>,
    ) -> Option<AuthPolicy> {
        use crate::ports::config_store::ConfigStoreError;
        match load {
            Ok(cfg) => Some(Self::policy_from_cfg(&cfg.auth)),
            Err(ConfigStoreError::NotFound) => Some(Self::policy_from_cfg(
                &crate::config::schema::AuthConfig::default(),
            )),
            Err(_) => None,
        }
    }

    /// Spawn the policy refresher: re-reads the config + user count on a
    /// 10s cadence. Cheap (one small TOML parse + one COUNT(*)).
    pub fn spawn_refresh(self: &Arc<Self>, tasks: &Tasks, cfg_store: Arc<FileConfigStore>) {
        let own = (self.clone(), cfg_store);
        tasks.supervise("auth_policy", STALE_AFTER, own, |beat, own| async move {
            let (rt, cfg_store) = own;
            loop {
                beat.mark();
                // ACCT-02: map the load result to the next policy. A
                // present config rebuilds policy from it; a NotFound config
                // EXPLICITLY reverts to disabled (nothing on disk can back
                // required mode); a transient read error keeps the last
                // good policy so a flaky read never silently drops auth.
                if let Some(policy) = Self::policy_for_load_result(cfg_store.load().await) {
                    rt.policy.store(Arc::new(policy));
                }
                if let Ok(n) = rt.store.user_count().await {
                    rt.setup_complete
                        .store(n > 0, std::sync::atomic::Ordering::Relaxed);
                }
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            }
        });
    }

    /// Fixed-window limiter: max 10 attempts/min/IP on login + setup.
    pub async fn allow_login_attempt(&self, ip: IpAddr) -> bool {
        let now = chrono::Utc::now().timestamp();
        let mut map = self.login_attempts.lock().await;
        let entry = map.entry(ip).or_insert((0, now));
        if now - entry.1 >= 60 {
            *entry = (0, now);
        }
        entry.0 += 1;
        // Opportunistic shrink so the map can't grow unbounded.
        if map.len() > 4096 {
            map.retain(|_, (_, start)| now - *start < 60);
        }
        map.get(&ip).map(|(n, _)| *n <= 10).unwrap_or(true)
    }
}

/// True for compiled/static assets that must never be credential-gated.
fn is_public_asset(path: &str) -> bool {
    if path.starts_with("/pkg/") || path == "/sw.js" {
        return true;
    }
    // The service worker's install-time precache: the offline shell and the
    // PWA icons (sw.template.js PRECACHE list). The SW fetches these with no
    // credentials the moment it installs; on an auth-required instance a 401
    // here fails the whole precache, so the offline shell and push
    // notification icons never work. Static brand/shell bytes, no secrets.
    if path == "/offline.html" || path.starts_with("/icons/") {
        return true;
    }
    // The faces and the map scripts every page names in its head, the sign-in
    // page too: without them it is drawn in the system's fonts and asks for
    // three files it may not have. The same bytes in every image.
    if path.starts_with("/fonts/") || path.starts_with("/vendor/") {
        return true;
    }
    if path.starts_with("/site/photos") {
        return false;
    }
    // Root-level static files (favicon, brand mark, manifest, fonts).
    // One path segment + a known asset extension.
    let is_root_file = path.rfind('/') == Some(0);
    let ext_ok = [
        ".svg",
        ".png",
        ".ico",
        ".webmanifest",
        ".woff2",
        ".woff",
        ".css",
        ".js",
        ".map",
        ".txt",
    ]
    .iter()
    .any(|e| path.ends_with(e));
    is_root_file && ext_ok
}

fn is_auth_endpoint(path: &str) -> bool {
    matches!(
        path,
        "/login"
            | "/api/auth/status"
            | "/api/auth/login"
            | "/api/auth/setup"
            | "/api/v1/auth/status"
            | "/api/v1/auth/login"
            | "/api/v1/auth/setup"
    )
}

fn is_health(path: &str) -> bool {
    path == "/api/health"
        || path == "/api/v1/health"
        || path == "/api/health/"
        || path == "/api/v1/health/"
}

fn is_info(path: &str) -> bool {
    path == "/api/info" || path == "/api/v1/info"
}

/// The Prometheus exposition endpoint. Public like /api/health: it carries
/// only aggregate operational counters (verdict mix, refresh/degraded counts,
/// controller/cloud error counts, last-fetch latency) -- no secrets, config, or
/// PII -- so a scraper (the monitoring host) reaches it without credentials. A deployment
/// that wants it private firewalls /metrics at the proxy. As on /api/health, who
/// is signed in gets more: the background tasks by name.
fn is_metrics(path: &str) -> bool {
    path == "/metrics"
}

/// Bundled documentation, served same-origin at /docs (see
/// docs_serve.rs). Public so in-app help is reachable pre-login and on
/// fresh installs (a locked-out operator still needs the setup guide).
/// Static doc HTML + assets carry no secrets. Precise prefix match so
/// only /docs and paths beneath it are exempt, not e.g. /docsomething.
fn is_docs(path: &str) -> bool {
    path == "/docs" || path.starts_with("/docs/")
}

fn is_wizard_surface(path: &str) -> bool {
    path == "/setup"
        || path.starts_with("/setup/")
        || path.starts_with("/api/wizard")
        || path.starts_with("/api/v1/wizard")
}

/// True for a private-range or loopback client address: the LAN LocalSky
/// already trusts in its default (proxy/isolated-LAN) posture. Covers IPv4
/// loopback + RFC1918 (10/8, 172.16/12, 192.168/16) and IPv6 loopback +
/// unique-local (fc00::/7). Used ONLY by the disabled-mode privileged gate
/// to admit the reverse proxy / LAN browser while still refusing a public
/// internet caller. NOT a substitute for trusted_networks in Required mode.
pub(crate) fn is_private_or_loopback(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        // map ::ffff:a.b.c.d to its v4 view first.
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return v4.is_loopback() || v4.is_private();
            }
            // fc00::/7 unique-local.
            v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

/// Privileged config/backup surface that must ALWAYS require an
/// authenticated identity OR a trusted-network / loopback caller, even when
/// global AuthMode is Disabled (security wave 3). On the shipped default
/// (Disabled) the rest of the API is intentionally LAN-friendly and
/// anonymous, but these specific routes either WRITE config or expose the
/// full config surface (including the raw TOML + downloadable backup), so
/// an unauthenticated, untrusted caller must be refused here regardless of
/// mode. The ordinary redacted GET /api/config and the normal read /
/// snapshot / stream surface are deliberately NOT included so the default
/// posture stays frictionless for non-sensitive reads.
///
/// The set, normalized across the /api and /api/v1 prefixes:
///   - any state-changing method on /api*/config* (PUT/POST/DELETE):
///     config writes, preview, rollback, raw PUT
///   - GET /api*/config/raw: the verbatim/redacted TOML editor read
///   - ALL methods on /api*/backup*: the bundle download stages secrets +
///     a DB copy off the box; restore writes config + stages a DB swap
/// (The rollback + snapshot WRITE routes live under /config, so they are
/// covered by the state-changing /config rule.)
///   - the wizard's ALTERNATE config-write paths (LS-API-12). The wizard
///     persists the SAME localsky.toml as /api/config, just by another
///     route, so it has to clear the identical bar:
///       - POST   /api*/wizard/apply        : writes the whole config
///       - PUT    /api*/wizard/draft        : stages the full config
///       - DELETE /api*/wizard/draft        : clears the staged config
///       - POST   /api*/wizard/seed_current : mirrors the live config into
///                                            a draft
///     Only these four are swept in. The wizard's outbound probe/test/scan/
///     discover endpoints are deliberately NOT here: they keep ProbeGuard,
///     which admits a private/LAN client so a fresh self-hoster can drive
///     onboarding from their own LAN. Adding them to the privileged gate
///     would be redundant with ProbeGuard and identical in outcome, so the
///     split is by responsibility (config-write gate vs SSRF/probe guard).
/// Normalize the /api/v1/... prefix to /api/... so one rule set covers
/// both the canonical and legacy API mounts.
fn normalize_api_prefix(path: &str) -> std::borrow::Cow<'_, str> {
    match path.strip_prefix("/api/v1/") {
        Some(rest) => std::borrow::Cow::Owned(format!("/api/{rest}")),
        None => std::borrow::Cow::Borrowed(path),
    }
}

/// API-token administration surface that must ALWAYS require a real
/// authenticated owner identity (LS-API-06), regardless of global
/// AuthMode and regardless of where the caller sits on the network. This
/// is a STRICTER bar than [`is_privileged_path`]: minting or revoking a
/// long-lived API token is the keys-to-the-kingdom operation, so a
/// trusted-network / loopback / private-LAN match is NOT sufficient here
/// (unlike the config/backup privileged gate). Only a valid session or
/// API token attributed to an owner account passes.
///
/// The set, normalized across the /api and /api/v1 prefixes:
///   - POST   /api*/auth/tokens        : mint a new token
///   - DELETE /api*/auth/tokens/{id}   : revoke a token
/// (GET /api*/auth/tokens lists token metadata only, no secret; it stays
/// on the ordinary auth path. The mutating mint/revoke routes are the
/// ones that must never be reachable unauthenticated, even in Disabled
/// mode where the rest of the API is intentionally LAN-anonymous.)
fn is_token_admin_path(method: &Method, path: &str) -> bool {
    let path = normalize_api_prefix(path);
    let tokens_root = path == "/api/auth/tokens";
    let tokens_child = path.starts_with("/api/auth/tokens/");
    match *method {
        // Mint a token: POST to the collection root.
        Method::POST => tokens_root,
        // Revoke a token: DELETE /tokens/{id}.
        Method::DELETE => tokens_child,
        _ => false,
    }
}

/// The wizard's ALTERNATE config-write surface (LS-API-12). These routes
/// persist or stage the SAME localsky.toml that /api/config writes, just
/// via the setup/edit flow, so they must clear the identical privileged
/// bar. Exactly four routes, normalized across /api and /api/v1:
///   - POST   /api*/wizard/apply        : write the whole config
///   - PUT    /api*/wizard/draft        : stage the full config
///   - DELETE /api*/wizard/draft        : clear the staged config
///   - POST   /api*/wizard/seed_current : mirror the live config to a draft
/// The probe/test/scan/discover endpoints are intentionally EXCLUDED here
/// (they keep ProbeGuard for LAN onboarding); only these config-write paths
/// are gated. Path is already prefix-normalized by the caller.
fn is_wizard_config_write(method: &Method, normalized_path: &str) -> bool {
    match *method {
        Method::POST => {
            normalized_path == "/api/wizard/apply" || normalized_path == "/api/wizard/seed_current"
        }
        Method::PUT | Method::DELETE => normalized_path == "/api/wizard/draft",
        _ => false,
    }
}

/// Whether a credential-less caller is vouched for on the privileged
/// config/backup/wizard-config-write gate, by network position alone. This
/// is the exact admission rule the gate applies before falling back to a
/// real credential, extracted as a pure function so the fresh-install LAN
/// path can be unit-tested without standing up a router + DB.
///
///   - loopback or a configured trusted_networks CIDR: always vouched (in
///     BOTH modes), the same-box owner / explicit-trust case.
///   - in the DISABLED default posture ONLY, any private/LAN address
///     (RFC1918 / ULA / loopback) is vouched: this is the product's
///     "behind a reverse proxy / on an isolated trusted LAN" model and is
///     exactly what a fresh-install LAN owner sends (private client IP,
///     auth Disabled, no trusted_networks) when driving the wizard. We
///     refuse only the INTERNET-anonymous caller here.
///   - when the operator opts into Required mode the bar rises: only an
///     explicit trusted_networks / loopback match passes without a
///     credential; a bare private IP no longer suffices.
/// Whether a credential-less caller is vouched on the privileged gate, with the
/// reverse-proxy caveat folded in.
///
/// When `proxied_unconfigured` is true (a forwarding header is present but no
/// `trusted_proxies` are configured), the socket peer is the proxy's OWN
/// address, not the client's, so the Disabled-mode "any private IP is vouched"
/// branch is UNSAFE: a single internet caller behind that proxy looks exactly
/// like a LAN client, which would hand them the privileged surface (backup =
/// full secrets + history DB, config writes, restart). In that state we drop
/// the private-IP allowance and fall back to credential-or-refuse. Loopback and
/// an explicit `trusted_networks` match still pass (those are real trust the
/// operator configured or the same box), so a correctly-set-up proxy
/// (`trusted_proxies` populated → `proxied_unconfigured` is false) and a
/// direct-LAN owner (no forwarding header → also false) are unaffected.
pub(crate) fn privileged_caller_vouched_proxied(
    ip: &IpAddr,
    policy: &AuthPolicy,
    proxied_unconfigured: bool,
) -> bool {
    ip.is_loopback()
        || policy.trusted.iter().any(|net| net.contains(ip))
        || (!proxied_unconfigured && !policy.required && is_private_or_loopback(ip))
}

/// A reverse proxy is very likely in front but unconfigured: a forwarding
/// header is present yet `trusted_proxies` is empty. The peer is then the
/// proxy's address, so the real client IP (and the private-LAN vouching that
/// depends on it) cannot be trusted. Cheap header check; shared by the
/// exposure warning and the privileged gate so both read the same signal.
fn proxied_but_unconfigured(headers: &header::HeaderMap, policy: &AuthPolicy) -> bool {
    policy.trusted_proxies.is_empty() && came_through_a_proxy(headers)
}

/// A proxy says so itself; one that sends neither header cannot be told from
/// a caller of its own.
pub(crate) fn came_through_a_proxy(headers: &header::HeaderMap) -> bool {
    headers.contains_key("x-forwarded-for") || headers.contains_key("forwarded")
}

fn supervisor_present() -> bool {
    std::env::var("SUPERVISOR_TOKEN").is_ok_and(|token| !token.trim().is_empty())
}

/// Supervisor already authenticates its ingress session. Accept its config
/// writes in the default mode only, on an actual supervised installation and
/// from its documented socket address. A forged ingress header or forwarded IP
/// never grants trust. Explicit LocalSky Required mode still needs its login.
/// https://developers.home-assistant.io/docs/apps/presentation/
fn supervisor_ingress_vouched(req: &Request<Body>, policy: &AuthPolicy, supervised: bool) -> bool {
    if !supervised || policy.required {
        return false;
    }
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip());
    if peer != Some(IpAddr::V4(std::net::Ipv4Addr::new(172, 30, 32, 2))) {
        return false;
    }
    crate::base::from_headers(req.headers())
        .strip_prefix("/api/hassio_ingress/")
        .is_some_and(|token| !token.is_empty() && !token.contains('/'))
}

/// Reverse-proxy identity vouching (auth.proxy_auth_header). True only when
/// ALL of:
///   - `proxy_auth_header` is configured, AND
///   - the DIRECT SOCKET PEER is inside `trusted_proxies`, AND
///   - the request carries that header with a non-empty value, AND
///   - the allow-list (`proxy_auth_allow`), when non-empty, contains the
///     value case-insensitively.
/// The peer test runs against the raw socket address BEFORE any
/// X-Forwarded-For resolution, so the check is spoof-proof: a direct client
/// stamping the header itself never matches (its own peer address is not a
/// trusted proxy), and only a proxy the operator declared can vouch. A
/// vouched caller is treated as an authenticated operator on the privileged
/// config/backup gate in BOTH auth modes; token admin (mint/revoke) still
/// requires a real owner credential (LS-API-06), and the proxy MUST strip or
/// overwrite the header on client traffic for the scheme to be sound.
pub(crate) fn proxy_identity_vouched(
    extensions: &axum::http::Extensions,
    headers: &header::HeaderMap,
    policy: &AuthPolicy,
) -> bool {
    let Some(name) = policy.proxy_auth_header.as_deref() else {
        return false;
    };
    let Some(peer) = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip())
    else {
        return false;
    };
    if !policy.trusted_proxies.iter().any(|net| net.contains(&peer)) {
        return false;
    }
    // Exactly ONE value: a proxy that APPENDS its identity header instead of
    // stripping the client's leaves two values, and get() would read the
    // client-controlled first one. Ambiguity fails closed regardless of the
    // proxy's strip behavior.
    let mut values = headers.get_all(name).iter();
    let (Some(raw), None) = (values.next(), values.next()) else {
        return false;
    };
    let Some(value) = raw.to_str().ok().map(str::trim).filter(|v| !v.is_empty()) else {
        return false;
    };
    policy.proxy_auth_allow.is_empty()
        || policy
            .proxy_auth_allow
            .iter()
            .any(|a| a.trim().eq_ignore_ascii_case(value))
}

/// Hint attached to a privileged-route 401 when the refusal is specifically
/// a proxy-path one, so the settings UI can name the config keys that fix it
/// instead of a bare "unauthorized". Two shapes qualify:
///   - a forwarding header with NO trusted_proxies configured: the
///     fail-closed drop of private-IP vouching (the operator's own browser
///     401s through their unconfigured proxy), or
///   - the peer IS a declared trusted proxy but the forwarded client did not
///     clear the gate (external client behind the proxy, or the proxy's
///     identity header absent/rejected).
/// None for every other refusal (direct public caller etc.).
fn proxied_refusal_hint(
    extensions: &axum::http::Extensions,
    headers: &header::HeaderMap,
    policy: &AuthPolicy,
) -> Option<&'static str> {
    if proxied_but_unconfigured(headers, policy) {
        return Some(
            "This request arrived through a reverse proxy, but auth.trusted_proxies is not \
             configured, so LocalSky cannot tell your LAN from the internet behind that proxy \
             and fails closed. Set auth.trusted_proxies to your proxy's address/CIDR (or sign \
             in). An authenticating proxy can also vouch signed-in callers via \
             auth.proxy_auth_header.",
        );
    }
    let peer = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip())?;
    if policy.trusted_proxies.iter().any(|net| net.contains(&peer)) {
        return Some(
            "This request was forwarded by a proxy in auth.trusted_proxies, but the forwarded \
             client is not vouched for configuration changes. Sign in, add the client's network \
             to auth.trusted_networks, or set auth.proxy_auth_header so your authenticating \
             proxy's identity header vouches signed-in callers.",
        );
    }
    None
}

fn is_privileged_path(method: &Method, path: &str) -> bool {
    // Normalize /api/v1/... -> /api/... so one rule set covers both.
    let path = normalize_api_prefix(path);
    let path = path.as_ref();

    // All backup routes are privileged in every method (download + restore
    // + snapshot listing): the download alone exfiltrates config + DB.
    if path == "/api/backup" || path.starts_with("/api/backup/") {
        return true;
    }

    // The diagnostics bundle carries the (redacted) config, the health
    // topology and recent logs: the same bar as the config surface. The
    // settings summary under it holds far less, and clears the same bar.
    if path == "/api/diagnostics" || path.starts_with("/api/diagnostics/") {
        return true;
    }

    // In-app restart: kills and relaunches the process. Same bar as a config
    // write; an anonymous internet caller must never bounce the service.
    if path == "/api/system/restart" {
        return true;
    }

    // Irrigation actuation: POST /api/irrigation/action runs / stops / pauses /
    // skips physical valves. It clears the same anonymous-internet bar as a config
    // write; an unauthenticated caller in disabled mode must never open a valve.
    // /simulate is a read-only dry-run preview and intentionally stays open.
    if matches!(
        path,
        "/api/irrigation/action"
            | "/api/irrigation/quick-run"
            | "/api/irrigation/quick-run/stop"
            | "/api/irrigation/notification-stop"
    ) && !matches!(*method, Method::HEAD | Method::OPTIONS | Method::GET)
    {
        return true;
    }

    // Tuning dismiss/undismiss mutate persisted operator preferences
    // (which recommendations stay silenced, including the weekly push
    // trigger): same privileged posture as the zones/apply config write.
    // The soil opt-in offer's dismissal is the same kind of record (an
    // anonymous internet caller must not be able to silence, or snooze
    // away, an offer the operator never saw), so it clears the same bar.
    if (path == "/api/irrigation/tuning/dismiss"
        || path == "/api/irrigation/tuning/undismiss"
        || path == "/api/irrigation/soil-invite/dismiss")
        && !matches!(*method, Method::HEAD | Method::OPTIONS | Method::GET)
    {
        return true;
    }

    // The wizard's alternate config-write paths (apply / draft PUT+DELETE /
    // seed_current) persist or stage the same localsky.toml as /api/config,
    // so they clear the same bar. Probe/test/scan/discover are NOT here.
    if is_wizard_config_write(method, path) {
        return true;
    }

    // POST /api/sensors/soil/remove retires a zone's soil probe: it is another
    // alternate config-write + destructive path. It persists localsky.toml
    // (clears zone.soil_sensor_id) and, two minutes later, deletes the probe's
    // recorded history and can drive an authenticated unregister call to the
    // configured gateway. It
    // must clear the same anonymous-internet bar as /api/config, so an
    // unauthenticated caller in Disabled mode cannot strip soil bindings (which
    // feed watering-safety skip logic) or wipe sensor history. State-changing
    // only; the sensor reads it sits beside stay open.
    if path == "/api/sensors/soil/remove"
        && !matches!(*method, Method::HEAD | Method::OPTIONS | Method::GET)
    {
        return true;
    }

    // POST /api/notifications/test makes this server send a request to an
    // address in the body, and can attach the stored ntfy token to it.
    if path == "/api/notifications/test"
        && !matches!(*method, Method::HEAD | Method::OPTIONS | Method::GET)
    {
        return true;
    }

    // AuthMode-Disabled hardening: in the shipped default an
    // anonymous internet caller could otherwise seed push subscriptions
    // (POST /push/subscribe) or fill disk with photo uploads (POST
    // /zones/photo). Neither is a benign read, so both clear the same
    // anonymous-internet bar as a config write. A LAN/loopback/trusted
    // caller is still vouched by IP (the gate's IP branch), so a normal
    // self-hoster's own browser keeps working; only the public-anonymous
    // caller is refused. State-changing methods only (a GET never reaches
    // these handlers).
    if !matches!(*method, Method::HEAD | Method::OPTIONS | Method::GET) {
        let is_push_sub = path.starts_with("/api/push/");
        let is_photo_upload = path == "/api/zones/photo";
        if is_push_sub || is_photo_upload {
            return true;
        }
    }

    let is_config = path == "/api/config" || path.starts_with("/api/config/");
    if !is_config {
        return false;
    }
    // Raw TOML read is privileged even as a GET (it is the editor's
    // full-surface read; redaction protects the body, gating protects the
    // route from an anonymous internet caller in disabled mode).
    if *method == Method::GET {
        return path == "/api/config/raw";
    }
    // Every state-changing method under /config: PUT /, POST /preview,
    // POST /rollback, PUT /raw, and any future mutating route.
    !matches!(*method, Method::HEAD | Method::OPTIONS)
}

/// The radar pictures this server keeps (src/api/radar_tiles.rs): the frame
/// lists, the tiles, and how much is kept. A tile that is not kept yet costs
/// a request to its source from the owner's address, and the sources' terms
/// allow a cache for one's own people, not a service. So with sign-in off
/// these routes take the network rule of the privileged ones. With sign-in
/// required they are ordinary reads.
fn is_radar_tiles_path(path: &str) -> bool {
    let path = normalize_api_prefix(path);
    path == "/api/radar/tiles"
        || path.starts_with("/api/radar/tiles/")
        || path.starts_with("/api/radar/frames/")
}

fn wants_html(req: &Request<Body>) -> bool {
    req.method() == Method::GET
        && req
            .headers()
            .get(header::ACCEPT)
            .and_then(|v| v.to_str().ok())
            .map(|a| a.contains("text/html"))
            .unwrap_or(false)
}

fn cookie_token(req: &Request<Body>) -> Option<String> {
    let cookies = req.headers().get(header::COOKIE)?.to_str().ok()?;
    cookies.split(';').find_map(|c| {
        let (k, v) = c.trim().split_once('=')?;
        (k == super::SESSION_COOKIE).then(|| v.trim().to_string())
    })
}

fn bearer_token(req: &Request<Body>) -> Option<String> {
    let v = req.headers().get(header::AUTHORIZATION)?.to_str().ok()?;
    v.strip_prefix("Bearer ").map(|t| t.trim().to_string())
}

/// ?access_token=lsk_..., accepted only on SSE endpoints.
fn query_token(req: &Request<Body>) -> Option<String> {
    let path = req.uri().path();
    if !path.ends_with("/stream") {
        return None;
    }
    let q = req.uri().query()?;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == "access_token").then(|| v.to_string())
    })
}

/// Client IP for policy decisions (trusted_networks bypass, login rate
/// limiting). The socket peer address is authoritative. X-Forwarded-For
/// is honored ONLY when the peer itself is a configured trusted proxy,
/// and then the LAST hop not in trusted_proxies wins: rightmost entries
/// were appended by our own proxy chain, while anything left of the
/// first untrusted hop is client-supplied and trivially spoofable.
pub fn client_ip(req: &Request<Body>, trusted_proxies: &[ipnet::IpNet]) -> Option<IpAddr> {
    client_ip_parts(req.extensions(), req.headers(), trusted_proxies)
}

/// Same client-IP derivation as [`client_ip`], but reading from request
/// `Parts` (extensions + headers) so `FromRequestParts` extractors (e.g.
/// the wizard probe guard) can make the identical trusted-proxy/XFF
/// decision without owning a full `Request<Body>`.
pub fn client_ip_parts(
    extensions: &axum::http::Extensions,
    headers: &header::HeaderMap,
    trusted_proxies: &[ipnet::IpNet],
) -> Option<IpAddr> {
    let peer = extensions
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip())?;
    if !trusted_proxies.iter().any(|net| net.contains(&peer)) {
        return Some(peer);
    }
    let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) else {
        return Some(peer);
    };
    for hop in xff.split(',').rev() {
        match hop.trim().parse::<IpAddr>() {
            Ok(ip) if trusted_proxies.iter().any(|net| net.contains(&ip)) => continue,
            Ok(ip) => return Some(ip),
            // Malformed hop: stop walking, fall back to the peer.
            Err(_) => break,
        }
    }
    Some(peer)
}

/// True when a browser-supplied Origin may perform a state-changing
/// request. Same-origin (Origin host equal to the Host or
/// X-Forwarded-Host the request arrived with) passes; so does an exact
/// entry in auth.trusted_origins (full origin or bare host). "null" and
/// malformed Origins are rejected: they only show up cross-origin
/// (sandboxed iframes, data: URLs) where a write has no business.
fn origin_allowed(
    origin: &str,
    host: Option<&str>,
    fwd_host: Option<&str>,
    trusted_origins: &[String],
) -> bool {
    let origin = origin.trim().trim_end_matches('/');
    let Some(origin_host) = origin.split("://").nth(1).filter(|h| !h.is_empty()) else {
        return false;
    };
    if trusted_origins
        .iter()
        .map(|t| t.trim().trim_end_matches('/'))
        .any(|t| t.eq_ignore_ascii_case(origin) || t.eq_ignore_ascii_case(origin_host))
    {
        return true;
    }
    [host, fwd_host]
        .iter()
        .flatten()
        .any(|h| h.trim().eq_ignore_ascii_case(origin_host))
}

fn unauthorized_api() -> Response {
    let mut resp = (
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({ "error": "unauthorized" })),
    )
        .into_response();
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"localsky\""),
    );
    resp
}

/// 401 with an actionable `hint` alongside the machine `error`, for the
/// proxy-shaped privileged refusals (see proxied_refusal_hint). Same status
/// + Bearer challenge as unauthorized_api; only the body gains the hint.
fn unauthorized_api_with_hint(hint: &str) -> Response {
    let mut resp = (
        StatusCode::UNAUTHORIZED,
        axum::Json(serde_json::json!({ "error": "unauthorized", "hint": hint })),
    )
        .into_response();
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Bearer realm=\"localsky\""),
    );
    resp
}

/// One-shot guard for the exposure warning (see `enforce`): the
/// "public IP while auth Disabled" warning fires at most once per process.
static EXPOSED_WHILE_OPEN_WARNED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Store-independent gate for the no-history-DB boot; fail-closed.
///
/// When no history DB is mounted there is no [`AuthStore`], so the full
/// [`enforce`] middleware (which needs the store to validate credentials) was
/// previously NOT layered at all, and the Origin check + the privileged
/// config/backup/push/photo/actuation gate silently disappeared: every
/// state-changing route became reachable cross-origin and unauthenticated.
/// This struct carries only the hot [`AuthPolicy`] (no store) so the
/// structural protections still layer and FAIL CLOSED: with no store, a
/// privileged route admits ONLY an IP-vouched caller (loopback / trusted_
/// networks / private-LAN-in-disabled), and a credential can never be
/// presented, so a public/anonymous caller is refused outright. Identity is
/// always Anonymous here (there is no store to attribute a User to).
pub struct NoStoreGate {
    pub policy: arc_swap::ArcSwap<AuthPolicy>,
    supervised: bool,
}

impl NoStoreGate {
    pub fn new() -> Self {
        Self {
            policy: arc_swap::ArcSwap::from_pointee(AuthPolicy::default()),
            supervised: supervisor_present(),
        }
    }

    /// Refresh the policy from the config file on the same 10s cadence as
    /// [`AuthRuntime::spawn_refresh`]. No user-count poll (there is no store);
    /// trusted_networks/proxies/origins still come from the config so a LAN
    /// owner's Origin + trusted-IP rules apply even without persistence.
    pub fn spawn_refresh(self: &Arc<Self>, tasks: &Tasks, cfg_store: Arc<FileConfigStore>) {
        let own = (self.clone(), cfg_store);
        tasks.supervise("auth_policy", STALE_AFTER, own, |beat, own| async move {
            let (gate, cfg_store) = own;
            loop {
                beat.mark();
                if let Some(policy) = AuthRuntime::policy_for_load_result(cfg_store.load().await) {
                    gate.policy.store(Arc::new(policy));
                }
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            }
        });
    }
}

impl Default for NoStoreGate {
    fn default() -> Self {
        Self::new()
    }
}

/// The structural half of [`enforce`] for the no-store boot: Origin check on
/// state-changing requests + the privileged / token-admin gate, with NO
/// credential validation (there is no store). Fails closed:
///   - Origin check: identical to `enforce` (cross-origin writes rejected in
///     both modes).
///   - token-admin (mint/revoke API token): always refused, no store to
///     authenticate an owner.
///   - privileged (config/backup/push/photo/actuation/wizard-config-write):
///     an IP-vouched caller (loopback / trusted_networks / private-LAN in the
///     disabled default) passes; everyone else is refused (no credential is
///     possible without a store).
/// Every other path is admitted Anonymous, matching the disabled-default
/// posture for ordinary reads. Demo mode is handled by the outer demo_guard,
/// so this gate does not special-case it.
pub async fn enforce_no_store(
    State(gate): State<Arc<NoStoreGate>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let policy = gate.policy.load_full();
    let path = req.uri().path().to_string();
    // No store -> auth can never be "required"; report Disabled so /info and
    // the health trim behave as in the open posture.
    req.extensions_mut().insert(AuthRequired(false));

    // Origin check on state-changing requests (CSRF / DNS-rebinding), the
    // ONLY thing stopping a hostile site from firing cross-origin writes at a
    // LAN instance with auth disabled. Identical to `enforce`. /ingest is
    // exempt (weather hardware POSTs; per-source secrets gate those).
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        && !path.starts_with("/ingest")
        && !path.starts_with("/api/v1/ingest")
    {
        if let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
        {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok());
            let fwd_host = req
                .headers()
                .get("x-forwarded-host")
                .and_then(|v| v.to_str().ok());
            // HA Supervisor ingress: the browser's Origin is the HOME
            // ASSISTANT UI origin (hostname/LAN IP/Nabu Casa URL), which the
            // addon cannot enumerate ahead of time, so the equality check
            // always fails and every write from the HA sidebar would 403.
            // The Supervisor validates its ingress session cookie BEFORE
            // forwarding anything, so authentication and CSRF live at that
            // boundary. X-Ingress-Path cannot be attached by a hostile page
            // (custom headers require a CORS preflight we never grant), and
            // a non-browser client forging it is outside CSRF's threat model
            // (it can already set any Origin it likes).
            let via_ingress = req.headers().get("x-ingress-path").is_some();
            if !via_ingress && !origin_allowed(origin, host, fwd_host, &policy.trusted_origins) {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(serde_json::json!({ "error": "cross-origin write rejected" })),
                )
                    .into_response();
            }
        }
    }

    // Token admin (mint/revoke) requires a real owner identity, which needs a
    // store we do not have: refuse unconditionally. (No tokens can exist
    // without a store anyway.)
    if is_token_admin_path(req.method(), &path) {
        if wants_html(&req) {
            let login = format!("{}/login", crate::base::from_headers(req.headers()));
            return Redirect::temporary(&login).into_response();
        }
        return unauthorized_api();
    }

    // Privileged gate, IP-vouching only (no credential possible without a
    // store). This is the fail-closed core: config/backup/push/photo/
    // actuation/wizard-config-write are refused for a non-vouched caller,
    // and so are the kept radar pictures: nobody can sign in here.
    if is_privileged_path(req.method(), &path) || is_radar_tiles_path(&path) {
        // Reverse-proxy identity first: checked against the raw socket peer
        // BEFORE any X-Forwarded-For resolution (spoof-proof; see
        // proxy_identity_vouched). An authenticating proxy the operator
        // declared vouches the caller as an operator here.
        if supervisor_ingress_vouched(&req, &policy, gate.supervised)
            || proxy_identity_vouched(req.extensions(), req.headers(), &policy)
        {
            req.extensions_mut().insert(RequestIdentity::TrustedNetwork);
            return next.run(req).await;
        }
        let client = client_ip(&req, &policy.trusted_proxies);
        let proxied = proxied_but_unconfigured(req.headers(), &policy);
        if client.map(|ip| privileged_caller_vouched_proxied(&ip, &policy, proxied)) == Some(true) {
            req.extensions_mut().insert(RequestIdentity::TrustedNetwork);
            return next.run(req).await;
        }
        if wants_html(&req) {
            let login = format!("{}/login", crate::base::from_headers(req.headers()));
            return Redirect::temporary(&login).into_response();
        }
        // Proxy-shaped refusals carry the hint naming the config keys that
        // fix them (auth.trusted_proxies / auth.proxy_auth_header).
        if let Some(hint) = proxied_refusal_hint(req.extensions(), req.headers(), &policy) {
            return unauthorized_api_with_hint(hint);
        }
        return unauthorized_api();
    }

    // Everything else is an ordinary anonymous request (the disabled-default
    // posture for non-sensitive reads + the open app surface).
    req.extensions_mut().insert(RequestIdentity::Anonymous);
    next.run(req).await
}

pub async fn enforce(
    State(rt): State<Arc<AuthRuntime>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let policy = rt.policy.load_full();
    let path = req.uri().path().to_string();
    req.extensions_mut().insert(AuthRequired(policy.required));

    // Posture nudge: on the shipped default (auth Disabled), a request that
    // arrives from a PUBLIC source IP means this instance is very likely exposed
    // to the internet with no login. Warn once per process so the operator sees
    // it without spamming a line per request. After it fires, the steady-state
    // cost is a single relaxed atomic load. Required mode is already protected,
    // so it is exempt.
    if !policy.required
        && !supervisor_ingress_vouched(&req, &policy, rt.supervised)
        && !EXPOSED_WHILE_OPEN_WARNED.load(std::sync::atomic::Ordering::Relaxed)
    {
        // client_ip resolves the real client only when the socket peer is a
        // configured trusted_proxy; otherwise it returns the peer itself. Two
        // exposure shapes to catch:
        //   - direct: the peer is a PUBLIC IP (direct internet bind).
        //   - proxied: the peer is private BUT a forwarding header is present and
        //     NO trusted_proxies are configured -- i.e. an (unconfigured) reverse
        //     proxy is in front, which may well be internet-facing. This is the
        //     dominant deployment and the prior version missed it entirely
        //     (peer = the proxy's own private IP, so the public test never fired).
        let peer = client_ip(&req, &policy.trusted_proxies);
        let direct_public = matches!(peer, Some(ip) if !is_private_or_loopback(&ip));
        let proxied_unconfigured = proxied_but_unconfigured(req.headers(), &policy)
            && matches!(peer, Some(ip) if is_private_or_loopback(&ip));
        if direct_public || proxied_unconfigured {
            EXPOSED_WHILE_OPEN_WARNED.store(true, std::sync::atomic::Ordering::Relaxed);
            if direct_public {
                if let Some(ip) = peer {
                    tracing::warn!(
                        client_ip = %ip,
                        "LocalSky served a request from a PUBLIC IP while authentication is \
                         DISABLED. If this instance is reachable from the internet, enable a login \
                         under Settings -> Account, or restrict access at your firewall / reverse \
                         proxy. LAN-only use needs no login."
                    );
                }
            } else {
                tracing::warn!(
                    "LocalSky received a forwarded request (proxy header present) while \
                     authentication is DISABLED and no trusted_proxies are configured. If the \
                     reverse proxy in front is internet-facing without its own login, enable a \
                     login under Settings -> Account, or set auth.trusted_proxies so real client \
                     IPs (and this exposure check) work. LAN-only use needs no login."
                );
            }
        }
    }

    // Origin check on state-changing requests (CSRF + DNS-rebinding
    // hardening alongside SameSite=Lax). Enforced in BOTH auth modes:
    // with auth disabled this is the only thing stopping a hostile
    // website from firing cross-origin writes at a LAN instance.
    // Browsers always attach Origin to cross-origin POST/PUT/PATCH/
    // DELETE; header-less clients (curl, integrations) pass. /ingest/*
    // is exempt (weather hardware POSTs; per-source secrets gate those).
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        && !path.starts_with("/ingest")
        && !path.starts_with("/api/v1/ingest")
    {
        if let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
        {
            let host = req
                .headers()
                .get(header::HOST)
                .and_then(|v| v.to_str().ok());
            let fwd_host = req
                .headers()
                .get("x-forwarded-host")
                .and_then(|v| v.to_str().ok());
            // HA Supervisor ingress: the browser's Origin is the HOME
            // ASSISTANT UI origin (hostname/LAN IP/Nabu Casa URL), which the
            // addon cannot enumerate ahead of time, so the equality check
            // always fails and every write from the HA sidebar would 403.
            // The Supervisor validates its ingress session cookie BEFORE
            // forwarding anything, so authentication and CSRF live at that
            // boundary. X-Ingress-Path cannot be attached by a hostile page
            // (custom headers require a CORS preflight we never grant), and
            // a non-browser client forging it is outside CSRF's threat model
            // (it can already set any Origin it likes).
            let via_ingress = req.headers().get("x-ingress-path").is_some();
            if !via_ingress && !origin_allowed(origin, host, fwd_host, &policy.trusted_origins) {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(serde_json::json!({ "error": "cross-origin write rejected" })),
                )
                    .into_response();
            }
        }
    }

    // Token-admin gate (LS-API-06). Minting (POST /auth/tokens) or
    // revoking (DELETE /auth/tokens/{id}) an API token must ALWAYS require
    // a real authenticated owner identity, in BOTH auth modes and from any
    // network position. This is deliberately STRICTER than the
    // config/backup privileged gate below: a trusted-network / loopback /
    // private-LAN match is NOT sufficient to mint or revoke a long-lived
    // API token, because that token is itself a credential that would then
    // work from anywhere. So even in the shipped default (AuthMode::
    // Disabled), where the rest of the API is intentionally LAN-anonymous,
    // these two routes require a valid session or API token attributed to
    // an owner account. The demo already 403s them via demo_guard, so skip
    // there (demo has no real owner to authenticate as).
    if is_token_admin_path(req.method(), &path) && !super::demo_guard::is_demo() {
        let user = if let Some(tok) = bearer_token(&req).or_else(|| query_token(&req)) {
            rt.store.validate_api_token(&tok).await.ok().flatten()
        } else if let Some(cookie) = cookie_token(&req) {
            rt.store
                .validate_session(&cookie, policy.session_ttl_days)
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        match user {
            Some(id) => {
                req.extensions_mut().insert(RequestIdentity::User(id));
                return next.run(req).await;
            }
            // No real credential: refuse, regardless of mode or network.
            // Token admin is never reachable by a trusted-network caller.
            None => {
                if wants_html(&req) {
                    let login = format!("{}/login", crate::base::from_headers(req.headers()));
                    return Redirect::temporary(&login).into_response();
                }
                return unauthorized_api();
            }
        }
    }

    // Privileged config/backup gate (security wave 3). Runs in BOTH auth
    // modes, BEFORE the disabled-mode short-circuit below, so config writes
    // + the raw-config read + the whole backup surface always require an
    // authenticated identity OR a trusted-network / loopback caller, even
    // on the shipped default (AuthMode::Disabled). This protects a
    // self-hoster in the default posture without forcing full auth, and
    // does not touch the LAN-friendly default for ordinary reads.
    // The public read-only demo is intentionally anonymous-readable and is
    // already write-locked at the outermost layer by auth::demo_guard
    // (every config/backup MUTATION returns 403 there). Its config GETs are
    // redacted demo data, so the privileged READ gate would only break the
    // demo's "kick the tires" browsing without adding protection. Skip the
    // gate in demo mode; demo_guard remains the demo's mutation boundary.
    // The kept radar pictures join the gate while sign-in is off; with
    // sign-in required the ordinary gate below covers them.
    let gated =
        is_privileged_path(req.method(), &path) || (!policy.required && is_radar_tiles_path(&path));
    if gated && !super::demo_guard::is_demo() {
        // Reverse-proxy identity (auth.proxy_auth_header): an authenticating
        // proxy inside trusted_proxies has already logged this caller in and
        // stamps its identity header. Checked against the raw socket peer
        // BEFORE any X-Forwarded-For resolution (spoof-proof; see
        // proxy_identity_vouched), and honored in BOTH auth modes.
        if supervisor_ingress_vouched(&req, &policy, rt.supervised)
            || proxy_identity_vouched(req.extensions(), req.headers(), &policy)
        {
            req.extensions_mut().insert(RequestIdentity::TrustedNetwork);
            return next.run(req).await;
        }
        // Loopback (same-box owner via same-host proxy, CLI, healthcheck)
        // and a configured trusted_networks client are vouched for without
        // credentials, mirroring the wizard ProbeGuard's allowance.
        let client = client_ip(&req, &policy.trusted_proxies);
        // If a reverse proxy is in front but unconfigured, the peer is the
        // proxy, not the client: drop the Disabled-mode private-IP vouching so
        // an internet caller forwarded by that proxy cannot reach backup/config.
        // Loopback / trusted_networks still pass. (Proxy hardening.)
        let proxied = proxied_but_unconfigured(req.headers(), &policy);
        let trusted_ip = client.map(|ip| privileged_caller_vouched_proxied(&ip, &policy, proxied));
        if trusted_ip == Some(true) {
            req.extensions_mut().insert(RequestIdentity::TrustedNetwork);
            return next.run(req).await;
        }
        // Otherwise require a valid credential (Bearer / cookie / stream
        // token), regardless of global mode.
        let user = if let Some(tok) = bearer_token(&req).or_else(|| query_token(&req)) {
            rt.store.validate_api_token(&tok).await.ok().flatten()
        } else if let Some(cookie) = cookie_token(&req) {
            rt.store
                .validate_session(&cookie, policy.session_ttl_days)
                .await
                .ok()
                .flatten()
        } else {
            None
        };
        if let Some(id) = user {
            req.extensions_mut().insert(RequestIdentity::User(id));
            return next.run(req).await;
        }
        // Unauthenticated, untrusted caller on a privileged route: refuse.
        // HTML GET (the raw-config editor opened directly) gets a login
        // redirect; everything else (API/JSON, writes) gets 401. Proxy-shaped
        // refusals (unconfigured trusted_proxies fail-closed, or a forwarded
        // external client behind a declared proxy) carry the hint naming the
        // config keys that fix them.
        if wants_html(&req) {
            let login = format!("{}/login", crate::base::from_headers(req.headers()));
            return Redirect::temporary(&login).into_response();
        }
        if let Some(hint) = proxied_refusal_hint(req.extensions(), req.headers(), &policy) {
            return unauthorized_api_with_hint(hint);
        }
        return unauthorized_api();
    }

    if !policy.required {
        req.extensions_mut().insert(RequestIdentity::Anonymous);
        return next.run(req).await;
    }

    let setup_complete = rt.setup_complete.load(std::sync::atomic::Ordering::Relaxed);

    // Exemptions.
    if is_public_asset(&path)
        || is_auth_endpoint(&path)
        || is_info(&path)
        || path.starts_with("/ingest")
        || path.starts_with("/api/v1/ingest")
        || is_docs(&path)
        || (!setup_complete && is_wizard_surface(&path))
    {
        req.extensions_mut().insert(RequestIdentity::Anonymous);
        return next.run(req).await;
    }

    // Trusted-network bypass.
    if let Some(ip) = client_ip(&req, &policy.trusted_proxies) {
        if policy.trusted.iter().any(|net| net.contains(&ip)) {
            req.extensions_mut().insert(RequestIdentity::TrustedNetwork);
            return next.run(req).await;
        }
    }

    // Credential acceptance: Bearer -> cookie -> stream query token.
    let identity = {
        if let Some(tok) = bearer_token(&req).or_else(|| query_token(&req)) {
            rt.store
                .validate_api_token(&tok)
                .await
                .ok()
                .flatten()
                .map(RequestIdentity::User)
        } else if let Some(cookie) = cookie_token(&req) {
            rt.store
                .validate_session(&cookie, policy.session_ttl_days)
                .await
                .ok()
                .flatten()
                .map(RequestIdentity::User)
        } else {
            None
        }
    };

    if let Some(id) = identity {
        req.extensions_mut().insert(id);
        return next.run(req).await;
    }

    // Health stays reachable for liveness probes, metrics for a scraper; the
    // handlers trim the body for anonymous callers based on the extension we
    // set here.
    if is_health(&path) || is_metrics(&path) {
        req.extensions_mut().insert(RequestIdentity::Anonymous);
        return next.run(req).await;
    }

    if wants_html(&req) {
        // Prefix-aware: under HA ingress (or any prefix proxy setting
        // X-Ingress-Path) the browser-facing login URL carries the prefix.
        let login = format!("{}/login", crate::base::from_headers(req.headers()));
        return Redirect::temporary(&login).into_response();
    }
    let mut refusal = unauthorized_api();
    let read = matches!(*req.method(), Method::GET | Method::HEAD);
    if read && bearer_token(&req).or_else(|| query_token(&req)).is_none() {
        refusal.extensions_mut().insert(SignedOut);
    }
    refusal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_exemptions() {
        assert!(is_public_asset("/pkg/localsky.wasm"));
        assert!(is_public_asset("/sw.js"));
        assert!(is_public_asset("/brand-mark.svg"));
        assert!(is_public_asset("/manifest.webmanifest"));
        assert!(is_public_asset("/favicon.ico"));
        assert!(is_public_asset("/fonts/dm-sans-regular.woff2"));
        assert!(is_public_asset("/vendor/leaflet/leaflet.css"));
        assert!(!is_public_asset("/site/photos/zone.jpg"));
        assert!(!is_public_asset("/api/v1/snapshot"));
        assert!(!is_public_asset("/zones"));
        // Nested paths with asset extensions are not root files.
        assert!(!is_public_asset("/site/photos/x.png"));
    }

    #[test]
    fn privileged_path_classification() {
        // Config writes are privileged on every state-changing method, both
        // prefixes.
        assert!(is_privileged_path(&Method::PUT, "/api/config"));
        assert!(is_privileged_path(&Method::PUT, "/api/v1/config"));
        assert!(is_privileged_path(&Method::PUT, "/api/config/raw"));
        assert!(is_privileged_path(&Method::POST, "/api/config/rollback"));
        assert!(is_privileged_path(&Method::POST, "/api/config/put_back"));
        assert!(is_privileged_path(&Method::POST, "/api/v1/config/preview"));
        // GET /config/raw is privileged (full-surface editor read).
        assert!(is_privileged_path(&Method::GET, "/api/config/raw"));
        assert!(is_privileged_path(&Method::GET, "/api/v1/config/raw"));
        // ALL backup methods are privileged: the download exfiltrates
        // config + DB, restore writes.
        assert!(is_privileged_path(&Method::GET, "/api/v1/backup"));
        assert!(is_privileged_path(&Method::POST, "/api/v1/backup/restore"));
        assert!(is_privileged_path(&Method::GET, "/api/v1/backup/snapshots"));
        assert!(is_privileged_path(&Method::GET, "/api/v1/backup/last"));
        assert!(is_privileged_path(&Method::GET, "/api/backup"));

        // Irrigation actuation is privileged: POST /irrigation/action opens valves.
        assert!(is_privileged_path(&Method::POST, "/api/irrigation/action"));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/irrigation/action"
        ));

        // Push subscribe/unsubscribe + photo upload are privileged in the
        // disabled default (anonymous internet must not seed subscriptions or
        // fill disk). Both prefixes; POST only.
        assert!(is_privileged_path(&Method::POST, "/api/push/subscribe"));
        assert!(is_privileged_path(&Method::POST, "/api/v1/push/subscribe"));
        assert!(is_privileged_path(&Method::POST, "/api/push/preferences"));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/push/preferences/read"
        ));
        assert!(is_privileged_path(&Method::POST, "/api/push/unsubscribe"));
        assert!(is_privileged_path(&Method::POST, "/api/v1/push/test"));
        assert!(is_privileged_path(&Method::POST, "/api/zones/photo"));
        assert!(is_privileged_path(&Method::POST, "/api/v1/zones/photo"));
        // The notification test makes the server send, with a stored token.
        assert!(is_privileged_path(&Method::POST, "/api/notifications/test"));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/notifications/test"
        ));
        // The tuning-report Apply persists a ZoneConfig field: a config
        // write under /api/config, privileged automatically on the
        // state-changing method, both prefixes. Pinned so a future route
        // move cannot silently drop the gate.
        assert!(is_privileged_path(&Method::POST, "/api/config/zones/apply"));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/config/zones/apply"
        ));
        assert!(!is_privileged_path(&Method::GET, "/api/config/zones/apply"));
        // The tuning report itself is a read like the other history GETs.
        assert!(!is_privileged_path(
            &Method::GET,
            "/api/v1/irrigation/tuning"
        ));
        // Dismiss/undismiss mutate persisted operator preferences (incl.
        // the weekly push trigger): privileged like zones/apply, both
        // prefixes, state-changing methods only.
        assert!(is_privileged_path(
            &Method::POST,
            "/api/irrigation/tuning/dismiss"
        ));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/irrigation/tuning/dismiss"
        ));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/irrigation/tuning/undismiss"
        ));
        assert!(!is_privileged_path(
            &Method::GET,
            "/api/v1/irrigation/tuning/dismiss"
        ));
        // The soil opt-in offer's dismissal is the same kind of persisted
        // operator preference; its state read stays open like the report.
        assert!(is_privileged_path(
            &Method::POST,
            "/api/irrigation/soil-invite/dismiss"
        ));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/irrigation/soil-invite/dismiss"
        ));
        assert!(!is_privileged_path(
            &Method::GET,
            "/api/v1/irrigation/soil-invite"
        ));

        // Retiring a soil probe persists config, deletes history, and can
        // unregister a gateway channel: an alternate config-write, privileged
        // on the state-changing method across both prefixes.
        assert!(is_privileged_path(
            &Method::POST,
            "/api/sensors/soil/remove"
        ));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/sensors/soil/remove"
        ));
        // But the sensor READ surface it sits beside stays LAN-friendly.
        assert!(!is_privileged_path(&Method::GET, "/api/sensors/soil"));
        assert!(!is_privileged_path(&Method::GET, "/api/sensors/discovered"));
        assert!(!is_privileged_path(
            &Method::GET,
            "/api/sensors/soil/remove"
        ));
        // The vapid-key READ stays public (the frontend needs it before any
        // subscription exists).
        assert!(!is_privileged_path(&Method::GET, "/api/push/vapid-key"));
        assert!(!is_privileged_path(&Method::GET, "/api/push/subscribe"));

        // NOT privileged: the redacted ordinary config GET + the normal
        // read/snapshot surface stay LAN-friendly.
        assert!(!is_privileged_path(&Method::GET, "/api/config"));
        assert!(!is_privileged_path(&Method::GET, "/api/v1/config"));
        // The dry-run preview does not actuate and stays open.
        assert!(!is_privileged_path(
            &Method::POST,
            "/api/irrigation/simulate"
        ));
        assert!(!is_privileged_path(&Method::GET, "/api/irrigation/action"));
        assert!(!is_privileged_path(&Method::GET, "/api/config/schema"));
        assert!(!is_privileged_path(&Method::GET, "/api/config/snapshots"));
        assert!(!is_privileged_path(&Method::GET, "/api/config/validate"));
        assert!(!is_privileged_path(&Method::GET, "/api/v1/snapshot"));
        assert!(!is_privileged_path(
            &Method::GET,
            "/api/v1/irrigation/stream"
        ));
        assert!(!is_privileged_path(&Method::GET, "/zones"));
        // HEAD/OPTIONS on config are not state-changing.
        assert!(!is_privileged_path(&Method::OPTIONS, "/api/config"));
        assert!(!is_privileged_path(&Method::HEAD, "/api/config"));
        // A lookalike path is not the backup surface.
        assert!(!is_privileged_path(&Method::GET, "/api/backupsomething"));
    }

    #[test]
    fn wizard_config_write_paths_are_privileged() {
        // The wizard's three config-write surfaces persist/stage the same
        // localsky.toml as /api/config, so they clear the same bar. Both
        // /api and /api/v1 prefixes.
        // apply: POST writes the whole config.
        assert!(is_privileged_path(&Method::POST, "/api/wizard/apply"));
        assert!(is_privileged_path(&Method::POST, "/api/v1/wizard/apply"));
        // draft: PUT stages, DELETE clears.
        assert!(is_privileged_path(&Method::PUT, "/api/wizard/draft"));
        assert!(is_privileged_path(&Method::PUT, "/api/v1/wizard/draft"));
        assert!(is_privileged_path(&Method::DELETE, "/api/wizard/draft"));
        assert!(is_privileged_path(&Method::DELETE, "/api/v1/wizard/draft"));
        // seed_current: POST mirrors live config into a draft.
        assert!(is_privileged_path(
            &Method::POST,
            "/api/wizard/seed_current"
        ));
        assert!(is_privileged_path(
            &Method::POST,
            "/api/v1/wizard/seed_current"
        ));

        // NOT privileged: GET draft + GET state are ordinary reads (the
        // wizard UI loads them); they stay LAN-friendly.
        assert!(!is_privileged_path(&Method::GET, "/api/wizard/draft"));
        assert!(!is_privileged_path(&Method::GET, "/api/v1/wizard/draft"));
        assert!(!is_privileged_path(&Method::GET, "/api/wizard/state"));

        // NOT privileged here: the probe/test/scan/discover endpoints keep
        // ProbeGuard for LAN onboarding, so the privileged gate must NOT
        // sweep them in (that would be redundant and could double-gate).
        assert!(!is_privileged_path(
            &Method::POST,
            "/api/wizard/test_source"
        ));
        assert!(!is_privileged_path(
            &Method::POST,
            "/api/wizard/test_controller"
        ));
        assert!(!is_privileged_path(&Method::POST, "/api/wizard/test_llm"));
        assert!(!is_privileged_path(&Method::POST, "/api/wizard/scan_zones"));
        assert!(!is_privileged_path(&Method::POST, "/api/wizard/probe_soil"));
        assert!(!is_privileged_path(&Method::GET, "/api/wizard/discover"));
        assert!(!is_privileged_path(&Method::GET, "/api/wizard/geocode"));

        // Wrong method on a config-write path is not privileged: POST /draft
        // is not a draft route (the draft router has no POST), and PUT
        // /apply / PUT /seed_current are not real routes either.
        assert!(!is_privileged_path(&Method::POST, "/api/wizard/draft"));
        assert!(!is_privileged_path(&Method::PUT, "/api/wizard/apply"));
        assert!(!is_privileged_path(&Method::HEAD, "/api/wizard/draft"));
        // A lookalike path is not the wizard config-write surface.
        assert!(!is_privileged_path(&Method::POST, "/api/wizard/applyx"));
        assert!(!is_privileged_path(&Method::POST, "/api/wizardly/apply"));
    }

    #[test]
    fn quick_run_actuation_is_privileged_on_both_api_prefixes() {
        for prefix in ["/api", "/api/v1"] {
            for suffix in [
                "/irrigation/quick-run",
                "/irrigation/quick-run/stop",
                "/irrigation/notification-stop",
            ] {
                let path = format!("{prefix}{suffix}");
                assert!(is_privileged_path(&Method::POST, &path));
                assert!(!is_privileged_path(&Method::GET, &path));
            }
        }
    }

    #[test]
    fn fresh_install_lan_wizard_admitted_public_refused() {
        // Models the shipped fresh-install default: AuthMode Disabled, no
        // trusted_networks configured. The gate that runs on the wizard's
        // config-write routes is: is_privileged_path() && (vouched-by-IP ||
        // valid credential). Here we assert the IP branch directly, since
        // that is what a credential-less fresh-install owner relies on.
        let fresh = AuthPolicy {
            required: false,
            session_ttl_days: 30,
            trusted: vec![],
            trusted_proxies: vec![],
            trusted_origins: vec![],
            proxy_auth_header: None,
            proxy_auth_allow: vec![],
        };

        // The wizard config-write routes a fresh-install owner drives.
        let write_routes = [
            (Method::POST, "/api/wizard/apply"),
            (Method::PUT, "/api/wizard/draft"),
            (Method::DELETE, "/api/wizard/draft"),
            (Method::POST, "/api/wizard/seed_current"),
            (Method::POST, "/api/v1/wizard/apply"),
            (Method::PUT, "/api/v1/wizard/draft"),
        ];

        let lan_owner: IpAddr = "10.0.0.50".parse().unwrap();
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let public: IpAddr = "203.0.113.5".parse().unwrap();

        for (method, path) in &write_routes {
            // The route is privileged (so the gate engages)...
            assert!(
                is_privileged_path(method, path),
                "{method} {path} must be privileged"
            );
            // ...and a private-LAN owner IP is vouched without a credential,
            // so the fresh-install LAN wizard still works.
            assert!(
                privileged_caller_vouched_proxied(&lan_owner, &fresh, false),
                "fresh-install LAN owner must drive {method} {path}"
            );
            // Loopback (same-box proxy / CLI) is vouched too.
            assert!(privileged_caller_vouched_proxied(&loopback, &fresh, false));
            // A public anonymous caller is REFUSED by IP: it then falls
            // through to the credential check (which it has none for).
            assert!(
                !privileged_caller_vouched_proxied(&public, &fresh, false),
                "public anonymous caller must be refused on {method} {path}"
            );
        }
    }

    #[test]
    fn required_mode_raises_bar_on_wizard_writes() {
        // Once the operator opts into Required mode, a bare private-LAN IP no
        // longer suffices on the wizard config-write gate: only an explicit
        // trusted_networks / loopback match passes without a credential
        // (mirroring /api/config). A real credential is still accepted by the
        // gate's fallback (not modeled here; this asserts the IP branch).
        let required_no_trust = AuthPolicy {
            required: true,
            session_ttl_days: 30,
            trusted: vec![],
            trusted_proxies: vec![],
            trusted_origins: vec![],
            proxy_auth_header: None,
            proxy_auth_allow: vec![],
        };
        let lan: IpAddr = "10.0.0.50".parse().unwrap();
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        // Bare LAN IP is NOT vouched in Required mode without trusted_networks.
        assert!(!privileged_caller_vouched_proxied(
            &lan,
            &required_no_trust,
            false
        ));
        // Loopback still passes (same-box owner).
        assert!(privileged_caller_vouched_proxied(
            &loopback,
            &required_no_trust,
            false
        ));

        // With the LAN explicitly trusted, it is vouched again even in
        // Required mode.
        let required_trusted = AuthPolicy {
            required: true,
            session_ttl_days: 30,
            trusted: vec!["10.0.0.0/24".parse().unwrap()],
            trusted_proxies: vec![],
            trusted_origins: vec![],
            proxy_auth_header: None,
            proxy_auth_allow: vec![],
        };
        assert!(privileged_caller_vouched_proxied(
            &lan,
            &required_trusted,
            false
        ));
    }

    #[test]
    fn unconfigured_proxy_drops_private_ip_vouching_on_privileged_gate() {
        // Proxy hardening. In the shipped default (Disabled, no
        // trusted_proxies) a reverse proxy in front makes every forwarded
        // request arrive with the PROXY's private peer IP. Without the proxy
        // caveat, that peer would be vouched as a LAN owner and hand an
        // internet caller the full privileged surface (backup = secrets + DB).
        let fresh = AuthPolicy {
            required: false,
            session_ttl_days: 30,
            trusted: vec![],
            trusted_proxies: vec![],
            trusted_origins: vec![],
            proxy_auth_header: None,
            proxy_auth_allow: vec![],
        };
        let proxy_peer: IpAddr = "172.18.0.2".parse().unwrap(); // e.g. a docker-network proxy
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();

        // Direct LAN (no proxy detected): still vouched, the fresh-install case.
        assert!(privileged_caller_vouched_proxied(
            &proxy_peer,
            &fresh,
            false
        ));
        // Proxy detected but unconfigured: the private peer is NO LONGER
        // vouched, so the request falls through to credential-or-refuse.
        assert!(!privileged_caller_vouched_proxied(
            &proxy_peer,
            &fresh,
            true
        ));
        // Loopback still passes even behind a proxy (same-box owner / CLI /
        // healthcheck): it is genuine trust, not the ambiguous private peer.
        assert!(privileged_caller_vouched_proxied(&loopback, &fresh, true));

        // Once the operator sets trusted_proxies, the caveat no longer applies
        // (proxied_but_unconfigured is false), so a real forwarded LAN client
        // resolved from XFF is vouched again.
        let configured = AuthPolicy {
            trusted_proxies: vec!["172.18.0.0/16".parse().unwrap()],
            ..fresh.clone()
        };
        let lan_client: IpAddr = "10.0.0.50".parse().unwrap();
        // proxied=false here because trusted_proxies is non-empty at the call
        // site (proxied_but_unconfigured returns false), so vouching holds.
        assert!(privileged_caller_vouched_proxied(
            &lan_client,
            &configured,
            false
        ));

        // And an explicit trusted_networks match survives the caveat too.
        let trusted_net = AuthPolicy {
            trusted: vec!["10.0.0.0/24".parse().unwrap()],
            ..fresh.clone()
        };
        assert!(privileged_caller_vouched_proxied(
            &lan_client,
            &trusted_net,
            true
        ));
    }

    #[test]
    fn proxied_but_unconfigured_detects_forwarding_headers() {
        let empty = AuthPolicy {
            required: false,
            session_ttl_days: 30,
            trusted: vec![],
            trusted_proxies: vec![],
            trusted_origins: vec![],
            proxy_auth_header: None,
            proxy_auth_allow: vec![],
        };
        // No forwarding header: not proxied.
        let mut h = header::HeaderMap::new();
        assert!(!proxied_but_unconfigured(&h, &empty));
        // X-Forwarded-For present, no trusted_proxies: proxied+unconfigured.
        h.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert!(proxied_but_unconfigured(&h, &empty));
        // Same header, but trusted_proxies configured: NOT unconfigured.
        let configured = AuthPolicy {
            trusted_proxies: vec!["172.18.0.0/16".parse().unwrap()],
            ..empty.clone()
        };
        assert!(!proxied_but_unconfigured(&h, &configured));
        // The RFC 7239 `Forwarded` header also counts.
        let mut h2 = header::HeaderMap::new();
        h2.insert("forwarded", HeaderValue::from_static("for=203.0.113.9"));
        assert!(proxied_but_unconfigured(&h2, &empty));
    }

    #[test]
    fn token_admin_path_classification() {
        // Mint: POST to the collection root, both prefixes.
        assert!(is_token_admin_path(&Method::POST, "/api/auth/tokens"));
        assert!(is_token_admin_path(&Method::POST, "/api/v1/auth/tokens"));
        // Revoke: DELETE /tokens/{id}, both prefixes.
        assert!(is_token_admin_path(&Method::DELETE, "/api/auth/tokens/7"));
        assert!(is_token_admin_path(
            &Method::DELETE,
            "/api/v1/auth/tokens/7"
        ));
        // GET (list metadata) is NOT token-admin: it stays on the ordinary
        // auth path. Only mint/revoke are the keys-to-the-kingdom routes.
        assert!(!is_token_admin_path(&Method::GET, "/api/auth/tokens"));
        assert!(!is_token_admin_path(&Method::GET, "/api/v1/auth/tokens"));
        // DELETE on the bare collection (no id) is not a revoke route.
        assert!(!is_token_admin_path(&Method::DELETE, "/api/auth/tokens"));
        // POST to a child path is not the mint route.
        assert!(!is_token_admin_path(&Method::POST, "/api/auth/tokens/7"));
        // Other auth endpoints are untouched by this gate.
        assert!(!is_token_admin_path(&Method::POST, "/api/auth/login"));
        assert!(!is_token_admin_path(&Method::POST, "/api/auth/setup"));
        // A lookalike path is not the token surface.
        assert!(!is_token_admin_path(
            &Method::POST,
            "/api/auth/tokensomething"
        ));
    }

    #[test]
    fn private_or_loopback_recognition() {
        // Loopback + RFC1918 are "the LAN we trust in disabled mode".
        assert!(is_private_or_loopback(&"127.0.0.1".parse().unwrap()));
        assert!(is_private_or_loopback(&"172.16.5.20".parse().unwrap()));
        assert!(is_private_or_loopback(&"172.16.5.9".parse().unwrap()));
        assert!(is_private_or_loopback(&"10.0.0.20".parse().unwrap())); // a private reverse-proxy hop
        assert!(is_private_or_loopback(&"::1".parse().unwrap()));
        assert!(is_private_or_loopback(&"fc00::1234".parse().unwrap()));
        assert!(is_private_or_loopback(&"::ffff:10.0.0.50".parse().unwrap()));
        // Public internet addresses are NOT trusted: the gate refuses them.
        assert!(!is_private_or_loopback(&"203.0.113.5".parse().unwrap()));
        assert!(!is_private_or_loopback(&"8.8.8.8".parse().unwrap()));
        assert!(!is_private_or_loopback(&"172.32.0.1".parse().unwrap())); // just outside 172.16/12
        assert!(!is_private_or_loopback(&"2606:4700::1".parse().unwrap()));
    }

    #[test]
    fn endpoint_classification() {
        assert!(is_auth_endpoint("/api/v1/auth/login"));
        assert!(is_auth_endpoint("/login"));
        assert!(!is_auth_endpoint("/api/v1/auth/tokens"));
        assert!(is_info("/api/v1/info"));
        assert!(is_health("/api/v1/health"));
        assert!(is_metrics("/metrics"));
        assert!(!is_metrics("/metrics/x"));
        assert!(!is_metrics("/api/metrics"));
        assert!(is_wizard_surface("/setup/controllers"));
        assert!(is_wizard_surface("/api/v1/wizard/draft"));
        // Bundled docs are public; the exemption is a precise prefix.
        assert!(is_docs("/docs"));
        assert!(is_docs("/docs/"));
        assert!(is_docs("/docs/controllers"));
        assert!(is_docs("/docs/css/general.css"));
        assert!(!is_docs("/docsomething"));
        assert!(!is_docs("/api/docs"));
    }

    #[test]
    fn refresher_reverts_to_disabled_on_notfound() {
        use crate::config::schema::{AuthConfig, AuthMode, Config};
        use crate::ports::config_store::ConfigStoreError;

        // Present config with required mode -> policy required.
        let mut cfg = Config::default();
        cfg.auth.mode = AuthMode::Required;
        let p =
            AuthRuntime::policy_for_load_result(Ok(cfg)).expect("present config rebuilds policy");
        assert!(p.required);

        // NotFound -> explicit revert to disabled (the ACCT-02 invariant):
        // an in-memory required must not survive the config disappearing.
        let p = AuthRuntime::policy_for_load_result(Err(ConfigStoreError::NotFound))
            .expect("NotFound yields a (disabled) policy, not a keep");
        assert!(!p.required, "NotFound must revert to disabled");

        // Transient error -> keep last good (None), never silently drop auth.
        assert!(
            AuthRuntime::policy_for_load_result(Err(ConfigStoreError::io(
                &std::io::Error::from(std::io::ErrorKind::PermissionDenied),
                "test config load"
            )))
            .is_none(),
            "transient read error must keep the last good policy"
        );

        // Sanity: a disabled config maps to disabled.
        let mut disabled = Config::default();
        disabled.auth = AuthConfig::default();
        let p = AuthRuntime::policy_for_load_result(Ok(disabled)).unwrap();
        assert!(!p.required);
    }

    #[test]
    fn policy_parses_cidrs() {
        let cfg = crate::config::schema::AuthConfig {
            mode: AuthMode::Required,
            session_ttl_days: 30,
            trusted_networks: vec!["10.1.2.0/24".into(), "garbage".into()],
            trusted_proxies: vec!["172.18.0.0/16".into(), "nonsense".into()],
            trusted_origins: vec!["https://dash.example.com".into()],
            proxy_auth_header: Some("  X-Auth-Request-Email  ".into()),
            proxy_auth_allow: vec!["owner@example.com".into()],
        };
        let p = AuthRuntime::policy_from_cfg(&cfg);
        assert!(p.required);
        assert_eq!(p.trusted.len(), 1);
        // The header name is trimmed; a whitespace-only name would be None.
        assert_eq!(p.proxy_auth_header.as_deref(), Some("X-Auth-Request-Email"));
        assert_eq!(p.proxy_auth_allow.len(), 1);
        assert!(p.trusted[0].contains(&"10.1.2.50".parse::<IpAddr>().unwrap()));
        assert!(!p.trusted[0].contains(&"172.16.0.1".parse::<IpAddr>().unwrap()));
        assert_eq!(p.trusted_proxies.len(), 1);
        assert_eq!(p.trusted_origins.len(), 1);
    }

    fn req_with_peer(peer: &str, xff: Option<&str>) -> Request<Body> {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/auth/login")
            .body(Body::empty())
            .unwrap();
        if let Some(xff) = xff {
            req.headers_mut()
                .insert("x-forwarded-for", HeaderValue::from_str(xff).unwrap());
        }
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(
                peer.parse().unwrap(),
                40000,
            )));
        req
    }

    #[test]
    fn spoofed_xff_from_untrusted_peer_is_ignored() {
        // Attacker on the WAN claims to be on the trusted LAN via XFF.
        let req = req_with_peer("203.0.113.5", Some("10.0.0.10"));
        let ip = client_ip(&req, &[]).unwrap();
        assert_eq!(ip, "203.0.113.5".parse::<IpAddr>().unwrap());
        // Even with proxies configured, a peer outside the list keeps
        // its own address.
        let proxies = vec!["172.18.0.0/16".parse::<ipnet::IpNet>().unwrap()];
        let ip = client_ip(&req, &proxies).unwrap();
        assert_eq!(ip, "203.0.113.5".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn xff_honored_from_trusted_proxy_takes_last_untrusted_hop() {
        let proxies = vec!["172.18.0.0/16".parse::<ipnet::IpNet>().unwrap()];
        // client -> evil-claimed hop -> real client -> our proxy chain.
        let req = req_with_peer("172.18.0.2", Some("10.9.9.9, 198.51.100.7, 172.18.0.3"));
        let ip = client_ip(&req, &proxies).unwrap();
        // 172.18.0.3 is a trusted hop (skipped); 198.51.100.7 is the
        // last untrusted hop; 10.9.9.9 is client-forgeable and ignored.
        assert_eq!(ip, "198.51.100.7".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn trusted_proxy_without_xff_falls_back_to_peer() {
        let proxies = vec!["172.18.0.0/16".parse::<ipnet::IpNet>().unwrap()];
        let req = req_with_peer("172.18.0.2", None);
        let ip = client_ip(&req, &proxies).unwrap();
        assert_eq!(ip, "172.18.0.2".parse::<IpAddr>().unwrap());
        // Garbage XFF also falls back to the peer.
        let req = req_with_peer("172.18.0.2", Some("not-an-ip"));
        let ip = client_ip(&req, &proxies).unwrap();
        assert_eq!(ip, "172.18.0.2".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn origin_check_blocks_cross_origin_writes() {
        let none: &[String] = &[];
        // Same-origin passes (typical browser request).
        assert!(origin_allowed(
            "http://10.0.0.20:3000",
            Some("10.0.0.20:3000"),
            None,
            none
        ));
        // Cross-origin (hostile site, DNS rebinding) rejected.
        assert!(!origin_allowed(
            "http://evil.example",
            Some("10.0.0.20:3000"),
            None,
            none
        ));
        // Opaque "null" origin rejected.
        assert!(!origin_allowed("null", Some("10.0.0.20:3000"), None, none));
        // Reverse proxy: X-Forwarded-Host carries the public name.
        assert!(origin_allowed(
            "https://sky.example.com",
            Some("10.0.0.20:3000"),
            Some("sky.example.com"),
            none
        ));
        // Explicit trusted origin passes despite the Host mismatch.
        let trusted = vec!["https://dash.example.com".to_string()];
        assert!(origin_allowed(
            "https://dash.example.com",
            Some("10.0.0.20:3000"),
            None,
            &trusted
        ));
    }

    #[test]
    fn offline_shell_and_icons_are_public_assets() {
        // sw.template.js PRECACHE fetches these with no credentials at
        // install time; gating them fails the whole precache (no offline
        // shell, no push-notification icons) on an auth-required instance.
        assert!(is_public_asset("/offline.html"));
        assert!(is_public_asset("/icons/icon-192.png"));
        assert!(is_public_asset("/icons/badge-96.png"));
        assert!(is_public_asset("/icons/nested/anything.svg"));
        // Lookalikes are NOT swept in.
        assert!(!is_public_asset("/offline.html/evil"));
        assert!(!is_public_asset("/iconsx/icon.png"));
        assert!(!is_public_asset("/api/icons/icon.png"));
    }

    // ── enforce() end-to-end (in-memory oneshot, no HTTP server) ──
    //
    // The gate is exercised through the real middleware layering
    // (Router::fallback(200) + from_fn_with_state(enforce)), driving the
    // COMPOSED order: origin check -> token-admin gate -> privileged gate ->
    // mode gate -> credential precedence. The router answers 200 to
    // everything, so any non-200 is the middleware's decision.

    use tower::ServiceExt;

    /// A live AuthRuntime over an in-memory SQLite DB (same shape as
    /// store.rs's test helper), with the given mode and no trusted
    /// networks / proxies / origins. Returns the shared connection so a
    /// test can backdate session rows.
    fn auth_runtime(required: bool) -> (Arc<AuthRuntime>, Arc<Mutex<rusqlite::Connection>>) {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::persistence::run_migrations(&mut conn).unwrap();
        let db = Arc::new(Mutex::new(conn));
        let rt = Arc::new(AuthRuntime::new(AuthStore::new(db.clone())));
        rt.policy.store(Arc::new(AuthPolicy {
            required,
            session_ttl_days: 30,
            trusted: vec![],
            trusted_proxies: vec![],
            trusted_origins: vec![],
            proxy_auth_header: None,
            proxy_auth_allow: vec![],
        }));
        (rt, db)
    }

    /// enforce() layered over a catch-all 200 router.
    fn gated_app(rt: Arc<AuthRuntime>) -> axum::Router {
        axum::Router::new()
            .fallback(|| async { "ok" })
            .layer(axum::middleware::from_fn_with_state(rt, enforce))
    }

    /// Request with a socket peer (what client_ip reads absent trusted
    /// proxies) and optional extra headers.
    fn gated_req(
        method: Method,
        path: &str,
        peer: &str,
        headers: &[(&str, &str)],
    ) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let mut req = builder.body(Body::empty()).unwrap();
        req.extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(
                peer.parse().unwrap(),
                40000,
            )));
        req
    }

    #[tokio::test]
    async fn supervisor_ingress_admits_setup_without_trusting_spoofed_headers() {
        for with_store in [true, false] {
            for required in [false, true] {
                for supervised in [false, true] {
                    let app = if with_store {
                        let (mut rt, _db) = auth_runtime(required);
                        Arc::get_mut(&mut rt).unwrap().supervised = supervised;
                        gated_app(rt)
                    } else {
                        let mut gate = NoStoreGate::new();
                        gate.supervised = supervised;
                        gate.policy.store(Arc::new(AuthPolicy {
                            required,
                            ..Default::default()
                        }));
                        axum::Router::new().fallback(|| async { "ok" }).layer(
                            axum::middleware::from_fn_with_state(Arc::new(gate), enforce_no_store),
                        )
                    };
                    for peer in ["172.30.32.2", "172.30.33.5", "203.0.113.5"] {
                        for prefix in [
                            "/api/hassio_ingress/lab_token",
                            "",
                            "/unrelated",
                            "/api/hassio_ingress/../spoof",
                        ] {
                            let req = gated_req(
                                Method::PUT,
                                "/api/wizard/draft",
                                peer,
                                &[
                                    ("x-forwarded-for", "172.30.32.2"),
                                    ("x-ingress-path", prefix),
                                ],
                            );
                            let allowed = supervised
                                && !required
                                && peer == "172.30.32.2"
                                && prefix == "/api/hassio_ingress/lab_token";
                            let response = app.clone().oneshot(req).await.unwrap();
                            assert_eq!(response.status(), if allowed { StatusCode::OK } else { StatusCode::UNAUTHORIZED },
                                "store={with_store}, required={required}, supervised={supervised}, peer={peer}, prefix={prefix}");
                        }
                    }
                    // Supervisor admission never creates a LocalSky owner identity.
                    let response = app
                        .oneshot(gated_req(
                            Method::POST,
                            "/api/auth/tokens",
                            "172.30.32.2",
                            &[("x-ingress-path", "/api/hassio_ingress/lab_token")],
                        ))
                        .await
                        .unwrap();
                    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
                }
            }
        }
    }

    /// The settings summary, and the HEAD the feedback sheet asks before it
    /// offers one, are refused wherever the diagnostics bundle is.
    #[tokio::test]
    async fn the_settings_summary_is_refused_as_the_bundle_is() {
        // (sign-in required, peer, expected), none of them signed in.
        for (required, peer, expect) in [
            (false, "10.0.0.50", StatusCode::OK),
            (false, "203.0.113.5", StatusCode::UNAUTHORIZED),
            (true, "10.0.0.50", StatusCode::UNAUTHORIZED),
            (true, "203.0.113.5", StatusCode::UNAUTHORIZED),
        ] {
            let (rt, _db) = auth_runtime(required);
            let app = gated_app(rt);
            for (method, path) in [
                (Method::GET, "/api/v1/diagnostics"),
                (Method::HEAD, "/api/v1/diagnostics"),
                (Method::GET, "/api/v1/diagnostics/summary"),
                (Method::GET, "/api/diagnostics/summary"),
            ] {
                let req = gated_req(method.clone(), path, peer, &[]);
                let resp = app.clone().oneshot(req).await.unwrap();
                assert_eq!(
                    resp.status(),
                    expect,
                    "{method} {path} from {peer}, sign-in required: {required}"
                );
            }
        }
    }

    /// The kept radar pictures: this install's own people while sign-in is
    /// off, and with sign-in required the rule of every other read.
    #[tokio::test]
    async fn the_kept_radar_pictures_are_for_this_installs_own_people() {
        let xff = [("x-forwarded-for", "10.0.0.50")];
        // (sign-in required, peer, headers, expected), none of them signed in.
        let cases: [(bool, &str, &[(&str, &str)], StatusCode); 8] = [
            (false, "203.0.113.5", &[], StatusCode::UNAUTHORIZED),
            (false, "203.0.113.5", &xff, StatusCode::UNAUTHORIZED),
            (false, "10.0.0.50", &[], StatusCode::OK),
            (false, "127.0.0.1", &[], StatusCode::OK),
            // Behind a proxy nobody declared, the address is the proxy's.
            (false, "10.0.0.2", &xff, StatusCode::UNAUTHORIZED),
            (true, "203.0.113.5", &[], StatusCode::UNAUTHORIZED),
            (true, "10.0.0.50", &[], StatusCode::UNAUTHORIZED),
            // As on every ordinary read, also from the same machine.
            (true, "127.0.0.1", &[], StatusCode::UNAUTHORIZED),
        ];
        let paths = [
            "/api/v1/radar/frames/librewxr",
            "/api/v1/radar/tiles",
            "/api/v1/radar/tiles/librewxr/v2/radar/1/512/1/0/0/2/1_1.png",
        ];
        for (required, peer, headers, expect) in cases {
            let (rt, _db) = auth_runtime(required);
            let app = gated_app(rt.clone());
            for path in paths {
                let req = gated_req(Method::GET, path, peer, headers);
                let resp = app.clone().oneshot(req).await.unwrap();
                assert_eq!(
                    resp.status(),
                    expect,
                    "{path} from {peer} with {headers:?}, sign-in required: {required}"
                );
            }
            // The map data beside them stays an ordinary read.
            let req = gated_req(Method::GET, "/api/v1/radar/precip", peer, headers);
            let resp = app.clone().oneshot(req).await.unwrap();
            assert_eq!(resp.status() == StatusCode::OK, !required, "{peer}");

            if (required, peer, headers.len()) != (false, "203.0.113.5", 0) {
                continue;
            }
            // A credential passes from anywhere.
            let uid = rt
                .store
                .create_user("owner", "hunter22valid")
                .await
                .unwrap();
            let token = rt.store.create_api_token(uid, "map").await.unwrap();
            let bearer = format!("Bearer {token}");
            for path in paths {
                let req = gated_req(
                    Method::GET,
                    path,
                    peer,
                    &[("authorization", bearer.as_str())],
                );
                let resp = app.clone().oneshot(req).await.unwrap();
                assert_eq!(
                    resp.status(),
                    StatusCode::OK,
                    "{path} from {peer}, signed in"
                );
            }
        }

        // Without a database nobody can sign in: the network rule alone.
        let app = axum::Router::new().fallback(|| async { "ok" }).layer(
            axum::middleware::from_fn_with_state(Arc::new(NoStoreGate::new()), enforce_no_store),
        );
        for path in paths {
            for (peer, expect) in [
                ("203.0.113.5", StatusCode::UNAUTHORIZED),
                ("10.0.0.50", StatusCode::OK),
            ] {
                let req = gated_req(Method::GET, path, peer, &[]);
                let resp = app.clone().oneshot(req).await.unwrap();
                assert_eq!(resp.status(), expect, "{path} from {peer}, no database");
            }
        }
    }

    #[tokio::test]
    async fn enforce_disabled_mode_privileged_matrix() {
        let (rt, _db) = auth_runtime(false);
        let app = gated_app(rt);

        // (method, path, peer, expected, why): Disabled mode, no credential.
        let cases: &[(Method, &str, &str, StatusCode, &str)] = &[
            (
                Method::PUT,
                "/api/config",
                "203.0.113.5",
                StatusCode::UNAUTHORIZED,
                "privileged config write refused for anonymous PUBLIC even in Disabled mode",
            ),
            (
                Method::PUT,
                "/api/config",
                "127.0.0.1",
                StatusCode::OK,
                "loopback is vouched on the privileged gate",
            ),
            (
                Method::PUT,
                "/api/config",
                "10.0.0.50",
                StatusCode::OK,
                "a private-LAN caller is vouched in the Disabled default",
            ),
            (
                Method::GET,
                "/api/config/raw",
                "203.0.113.5",
                StatusCode::UNAUTHORIZED,
                "raw-config GET is privileged and refused for public-anonymous",
            ),
            (
                Method::GET,
                "/api/v1/backup",
                "203.0.113.5",
                StatusCode::UNAUTHORIZED,
                "backup surface refused for public-anonymous",
            ),
            (
                Method::GET,
                "/api/v1/backup/last",
                "203.0.113.5",
                StatusCode::UNAUTHORIZED,
                "the last automatic backup refused for a caller who is not signed in",
            ),
            (
                Method::GET,
                "/api/v1/backup",
                "10.0.0.7",
                StatusCode::OK,
                "backup surface admitted for a private-LAN caller in Disabled mode",
            ),
            (
                Method::POST,
                "/api/irrigation/action",
                "203.0.113.5",
                StatusCode::UNAUTHORIZED,
                "valve actuation refused for public-anonymous",
            ),
            (
                Method::POST,
                "/api/v1/notifications/test",
                "203.0.113.5",
                StatusCode::UNAUTHORIZED,
                "a notification test refused for a caller without a session",
            ),
            (
                Method::GET,
                "/api/v1/snapshot",
                "203.0.113.5",
                StatusCode::OK,
                "ordinary reads stay anonymous in Disabled mode, even from public",
            ),
            (
                Method::GET,
                "/zones",
                "203.0.113.5",
                StatusCode::OK,
                "app pages stay open in Disabled mode",
            ),
        ];
        for (method, path, peer, expect, why) in cases {
            let resp = app
                .clone()
                .oneshot(gated_req(method.clone(), path, peer, &[]))
                .await
                .unwrap();
            assert_eq!(resp.status(), *expect, "{method} {path} from {peer}: {why}");
        }

        // A public peer claiming a LAN address via XFF stays refused: with
        // no trusted_proxies configured the header is ignored entirely.
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "203.0.113.5",
                &[("x-forwarded-for", "10.0.0.50")],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "spoofed XFF from an untrusted public peer must not vouch the caller"
        );
    }

    #[tokio::test]
    async fn enforce_token_admin_requires_real_credential_even_loopback_disabled() {
        let (rt, _db) = auth_runtime(false);
        let app = gated_app(rt.clone());

        // Loopback + Disabled is the MOST permissive posture; mint/revoke
        // still refuse without a real credential (LS-API-06): IP vouching
        // never applies to token admin.
        for (method, path) in [
            (Method::POST, "/api/auth/tokens"),
            (Method::POST, "/api/v1/auth/tokens"),
            (Method::DELETE, "/api/auth/tokens/7"),
        ] {
            let resp = app
                .clone()
                .oneshot(gated_req(method.clone(), path, "127.0.0.1", &[]))
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::UNAUTHORIZED,
                "{method} {path} must refuse a credential-less loopback caller"
            );
        }

        // A real session is accepted.
        let uid = rt
            .store
            .create_user("owner", "hunter22valid")
            .await
            .unwrap();
        let cookie = rt.store.create_session(uid, 30, None).await.unwrap();
        let cookie_header = format!("{}={}", crate::auth::SESSION_COOKIE, cookie);
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::POST,
                "/api/auth/tokens",
                "127.0.0.1",
                &[("cookie", cookie_header.as_str())],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "a valid session may mint a token"
        );

        // A valid API token (Bearer) is also a real credential here, from
        // any network position.
        let tok = rt.store.create_api_token(uid, "ci").await.unwrap();
        let bearer = format!("Bearer {tok}");
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::POST,
                "/api/auth/tokens",
                "203.0.113.5",
                &[("authorization", bearer.as_str())],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "a valid Bearer token may mint a token"
        );
    }

    #[tokio::test]
    async fn enforce_required_mode_assets_credentials_and_expiry() {
        let (rt, db) = auth_runtime(true);
        let app = gated_app(rt.clone());

        // The SW install-time precache (offline shell + icons) and the
        // hydration assets stay public for an ANONYMOUS PUBLIC caller: a
        // 401 on any of these breaks the precache / hydration wholesale.
        for path in [
            "/offline.html",
            "/icons/icon-192.png",
            "/pkg/localsky_bg.wasm",
            "/sw.js",
        ] {
            let resp = app
                .clone()
                .oneshot(gated_req(Method::GET, path, "203.0.113.5", &[]))
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::OK,
                "{path} must stay public in Required mode"
            );
        }

        // An ordinary API read is refused anonymously with the Bearer
        // challenge; loopback is NOT exempt on ordinary paths in Required
        // mode (only trusted_networks or a credential admits).
        for peer in ["203.0.113.5", "127.0.0.1"] {
            let resp = app
                .clone()
                .oneshot(gated_req(Method::GET, "/api/v1/snapshot", peer, &[]))
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::UNAUTHORIZED,
                "anonymous {peer} must be refused in Required mode"
            );
            assert!(
                resp.headers().contains_key(header::WWW_AUTHENTICATE),
                "401 carries the Bearer challenge"
            );
            assert!(
                resp.extensions().get::<SignedOut>().is_some(),
                "a read nobody signed in for is not a failure"
            );
        }

        // A token that is refused is one: somebody presented a credential.
        for (path, headers) in [
            (
                "/api/v1/snapshot",
                &[("authorization", "Bearer lsk_unknown")][..],
            ),
            ("/api/v1/live/stream?access_token=lsk_unknown", &[][..]),
        ] {
            let resp = app
                .clone()
                .oneshot(gated_req(Method::GET, path, "203.0.113.5", headers))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
            assert!(resp.extensions().get::<SignedOut>().is_none(), "{path}");
        }
        // And so is a write.
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::POST,
                "/api/v1/irrigation/quick-run/stop",
                "203.0.113.5",
                &[],
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(resp.extensions().get::<SignedOut>().is_none());

        // A live session cookie is accepted.
        let uid = rt
            .store
            .create_user("owner", "hunter22valid")
            .await
            .unwrap();
        let cookie = rt.store.create_session(uid, 30, None).await.unwrap();
        let cookie_header = format!("{}={}", crate::auth::SESSION_COOKIE, cookie);
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::GET,
                "/api/v1/snapshot",
                "203.0.113.5",
                &[("cookie", cookie_header.as_str())],
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "a live session is accepted");

        // A live API token is accepted.
        let tok = rt.store.create_api_token(uid, "hacs").await.unwrap();
        let bearer = format!("Bearer {tok}");
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::GET,
                "/api/v1/snapshot",
                "203.0.113.5",
                &[("authorization", bearer.as_str())],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "a live API token is accepted"
        );

        // EXPIRED session: backdate expires_at past now; the SAME cookie is
        // then refused end-to-end (validate_session's expiry predicate).
        {
            let conn = db.lock().await;
            conn.execute(
                "UPDATE auth_sessions SET expires_at = ?1",
                rusqlite::params![chrono::Utc::now().timestamp() - 10],
            )
            .unwrap();
        }
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::GET,
                "/api/v1/snapshot",
                "203.0.113.5",
                &[("cookie", cookie_header.as_str())],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "an expired session must be refused"
        );
        assert!(
            resp.extensions().get::<SignedOut>().is_some(),
            "a page left open past its session is not a failure"
        );
    }

    /// The session-store TTL expiry predicate, tested directly (the
    /// session_lifecycle test never exercises an EXPIRED session): a
    /// session whose expires_at has passed validates to None, and the
    /// rolling-expiry bump can never resurrect it (the bump only applies
    /// to a row the expiry predicate still matches).
    #[tokio::test]
    async fn expired_session_validates_to_none() {
        let (rt, db) = auth_runtime(false);
        let uid = rt
            .store
            .create_user("owner", "hunter22valid")
            .await
            .unwrap();
        let cookie = rt.store.create_session(uid, 30, None).await.unwrap();
        assert_eq!(
            rt.store.validate_session(&cookie, 30).await.unwrap(),
            Some(uid),
            "fresh session validates"
        );

        // Simulate the TTL passing: backdate creation by 31 days and the
        // expiry to just past now.
        let now = chrono::Utc::now().timestamp();
        {
            let conn = db.lock().await;
            conn.execute(
                "UPDATE auth_sessions SET created_at = ?1, last_seen_at = ?1, expires_at = ?2",
                rusqlite::params![now - 31 * 86_400, now - 1],
            )
            .unwrap();
        }
        assert_eq!(
            rt.store.validate_session(&cookie, 30).await.unwrap(),
            None,
            "an expired session must validate to None"
        );
        // Still None on re-validation: no resurrection via the rolling bump.
        assert_eq!(rt.store.validate_session(&cookie, 30).await.unwrap(), None);
    }

    /// The Origin gate runs BEFORE the privileged gate's IP vouching: a
    /// cross-origin browser write from a fully IP-vouched LAN caller is
    /// still refused (CSRF / DNS rebinding), and the same-origin twin
    /// passes. Pins the composed order inside enforce().
    #[tokio::test]
    async fn enforce_origin_check_precedes_ip_vouching_on_writes() {
        let (rt, _db) = auth_runtime(false);
        let app = gated_app(rt);

        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "10.0.0.50",
                &[
                    ("origin", "http://evil.example"),
                    ("host", "10.0.0.60:3000"),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "cross-origin write refused before IP vouching applies"
        );

        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "10.0.0.50",
                &[
                    ("origin", "http://10.0.0.60:3000"),
                    ("host", "10.0.0.60:3000"),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "same-origin write from a vouched LAN caller passes"
        );

        // HA Supervisor ingress: the Origin is HA's UI origin (unknowable to
        // the addon) and the Supervisor has already validated its session
        // cookie, so a write arriving with X-Ingress-Path must NOT be
        // origin-rejected. This is the fresh-install wizard-save path on
        // HAOS; regressing it makes every save from the HA sidebar 403.
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "10.0.0.50",
                &[
                    ("origin", "http://homeassistant.local:8123"),
                    ("host", "10.0.0.60:3000"),
                    ("x-ingress-path", "/api/hassio_ingress/tok"),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "foreign-origin write via Supervisor ingress passes"
        );
    }

    /// Policy with an authenticating reverse proxy declared: trusted_proxies
    /// covers the docker bridge and proxy_auth_header names the identity
    /// header that proxy stamps.
    fn proxy_auth_policy(required: bool, allow: &[&str]) -> AuthPolicy {
        AuthPolicy {
            required,
            session_ttl_days: 30,
            trusted: vec![],
            trusted_proxies: vec!["172.18.0.0/16".parse().unwrap()],
            trusted_origins: vec![],
            proxy_auth_header: Some("X-Auth-Request-Email".into()),
            proxy_auth_allow: allow.iter().map(|s| s.to_string()).collect(),
        }
    }

    async fn body_json(resp: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
    }

    #[tokio::test]
    async fn proxy_identity_vouches_privileged_writes_from_trusted_peer_only() {
        // The oauth2-proxy shape: the proxy (a trusted_proxies peer) forwards a
        // PUBLIC client it has already authenticated and stamps the identity
        // header. The XFF-resolved client is public, so without the header the
        // caller is refused; with it, the write is vouched.
        let (rt, _db) = auth_runtime(false);
        rt.policy.store(Arc::new(proxy_auth_policy(false, &[])));
        let app = gated_app(rt.clone());

        // Header present from the trusted proxy peer: allowed.
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "172.18.0.2",
                &[
                    ("x-forwarded-for", "203.0.113.9"),
                    ("x-auth-request-email", "user@example.com"),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "trusted proxy peer + identity header vouches the privileged write"
        );

        // Header absent: unchanged current behavior (the forwarded public
        // client is refused with a credential-or-refuse 401).
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "172.18.0.2",
                &[("x-forwarded-for", "203.0.113.9")],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "no identity header: the forwarded public client stays refused"
        );
        // The refusal is proxy-shaped, so the body carries the actionable hint.
        let body = body_json(resp).await;
        let hint = body["hint"].as_str().unwrap_or_default();
        assert!(
            hint.contains("auth.proxy_auth_header") && hint.contains("auth.trusted_networks"),
            "the forwarded-client 401 hint names the fixing config keys: {hint}"
        );

        // Header stamped by a DIRECT untrusted peer: never honored (the check
        // runs on the socket peer before any XFF resolution, so a public
        // client cannot vouch itself by sending the header).
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "203.0.113.5",
                &[("x-auth-request-email", "user@example.com")],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "identity header from an untrusted peer is spoofing and is ignored"
        );
    }

    #[tokio::test]
    async fn proxy_identity_allow_list_and_required_mode() {
        let (rt, _db) = auth_runtime(false);
        let app = gated_app(rt.clone());
        let put = |header_val: &str| {
            gated_req(
                Method::PUT,
                "/api/config",
                "172.18.0.2",
                &[
                    ("x-forwarded-for", "203.0.113.9"),
                    ("x-auth-request-email", header_val),
                ],
            )
        };

        // Allow-list mismatch: refused even from the trusted proxy.
        rt.policy
            .store(Arc::new(proxy_auth_policy(false, &["owner@example.com"])));
        let resp = app.clone().oneshot(put("other@example.com")).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "an identity outside the allow list is refused"
        );

        // Allow-list match is case-insensitive (header values are emails).
        let resp = app.clone().oneshot(put("Owner@Example.COM")).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "allow-list match is case-insensitive"
        );

        // Required mode: the proxy identity vouches the privileged write too
        // (the privileged gate runs before the mode gate, in both modes).
        rt.policy.store(Arc::new(proxy_auth_policy(true, &[])));
        let resp = app.clone().oneshot(put("user@example.com")).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "Required mode: trusted proxy + identity header is an operator"
        );

        // An empty header value never vouches.
        let resp = app.clone().oneshot(put("   ")).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "a whitespace-only identity value never vouches"
        );
    }

    #[tokio::test]
    async fn proxy_identity_multivalued_header_fails_closed() {
        // A proxy that APPENDS its identity header instead of stripping the
        // client's leaves two values, and the first one is client-controlled.
        // The vouch must refuse the ambiguity outright, so a non-stripping
        // proxy deployment degrades to "sign in" rather than to self-vouching.
        let (rt, _db) = auth_runtime(false);
        rt.policy.store(Arc::new(proxy_auth_policy(false, &[])));
        let app = gated_app(rt.clone());
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "172.18.0.2",
                &[
                    // The forwarded client is PUBLIC so the ordinary
                    // private-IP vouching cannot mask the identity check
                    // (a proxy peer with no XFF reads as a LAN caller).
                    ("x-forwarded-for", "203.0.113.9"),
                    ("x-auth-request-email", "attacker@evil.example"),
                    ("x-auth-request-email", "owner@example.com"),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "a multi-valued identity header is ambiguous and never vouches"
        );
    }

    #[tokio::test]
    async fn origin_check_precedes_proxy_identity_vouch_on_writes() {
        // The CSRF origin check must refuse a cross-origin write BEFORE the
        // proxy identity early-return can vouch it: a hostile page in the
        // operator's browser rides the proxy (and its stamped header) exactly
        // like the operator does, so the vouch must never short-circuit the
        // origin refusal.
        let (rt, _db) = auth_runtime(false);
        rt.policy.store(Arc::new(proxy_auth_policy(false, &[])));
        let app = gated_app(rt.clone());
        let resp = app
            .clone()
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "172.18.0.2",
                &[
                    ("x-forwarded-for", "203.0.113.9"),
                    ("x-auth-request-email", "owner@example.com"),
                    ("origin", "http://evil.example"),
                    ("host", "sky.example.com"),
                ],
            ))
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::FORBIDDEN,
            "cross-origin write refused before the proxy identity vouch applies"
        );
    }

    #[tokio::test]
    async fn unconfigured_proxy_401_carries_trusted_proxies_hint() {
        // The fail-closed case: a forwarding header with NO trusted_proxies
        // configured drops the private-IP vouching, and the 401 must tell the
        // operator which key fixes it instead of a bare "unauthorized".
        let (rt, _db) = auth_runtime(false);
        let app = gated_app(rt);
        let resp = app
            .oneshot(gated_req(
                Method::PUT,
                "/api/config",
                "172.18.0.2",
                &[("x-forwarded-for", "10.0.0.50")],
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let body = body_json(resp).await;
        assert_eq!(body["error"], "unauthorized");
        let hint = body["hint"].as_str().unwrap_or_default();
        assert!(
            hint.contains("auth.trusted_proxies"),
            "the fail-closed 401 hint names auth.trusted_proxies: {hint}"
        );
    }
}
