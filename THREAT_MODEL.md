# LocalSky Threat Model & Security Model

This document describes LocalSky's security posture so an operator can deploy it
safely and a security researcher can orient quickly. For vulnerability reporting
and the hardening checklist, see [SECURITY.md](SECURITY.md).

LocalSky is a **self-hosted, LAN-first** irrigation controller and weather app.
It is designed to run on a trusted home network (often behind a reverse proxy or
inside Home Assistant OS ingress), not to be exposed directly to the public
internet. The design choices below follow from that intended deployment.

## 1. Deployment postures (`auth.mode`)

There are two postures. The shipped default is **Disabled**.

| Posture | `auth.mode` | Who can use the read/write API | Intended deployment |
|---|---|---|---|
| **Disabled** (default) | `disabled` | Anyone who can reach the port on the LAN; the *internet-anonymous* caller is still refused on privileged paths (see §3) | Trusted LAN, or behind a reverse proxy / HA-OS ingress that owns authn |
| **Required** | `required` | Only an authenticated owner session or API token | Direct LAN exposure where per-user login is wanted |

Disabled mode is **not** "no security": it is "the LAN is the trust boundary." The
privileged paths in §3 are gated in *both* modes; what Disabled relaxes is the
ordinary read/write API for callers whose source IP is on the local network.

## 2. Network-position admission (`privileged_caller_vouched`)

For the privileged gate, a credential-less caller is vouched for by network
position alone as follows (`src/auth/middleware.rs`):

- **Loopback** or a configured `auth.trusted_networks` CIDR: always vouched, in
  both postures (the same-box owner / explicit-trust case).
- In **Disabled** mode only: any private/LAN address (RFC1918 / ULA / loopback)
  is vouched. This is the "isolated trusted LAN / behind a reverse proxy" model
  and is exactly what a fresh-install LAN owner sends while driving the wizard.
  Only the **internet-anonymous** caller is refused.
- In **Required** mode the bar rises: only an explicit `trusted_networks` /
  loopback match passes without a credential; a bare private IP no longer
  suffices.

## 3. Privileged paths (gated in every posture)

These routes refuse the anonymous-internet caller regardless of `auth.mode`,
because they actuate hardware or read/write configuration and secrets
(`is_privileged_path`, `is_wizard_config_write`):

- `POST/PUT/DELETE /api*/config*` (config writes) and `GET /api*/config/raw`
  (full-surface TOML read).
- `POST /api*/irrigation/action` (run / stop / pause / skip a **physical
  valve**). `POST /api*/irrigation/simulate` is a read-only dry-run preview and
  is intentionally open.
- The wizard's alternate config-write surface: `POST /api*/wizard/apply`,
  `PUT/DELETE /api*/wizard/draft`, `POST /api*/wizard/seed_current`. The wizard
  probe/test/scan/discover endpoints keep a separate LAN onboarding guard and are
  *not* in this set.
- `POST /api*/notifications/test`: LocalSky sends one message to the ntfy or
  Slack address in the request and reports how it ended, and it can add the
  saved access token. The callers are those of a config write (§2); where it may
  send to is in §6. The read-only demo refuses it.
- All `/api*/backup*` routes in every method (the download alone exfiltrates
  config + the SQLite DB).
- `POST /api*/push/subscribe`, `POST /api*/push/unsubscribe`, and
  `POST /api*/zones/photo` (LS-REC-05). In the Disabled default an
  anonymous-internet caller could otherwise seed push subscriptions or fill
  disk with photo uploads, so these state-changing routes clear the same bar.
  A LAN / loopback / trusted-network caller is still vouched by IP, so a normal
  self-hoster's own browser keeps working. (`GET /api*/push/vapid-key` stays
  public: the frontend needs it before any subscription exists.)

A stricter gate applies to **token administration** (`is_token_admin_path`):
`POST /api*/auth/tokens` (mint) and `DELETE /api*/auth/tokens/{id}` (revoke)
require a *real owner credential* even in Disabled mode. (`GET .../tokens` returns
metadata only, no secrets, and stays on the ordinary path.)

## 4. CSRF / cross-origin (`origin_allowed`)

State-changing requests carrying a browser `Origin` are accepted only when the
Origin is **same-origin** (host equals the request Host) or matches an entry in
`auth.trusted_origins` (full origin or bare host). `"null"` and malformed Origins
are rejected. This blocks a malicious web page on the user's LAN from driving the
API cross-origin even in Disabled mode.

## 5. Trusted proxy / `X-Forwarded-For`

Client IP is resolved with `auth.trusted_proxies` (`client_ip_parts`): the peer
must itself be a trusted proxy before any `X-Forwarded-For` is honored, and then
the **rightmost** hop not in `trusted_proxies` is taken as the client. An
untrusted peer's spoofed XFF header is ignored. Misconfiguring `trusted_proxies`
to include untrusted networks would let a client spoof its source IP, so keep it
to the actual reverse-proxy addresses.

## 6. Outbound requests: the deliberate LAN-SSRF stance (`net::safe_fetch`)

The clients for operator-named devices and data sources (Tuya/YoLink region,
InfluxDB/Prometheus/REST poller, HA passthrough, Davis WLL, WeatherKit, Ecowitt
gateway, Synoptic, a self-hosted Open-Meteo, local irrigation controllers) are
built through `safe_fetch::build_safe_client`. It parses the target, accepts only
http and https, resolves the host once, **pins the connection to the resolved IP**
and follows no redirect. Loopback, link-local (with the cloud metadata address
169.254.169.254), unspecified, multicast and broadcast targets are refused
before any bytes are sent (`is_forbidden_target`).

Private LAN ranges (RFC1918 and ULA) are **deliberately allowed**: that is where
the gateways and controllers are. A caller who may write the config or use the
wizard's probes can therefore make LocalSky send a request to a LAN host.

Two clients follow the same rule with loopback allowed, because the service often
runs on the same host:

- The probe for a local language model (`net::build_llm_probe_client`).
- The notification test, `POST /api*/notifications/test`
  (`net::build_notification_test_client`), which also refuses the metadata
  addresses that Alibaba Cloud, AWS and Google Cloud keep outside the link-local
  ranges.

A caller who passes the privileged gate can use the notification test to make
the LocalSky host send one POST with a fixed body to any permitted address,
loopback and the LAN included. For Slack they choose the whole URL, with path and
query; for ntfy they choose the path and a bearer header. The answer tells them
whether the address answered, the HTTP status and kind of content, or the TLS or
network error, and after a redirect the address it points to, never a response
body. So they can see which LAN and loopback ports answer, and trigger an endpoint
that acts on a bare POST. An answer about an untrusted certificate also repeats
the file path held in `LOCALSKY_EXTRA_CA_CERTS`. One test per channel runs at a
time; there is no other limit.

The test adds the saved access token only when the address is the saved one, and
the Settings form and the setup step drop the token when its address changes. A
configuration written through the API (`PUT /api*/config`), the Advanced raw
editor (`PUT /api*/config/raw`) or the setup draft (`PUT /api*/wizard/draft`) is
not held to that: the redacted placeholder is replaced by the saved token
whatever address stands beside it, and the next notification sends the token
there. These are privileged writes (§3).

The ordinary client (`net::client`, `client_with`, `client_opts`) has no address
filter and follows redirects. Four of its users go to an address the operator
sets, whatever it is:

- Real ntfy and Slack deliveries: `[notifications]` in the config.
- The language model advisor: the base URL and API key of the `[llm]` block, or
  `LLM_BASE_URL` and `LLM_API_KEY`.
- The Rachio controller, when its `base_url` replaces the vendor's address.
- The Home Assistant REST client: `HA_URL` and its token, from the environment.

Its other users take no address from an operator or a caller. They read public
weather, geocoding and radar services, the vendor clouds (Ambient Weather, B-hyve,
Hydrawise, LaCrosse View, Netatmo, Tempest) and the release check, ask the Home
Assistant Supervisor for a restart, or, for the wizard's OpenSprinkler scan, try
ports 80 and 8080 on the /24 of each private address of the host.

A certificate in the file that `LOCALSKY_EXTRA_CA_CERTS` names is trusted for
every host, on every encrypted connection LocalSky opens:

- every HTTP client built in `net`: the filtered clients and the ordinary client
  above, so also the vendor clouds with their account tokens, the language model
  API with its key, and the release check;
- MQTT brokers with `tls = true`, with their login;
- WebSocket connections: Home Assistant with its token, and Blitzortung;
- browser push.

Whoever holds that authority's key and sits on the path can stand in for any of
them. The file is named only in the environment, no request can set it, and
certificate verification stays on. An MQTT connection without `tls = true` is not
encrypted: its login and its messages are readable on the network path.

If `HTTP_PROXY` or `HTTPS_PROXY` is set, the proxy resolves the name and makes the
connection, so the pinning does not apply.

## 7. Open-by-default ingest (`/ingest/*`)

The `/ingest/*` POST receivers (push-style sensor sources) are **open by
default**: a LAN sensor gateway can post readings without authenticating, because
many such gateways cannot present a credential. An optional per-source secret
(`secret_matches`) gates a source when configured. Ingest bodies are size-capped
(LS-API-09). Treat the LAN as the trust boundary for ingest; if that is not
acceptable, set per-source secrets or front the port with an authenticating
proxy.

## 8. Anonymous public surfaces (`/pkg/*`, `/metrics`, `/docs/*`)

The hydration WASM/JS/CSS under `/pkg/*` is served anonymously (and with the
crossorigin attributes browsers require) in both postures, so the SPA can boot
before any login. These are public build artifacts containing no secrets; gating
them would break hydration. Responses are compressed (brotli/gzip) transparently;
the live SSE stream (`text/event-stream`) is excluded from compression.

A few other endpoints are anonymous by design and carry nothing sensitive.
`/metrics` is the Prometheus exposition endpoint: aggregate operational counters
only (verdict mix, refresh and degraded counts, controller/cloud error counts,
last-fetch latency), no secrets, config, or PII, so a scraper reaches it without
credentials. A deployment that does not want its metrics public firewalls
`/metrics` at the proxy. `/docs/*` serves the bundled handbook (static pages, no
secrets) so in-app help and the setup guide work pre-login and on a fresh
install. `/api/v1/health` is reachable for liveness, but trims per-source and
topology detail for anonymous callers on an auth-required instance.

## 9. Secrets

Controller passwords, HA long-lived tokens, and the VAPID private key live in the
operator's config / mounted `/keys` (read-only). They are redacted from the
`/api/config/raw` response body and never logged. The public source mirror is
secret-scanned and sanitized before publication (see the release process); the
internal canonical repo intentionally tracks deployment secrets in git and is not
public.

## 10. Out of scope / known limitations

- **Operator-supplied config crashes** (malformed TOML) are not security issues.
- **Multi-tenant isolation**: LocalSky is single-deployment; there is one owner
  trust domain. Run a second instance for a second site.
- **HTTP controller adapters cannot be conformance-tested offline** because
  `safe_fetch` forbids loopback; they rely on per-adapter response-parsing tests
  (see `controllers/conformance.rs`).
- **Direct public-internet exposure is unsupported**: use Tailscale/WireGuard or
  an authenticating reverse proxy for remote access. A first-request-from-public
  posture warning is planned.

## Reporting

See [SECURITY.md](SECURITY.md) for private disclosure via GitHub Security
Advisories.
