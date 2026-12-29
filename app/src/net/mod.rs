// Outbound network safety. safe_fetch builds reqwest clients for
// user-supplied hosts/URLs (wizard device probes, LLM endpoint tests)
// with SSRF hardening: a forbidden-target address filter that still
// allows private LAN ranges, DNS-rebinding-proof IP pinning, no redirect
// following, and an http/https scheme restriction.

pub mod address;
pub mod extra_ca;
pub mod safe_fetch;
pub mod source_failure;
pub mod stream_failure;

/// The one way an adapter, a controller or a service builds its outbound
/// HTTP client: this timeout, this User-Agent (the derived per-install
/// identity, see `sources::derived_user_agent`), reqwest's defaults for
/// the rest. Adapters with a special need (a keyless authority that must
/// carry the operator's contact string, an SSRF-hardened user-supplied
/// host) start from `client_with` or `safe_fetch` instead of a builder of
/// their own.
pub fn client(timeout: std::time::Duration) -> reqwest::Client {
    client_with(timeout, &crate::sources::derived_user_agent())
}

/// `client` for a cloud that is sent valve commands. Opening the connection has
/// a time limit of its own, so a command that never went out is told apart from
/// one that got no answer.
pub fn command_client(timeout: std::time::Duration) -> reqwest::Client {
    client_opts(
        timeout,
        Some(safe_fetch::CONNECT_TIMEOUT),
        &crate::sources::derived_user_agent(),
    )
}

/// `client` with an explicit User-Agent.
pub fn client_with(timeout: std::time::Duration, user_agent: &str) -> reqwest::Client {
    client_opts(timeout, None, user_agent)
}

/// The full shape: a request timeout, an optional separate connect
/// budget (so a dead host fails fast and a ladder reaches a live mirror
/// within one tick instead of burning the whole request budget on TCP
/// timeouts), and the User-Agent.
pub fn client_opts(
    timeout: std::time::Duration,
    connect_timeout: Option<std::time::Duration>,
    user_agent: &str,
) -> reqwest::Client {
    client_trusting(extra_ca::current(), timeout, connect_timeout, user_agent)
}

/// The builder every client starts from: reqwest's defaults plus the
/// operator's own certificate authorities (`extra_ca`).
fn builder() -> reqwest::ClientBuilder {
    extra_ca::current().apply(reqwest::Client::builder())
}

/// How an MQTT client reaches its broker: in the clear, or over TLS with the
/// system's roots and the operator's own authorities trusted.
pub fn mqtt_transport(tls: bool) -> rumqttc::Transport {
    if tls {
        mqtt_tls(extra_ca::current().client_config())
    } else {
        rumqttc::Transport::tcp()
    }
}

fn mqtt_tls(config: std::sync::Arc<rustls::ClientConfig>) -> rumqttc::Transport {
    rumqttc::Transport::tls_with_config(rumqttc::TlsConfiguration::Rustls(config))
}

/// Open a WebSocket. Without extra authorities the library's own public roots
/// decide, as before; with them, the system's roots and the operator's do.
pub async fn websocket(
    url: &str,
) -> anyhow::Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
> {
    let extra = extra_ca::current();
    let connector = extra
        .loaded()
        .map(|_| tokio_tungstenite::Connector::Rustls(extra.client_config()));
    let (socket, _) =
        tokio_tungstenite::connect_async_tls_with_config(url, None, false, connector).await?;
    Ok(socket)
}

/// `client_opts` with the extra authorities passed in, so a test can compare
/// a client that has them with one that does not.
pub(crate) fn client_trusting(
    extra: &extra_ca::ExtraCa,
    timeout: std::time::Duration,
    connect_timeout: Option<std::time::Duration>,
    user_agent: &str,
) -> reqwest::Client {
    let mut b = extra
        .apply(reqwest::Client::builder())
        .timeout(timeout)
        .user_agent(user_agent);
    if let Some(c) = connect_timeout {
        b = b.connect_timeout(c);
    }
    built(b, timeout)
}

/// `client_trusting` for a message that counts as delivered only when the
/// address it was sent to accepts it: a redirect is the answer, not a new
/// place to ask.
pub(crate) fn client_without_redirects(
    extra: &extra_ca::ExtraCa,
    timeout: std::time::Duration,
    user_agent: &str,
) -> reqwest::Client {
    built(
        extra
            .apply(reqwest::Client::builder())
            .timeout(timeout)
            .user_agent(user_agent)
            .redirect(reqwest::redirect::Policy::none()),
        timeout,
    )
}

fn built(builder: reqwest::ClientBuilder, timeout: std::time::Duration) -> reqwest::Client {
    builder
        .build()
        // reqwest only fails to build on a TLS backend that cannot load its
        // roots. The client that takes its place has none of the caller's
        // settings but the time limit, and follows no redirect.
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "http client build failed; using defaults");
            reqwest::Client::builder()
                .timeout(timeout)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("a client without settings of its own")
        })
}

/// Safe typed transport evidence. Existing controller/probe/LLM wrappers
/// retain Display compatibility, but now include stable codes and status/OS
/// details. No configured URL, body or arbitrary upstream text is reflected.
pub fn reqwest_error_category(e: &reqwest::Error) -> crate::ports::source_error::SourceFailure {
    source_failure::from_reqwest(e, "HTTP request")
}

/// True when `ip` is loopback in ANY representation: IPv4 127/8, IPv6 ::1, or
/// an IPv4-mapped IPv6 loopback (::ffff:127.x.y.z). Companion of the LLM-probe
/// carve-out below; kept mapped-address-aware so a loopback cannot be judged
/// differently depending on which coat it wears.
fn is_loopback_any(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => v4.is_loopback(),
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// LLM-scoped safe-fetch variant: identical to
/// [`safe_fetch::build_safe_client`] EXCEPT that loopback targets are allowed.
///
/// WHY A SEPARATE POLICY (and why this does not weaken `safe_fetch`): the LLM
/// auto-detect prober's entire job is finding an inference server the operator
/// runs NEXT TO LocalSky: Ollama on localhost:11434, llama.cpp on :8080, LM
/// Studio on :1234. On a native (or --network=host) install those are loopback
/// by definition, so the strict device policy, which rightly treats loopback
/// as never-a-weather-device, made the shipped "Auto" default unable to detect
/// anything anywhere. Loopback is not an SSRF pivot for this path: the probe
/// GETs fixed kind-specific paths (/api/tags, /v1/models) and reports only
/// reachable-or-not, never the response body. Weather-source, controller, and
/// soil-gateway probes keep the strict `build_safe_client`; only LLM endpoints
/// route here.
///
/// Everything else is the same hardening, byte for byte:
///   - http/https schemes only,
///   - link-local + cloud metadata (169.254.0.0/16, fe80::/10), unspecified,
///     multicast, and broadcast targets are still rejected,
///   - the host resolves ONCE and the connection is pinned to the vetted IP
///     (anti DNS-rebinding),
///   - redirects are disabled.
pub async fn build_llm_probe_client(
    url_str: &str,
    timeout: std::time::Duration,
) -> Result<(reqwest::Client, reqwest::Url), safe_fetch::SafeFetchError> {
    use safe_fetch::SafeFetchError;

    let url = reqwest::Url::parse(url_str).map_err(|_| SafeFetchError::InvalidUrl)?;
    match url.scheme() {
        "http" | "https" => {}
        _ => return Err(SafeFetchError::UnsupportedScheme),
    }
    let host = url
        .host_str()
        .ok_or(SafeFetchError::InvalidUrl)?
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or(SafeFetchError::InvalidUrl)?;

    // The first address that is not forbidden UNDER THE LLM POLICY:
    // everything `is_forbidden_target` rejects except loopback.
    let vetted = vetted_addresses(&host, port, |ip| {
        !safe_fetch::is_forbidden_target(ip) || is_loopback_any(ip)
    })
    .await?;
    let client = pinned_client(&host, &vetted[..1], timeout)?;
    Ok((client, url))
}

/// The client of the notification test (`api::notifications`): the LLM
/// probe's policy, because an ntfy server on the same host or LAN is the main
/// case, with three differences. The fixed metadata addresses outside the
/// link-local ranges are refused as well. Every permitted address of a name is
/// pinned, so a server whose first address does not answer is reached the way
/// a real delivery reaches it. A bare IPv6 host works, and the lookup is under
/// the timeout too.
pub async fn build_notification_test_client(
    url_str: &str,
    timeout: std::time::Duration,
) -> Result<(reqwest::Client, reqwest::Url), safe_fetch::SafeFetchError> {
    use safe_fetch::SafeFetchError;

    let url = reqwest::Url::parse(url_str).map_err(|_| SafeFetchError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SafeFetchError::UnsupportedScheme);
    }
    let host = url
        .host_str()
        .ok_or(SafeFetchError::InvalidUrl)?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or(SafeFetchError::InvalidUrl)?;
    let lookup = vetted_addresses(&host, port, is_notification_test_target);
    let vetted = tokio::time::timeout(timeout, lookup)
        .await
        .map_err(|_| SafeFetchError::DnsFailed)??;
    let client = pinned_client(&host, &vetted, timeout)?;
    Ok((client, url))
}

/// Where a notification test may go: everything but the addresses
/// `is_forbidden_target` rejects (loopback excepted) and the metadata services
/// of Alibaba Cloud, AWS and Google Cloud that are not link-local.
fn is_notification_test_target(ip: &std::net::IpAddr) -> bool {
    const METADATA: [std::net::IpAddr; 3] = [
        std::net::IpAddr::V4(std::net::Ipv4Addr::new(100, 100, 100, 200)),
        std::net::IpAddr::V6(std::net::Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254)),
        std::net::IpAddr::V6(std::net::Ipv6Addr::new(0xfd20, 0xce, 0, 0, 0, 0, 0, 0x254)),
    ];
    (!safe_fetch::is_forbidden_target(ip) || is_loopback_any(ip))
        && !METADATA.contains(&ip.to_canonical())
}

/// Resolve `host` once (a bare IP resolves to itself; a name hits DNS) and
/// keep the addresses `permitted` accepts. Never empty: no address at all and
/// no permitted address are errors of their own.
async fn vetted_addresses(
    host: &str,
    port: u16,
    permitted: fn(&std::net::IpAddr) -> bool,
) -> Result<Vec<std::net::SocketAddr>, safe_fetch::SafeFetchError> {
    use safe_fetch::SafeFetchError;

    let mut addresses: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(SafeFetchError::DnsLookup)?
        .collect();
    if addresses.is_empty() {
        return Err(SafeFetchError::DnsFailed);
    }
    addresses.retain(|address| permitted(&address.ip()));
    if addresses.is_empty() {
        return Err(SafeFetchError::BlockedTarget);
    }
    Ok(addresses)
}

/// A client that follows no redirect and reaches `host` only at the vetted
/// addresses: reqwest connects to exactly what was checked, never to a
/// re-resolved (rebinding) address.
fn pinned_client(
    host: &str,
    vetted: &[std::net::SocketAddr],
    timeout: std::time::Duration,
) -> Result<reqwest::Client, safe_fetch::SafeFetchError> {
    builder()
        .timeout(timeout)
        .connect_timeout(safe_fetch::CONNECT_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(host, vetted)
        .build()
        .map_err(safe_fetch::SafeFetchError::ClientBuild)
}

/// Constant-time byte-string equality (SC-08). Compares the full length
/// of both inputs in a fixed number of operations per byte so the time
/// taken does not leak how many leading bytes matched, defeating a
/// byte-at-a-time timing oracle against a shared secret. A length
/// mismatch still returns false but is folded into the same accumulator
/// so the comparison cost tracks the longer of the two inputs rather than
/// short-circuiting on the first length check. Used by the /ingest
/// receivers (Ecowitt passkey, webhook token) where the comparand is a
/// low-entropy operator-chosen secret an attacker may probe repeatedly.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    // XOR the length difference into the accumulator so unequal lengths
    // can never pass, then fold every byte. Indexing past the shorter
    // slice is avoided by walking the longer length and reading 0 for the
    // out-of-range side, keeping the work proportional to the longer input
    // without an early return.
    let mut diff: u8 = (a.len() as u64 ^ b.len() as u64)
        .to_le_bytes()
        .iter()
        .fold(0u8, |acc, &x| acc | x);
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= x ^ y;
    }
    diff == 0
}

/// For a test: an address of this computer that refuses every connection while
/// the socket is held. A port that was opened and closed again may belong to
/// another test a moment later, and then somebody answers.
#[cfg(test)]
pub(crate) fn nobody_listens() -> (tokio::net::TcpSocket, std::net::SocketAddr) {
    let held = tokio::net::TcpSocket::new_v4().unwrap();
    held.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = held.local_addr().unwrap();
    (held, address)
}

#[cfg(test)]
#[path = "../../tests/support/tls_server.rs"]
pub(crate) mod tls_server;

#[cfg(test)]
mod tests {
    use crate::engine::clock::{program_root, program_sources};

    fn production(path: &std::path::Path) -> String {
        let src = std::fs::read_to_string(path).unwrap();
        if path.to_string_lossy().ends_with("_tests.rs") {
            return String::new();
        }
        crate::engine::clock::code_only(&crate::engine::clock::without_tests(&src))
    }

    /// Every outbound HTTP client is built by `net::client` or `client_with`
    /// (or `safe_fetch`, which pins its own DNS); no adapter, controller
    /// or service keeps a builder of its own, or a bare default client: it
    /// would have no timeout and would not trust the operator's own
    /// certificate authorities.
    #[test]
    fn no_client_builder_outside_net() {
        let mut offenders = Vec::new();
        for f in program_sources("") {
            let rel = f
                .strip_prefix(program_root())
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel.starts_with("src/net/") {
                continue;
            }
            let code = production(&f);
            for (n, line) in code.lines().enumerate() {
                // `reqwest::Client::new()` bare or imported, but not the
                // constructors of other types whose names end in Client.
                let bare = line.match_indices("Client::new()").any(|(at, _)| {
                    !line[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                });
                if bare || line.contains("Client::builder()") || line.contains("reqwest::get(") {
                    offenders.push(format!("{rel}:{}: {}", n + 1, line.trim()));
                }
            }
        }
        assert!(
            offenders.is_empty(),
            "build clients with net::client / net::client_with:
{}",
            offenders.join(
                "
"
            )
        );
    }

    /// A client that cannot be built as asked is replaced by one that is as
    /// careful: it follows no redirect, and it gives up after the same time.
    #[tokio::test]
    async fn the_client_of_last_resort_follows_no_redirect_and_has_a_time_limit() {
        let limit = std::time::Duration::from_secs(30);
        // No header can hold a line break, so this builder always fails.
        let refused = || reqwest::Client::builder().user_agent("LocalSky\n");
        assert!(refused().build().is_err());
        let client = super::built(refused(), limit);

        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/moved"))
            .respond_with(wiremock::ResponseTemplate::new(302).insert_header("Location", "/new"))
            .mount(&server)
            .await;
        let moved = client.get(format!("{}/moved", server.uri())).send().await;
        assert_eq!(moved.unwrap().status().as_u16(), 302);

        // Connections to it are made and never answered. The clock is paused
        // here, so it runs ahead to whatever ends the wait.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", silent.local_addr().unwrap());
        tokio::time::pause();
        let started = tokio::time::Instant::now();
        let ended = tokio::time::timeout(limit * 2, client.get(address).send())
            .await
            .expect("the client gives up by itself");
        assert!(ended.unwrap_err().is_timeout());
        assert!(started.elapsed() >= limit);
    }

    /// A polling adapter runs on `sources::poll::run_polling`, or at least
    /// reports its edges through `ReachabilityLatch`, so both reachability
    /// transitions reach the bus.
    #[test]
    fn every_polling_adapter_reports_both_reachability_edges() {
        let mut offenders = Vec::new();
        for f in program_sources("sources") {
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            if name == "poll.rs" || name == "mod.rs" {
                continue;
            }
            let code = production(&f);
            let polls = code.contains("interval(") && code.contains("SourceEvent::");
            if !polls {
                continue;
            }
            if !(code.contains("run_polling(") || code.contains("ReachabilityLatch")) {
                offenders.push(name);
            }
        }
        assert!(
            offenders.is_empty(),
            "poll through sources::poll (run_polling or ReachabilityLatch): {offenders:?}"
        );
    }

    use super::constant_time_eq;

    #[test]
    fn equal_strings_match() {
        assert!(constant_time_eq(b"hunter2", b"hunter2"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn different_strings_do_not_match() {
        assert!(!constant_time_eq(b"hunter2", b"hunter3"));
        // A length mismatch never passes, even if one is a prefix.
        assert!(!constant_time_eq(b"hunter2", b"hunter"));
        assert!(!constant_time_eq(b"hunter", b"hunter2"));
        assert!(!constant_time_eq(b"secret", b""));
    }

    #[tokio::test]
    async fn llm_probe_client_allows_loopback() {
        // The whole point of the LLM policy: a localhost Ollama target builds a
        // client instead of dying on BlockedTarget before a byte is sent.
        let (_client, url) = super::build_llm_probe_client(
            "http://127.0.0.1:11434/api/tags",
            std::time::Duration::from_secs(1),
        )
        .await
        .expect("loopback must be allowed on the LLM probe path");
        assert_eq!(url.host_str(), Some("127.0.0.1"));
    }

    #[tokio::test]
    async fn llm_probe_client_still_blocks_metadata_and_schemes() {
        // Loopback is the ONLY relaxation: the metadata endpoint and non-http
        // schemes stay rejected exactly like the strict device policy.
        let err = super::build_llm_probe_client(
            "http://169.254.169.254/latest/meta-data/",
            std::time::Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            super::safe_fetch::SafeFetchError::BlockedTarget
        ));
        let err =
            super::build_llm_probe_client("file:///etc/passwd", std::time::Duration::from_secs(1))
                .await
                .unwrap_err();
        assert!(matches!(
            err,
            super::safe_fetch::SafeFetchError::UnsupportedScheme
        ));
    }

    /// An ntfy server on this host, this network or a tailnet is the main use
    /// of the notification test; the metadata services and the other addresses
    /// no server has are refused, in either address family.
    #[tokio::test]
    async fn notification_test_client_allows_the_lan_and_refuses_metadata() {
        use super::safe_fetch::SafeFetchError;
        let timeout = std::time::Duration::from_secs(1);
        for allowed in [
            "http://127.0.0.1:2586/lawn",
            "http://[::1]:2586/lawn",
            "https://10.0.0.5:8443/lawn",
            "http://172.16.4.4/lawn",
            "http://100.64.0.7/lawn",
            "http://[fd12:3456::7]/lawn",
            "https://93.184.216.34/lawn",
        ] {
            let built = super::build_notification_test_client(allowed, timeout).await;
            assert!(built.is_ok(), "{allowed}: {:?}", built.err());
        }
        for refused in [
            "http://169.254.169.254/lawn",
            "http://[::ffff:169.254.169.254]/lawn",
            "http://[fe80::1]/lawn",
            "http://100.100.100.200/lawn",
            "http://[::ffff:100.100.100.200]/lawn",
            "http://[fd00:ec2::254]/lawn",
            "http://[fd20:ce::254]/lawn",
            "http://0.0.0.0/lawn",
            "http://[::]/lawn",
            "http://239.1.2.3/lawn",
            "http://255.255.255.255/lawn",
        ] {
            let built = super::build_notification_test_client(refused, timeout).await;
            assert!(
                matches!(built, Err(SafeFetchError::BlockedTarget)),
                "{refused}"
            );
        }
        let built = super::build_notification_test_client("file:///etc/hosts", timeout).await;
        assert!(matches!(built, Err(SafeFetchError::UnsupportedScheme)));
    }

    #[test]
    fn loopback_any_covers_v4_v6_and_mapped() {
        use super::is_loopback_any;
        assert!(is_loopback_any(&"127.0.0.1".parse().unwrap()));
        assert!(is_loopback_any(&"::1".parse().unwrap()));
        assert!(is_loopback_any(&"::ffff:127.0.0.1".parse().unwrap()));
        assert!(!is_loopback_any(&"10.0.0.50".parse().unwrap()));
        assert!(!is_loopback_any(&"169.254.169.254".parse().unwrap()));
    }

    #[tokio::test]
    async fn reqwest_error_category_is_typed_and_leaks_no_target() {
        // A timeout to an unroutable address yields a real reqwest::Error; the
        // category must be one of the fixed buckets and must NOT echo the
        // target host/URL or raw OS text (the leak the trim closes).
        let secret_host = "192.0.2.123"; // TEST-NET-1, unroutable.
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_millis(50))
            .build()
            .unwrap();
        let err = client
            .get(format!("http://{secret_host}:81/probe"))
            .send()
            .await
            .expect_err("unroutable target must error");
        let cat = super::reqwest_error_category(&err);
        use crate::ports::source_error::SourceErrorCode;
        assert!(matches!(
            cat.code,
            SourceErrorCode::Timeout | SourceErrorCode::Connection | SourceErrorCode::Request
        ));
        let cat = cat.to_string();
        // The target host never appears in the category text.
        assert!(
            !cat.contains(secret_host),
            "category must not echo the target host"
        );
    }
}
