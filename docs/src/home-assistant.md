# Connect Home Assistant

The LocalSky companion integration adds your server's weather, sensors, valves, and actions to Home Assistant.

You need a running LocalSky server. Install it [with Docker](getting-started.md) or as a [Home Assistant OS app](home-assistant-app.md).

## Install and pair

1. In Home Assistant, open Settings, **Marketplace** and search for **LocalSky**.
2. Open it and select **Install**. The first time you use the Marketplace, it asks you to accept a notice about community content.
3. Setup opens right away. A new installation needs no restart.
4. Pick the LocalSky that Home Assistant discovered, or enter its address and port.
5. If authentication is required, create an API token under LocalSky under Settings, **Account** and enter it there.

[![Open LocalSky in the Marketplace](https://my.home-assistant.io/badges/marketplace_repository.svg)](https://my.home-assistant.io/redirect/marketplace_repository/?owner=silenthooligan&repository=localsky-ha&category=integration)

Closed the setup? Open it again under Settings, Devices & services, Add integration, **LocalSky**.

The Marketplace is part of Home Assistant 2026.11 and newer. On an older version, or if you know this page as the HACS guide, see [Coming from HACS](#coming-from-hacs).

The companion requires HA 2024.11 or newer and LocalSky API 1.12.0 through 2.x. Use matching server and companion releases when updating.

Discovery uses mDNS. If it cannot cross a subnet or container network, pair manually with a reachable address. LocalSky verifies the server and instance identity before adopting a discovered address change.

### Update

Update the LocalSky server first, then the companion. New companion versions appear under Settings, **Updates**. An update needs a Home Assistant restart, and Home Assistant reminds you of it.

## Coming from HACS

Home Assistant 2026.11 replaced HACS with its own Marketplace. The companion is the same in both.

| Your Home Assistant | What to do |
|---|---|
| **2026.11 or newer**, companion installed with HACS earlier | Nothing. Home Assistant moved it to the Marketplace at the first start on 2026.11 and removed HACS. Your pairing, entities, dashboards, and automations stay. |
| **2026.11 or newer**, following older instructions | Where they say HACS, open Settings, **Marketplace**. HACS buttons on web pages open the Marketplace too. |
| **2024.11 to 2026.10** | Use HACS: search for **LocalSky**, download it, and restart Home Assistant. Then add it under Settings, **Devices & services**. The button above opens HACS on these versions. |

## Entities

| Group | What it provides |
|---|---|
| Weather | Current conditions and daily forecasts |
| Station | Available temperature, humidity, wind, rain, pressure, solar, and lightning readings |
| Irrigation | Decision and reason, pause control, and supported threshold controls |
| Zones | Valve controls, planned watering, and available soil readings |

The server's entity manifest determines what is available. A missing measurement remains unavailable rather than becoming zero. Multiple LocalSky instances can be paired separately.

## Watering actions

The integration provides `localsky.run_zone`, `stop_zone`, `stop_all`, `pause`, `resume`, `set_override`, and `set_zone_override`.

Choose actions and their fields in Developer tools, **Actions**. Runs and overrides use LocalSky's control path. A successful request does not by itself prove the valve is open or closed; check reported zone state.

An override does not remove all protections. Owner holds, unavailable required data, restrictions, and applicable safety checks can still prevent watering. [Rules and thresholds](skip-rules.md).

## Forecast-window action

`localsky.get_forecast_window` requires server API **2.3.0 or newer**. It returns a selected forecast over an interval:

```yaml
action: localsky.get_forecast_window
data:
  track: merged
  start: "{{ now().replace(minute=0, second=0, microsecond=0).isoformat() }}"
  end: "{{ (now().replace(minute=0, second=0, microsecond=0) + timedelta(hours=2)).isoformat() }}"
response_variable: forecast
```

Both timestamps are included. This example selects three hourly rows; each row's rainfall covers the following hour. Use `entry_id` when multiple instances are loaded.

`merged` is LocalSky's selected forecast. A configured extra model ID queries that model instead.

Before an automation uses the result:

- Check `complete` for hourly coverage.
- Check `age_s` against a freshness limit appropriate to the automation.
- Check the required summary values for null. Complete timestamps do not guarantee every measurement is present.
- Use the returned units: inches and Fahrenheit, regardless of app display settings.

[Forecast-window API](api-weather.md#forecast-windows)

## Use Home Assistant weather sensors

LocalSky can also read sensors that are in Home Assistant.

In LocalSky under Settings, **Devices**, add **Home Assistant** as a weather source. Enter its address and token, then choose the entity behind each reading. Under **Reading priority**, move Home Assistant up for those readings. The HAOS app can use its Supervisor connection.

For an existing HA WeatherFlow setup:

1. Disable or remove LocalSky's **Tempest hub** source to release its listener.
2. Add the WeatherFlow sensors as readings of the source **Home Assistant**.
3. For preceding-minute precipitation, choose **Rain last minute**. Use **Rain today** only for a sensor with the total of the day.
4. Keep a forecast provider enabled.
5. Check the source, values, and original observation times in LocalSky.

The minute-rain accumulator restores recorded totals after restart but cannot reconstruct minutes missed while offline. Polling an old HA state does not make the measurement fresh.

## Connection problems

| Symptom | Check |
|---|---|
| Not discovered | Pair manually; confirm HA can reach the server address. |
| Reauthentication requested | Create a replacement LocalSky API token and complete HA's reauth flow. |
| Login page instead of API JSON | Check the proxy route and authentication arrangement. |
| Duplicate MQTT and companion entities | Choose the publishing path you want. Remove only the affected LocalSky entities or retained topics. |
| Bulk HA read returns 500 | LocalSky then reads the mapped entities one by one. The HA/proxy log is needed to diagnose the original server error. |

Never clear the broker's entire discovery tree to remove LocalSky duplicates; it can remove other integrations' retained discovery messages.

If HA is unavailable, native LocalSky devices can continue independently. Sources or controllers that rely on HA remain dependent on it, and missing required readings can hold watering.

[Companion repository](https://github.com/silenthooligan/localsky-ha#readme) · [Troubleshooting](troubleshooting.md) · [API guide](developers.md)
