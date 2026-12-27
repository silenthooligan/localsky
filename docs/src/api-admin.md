# Configuration and administration

These operations manage the instance. Keep them separate from read-only dashboard or AI connectors. Paths use `/api/v1` unless stated otherwise. The fields of each request and answer are under [Settings routes](api-routes-settings.md), [Zone routes](api-routes-zones.md) and [Setup and backup routes](api-routes-setup.md).

## Configuration endpoints

Always mounted. Until the wizard writes `/data/localsky.toml`, `GET /api/v1/config` returns the env-compat-synthesized baseline (lat/lon from env vars, default sources, no controllers configured).

### `GET /api/v1/config`

Current config as JSON, with secrets redacted. Every known secret-bearing string (API keys, bearer tokens, controller passwords, and similar) is replaced with the sentinel `***redacted***` on the wire. The PUT handler accepts the sentinel back and preserves the stored value, so a GET-edit-PUT round trip never needs to know the real secrets. Of an address with a user name and password only those are replaced (`https://***redacted***@host`), and they are restored the same way.

A stored secret is restored only for the address it was saved with: the scheme, host and port must be the stored ones, a changed path does not matter. When you change the address, send the secret itself in place of the sentinel, or `null` where the field is optional. Otherwise the write answers `400` with `error: "secret_address_changed"`, a `detail` that names what changed and what to enter again, and the diagnostic code `LS_CONFIG_SECRET_ADDRESS`, and nothing is saved. Entries in `sources` and `controllers` are matched by `id`. The same holds for `PUT /api/v1/config/raw` and `PUT /api/v1/wizard/draft`.

### When somebody else saves too

A save replaces the whole document, so one made from an older copy would take back what another window, person or program saved in between. Every answer that carries the settings therefore names their revision in the header `X-LocalSky-Config-Revision`: `GET /config`, `GET /config/raw` and `GET /config/snapshots`. Send that header back with a write, and the write only goes through while the settings are still at that revision:

| Route | With the header |
|---|---|
| `PUT /api/v1/config` | Checked. The answer adds `config`, the settings as they were stored, secrets redacted |
| `PUT /api/v1/config/raw` | Checked |
| `POST /api/v1/config/rollback` | Checked. `GET /config/snapshots` names the revision for it |
| `POST /api/v1/backup/restore` | Checked, also for a bundle that waits for the next start |
| `POST /api/v1/wizard/apply` | Checked. A draft started over a finished setup has the revision in `based_on` |

A write from an older revision answers `409` with `error: "config_changed"` and a `detail` for people. Nothing is written, and the header of the answer names the current revision. Read the settings again, make the change in them, and send it with the new revision. The answer to a write that went through names the revision it made, so the next one can follow without another read.

The header is optional. A write without it goes through as it always has, over whatever is there, so a script that knows nothing of revisions keeps working. A script that reads the document, changes it and sends it back does well to send it:

```bash
curl -s -D headers.txt -o config.json http://localhost:8090/api/v1/config
# change config.json, then:
curl -X PUT http://localhost:8090/api/v1/config \
    -H "Content-Type: application/json" \
    -H "$(tr -d '\r' < headers.txt | grep -i '^x-localsky-config-revision:')" \
    -d @config.json
```

A revision is a text to send back as it is, not a number to count with. It stays the same until the settings change, by a save or by hand in the file, or until LocalSky starts again.

`POST /config/put_back`, `POST /config/zones/apply` and `POST /sensors/soil/remove` change one thing in the settings as they are, and need no revision.

### `GET /api/v1/config/schema`

JSON Schema generated from the Config struct via `schemars`. Use this from any tool that wants to render config forms or validate user input client-side.

```bash
curl http://localhost:8090/api/v1/config/schema | jq '.properties.deployment'
```

### `PUT /api/v1/config`

Replace the entire config. Body is a JSON object matching the schema. The server validates structurally (serde decode) and semantically, snapshots the previous config (retention: last 20 versions), writes `/data/localsky.toml`, and applies supported runtime changes. Check `restart_required` and `restart_reasons` for changes that need a restart.

Returns `200` with `{ "saved": <version info>, "validation": <report> }` on success (the report can carry non-blocking warnings); `422` with `{ "error": "config_invalid", "validation": <report> }` on validation failure; `400` for a sentinel without a stored value (`unmatched_redacted_secret`) or beside a changed address (`secret_address_changed`); `409` with `config_changed` when the request names [an older revision](#when-somebody-else-saves-too). The on-disk file is untouched after a refusal.

```bash
curl -X PUT http://localhost:8090/api/v1/config \
    -H 'Content-Type: application/json' \
    -H 'Authorization: Bearer lsk_...' \
    -d @new-config.json
```

### `GET /api/v1/config/validate`

Structured validation report (errors + warnings) for the config as currently on disk. Returns an empty report with a note when no config exists yet (wizard pending).

### `POST /api/v1/config/preview`

Dry-run validation. Body: `{ "candidate": <Config JSON> }`. Runs validation and returns `{ "ok": true|false, "errors": [...] }` without writing anything. Useful for client-side "validate before save" flows.

### `GET /api/v1/config/snapshots`

The on-disk config snapshot history, newest first. Every save snapshots the previous `localsky.toml` (newest 20 kept). Returns `{ "snapshots": [ { "ts", "applied_at_epoch", "schema_version", "note" }, ... ] }`. (`GET /api/v1/backup/snapshots` returns the same history.)

### `POST /api/v1/config/rollback`

Restore a previous snapshot. Body `{ "ts": <snapshot ts> }` (the legacy `?to=<ts>` query is also accepted). The snapshot is validated before the swap, the current config is snapshotted first so the rollback is itself reversible, and the restored config hot-reloads. Reachable even when the engine is degraded; use it to recover from a bad config push.

```bash
curl -X POST -H 'Authorization: Bearer lsk_...' \
    -H 'Content-Type: application/json' \
    -d '{"ts": 1765400000}' \
    http://localhost:8090/api/v1/config/rollback
```

### `POST /api/v1/config/put_back`

Put one removed source, zone or soil probe back. Body `{ "kind": "source" | "zone" | "probe", "id": "<source id, zone slug or probe id>" }`. The request names it and nothing else: a body with any other field is refused with `422`.

LocalSky takes it from the newest kept snapshot that still has it, with its saved password and its place in the list. For a source it also restores the reading picks, reading orders, forecast source and zone soil probes that its removal cleared, each only where nothing was chosen since. Everything else that changed since the removal stays.

A probe id is `ha:<entity>` or `source:<id>:<key>`. The probe returns to the sensor lists and to the zones it was on. `POST /api/v1/sensors/soil/remove` with `{ "probe_id", "also_gateway" }` takes one out: it answers `{ "zones_unbound", "gateway", "detail" }` at once, and deletes the probe's readings and its registration on an Ecowitt gateway two minutes later, unless the probe is back by then. `gateway` is `later`, `unavailable` (LocalSky has no login for it) or `skipped` (there is no gateway, or `also_gateway` is not set).

The configuration is validated, saved and applied as for `PUT /config`, with the same answer: `{ "saved", "validation", "restart_required", "restart_reasons" }`. `saved` is `null` when it was there already, and nothing changes then. `404 { "error": "no_saved_copy" }` means that no kept snapshot has it any more. No answer contains a password.

```bash
curl -X POST -H 'Authorization: Bearer lsk_...' \
    -H 'Content-Type: application/json' \
    -d '{"kind": "source", "id": "ecowitt_gw"}' \
    http://localhost:8090/api/v1/config/put_back
```

### `POST /api/v1/config/zones/apply`

Write one [tuning report](api-irrigation.md#export-and-review) recommendation through the validated config path. Body: `{ "zone_slug", "recommendation_id", "field", "value", "window_days" }`, echoing the recommendation as served. `window_days` is the window the report was fetched at (clamped 7..30; absent = the default 14): the server re-derives the zone's recommendation at that window against the exact config it is about to mutate, inside the config write lock, and answers `409 { "error": "stale_recommendation" }` when the claim no longer derives, so a stale page can never write an outdated value. A client viewing a non-default window MUST echo the report's `window_days` or its applies can 409 indefinitely. Companion fields ride server-side (a measured `precip_rate_mm_hr` also stamps `precip_rate_source = "measured"`). The mutation runs the same validation as `PUT /config` (`422` with the structured report on failure), snapshots the previous config, saves, hot-reloads the runtime, and returns `{ "applied", "zone", "field", "old_value", "new_value", "saved", "validation", "restart_required", "restart_reasons" }`. Privileged like every config write.

```bash
curl -X POST http://localhost:8090/api/v1/config/zones/apply \
    -H 'Content-Type: application/json' \
    -H 'Authorization: Bearer lsk_...' \
    -d '{"zone_slug":"back_yard","recommendation_id":"8f2c41a09b6d13e7","field":"precip_rate_mm_hr","value":18.0,"window_days":14}'
```

### `GET /api/v1/config/raw` and `PUT /api/v1/config/raw`

Read and write the raw TOML text instead of the JSON projection, for operators who prefer editing `localsky.toml` directly through the Settings raw editor.

### `GET /api/v1/config/field_sources`

The dataset behind Settings > Devices > Reading priority: the user-facing fields with a per-field picker (`user_fields`), every enabled source with the fields it can provide plus its tier (`device` / `cloud`), data nature, and region priority (`sources`), the saved per-field pins and ordered chains (`overrides`, `field_source_chains`), the forecast-capable candidates and the saved pin (`forecast_candidates`, `forecast_provider`), and a `region_label` for the "Automatic (region default)" tag. A field absent from both `overrides` and `field_source_chains` uses the automatic region order (sort that field's candidates by `region_priority` descending). This is the read side of the chain editor; writes go through the normal config PUT.

### `GET /api/v1/config/source_catalog`

The cloud-source catalog behind the cloud weather panel: one entry per cloud weather kind (highest honesty first), each carrying the static facts (data nature per field, key tier, real-time / localization / watering-risk copy, honesty and irrigation ranks), the live current-field list, region recommendation flags, whether the kind is already configured, and a live `status` computed by the same taxonomy as [`/api/v1/health`](api-errors.md) (`active` / `watching` / `standby` / `falling_through` / `offline`). Top-level shape: `{ "lat": ..., "lon": ..., "cloud_sources": [ ... ] }`. The region flags are for the configured location, or for `?lat=<lat>&lon=<lon>` when both are given; the setup wizard asks for the place in its draft that way.

## Wizard endpoints

Used during first-run; always mounted, and **public only until the first account exists** (see [Public paths](authentication.md#public-endpoints)). The dashboard routes to `/setup` when no `/data/localsky.toml` exists.

| Endpoint | Method | Purpose |
|---|---|---|
| `/api/v1/wizard/draft` | GET / PUT / DELETE | Read, save, or discard the wizard draft |
| `/api/v1/wizard/apply` | POST | Validate the draft and write it as the live config. Returns `{ "saved", "first_setup", "restart_required", "restart_reasons" }`; `first_setup` is `true` when there was no configuration before |
| `/api/v1/wizard/state` | GET | Wizard progress state |
| `/api/v1/wizard/seed_current` | POST | Seed the draft from the current live config (re-running the wizard) |
| `/api/v1/wizard/test_source` | POST | Deprecated since 0.9.0. `{ "source": <SourceEntry> }`; structural validation only, answers ok for any well-formed entry. Receiver sources confirm via live readings on the Sensors hub, polled sources within one cycle after apply |
| `/api/v1/wizard/test_controller` | POST | `{ "controller": <ControllerEntry> }`; live connect + status read. Returns `{ ok, reachable, master_enabled, water_level_pct, zone_count, firmware }`, `502` if unreachable, `422` if unsupported. Rachio entries add `discovered_device` (the account's first device, resolved when the entry has a token but no device id) and `rate_limit_remaining`; redacted secrets in the posted entry are restored from the stored config by entry id (`400 unmatched_redacted_secret` when unresolvable) |
| `/api/v1/wizard/test_llm` | POST | `{ "llm": <LlmConfig> }`; live probe of the configured LLM provider. A redacted key is restored from the draft or the stored config, for the address it was saved with (`400 unmatched_redacted_secret` or `transport_field_mismatch` otherwise) |
| `/api/v1/wizard/scan_zones` | POST | `{ "controller": <ControllerEntry> }`; zone discovery for controllers that support it. Returns `{ "zones": [ { "station_id", "name" } ] }`. Callers use it to offer the controller's own zones as choices: the zone editor's station picker, the controller editor's bind table, and the setup wizard's zone import. A redacted secret in the posted entry is restored from the stored config by entry id (`400 unmatched_redacted_secret` when no stored value matches). `422 controller_unsupported` when the kind is not probeable at all (`mqtt_command`, `ha_service_call`); `502 zone_scan_failed` when the controller is unreachable, rejects the credential, is rate limited, **or has no zone-discovery endpoint** (`hydrawise`, `bhyve`, `rainbird`, whose detail reads "operation not supported by this controller"). A client cannot tell "this kind cannot enumerate" from "this controller is offline" by status alone, so gate on the kind before calling: only `rachio`, `opensprinkler_direct`, `esphome_native`, `http_generic` and `dry_run` can enumerate |
| `/api/v1/wizard/probe_soil` | POST | `{ "host": "<gateway host>", "source_id": "..." }` (`source_id` optional); reads an Ecowitt gateway's live soil channels off its local API so the Sensors step can offer them for zone binding. `422` for an empty or non-LAN host, `502` if unreachable |
| `/api/v1/wizard/discover` | GET | One LAN sweep: passive Tempest, Ecowitt by broadcast and by address, OpenSprinkler by address, ESPHome devices over mDNS. `searched` lists the home networks it looked at; `hears_broadcasts` is false when LocalSky sits on Docker's own network |
| `/api/v1/wizard/geocode?q=<address>` | GET | Address search relay. OpenStreetMap Nominatim with the required User-Agent; when the typed form finds nothing, one retry with the town segment dropped, then the US Census Bureau geocoder for queries that read as a US address (ZIP, state code or state name). 30 requests per minute per client IP (`429 rate_limited`); upstream Nominatim calls are spaced one second apart per instance. `502` only when Nominatim itself failed and no fallback answered; no match is an empty `200` list |

`geocode` returns up to 5 candidates. `source` is `osm` or `census`:

```json
[
  {
    "display_name": "Orlando, Florida, USA",
    "lat": "28.5383",
    "lon": "-81.3792",
    "source": "osm"
  },
  {
    "display_name": "400 S Orange Ave, Orlando, FL 32801",
    "lat": "28.538340",
    "lon": "-81.379240",
    "source": "census"
  }
]
```

## Web Push endpoints

### `GET /api/v1/push/vapid-key`

Public VAPID key for browser subscription. Returns `{ "public_key": "<base64url>" }`, or `503` with `{ "error": "vapid not configured" }` when the keypair cannot be read or made. An installation without one makes it with the first call; see [Notifications](configuration.md#web-push-keys).

### `POST /api/v1/push/subscribe`

Body: the `PushSubscription` JSON from the browser's `pushManager.subscribe()` (`{ endpoint, keys: { p256dh, auth } }`). Idempotent upsert; returns `{ "ok": true }`.

### `POST /api/v1/push/unsubscribe`

Body: `{ "endpoint": "..." }`. Returns `{ "ok": true, "removed": <n> }`.

Both subscribe endpoints return `503` if the history database was not openable at startup.

### `POST /api/v1/push/test`

Send one message, titled `LocalSky test`, to one subscribed device. Same authorization as subscribing. Body: `{ endpoint, keys: { p256dh, auth } }` as at registration; the keys must match, so a caller reaches only a device whose subscription it holds. Quiet hours and the device's choices do not hold a test back. Nothing is saved.

| Status | Body |
|---|---|
| `200` | `{ "ok": true }`: the browser's push service accepted the message |
| `404` | `{ "error": "device_not_connected", "detail" }`, nothing was sent: no such subscription, or other keys |
| `429` | `{ "error": "notification_test_running", "detail" }`, nothing was sent: another device test has no answer yet |
| `502` | `{ "error": "notification_test_failed", "detail", "diagnostic" }`: the push service was not reached or refused the message. `diagnostic.failure.code` is a [connection error code](source-errors.md). After a 404 or 410 from the push service LocalSky removes the subscription |
| `503` | `{ "error", "detail" }`, nothing was sent: `web_push_unavailable` (no key or no database), `web_push_off` (server delivery is off) or `device_not_read` |

## Shared channel test

### `POST /api/v1/notifications/test`

Send one message, titled `LocalSky test`, through ntfy or Slack. Privileged like every config write. Nothing is saved.

```bash
curl -X POST http://localhost:8090/api/v1/notifications/test \
    -H "Authorization: Bearer $LOCALSKY_TOKEN" \
    -H 'Content-Type: application/json' \
    -d '{"channel": "ntfy", "ntfy": {"base_url": "https://ntfy.sh", "topic": "your-private-topic", "auth_token": null}}'
```

`channel` is `ntfy` or `slack`. The `ntfy` and `slack` objects have the shape of the same sections in `GET /api/v1/config`; leave the object out to test the saved values. A redacted secret stands for the saved one, and a test uses a saved access token, or a saved login in the address, only at the saved server: the scheme, host and port of `base_url` must match.

The test follows no redirect and does not send to link-local, unspecified, multicast or broadcast addresses or to the metadata addresses of Alibaba Cloud, AWS and Google Cloud. Private and loopback addresses are allowed.

| Status | Body |
|---|---|
| `200` | `{ "ok": true, "channel": "ntfy" }`: the service accepted the message |
| `400` | `{ "error", "detail" }`, nothing was sent: `channel_not_configured`, `invalid_address`, `topic_missing`, `unmatched_redacted_secret`, `transport_field_mismatch` (a redacted token or login with another server in `base_url`) or `blocked_address` |
| `429` | `{ "error": "notification_test_running", "channel", "detail" }`, nothing was sent: another test of this channel has no answer yet |
| `502` | `{ "error": "notification_test_failed", "channel", "detail", "diagnostic" }`: the send failed. `detail` says what to change; `diagnostic.failure.code` is a [connection error code](source-errors.md). After a redirect (`LS_HTTP_REDIRECT`) `detail` names the server it points to |

## Zone photos

### `POST /api/v1/zones/photo`

Multipart upload, field name `file`. Accepts `jpg`, `jpeg`, `png`, `gif`, `webp` up to 10 MB (SVG is rejected because it can carry script). Returns `{ "url": "/site/photos/...", "filename": "..." }`. The served photos under `/site/photos/*` require authentication.

## System

`POST /api/v1/system/restart` restarts LocalSky from inside the app
(privileged: same authentication bar as a config write). Body is optional:
`{"force": true}` overrides the active-watering guard, which otherwise
answers `409 watering_in_progress` naming the running zones. Responds
`202 {"mode": "in_place"}`, then starts the program again in the same process.
The process id stays, so the container, the service or the Home Assistant app
does not stop, and no restart policy is needed. It takes about a second;
`started_ms` in `/api/v1/info` changes when the new start answers. If the program
cannot be started that way, the Supervisor restarts the Home Assistant app, and
everywhere else the process exits with code 64 for its container or service to
start again.

## Backup and restore

| Endpoint | Method | Purpose |
|---|---|---|
| `/api/v1/backup` | GET | tar.gz bundle: `localsky.toml` + its ledger + a consistent database copy + manifest. Deliberately excludes the VAPID private key directory |
| `/api/v1/backup/restore` | POST | Multipart restore (`bundle`, or bare `config` / `db`); the database swaps in at next boot |
| `/api/v1/backup/status` | GET | The backups LocalSky makes by itself, below |
| `/api/v1/backup/last` | GET | The newest of those backups, the file as it is in the folder. `404` without one, `503` when the folder cannot be read. The request names no file |
| `/api/v1/backup/snapshots` | GET | Config snapshot history feeding `POST /api/v1/config/rollback` |

### `GET /api/v1/backup/status`

```json
{
  "enabled": true,
  "hour": 1,
  "timezone": "America/New_York",
  "every_hours": null,
  "keep": 3,
  "set_by": [],
  "folder": "/data/backups",
  "folder_problem": null,
  "last": {
    "file": "localsky-auto-backup-20261226-060000.tar.gz",
    "made_epoch": 1798264800,
    "bytes": 4103220
  },
  "tried_epoch": 1798264800,
  "failure": null,
  "before_update": {
    "file": "localsky-before-update-M0028.db",
    "made_epoch": 1798178400,
    "bytes": 41032200,
    "update_finished": true,
    "checked": true
  },
  "before_update_failure": null
}
```

`hour` is in the deployment's time zone, which `timezone` names; it is `null` when LocalSky does not know it and goes by the server's clock. `every_hours` has a number when `LOCALSKY_AUTO_BACKUP_HOURS` is set, and then `hour` means nothing. `set_by` names the variables that decide in place of [`[persistence.backup]`](configuration.md#persistencebackup). `last` is the newest backup in the folder, `null` when there is none. When the folder cannot be read, `folder_problem` says why, and `last` is `null` because nobody knows. `tried_epoch` is when LocalSky last started a backup by itself, `null` before the first one. `failure` and `before_update_failure` are `null` or `{ "at_epoch", "reason" }`, with `reason` as Settings shows it. `failure` clears with the next backup that works. In `before_update`, `update_finished` is `false` while the update that the copy was made for has not finished, and `checked` is `false` when there was no time to check the copy.

### What a restore does

- **Validate every uploaded part before changing live or staged files.** Config and ledger must parse and the config must be supported by this release. A database must pass SQLite integrity checks, match a supported LocalSky migration history and schema, and successfully run pending migrations on a disposable copy. Malformed uploads and unsupported or inconsistent databases are rejected; the original uploaded database bytes stay unchanged.
- **Stage database-bearing restores for restart.** The supplied config, ledger, and database become `localsky.toml.restore`, `localsky.ledger.toml.restore`, and `irrigation.db.restore`. A synced `irrigation.db.restore-state.json` records their paths, hashes, and which optional parts are absent. It moves from `publishing` to `ready` only after the complete set is published. A DB-only restore replaces any earlier pending set without inheriting its stale config or ledger stages.
- **Hold new watering.** Accepting a database-bearing restore, including DB-only, latches the shared restart hold before staging changes. Manual runs and overrides cannot bypass it, and another settings save cannot clear it. Already-running controller timers may finish; the hold does not stop an active valve. Use Stop if you need to stop current watering. The response reports `restart_required` and its reasons.
- **Verify and activate at boot.** Before opening the database or registering controllers, LocalSky verifies the complete `ready` set and its compatibility again, then records `applying`. Prior config, ledger, and database files are retained as `.pre-restore.<transaction>` copies; the old database's WAL, SHM and rollback-journal files move with its recovery copy. The marker clears only after all replacements succeed, the database opens, and the config loads. Any failure refuses startup.

These are separate file replacements, **not an atomic multi-file restore**. Ordinary staging errors attempt to restore the previous stages. Power loss, process termination, or an uncertain rollback can leave a partial set; the durable marker prevents a new process from running against it. An interrupted `publishing` or `applying` marker, mismatched files, or an older release's unmarked `.restore` files require [manual recovery](backup-restore.md#a-restore-was-interrupted).

A **config-only** upload applies through the normal config and runtime path. Thresholds, weather sources and scripts take effect immediately. A changed controller or zone waits until nothing waters on that controller and it has confirmed that its valves are closed; no other run starts in between. A changed location, time zone or deployment mode requires a restart and holds new watering until then. During the apply, `localsky.toml.restore-hot-apply.pending` protects the config/ledger pair; it clears only after saving both and publishing the runtime change. A failed or interrupted apply leaves recovery required rather than claiming the previous config was restored.

You can also restore pieces individually: `-F config=@localsky.toml` applies a config, while `-F db=@irrigation.db` stages only a database. Read the response's `restart_required` and `restart_reasons` fields after either request. A disconnected HTTP client does not cancel an already accepted restore; check its state before submitting another.

A database copy made while LocalSky runs can miss committed WAL data; `GET /api/v1/backup` uses SQLite's online backup and is safe. Files copied by hand bypass the upload checks: keep the config, its ledger and the database together, and do not combine a self-contained database with unrelated WAL, SHM or rollback-journal files.

[Authentication](authentication.md) · [Backup and restore](backup-restore.md) · [Error handling](api-errors.md)
