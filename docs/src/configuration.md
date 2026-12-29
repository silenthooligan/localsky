# Configuration file

Use the Settings forms for normal changes. This reference covers the TOML fields in `/data/localsky.toml`; the server also exposes its JSON Schema at `/api/v1/config/schema`.

Saves validate the candidate, retain a config snapshot, and apply what they can at once: weather sources, controllers, zones, scripts, rules, schedules and limits. A changed controller or zone waits until nothing waters on that controller and it has confirmed that its valves are closed; no other run starts in between. The answer names what still needs a restart. A changed location, time zone or deployment mode is one of these, and holds new watering until the restart. Keep the server-owned `localsky.ledger.toml` beside the configuration; do not edit migration records by hand.

## Top-level structure

```toml
schema_version = 3
forecast_provider = "..."     # optional root-level source ID

[deployment]
[features]
[[sources]]
[field_source_overrides]      # optional: per-reading single pin (reading -> source id)
[field_source_chains]         # optional: per-reading ordered backup chain
[[controllers]]
[zones.<slug>]
[llm]
[notifications]
[engine]
[[manual_schedules]]
[scripting]
[conditions]
[auth]
[network]
[updates]
[persistence]
[ui]
```

Every section except `deployment` is optional (zero-source / zero-controller configs are valid for first boots before the wizard has been completed). `schema_version` is required; a config whose `schema_version` is higher than the binary supports is refused at load (see [Upgrading LocalSky](upgrading.md#roll-back)).

## `[deployment]`

```toml
[deployment]
location = { lat = 52.52, lon = 13.40, elevation_m = 34 }   # your coordinates, decimal degrees
units = "metric"
timezone = "Europe/Berlin"                                  # your IANA timezone
display_name = "My Yard"
```

Or, for a US install:

```toml
[deployment]
location = { lat = 28.5, lon = -81.4, elevation_m = 30 }
units = "imperial"
timezone = "America/New_York"
display_name = "My Yard"
```

- `location.lat` / `location.lon`: required, decimal degrees
- `location.elevation_m`: optional, used by FAO-56 net-radiation
- `units`: `"metric"` or `"imperial"`. The setup wizard pre-selects this from your location; existing configs keep their value. Configs written without the field fall back to `"imperial"` for backward compatibility. Per-field overrides live in browser localStorage, not here
- `timezone`: optional IANA name. Null derives from lat/lon at boot
- `display_name`: surfaces in the MQTT discovery node_id (slugified) and the dashboard title
- `ha_sprinkler_prefix`: HA-mode controller entity prefix, default `"opensprinkler"` for existing installs. Settings > Home Assistant shows it under **Names of the sprinkler entities** and previews the exact enabled, water-level, and per-zone running entities. A changed prefix requires restart so readback and action bindings use the same names. Missing or unavailable running entities remain unknown; they never certify an idle valve.

## `[features]`

```toml
[features]
demo_mode             = false
enable_mqtt_publish   = true
enable_advisor        = true
enable_push           = true
nerd_mode_default     = false
telemetry             = false
```

All defaults shown. `demo_mode` is a readout: `LOCALSKY_DEMO=1` seeds a demo config (four zones, a dry-run controller, synthetic weather) and sets it. Setting it by hand changes nothing; the `demo_replay` source kind is the synthetic weather feed a demo uses and can be added to any config.

## `[[sources]]`

A list. Each entry has an `id`, `priority`, `enabled`, and a `kind` discriminator with per-kind `config` block.

```toml
[[sources]]
id = "tempest_lan"
priority = 100
enabled = true
kind = "tempest_udp"
[sources.config]
bind_addr = "0.0.0.0:50222"
hub_serial = null  # filter to a specific Tempest hub; null = accept any
```

Supported `kind` values: `tempest_udp`, `tempest_ws`, `open_meteo`, `ecowitt_local`, `ecowitt_gw_poll`, `davis_wll`, `nws`, `openweather`, `pirate_weather`, `met_norway`, `synoptic`, `noaa_mrms`, `ambient_weather`, `netatmo`, `yolink`, `lacrosse`, `tuya_cloud`, `ha_passthrough`, `mqtt`, `http_webhook`, `rest_poll`, `prometheus`, `influxdb`, `weatherkit`, `demo_replay`. See [app/crates/localsky-model/src/config/schema.rs](https://github.com/silenthooligan/localsky/blob/main/app/crates/localsky-model/src/config/schema.rs) `SourceKind` enum for per-kind config fields.

New in 0.7.0: `synoptic` (Synoptic Data / MesoWest, a dense real-station observation network keyed by a free API token, current wind/pressure/temp/humidity like NWS but from a much denser mesonet) and `noaa_mrms` (NOAA Multi-Radar Multi-Sensor, keyless US-only gauge-corrected radar rain that sees the rain on your block, refreshed about every 2 minutes). Both emit only current scalars into the merge, not forecast snapshots.

Two kinds deserve a callout because they accept data from anything:

- `mqtt` subscribes to broker topics (Tasmota, ESPHome, Zigbee2MQTT, any raw publisher). Config: `broker_host`, `broker_port` (default 1883), optional `tls` (default false; brokers usually take encrypted connections on 8883), optional `username`/`password`, and a `subscriptions` list mapping each topic to a weather field with optional scale/offset.
- `http_webhook` accepts JSON POSTs at a path you choose under `/ingest/` from anything that can speak HTTP (Arduino, a Pi script, a commercial gateway). Config: `path`, optional shared-secret `token` (sent as the `X-LocalSky-Token` header or `?token=` query parameter), and a `fields` mapping list.

A mapping to rain today takes an optional `resets_at`, the time a gauge starts its daily total over, as `HH:MM` on the deployment's clock. It works on `mqtt` subscriptions and on `http_webhook` and `rest_poll` fields; an `ha_passthrough` source takes `rain_resets_at` beside its `field_map`. Leave it out for a gauge that resets at midnight. A value that is not a time from `00:00` to `23:59` is refused with the error code `rain_reset_time_invalid`. [How it counts](sources.md#a-gauge-that-resets-at-a-set-time).

```toml
[[sources.config.subscriptions]]
topic = "garden/rain"
field = "rain_today_in"
scale = 0.03937  # the gauge reports mm
resets_at = "09:00"
```

`priority` matters when multiple sources report the same field. Convention: 100 = LAN station; 50 = forecast model; 10 = fallback. Cloud forecast sources added through the UI are re-ranked automatically to the researched region defaults (US: NWS 70 > Pirate 60 > OpenWeather/WeatherKit 55 > Open-Meteo 50; Europe/Nordics: Met.no 70; NWS is auto-disabled outside the US where it has no coverage).

### Default forecast failover chain

Every located install automatically carries its region's keyless forecast authority alongside Open-Meteo: **NWS + NOAA MRMS** in the US, **MET Norway** in Europe and the Nordics. They are seeded once, at their region rank (above the Open-Meteo 50 backstop), including on existing installs at upgrade, so a single provider outage cannot blank the forecast, the 7-day verdicts, or the rain-skip inputs. Deleting a seeded source is permanent; LocalSky records the id in `seeded_source_ids` and never re-adds it. When a lower-ranked provider is serving because the primary has gone quiet, the forecast header shows an amber "via [provider] · backup" link into the source status page. Open-Meteo itself also retries against two verified Open-Meteo mirror hosts before giving up, and data served that way is labeled "Open-Meteo (mirror)".

### Open-Meteo past days

The `open_meteo` source's `past_days` (default 3, clamped 1..=7) sets how many past days of daily model data ride along with the forecast. Those archived days are the model-archive rung of the observed-rain ladder: on installs without a gauge or radar day totals they are what the weekly water balance and the days-since-rain backstop read. The value is honored live since 0.7.17 (earlier builds always fetched 3 regardless of the setting); a config save applies on the next forecast refresh, no restart. A persisted `past_days = 1` is rewritten to 3 on load: 1 was the old never-honored template default, not an operator choice, and honoring it as written would shrink the archive on upgrade.

Related: the observed-rain ledger (`forecast_observations`) tags each day's total with its source (`gauge` | `radar` | `none`). A day whose rain owner is a model fill, stale, or absent records a `none` placeholder that never trains the bias model and never counts as a measured-dry day (a model's "rain today" is a whole-day forecast, not an observation); rows from before 0.7.17 read `legacy` and are treated as gauge-quality only on installs with a station source.

### Self-hosting Open-Meteo

Open-Meteo's engine is open source, and LocalSky can point at your own instance: set `endpoint` on the `open_meteo` source to its base URL. Your instance becomes the FIRST rung of the endpoint ladder; the hosted api.open-meteo.com and its mirrors stay behind it as automatic fallback, so a down self-hosted box degrades gracefully instead of blanking the forecast. Data served this way is labeled "Open-Meteo (self-hosted)".

```toml
[[sources]]
id = "open_meteo"
[sources.config]
endpoint = "http://192.0.2.10:8080"
```

What self-hosting actually does: the open-meteo container serves the same `/v1/forecast` API from model data it syncs to local disk. The data still comes from upstream (it downloads processed model runs from Open-Meteo's public AWS open-data bucket on a schedule), so you are not eliminating the data dependency; you are moving the failure domain. The API tier becomes yours (LAN latency, no rate limits, immune to api.open-meteo.com outages like 2026-07), while the sync runs in the background and a missed sync just means a gradually aging model run instead of an immediate outage.

Honest sizing: one regional high-resolution model with a limited history window is a few GB of disk and modest steady bandwidth; adding global models multiplies that quickly (tens of GB and up). A reasonable single-home setup syncs just the model that covers you (e.g. `ncep_hrrr_conus` plus `ncep_gfs013` fallback in the US, `dwd_icon_d2` + `dwd_icon` in Europe). See [github.com/open-meteo/open-meteo](https://github.com/open-meteo/open-meteo/blob/main/docs/getting-started.md) for the container and sync configuration. For most installs the hosted service plus LocalSky's built-in mirror ladder and regional failover chain is plenty; self-host when you want LAN-only forecasts, you hit rate limits, or you simply like running your own weather API.

## Per-field source selection

Three optional top-level keys let you steer which source drives each reading, on top of the per-source `priority`. All three are additive: leave them out and the plain priority merge applies unchanged.

`field_source_chains` maps a reading name (`temperature`, `humidity`, `wind_mph`, `rain_today_in`, `pressure_in_hg`, and so on) to an ordered list of source ids. The first source in the chain that is reporting fresh data owns the reading; if it goes quiet the next takes over. A reading with no chain falls back to the global per-source priority arbitration. Example:

```toml
[field_source_chains]
rain_today_in = ["ecowitt", "nws", "open_meteo"]
wind_mph = ["tempest", "open_meteo"]
```

`field_source_overrides` is the older single-pin form of the same idea: a reading name mapped to one source id. A pin is just a one-element chain, and the safety fallback is the same (the pin only wins while its source has a fresh value; otherwise the priority merge takes over). New configs should prefer `field_source_chains`; a bare pin still works.

```toml
[field_source_overrides]
pressure_in_hg = "davis"
```

`forecast_provider` pins which forecast-capable source drives the whole forecast pipeline (the daily/hourly arrays, ET0, and rain-tomorrow). The value is a source `id` for a forecast kind (`open_meteo`, `nws`, `met_norway`, `openweather`, `pirate_weather`, `weatherkit`). `null` (the default) keeps the priority arbitration, with Open-Meteo as the low-priority failover; naming a provider pins it to win regardless of ranking. An absent or disabled id is silently ignored, so a pin never blanks the forecast.

```toml
forecast_provider = "nws_forecast"
```

Settings, Devices, Reading priority is the visual equivalent: drag rows or use arrow keys to reorder each reading's chain (toggling between the automatic defaults and Custom), and pick the forecast provider. Soil moisture is out of scope here; it is bound per zone via `soil_probes`.

## `[[controllers]]`

```toml
[[controllers]]
id = "os_main"
default = true
enabled = true
kind = "opensprinkler_direct"
[controllers.config]
host = "192.0.2.10"
port = 80
password_md5 = "..."
poll_interval_s = 10
```

Exactly one controller should have `default = true`. The validator rejects PUTs that leave the system with zero defaults when any controller exists.

Supported `kind` values: `opensprinkler_direct`, `esphome_native`, `http_generic`, `mqtt_command`, `ha_service_call`, `rachio`, `hydrawise`, `bhyve`, `rainbird`, `dry_run`.

An ESPHome device takes `host`, `port` (default 6053) and `encryption_key`, the key under `api: encryption: key:` in the device's own configuration. Each zone's `controller_station` names one of its entities, `switch.<object id>` or `valve.<object id>`. Before LocalSky 1.2.5 the kind had a field `password`; ESPHome removed that password in 2026.1.0, and LocalSky passes over the field ([ESPHome devices](diy-controllers.md#an-esphome-device)).

## Editable, migrating ids

Source and controller `id` fields are editable. Renaming one migrates every reference automatically: the `field_source_chains` picks, the `forecast_provider` pin, each zone's probe IDs (including legacy `soil_sensor_id`), and each zone's `controller_id`. A rename never leaves a dangling reference. Rename through the Settings UI or by editing the config and applying it.

## `[zones.<slug>]`

Keyed by zone slug. Each zone:

```toml
[zones.back_yard]
display_name = "Back Yard"
area_sqft = 1800
species = "st_augustine"
soil_texture = "sandy_loam"
slope_pct = 2.0
sun_exposure = "full"           # full | partial | shade
sprinkler_type = "rotor"         # rotor | spray | mp_rotator | drip | bubbler
precip_rate_mm_hr = 14.2         # measured via catch-cup; null = catalog default
precip_rate_source = "measured"  # measured | catalog
root_depth_mm = null             # null = species default
mad_pct_override = null          # null = species default
max_run_minutes = null           # null = 60; longest single run (whole minutes, 5..=360)
controller_id = "os_main"
controller_station = "1"         # the controller's own id for this zone
controller_zone_name = null      # the controller's name for it; a label only
soil_probes = []                 # no bindings: use the water balance alone
soil_aggregation = "median"     # median | average | minimum
target_min_pct_soil = 30.0
saturation_pct_soil = 70.0
weekly_budget_in = null          # null = 1.00 turf, 0.50 shrub/garden/bed
sessions_per_week = null         # 1..=7; null = 2 turf, 1 shrub/garden/bed
rain_credit_cap_in = null        # 0.05..=5.0 in/day; null = derived from soil + roots
scheduling_model = null          # null = the engine default; weekly | soil
photo_url = null
```

`weekly_budget_in` and `sessions_per_week` are the two settings that size a
run; the zone editor (Settings, then Zones) carries them as **Weekly target**
and **Sessions per week**. The weekly balance settles `weekly_budget_in` (a gross weekly depth,
inches including rain) against observed rain, water already applied, and a
probability-weighted forecast credit, then splits the remainder across the
sessions still expected this week. Neither moves with the season: nothing
recomputes them from ET0 or the crop coefficient. When unset, both come
from a default set by the zone's `species`: its peak crop coefficient
against reference turf, so warm-season turf starts at 1.00 in over 2
sessions, a vegetable bed at 1.15 in, and established shrubs at 0.55 in
over 1. See [Weekly water budget](water-budget.md).

`rain_credit_cap_in` caps how much rain one DAY may credit against the
weekly target (inches). Rain beyond it in a single day drains past the
roots and does not count. Unset, it derives from the zone's soil texture
and root depth; the zone editor carries it as **Rain the soil can bank
per day** with the derived value in the placeholder. A save outside
0.05..=5.0 is refused; a value already in a config file is clamped into
range at load. See [Weekly water budget](water-budget.md).

`scheduling_model` pins this zone to one scheduling model regardless of
the engine default; `null` follows `engine.scheduling_model`. The zone
editor carries it as **Watering method** after the rain-cap field. Under
`soil`, the weekly fields change roles: a `weekly_budget_in` you set by
hand acts as a rolling-7-day delivery ceiling on the soil model's refills
instead of sizing sessions (an inferred target never caps),
`sessions_per_week` stops steering because cadence is emergent from soil
texture and roots, and `rain_credit_cap_in` keeps its per-day meaning
inside the soil replay. All three keep their full weekly meaning for
zones the weekly model governs. See
[the soil model](irrigation-engine.md#the-soil-model).

`sessions_per_week` accepts 1 through 7. Sessions space at
`floor(7 / sessions_per_week)` days, so above 7 that spacing works out to
less than a day and stops holding a zone that has already watered today. A
save outside the range is refused; a value already in a config file is read
as 7 rather than blocking the file from loading.

`species` enum: `st_augustine`, `bermuda`, `zoysia`, `bahia`, `centipede`, `kentucky_bluegrass`, `tall_fescue`, `perennial_ryegrass`, `ornamental_shrubs`, `vegetable_garden`, `drip_xeriscape`, `other`. See [grass-species.md](grass-species.md).

`soil_texture` enum: `sand`, `loamy_sand`, `sandy_loam`, `loam`, `silt_loam`, `clay_loam`, `clay`. See [soil-textures.md](soil-textures.md).

`max_run_minutes` caps a single dispatch for the zone (60 minutes when unset). It applies live on save. Raising it past 60 is confirmed in the UI at save time and sends a notification to subscribed devices; an active watering restriction's per-zone cap still wins via min().

The [tuning report](tuning-report.md)'s Apply action writes exactly these fields (`soil_texture`, `precip_rate_mm_hr` plus `precip_rate_source`, `root_depth_mm`, `weekly_budget_in`, `sessions_per_week`, `max_run_minutes`) through the same validated save path as the settings editor; `null` restores the documented default.

## `[llm]`

```toml
[llm]
provider = "auto"            # auto | ollama | llamacpp | openai_compat
timeout_s = 20
explanation_ttl_s = 300
anomaly_ttl_s = 3600

[llm.config]
# fields depend on provider
```

`auto` probes localhost in order: Ollama (11434), llama.cpp (8080), LM Studio (1234). First success wins. Override the probe list via `[llm.config] probe_order = ["http://..."]`.

`ollama` requires `{ base_url, model }`.
`llamacpp` requires `{ base_url }`; `model` optional.
`openai_compat` requires `{ base_url, model }`; `api_key` optional.

Omit the entire `[llm]` block to disable the advisor.

## `[notifications]`

```toml
[notifications]

[notifications.web_push]
vapid_public        = "..."
vapid_private_path  = "/keys/vapid-private.pem"
vapid_subject       = "mailto:you@example.com"

[notifications.mqtt]
host             = "broker.local"
port             = 1883
tls              = false            # true encrypts; usually port 8883
username         = null
password         = null
discovery_prefix = "homeassistant"
publish_enabled  = true
subscribe_enabled = false

[notifications.ntfy]
base_url   = "https://ntfy.sh"
topic      = "your-private-topic"
auth_token = null

[notifications.slack]
webhook_url = "https://hooks.slack.com/services/..."
```

Each section is optional. Omit to disable that channel. **Send test notification** under Settings > Notifications checks ntfy and Slack; see [Notifications](notifications.md#send-a-test-notification). A test sends to servers on your network, on the LocalSky host and on the internet. It does not send to link-local, unspecified, multicast or broadcast addresses or to the metadata addresses of Alibaba Cloud, AWS and Google Cloud, and it does not follow a redirect. One test per channel runs at a time.

### Web Push keys

Web Push needs a VAPID keypair, so that the push service can verify that messages come from your LocalSky. LocalSky makes it by itself the first time it is needed, keeps the private key in `keys/vapid-private.pem` beside its configuration file, and reuses it. A [backup](backup-restore.md) leaves the key out: restored on another server, LocalSky makes a new one, and each device has to connect once more.

To use a keypair of your own, name it in the environment. A key is used only when both the path and the public key are set:

| Variable | What it is |
|---|---|
| `VAPID_PRIVATE_KEY_PATH` | Path (inside the container) to a PEM private key file. Both PKCS#8 (`BEGIN PRIVATE KEY`) and SEC1 (`BEGIN EC PRIVATE KEY`) PEMs are accepted |
| `VAPID_PUBLIC_KEY` | The matching public key as **unpadded base64url** (87 characters): the raw 65-byte uncompressed P-256 point, the same `applicationServerKey` format browsers use |
| `VAPID_SUBJECT` | Optional contact URI (`mailto:` or `https:`) the push service can use to reach you. Defaults to the LocalSky project URL |

LocalSky works out the public key from the private key file, so the two cannot disagree. When a key you named cannot be read, LocalSky does not make another one, because every connected device trusts yours: Web Push stays unavailable until the file is back, and the log names it. Other notification channels continue working.

#### 1. Generate the keypair

`openssl` produces exactly what LocalSky loads:

```bash
mkdir -p ./localsky-keys

#### 2. Mount the key and set the environment

The private key lives in a host directory mounted read-only into the container. With Docker Compose:

```yaml
environment:
  - VAPID_PUBLIC_KEY=BNJxRy7...87-chars
  - VAPID_PRIVATE_KEY_PATH=/keys/vapid-private.pem
  - VAPID_SUBJECT=mailto:you@example.com
volumes:
  - ./localsky-keys:/keys:ro
```

The app runs as uid 10001. Unlike the writable `/data` volume (whose ownership the container fixes automatically), the keys directory is mounted read-only, so the container cannot adjust it for you. Make sure uid 10001 can read the PEM on the host:

```bash
chown 10001:10001 ./localsky-keys/vapid-private.pem
chmod 440 ./localsky-keys/vapid-private.pem
```

Restart the container after changing its environment variables.

The `[notifications.web_push]` block in `localsky.toml` (`vapid_public`, `vapid_private_path`, `vapid_subject`) takes precedence over these environment variables.

#### 3. Verify the server side

```bash
curl http://localhost:8090/api/v1/push/vapid-key
```

A configured instance returns `{ "public_key": "BNJxRy7..." }`. A `503` with `{ "error": "vapid not configured" }` means the key did not load; check the container logs for `push:` warnings, which name the file.

`503` from `POST /api/v1/push/subscribe` with `"history db not configured"` means that the history database, where subscriptions are stored, could not be opened at startup. A delivery that fails later leaves a line `push: send ... failed` in the log. Endpoints a browser has revoked are removed the next time a push to them fails.

## `[engine]`

```toml
[engine]
scheduling_model         = "soil"   # weekly | soil; the wizard writes soil for new installs
capture_efficiency       = 0.70     # read by the soil model (see below)
session_rain_defer_in    = 0.10     # weekly-model zones only; soil zones defer by deficit
soak_minutes             = 5        # floor under the derived per-zone soak, not the soak itself
interleave_cycles        = true     # water other zones during soak pauses; turn off for well/low-recovery supplies
et0_method               = "auto"   # not read at all (see below)

[engine.skip_rules]
already_wet_in              = 0.05   # 1.3 mm
rain_now_in_hr              = 0.01   # 0.25 mm/hr
rain_next_4h_skip_in        = 0.10   # 2.5 mm
rain_3day_factor            = 1.5
heat_advisory_temp_f        = 95.0   # 35 C
heat_advisory_humidity_pct  = 60.0
heat_advisory_dry_days      = 2
wind_forecast_slack_mph     = 5.0    # 8 km/h
max_wind_mph                = 10.0   # 16 km/h
min_temp_f                  = 38.0   # 3.3 C
rain_skip_in                = 0.25   # 6.4 mm
frost_skip_soil_f           = 35.0   # 1.7 C
```

All values match v0.1 hardcoded constants, with two exceptions. See [skip-rules.md](skip-rules.md) for what each skip threshold does.

`scheduling_model` picks which model sizes and schedules automatic morning runs for every zone without a per-zone pin: the weekly water balance (`weekly`) or the [soil model](irrigation-engine.md#the-soil-model) (`soil`, the default). The Engine settings page carries it, it hot-reloads like the rest of the watering policy, and the setup wizard writes `soil` for new installs at apply time; an upgraded config keeps whatever it holds. A config that never chose carries no key at all and follows the shipped default (`soil` today), and saves of unrelated settings keep it that way: only choosing a model on the Engine page (or writing the key yourself) makes the choice explicit.

`capture_efficiency` is read by the soil model: the replay credits rain and applied water through it and each refill divides by it, so on soil-governed zones editing it changes run length, and the zone math panel there shows the configured value. Weekly-governed sizing does not read it (the weekly target is gross), and the soil projection plus the math panel on weekly zones keep the fixed 0.70. Its other reader is the tuning report's measured-sprinkler-rate check, which divides a probe's rise by it. `et0_method` is accepted and validated but not read: the ET0 path always runs the automatic method (Penman-Monteith when the inputs are there, otherwise ASCE-simplified, otherwise Hargreaves-Samani).

`interleave_cycles` waters other zones during a zone's cycle-and-soak pauses instead of idling through them, shortening the morning sequence. Default on; turn it off on installs fed by a well or low-recovery pump, where the idle soak gaps double as supply recovery time (the setup wizard's water-supply question sets this for you). One valve still runs at a time and soaks are minimums that may stretch, never shrink; details in [irrigation-engine.md](irrigation-engine.md#cycle-and-soak). `interleave_cycles` and `soak_minutes` hot-reload with the rest of the watering policy: a change applies on the next scheduler tick (the next morning's plan), no restart needed. Both, plus the seasonal water-budget dial, are editable on the Engine settings page.

### Rules and limits

The limits of the [rule list](skip-rules.md) are the keys above, under `[engine.skip_rules]`. Three more have no field in the app:

```toml
[engine.skip_rules]
rain_observed_window_days  = 1     # today plus this many past days of measured rain
soil_quarantine_enabled    = true  # distrust offline or outlying probes
soil_outlier_threshold_pct = 35.0  # distance from the other probes before distrust
```

- `disabled_rules` lists the ids of rules switched off in Rule Lab. Ids of rules that are always on are ignored. A disabled rule stays in the decision trace.
- Freeze, wind and rain rules read `temp_now_f`, `temp_min_24h_f`, `wind_now_mph`, `wind_max_today_mph`, `rain_intensity_now_in_hr`, `rain_today_in`, `rain_next_4h_in` and `rain_3day_weighted_in`. A rule whose reading is missing does nothing, except for the rain forecast, where a missing amount holds.
- The rule **Soil too dry** compares a zone's probe with its `target_min_pct_soil`.
- With `soil_quarantine_enabled`, the reading of a distrusted probe is taken from the other trusted probes for the saturation and dry-floor rules. A zone whose own bound probe is missing or untrusted is still held.
- Your own rules are under `conditions.rules`. All enabled rules in scope are walked: the first skip gives the reason, scale factors multiply and are clamped to 0.5 to 1.5, and the result is capped at the zone's maximum run time. A comparison with a missing reading is unknown and does not fire a rule. Tomorrow's rain chance counts as 100 percent when a provider gives none.
- Rhai script rules can only add holds, and they apply under Force too. Missing rain inputs are `()`; a script that does arithmetic on them fails and holds watering under the script's name.
- A verdict is `skip`, `run` or `run_extended`. `run_extended` is a label; the minutes come from the zone's need.
- Limits apply at the next pass, within a minute, without a restart. Every decision is stored in the table `verdict_history` with its inputs.

### Watering restrictions

Rules from your water authority, municipality, or homeowners' association live under `[engine]` as a list. Empty list (the default) means no restrictions are enforced. When multiple restrictions are active, the engine ANDs them all; the strictest wins.

Example: a Florida water-district rule, keyed to the daylight-saving switch:

```toml
[[engine.watering_restrictions]]
id = "sjrwmd_dst"
name = "SJRWMD daylight-saving rule"
enabled = true                      # default: true
effective = { kind = "dst_only" }   # all_year | dst_only | standard_only | date_range
allowed_weekdays_odd  = [3, 6]      # 0 = Sunday .. 6 = Saturday; empty = no parity gate
allowed_weekdays_even = [4, 0]
forbidden_hour_start = 10           # inclusive start of the no-watering window (local hour)
forbidden_hour_end   = 16           # exclusive end
max_minutes_per_zone = 60           # optional per-session cap; min of all active caps wins
```

Example: an Australian-style summer stage restriction (no watering 10:00-16:00, December 1 to March 31, even-numbered houses Tuesday/Saturday, odd-numbered Wednesday/Sunday):

```toml
[[engine.watering_restrictions]]
id = "summer_stage2"
name = "Stage 2 summer restrictions"
effective = { kind = "date_range", start_month = 12, start_day = 1, end_month = 3, end_day = 31 }
allowed_weekdays_even = [2, 6]
allowed_weekdays_odd  = [3, 0]
forbidden_hour_start = 10
forbidden_hour_end   = 16
```

`effective` decides when the rule applies: `all_year`, `dst_only`, `standard_only` (the complement), or `date_range` with `start_month`/`start_day`/`end_month`/`end_day` (wraparound ranges like Nov 15 to Feb 28 work). `dst_only` uses **US** daylight-saving dates (2nd Sunday of March to 1st Sunday of November); outside the US, use `date_range` for seasonal windows. The odd/even weekday gates only do anything when `[deployment]` sets `address_parity = "odd"` or `"even"`; the default `"not_applicable"` makes parity gates a no-op.

## `[[manual_schedules]]`

Fixed weekday-and-time schedules that run beside the automatic plan. Each schedule fires one zone:

```toml
[[manual_schedules]]
id = "back_yard_mwf"
name = "Back yard, Mon/Wed/Fri early"
zone_slug = "back_yard"        # must match a key under [zones]
enabled = true                 # default: true
weekdays = [1, 3, 5]           # 0 = Sunday .. 6 = Saturday; empty = never fires
start_hour = 5                 # local time, 0..23
start_minute = 30              # 0..59
duration_minutes = 20
mode = "override"              # override (default) | floor
ignore_weather_safety = false   # explicit per-schedule weather waiver; off by default
```

- `override` (default): while an enabled override schedule applies to a zone that day, automatic watering of that zone is suppressed. The zone's automatic plan for that day is zero and the detail panel reads "Scheduled 0 min"; the engine's other figures still show.
- `floor`: the schedule fires AND the engine may add more runs that week if the weekly water balance says the zone still needs water. The scheduled run's water counts against the weekly target like any other run, and it resets the session-spacing clock, so a schedule firing as often as the zone's own `sessions_per_week` cadence leaves the engine no day to add on. See [Manual schedules](schedules.md).

Manual schedules respect watering restrictions exactly like automatic runs do: a blocked dispatch is skipped with the reason logged to run history.

Rain delay, a pause with no end, and an active Skip override also stop a manual schedule. `ignore_weather_safety = true` is a separate deliberate waiver: the UI requires a confirmation naming the physical risks, marks the saved schedule **Ignores weather**, and records the bypassed gate when it dispatches. The waiver never defeats an operator hold or a watering restriction. The dashboard's Force control has narrower scope: it bypasses rain and soil recommendations while enabled safety checks remain binding.

## `[auth]`

Authentication policy. Identity itself (accounts, sessions, `lsk_` API tokens) lives in the SQLite database, not in this file; this block only sets the policy. Full walkthrough: [Authentication](authentication.md).

```toml
[auth]
mode = "disabled"          # disabled (default) | required
session_ttl_days = 30      # rolling browser-session lifetime
trusted_networks = []      # CIDRs that skip auth while mode = "required", e.g. ["10.0.0.0/24"]
trusted_proxies = []       # CIDRs of YOUR reverse proxies; makes X-Forwarded-For believable
# proxy_auth_header = "X-Auth-Request-Email"  # identity header an authenticating proxy stamps
# proxy_auth_allow = ["you@example.com"]      # allowed values (case-insensitive); empty = any non-empty value
```

Configs without an `[auth]` block behave exactly as before (no login). With `mode = "required"`, static assets, `/api/v1/info`, and the `/ingest/*` receivers stay public; everything else needs a session or a Bearer token.

`proxy_auth_header` names the identity header an authenticating reverse proxy (for example oauth2-proxy's `X-Auth-Request-Email`) stamps on requests it has already logged in. It is honored only when the request's direct peer is inside `trusted_proxies`, and it vouches the caller as an authenticated operator on the privileged config/backup routes in both auth modes. `proxy_auth_allow` optionally restricts which header values qualify. The proxy must strip or overwrite the header on client traffic. Full walkthrough: [Authentication](authentication.md#an-authenticating-proxy).

## `[network]`

```toml
[network]
mdns_enabled = true   # default: true
```

Announces `_localsky._tcp` via mDNS so the Home Assistant integration and LAN clients can discover the instance. Announce-only; needs host networking under Docker to be visible beyond the container.

## `[updates]`

```toml
[updates]
check_enabled = false   # default: false
```

Off by default; nothing phones home. When enabled (restart required), LocalSky polls the project version manifest at `localsky.io/latest.json` about once a day (the running version travels in the User-Agent, nothing per-install) and serves the comparison at `GET /api/v1/updates`. Nothing self-updates; `docker pull` stays the upgrade mechanism. See [Upgrading LocalSky](upgrading.md#update-notifications).

## `[persistence]`

Open Settings, **History retention**, or search Settings for “retention”. Sensor
readings default to 90 days; watering records default to forever. Enter 0 to keep
either forever. Shortening a limit asks for confirmation because cleanup permanently
deletes older records. Download a backup first if you need to keep them.

Saved limits apply without restarting: sensor cleanup runs hourly as readings
arrive, and watering cleanup runs daily. The equivalent configuration is:

```toml
[persistence]
retention_days      = 90   # default: 90
runs_retention_days = 0    # default: 0 (keep forever)
```

- `retention_days`: days of sensor readings to keep. Older readings are deleted as new ones arrive, at most once an hour. `0` keeps everything forever.
- `runs_retention_days`: days of run / skip / decision history to keep. `0` (the default) keeps everything forever, which is what makes year-over-year trends in History possible. Set a cap only if disk is genuinely tight.

### `[persistence.backup]`

```toml
[persistence.backup]
enabled = true   # default: true
hour    = 1      # default: 1, the hour of the day in your time zone, 0 to 23
keep    = 3      # default: 3, 1 to 30
```

The [backup LocalSky makes every night](backup-restore.md). Three do not take much room, and a mistake noticed two days later can still be undone. A saved change applies without a restart. `LOCALSKY_AUTO_BACKUP_HOURS` and `LOCALSKY_BACKUP_KEEP` [win over it](backup-restore.md#with-variables-in-place-of-settings), and `LOCALSKY_BACKUP_DIR` names another folder.

### Files in the data folder

| File | What it holds |
|---|---|
| `localsky.toml` | Your entire configuration: location, sources, controllers, zones, schedules, restrictions, notification channels |
| `localsky.ledger.toml` | LocalSky's own record beside the config: which config migrations have run, which forecast authorities it seeded, the Home Assistant helper migration. Not for editing |
| `irrigation.db` | The SQLite database: run history, sensor history, verdict history, decision traces, web push subscriptions, and (when auth is enabled) accounts, sessions, and API tokens. It also holds a small cache of outside answers: the map's forecast, wind and storm layers, the NWS grid cell and stations for your location, and the update check |
| `irrigation.db-wal`, `irrigation.db-shm` | SQLite write-ahead-log sidecars; present while the container runs |
| `backups/` | The backups LocalSky makes by itself, and one copy of the database from before the last update that changed it |
| `backup-status.json` | When the last backup was tried, and why there is none |
| `*.restore`, `irrigation.db.restore-state.json` | Pending restore files and the durable record that identifies a complete staged set; preserve them if startup reports an interrupted restore |
| `localsky.toml.restore-hot-apply.pending` | Present during a config-only restore; a leftover means the apply did not finish and startup requires recovery |
| `*.pre-restore.<transaction>` | Prior live files retained during restore activation, including the old database's journal sidecars |
| `localsky.toml.draft` | First-run wizard progress, if you saved mid-wizard; deleted when the wizard finishes |
| `instance-id` | A stable random identity used for mDNS and Home Assistant pairing |
| `site/photos/` | Zone photos uploaded through the zone editor |
| `radar-tiles/` | Radar pictures kept for the map, at most 200 MB. LocalSky fetches them again when they are missing |

The database runs in WAL mode, so SQLite can recover interrupted database transactions. Replacing the config, ledger, and database is a separate operation: an interrupted restore refuses startup until you recover a complete set.

### The size of the database

Most of `irrigation.db` is sensor readings. Since release 1.2.4 a reading takes about a tenth of the space it took before. Two minutes after the first start of the new release, LocalSky begins to move the readings you have to the new form. That takes minutes on a fast disk and can take hours on an SD card. Watering, pages and backups work as usual meanwhile, and a restart only interrupts the move. The log has one line when it begins and one when it is done, with the number of readings and the sizes.

Backups made after that are small. The file `irrigation.db` itself still has its old size then, with most of it free. The next time LocalSky starts, it gives the free part back to the disk, before it connects to your controllers. The log has a line with the size before and after and the time it took: seconds on a fast disk. LocalSky does this whenever at least half of the file is free and that is 50 MB or more.

If a zone was running when LocalSky stopped, closing the valve comes first, and a later start shrinks the file. If the small copy of the file takes longer than 10 seconds to build, or the disk is too full, LocalSky leaves the file as it is, says so in the log, and tries again at the first start after 30 days. On a slow disk you can do it yourself instead. Wait for the line that says the move is done, stop LocalSky when no zone is running, and rewrite the file:

```bash
docker stop localsky
sqlite3 /opt/localsky/data/irrigation.db "VACUUM;"
docker start localsky
```

The rewrite needs free disk space of up to twice the size the file ends at: one copy in the system's temporary folder, one beside the database.

An older release does not see the readings that were moved. To go back to one, restore a backup made before the update, or [the copy LocalSky made before it](backup-restore.md#go-back-after-an-update).

## `[ui]`

Server-side UI presentation defaults. These set the baseline; per-browser choices persist in each device's localStorage and win over them once a user changes something.

```toml
[ui]
hidden_soil_probes = []                      # soil probes removed from the sensor lists
default_style      = "field"                 # field | slate | classic; the wizard writes field for new installs

[ui.radar]
providers      = []                          # default: [] (Auto, the set for the region)
default_layers = ["precip", "nexrad", "..."] # overlays on for a browser with no saved preference
keep_tiles     = true                        # keep the animated radar's pictures on this server
```

- `ui.hidden_soil_probes`: soil probes you removed that their origin still offers (a Home Assistant sensor, or a channel a source keeps reporting), as probe ids (`ha:<entity>` or `source:<id>:<key>`). The sensor lists and the zone picker leave them out. **Remove probe** adds to this list and **Show again** under Settings, Sensors takes a probe off it. A probe bound to a zone is always listed.

- `ui.default_style`: the [theme](theme.md) of a browser that has not chosen one. Without the key, an existing installation keeps Classic Blue and asks each browser once.

- `ui.radar.providers`: the radar tile providers offered in the layer menu, by catalog id (see `radar_catalog::providers()`). Empty (the default) means Auto: the regional recommended set for your station location. Non-empty means exactly this menu, in this order; any catalog provider is allowed anywhere, so you can deliberately switch on an out-of-region source to compare.
- `ui.radar.default_layers`: which overlays are enabled by default for a browser that has no stored preference yet. Accepts provider ids and feature ids from the radar catalog. Once a user toggles layers, their per-browser choice persists in localStorage and wins over this list.
- `ui.radar.keep_tiles`: `true` (the default) fetches each picture of the animated radar once and serves it to every device, from the `radar-tiles` folder in the data folder (200 MB at most). `false` empties the folder, and every browser asks the sources itself.

## Env var interpolation

Anywhere a string field appears, you can interpolate environment variables via `${NAME}`. Useful for secrets:

```toml
[notifications.web_push]
vapid_public  = "${VAPID_PUBLIC}"
vapid_private_path = "${VAPID_PRIVATE_PATH}"
```

Escape with `$${literal}` if you need a literal `${...}` in the value.

## Saved secrets

Settings, the raw editor and the API do not show a saved password, token or key. They show `***redacted***` in its place, and saving that back keeps the saved value. A user name and password written into an address are hidden the same way, and the rest of the address stays readable: `https://***redacted***@host:8123`.

A saved secret goes only to the server it was saved with. If you change the scheme, host or port of an address and leave `***redacted***` beside it, LocalSky refuses the save, says which field to enter again and changes nothing. Enter the secret together with the new address. Changing only the path keeps the secret. A key for a service without an address of its own, such as `openweather`, is kept as long as the entry's `kind` stays the same. An address written as `${NAME}` counts as changed, so enter the secret with it, or name both in the file.

Sources and controllers are matched by their `id`. Renaming one under Settings > Devices keeps its secrets. In the raw editor a new `id` is a new entry, so enter its secrets again.

## Trusted certificates

`LOCALSKY_EXTRA_CA_CERTS` is an environment variable, not a config field: the path, inside the container, of a PEM file with root certificates to trust in addition to the system's. Set it if a server LocalSky connects to uses a certificate from your own authority. It is read at startup and applies to every encrypted connection LocalSky opens: HTTPS, MQTT with `tls = true`, the live Home Assistant connection (`wss://`) and Web Push. Unset, nothing changes. Steps: [Your own certificate authority](notifications.md#your-own-certificate-authority).

If the file is missing, unreadable, damaged or contains a private key, LocalSky starts without it, writes `LS_CONFIG_EXTRA_CA` to the log and says so in a failed test. The app runs as uid 10001, which must be able to read the file. If the file is loaded and a server is still not trusted, check that it holds the authority that issued the server's certificate, and that the server sends its intermediate certificates along with its own. A self-signed server certificate is not an authority and is usually still refused: issue the server a certificate from your own authority, with the server's name or address in it. The diagnostics bundle shows the path and the number of certificates, never their contents.

## Validation

`PUT /api/v1/config` validates structurally (serde decode) and semantically:

- `schema_version` must equal or be less than what the binary supports
- Source ids and controller ids must be unique
- Exactly one controller can have `default = true` (zero is allowed only when `[[controllers]]` is empty)
- Each zone's `controller_id` must reference a configured controller
- `lat` in `[-90, 90]`, `lon` in `[-180, 180]`

Bad PUTs return 422 with the specific failure; on-disk file is untouched.

## Migrations

There are two migration chains. Config migrations (`schema_version` in `localsky.toml`) are an ordered list applied exactly once on load and recorded in `localsky.ledger.toml` beside the config; that ledger also holds the server-owned records (seeded forecast authorities, the 0.7.22 helper migration) that no config write can touch, and it travels inside a backup bundle. On boot, the database migration runner replays any database migrations the file has not seen yet. Schema bumps live in [app/src/persistence/migrations/](https://github.com/silenthooligan/localsky/blob/main/app/src/persistence/migrations/) as numbered SQL files, each applied in its own transaction and recorded in the `schema_migrations` table. The config file's own `schema_version` is currently `3`; older configs migrate their soil binding into the probe list, and a config newer than the binary is refused at load. Details: [Upgrading LocalSky](upgrading.md#config-and-database-migrations).

LocalSky records a config snapshot on every save. Each successful write (a settings `PUT`, a raw-TOML save, or the wizard apply) first copies the previous on-disk `localsky.toml` to `<config_dir>/snapshots/<unix_ts>.toml`, keeping the newest 20 and pruning older ones. To list and restore them:

```bash
# List available snapshots (newest first).
curl http://localhost:8090/api/v1/config/snapshots
# -> {"snapshots":[{"ts":1765400000,"applied_at_epoch":1765400000,"schema_version":2,"note":null}, ...]}

# Roll back to one. The snapshot is validated before the swap, and the
# current config is snapshotted first so the rollback is itself reversible.
curl -X POST -H 'Content-Type: application/json' \
    -d '{"ts": 1765400000}' \
    http://localhost:8090/api/v1/config/rollback
```

`POST /api/v1/config/rollback` also accepts the legacy `?to=<ts>` query form. A rollback hot-reloads the restored config into the running engine just like a normal save. Snapshots cover config only; keep [backup bundles](backup-restore.md) for full config-plus-database history.

## Programmatic schema

The JSON Schema is published at runtime: `GET /api/v1/config/schema`. The settings UI uses it to generate form widgets and to validate input client-side. Schemars-derived, so it tracks the Rust struct definitions exactly.

## Backup + restore

Covered in full in [Backup, restore, and recovery](backup-restore.md). The short version: all persistent state is `/data/localsky.toml` plus `/data/irrigation.db`, and `GET /api/v1/backup` hands you both as one consistent `.tar.gz` (also available as the Download backup button under Settings, Advanced). LocalSky makes the same file every night by itself.

## Optional analytics for public instances

LocalSky never sends telemetry. If you run a *public* instance (a demo,
a showcase) and want to measure visits with your own analytics tool,
set all of these and the app shell renders one script tag; leave them
unset (the default) and nothing is loaded or sent, ever:

```bash
LOCALSKY_ANALYTICS_SRC=/stats/u.js            # your tracker script URL
LOCALSKY_ANALYTICS_WEBSITE_ID=<your-site-id>  # data-website-id value
LOCALSKY_ANALYTICS_HOST_URL=                  # optional data-host-url
```

### Multiple soil probes

Use the zone editor to select probe IDs returned by `/api/v1/sensors/soil`.
Each binding has `sensor_id`, `excluded_from_decisions` (default false), and
`stale_after_s` (default 86400; range 1 through 604800 seconds). For example:

```toml
[[zones.back_yard.soil_probes]]
sensor_id = "source:ecowitt_gw:soilmoisture1"
excluded_from_decisions = false
stale_after_s = 900

[[zones.back_yard.soil_probes]]
sensor_id = "source:ecowitt_gw:soilmoisture2"
excluded_from_decisions = true
stale_after_s = 900
```

A nonempty `soil_probes` list takes precedence over legacy `soil_sensor_id`.
An empty list falls back to the legacy field, so clear both to remove all
bindings. Excluding every probe keeps the zone held. See
[probe aggregation and freshness](soil-sensors.md#several-probes-in-one-zone).

Probes removed in the app while their source still offers them are listed in
`ui.hidden_soil_probes`. Binding such a probe to a zone in this file lists it
again, whatever that list says.
