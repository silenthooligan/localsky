# Troubleshooting

Start with the failing component and its error detail. A running server can still have an unavailable source, an unbound zone, or a controller that did not complete a command.

## Capture useful evidence

Open **Settings > About** for the version and inspect the relevant device status. For Docker:

```bash
docker logs --since 15m localsky
curl -i http://localhost:8090/api/v1/info
```

Use `GET /api/v1/health` for health detail; anonymous responses are reduced. `?strict=1` returns 503 when overall status is not healthy. Supply a bearer token for privileged diagnostics.

For a report, include the action, timestamp and timezone, LocalSky version, installation type, stable error code, and request ID.

## A notice at the top of the page

These notices are on every page while the trouble lasts, with the time since when.

| Notice | What it means | What watering does |
|---|---|---|
| **This device is offline** | The phone or computer has no network. The page keeps the last values. | LocalSky goes on without it. |
| **LocalSky is not answering** | This device has a network, but the server does not answer. The page reconnects by itself. | No watering starts while the server is off. |
| **No weather source has reported since…** | Every source has been silent for an hour, most often because the server has no internet. | The last forecast counts for up to six hours. After that watering is skipped until a source answers. |
| **The sprinkler controller has not answered since…** | LocalSky cannot reach it: no power, no network, or a changed address. | Its zones cannot be watered until it answers. |

When only the forecast is missing and a station still reports, the header of the 7-day forecast says since when, and the current readings go on.

## Report a problem

**Feedback**, the last row of every page, opens a GitHub issue with your words and the version, build, page, window size and browser already filled in. Nothing is sent until you submit the issue on GitHub. Two more things are there if you want them:

- **Include a settings summary** adds the kinds of sources, controllers and services you use, what is switched on, and the state of the health checks. It has no names, addresses, keys, coordinates or log text, and the sheet shows the exact lines first. The UTC offset and the regional services in it show your country or region. If your own text is long, the end of the summary is cut and its last line says so.
- **Download full diagnostics** saves `localsky-diagnostics-<date>.json`: health, the configuration, the current watering decision and the last 300 log lines. Passwords, keys, the ntfy topic and the sign-in allow list are removed. Names, contact and network addresses, identifiers and your location are in it. LocalSky does not send it anywhere. Read it before you attach it to a public issue, or keep it for a maintainer who asks.

Both need the same access as changing settings. With sign-in off, anyone on your own network has that access and sees both. The same data is at `GET /api/v1/diagnostics/summary` and `GET /api/v1/diagnostics`.

[API error reference](api-errors.md) · [Source error codes](source-errors.md)

## Home Assistant returns HTTP 500

A 500 from HA's `/api/states` is an upstream failure, not proof that a mapped entity is missing. LocalSky 0.9.2 can fall back to reading individually mapped entities within the same request deadline.

If the mapped reading now works, the fallback recovered that input. It does not identify or repair the cause of HA's bulk-endpoint failure. Check HA's logs at the same timestamp for the exception and integration involved. Include LocalSky's operation, upstream status, error code, and request ID when reporting continued failures.

For a single unavailable entity, verify the exact entity ID, its current state, unit, and mapping in LocalSky. Do not map a preceding-minute rain reading as a daily total; use **Rain last minute (accumulate today)**.

## Home Assistant shows LocalSky offline over MQTT

LocalSky publishes `online` to `<discovery prefix>/<node>/availability` when it connects to the broker, and the broker publishes `offline` for it when that connection ends. If the topic reads `offline` while LocalSky runs, or the retained discovery payloads still name an older `sw_version`, the broker is not keeping what LocalSky publishes.

The usual cause is a broker access list. Mosquitto acknowledges a publish its access list denies, so the connection looks healthy from LocalSky's side, and the broker log shows `Denied PUBLISH from localsky-pub-<name>`. Give the user in the Home Assistant MQTT settings permission to publish and subscribe under the discovery prefix, for example `topic readwrite homeassistant/#`. A user that can only read probe topics is not enough. Also confirm the host and port are the broker Home Assistant uses.

From 1.1.1, LocalSky subscribes to its own availability topic and logs a warning when its `online` does not come back within 15 seconds. An `offline` that arrives while LocalSky is connected is answered with `online`, at most once a minute.

Changing the deployment's Identity name, or the discovery prefix, moves LocalSky to a new MQTT node. The old node's retained topics stay on the broker, and Home Assistant keeps a LocalSky device from them with every entity unavailable. From 1.1.2, LocalSky records the node it publishes under and removes the previous node's retained topics after a change. On earlier versions, delete the topics under `<prefix>/+/<old node>/` and `<prefix>/<old node>/availability` yourself.

## OpenWeather returns 401

LocalSky calls OpenWeather One Call API (endpoint 3.0). It needs OpenWeather's separate "One Call API" subscription, which their checkout lists as OneCall 4.0, and the first 1,000 calls a day are free. A key without that subscription gets 401 even though it works on the 2.5 endpoints. Subscribe in your OpenWeather account. LocalSky polls every 10 minutes, about 144 calls a day.

## Tempest has no readings

The local Tempest path listens for UDP broadcasts on port 50222. Confirm the source is enabled, the hub is on a reachable broadcast network, and Docker uses host networking where necessary.

If HA already owns the local listener on the same host, use [HA passthrough](hacs.md#use-home-assistant-weather-sensors) or move ownership deliberately. Disabling or removing LocalSky's native source releases its listener within about 15 seconds.

A cloud Tempest connection is a separate path with its own credentials and internet requirement.

## Ecowitt discovery finds nothing

Local discovery needs broadcast reachability to the gateway. Enter the gateway IP manually for a polling source if discovery cannot cross your network. For custom uploads, verify the destination host, port, protocol, and path against [sensor setup](sensors.md).

## Rain today went down within the same day

The log says `rain today went DOWN within the same day; keeping the higher total`, and the source's row under **Settings → Devices** shows the time it happened. A daily total should only rise until midnight, so LocalSky keeps the higher figure. There are two usual causes:

- The gauge resets its daily total at a set time, such as 09:00. [Set that time](sources.md#a-gauge-that-resets-at-a-set-time) on the source.
- The mapped value is rain per minute or rain in the last hour, not a daily total. Map a daily total instead.

The log line `rain today went DOWN away from the reset time set for this source` means a reset time is set and the total fell at another time. Check the time in the gauge's own settings, and the time zone under **Settings → Location**.

## Watering did not run

Open **History > Daily log** for the recorded decision, then **Watering decisions** for current evidence. A missing historical record is not a recorded skip.

Check the zone's binding, pause and override state, permitted watering days, forecast coverage, soil evidence, and controller health. A configured probe that is missing or untrusted can hold its zone. Missing required forecast evidence can hold automatic watering.

A request being accepted does not establish that a physical valve opened. Verify device feedback and the run outcome. See [controllers](controllers.md) and [skip reasons](skip-breakdown.md).

## Water ran despite rain later

Compare the recorded decision with what was known at dispatch: recent measured rain, earlier watering, soil demand, and the forecast issued before the run. Later rainfall does not by itself prove that the earlier decision ignored rain.

The forecast archive preserves received forecasts; history preserves decisions and runs. Use both to distinguish a forecast miss from stale input, missing history, an incorrect zone rate, or a planning defect. Include those timestamps in a report.

## A valve may still be open

Use **Stop** and verify the valve physically. If LocalSky cannot reach the controller, use the controller's own stop or shut off the water supply. Preserve the command error and controller logs for diagnosis.

Controller timers and LocalSky's shutoff retries reduce risk, but a successful network response cannot guarantee a mechanically closed valve.

## Setup cannot save

Check that `/data` is persistent and writable. The container normally runs as uid 10001 and prepares the volume at startup. NAS mappings may require explicit `PUID` and `PGID` matching the share owner. Inspect the startup error before changing permissions; do not make the entire volume world-writable.

## Port already in use

Change the host port mapping for bridge networking. With host networking, change `LEPTOS_SITE_ADDR` to a free listen port and update any healthcheck or client URL that refers to it.

## Login or live updates fail through a proxy

Check HTTPS forwarding, `trusted_proxies`, and SSE buffering. Test from a signed-out browser. Follow the matching examples in [reverse proxy setup](reverse-proxy.md).

## Restore or startup failed

Preserve the data directory and the full startup error. Repeated restarts do not repair an incomplete restore. Follow [backup and recovery](backup-restore.md#a-restore-was-interrupted); do not delete the marker to force startup.
