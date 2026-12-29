<h1 align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/brand/wordmark-dark.svg"><img src="docs/assets/brand/wordmark-light.svg" alt="LocalSky" width="380"></picture></h1>
<p align="center"><strong>Weather-aware irrigation. On your hardware.</strong></p>
<p align="center">
<a href="https://demo.localsky.io">Try the demo</a> ·
<a href="https://localsky.io/docs/getting-started">Install</a> ·
<a href="https://localsky.io/docs/">Read the guide</a> ·
<a href="https://localsky.io/docs/developers">Build an integration</a>
</p>
<p align="center">
<a href="https://github.com/silenthooligan/localsky/releases/latest"><img src="docs/assets/badges/release.svg" alt="Latest release"></a>
<a href="https://github.com/silenthooligan/localsky/actions/workflows/ci.yml"><img src="https://github.com/silenthooligan/localsky/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
<a href="LICENSE"><img src="docs/assets/badges/license.svg" alt="Apache 2.0 license"></a>
</p>

LocalSky brings your weather, soil conditions, and irrigation into one app. It decides when each zone needs water, accounts for recent rain and watering, and looks ahead before scheduling the next run. You can see what happened today, what is planned next, and the reason behind each decision.

Run it on your own server, NAS, Raspberry Pi, or Home Assistant OS. Use your existing supported controller and sensors. Home Assistant is optional. There is no LocalSky cloud account or subscription.

**New in 1.2**

- A sprinkler controller, a zone, or a weather source works as soon as you save it. No restart.
- A backup every night, without anything to set up. It keeps the newest three, and you can download the last one.
- After a restart in the middle of the morning, watering goes on with what each zone was still owed.
- An [ESPHome device](https://localsky.io/docs/controllers) can be your sprinkler controller directly, with its encryption key and without MQTT.
- Setup takes a few minutes, with a short way for weather only, and ends on a running dashboard. **Scan my network** finds your devices from inside Docker too.
- LocalSky says when a sprinkler controller or every weather source has gone silent, since when, and what that means for watering.
- Pages open with their readings in them and answer the first tap sooner, also on a slow phone.
- Metric or imperial, everywhere: every reading, reason and notification is in the units you chose, and each phone or computer can have its own.
- A calmer interface in plain words. Every form looks the same, nothing hides in closed sections, and a rule, source or zone you remove comes back with **Undo**.
- **Send test notification** for this device, ntfy and Slack, with the result right below the button.
- Encrypted MQTT, and [your own certificate authority](https://localsky.io/docs/notifications) for every encrypted connection LocalSky opens.
- Rain gauges that [reset at a set time](https://localsky.io/docs/sources), such as 09:00, count each calendar day right.
- The radar is drawn over the map again, and its loop keeps playing while you move around. Your server keeps the radar's pictures, so several devices no longer use up the source's request limit. In Australia, the Bureau of Meteorology's own radar is a source of its own.
- A reading no source reports is unknown, on the pages and in Home Assistant. It is never shown as 0.
- A saved password, token or key goes only to the server it was saved for.
- The [guide](https://localsky.io/docs/) starts with pictures of the app and leads from the install to a first watered zone.

[Release notes](https://github.com/silenthooligan/localsky/releases/latest)

![LocalSky irrigation dashboard with Quick Run and zone controls](docs/assets/screenshots/irrigation-desktop.png)

## Start here

The [LocalSky guide](https://localsky.io/docs/) shares the website's visual style,
with light and dark reading themes, search, and mobile navigation.

| I want to… | Go to |
|---|---|
| See the app before installing | [Live demo](https://demo.localsky.io) |
| Run LocalSky with Docker | [Installation guide](https://localsky.io/docs/getting-started) |
| Run it on Home Assistant OS | [LocalSky app](https://github.com/silenthooligan/localsky-apps#readme) |
| Add LocalSky entities to Home Assistant | [Companion integration](https://github.com/silenthooligan/localsky-ha#readme) |
| Check my controller or weather station | [Controllers](https://localsky.io/docs/controllers) · [Weather and sensors](https://localsky.io/docs/sensors) |
| Connect an automation, dashboard, or AI tool | [Developer guide](https://localsky.io/docs/developers) |

## Water for the conditions

Each zone has its own soil, plants, sprinkler rate, and limits. LocalSky uses reference evapotranspiration and a soil water balance to estimate demand. Rain and completed watering replenish that balance; soil capacity limits how much water can remain available.

The plan carries those conditions forward through the forecast. Expected rain can defer watering when the zone can wait. Restrictions, weather conditions, and available watering time also shape the schedule.

**Today is a record. Tomorrow is a projection.** Open Watering decisions for the inputs and zone reasons. History shows runs, cycles, and recorded skipped mornings. Missing measurements remain unknown.

[How watering decisions work →](https://localsky.io/docs/irrigation-engine)

## Your weather, in one place

Read local stations such as Tempest and Ecowitt, use Home Assistant sensors, or connect supported online providers. Choose which source supplies each reading and its backups. The dashboard brings current conditions, forecasts, radar, and history together.

You can use LocalSky for weather alone. Add a controller when you want irrigation.

![Weather dashboard with current conditions and forecasts](docs/assets/screenshots/dashboard-desktop.png)

## Choose your connections

- **Local controllers:** OpenSprinkler, ESPHome devices, supported HTTP controllers, MQTT valves, and Home Assistant service calls.
- **Cloud controllers:** supported Rachio, Hydrawise, B-hyve, and Rain Bird adapters.
- **Weather and soil:** local stations and probes, HA passthrough, MQTT, HTTP ingest, and forecast providers.
- **Notifications:** Web Push to each phone or browser with its own choices and quiet hours, ntfy, and Slack.
- **Other software:** REST, live SSE streams, MQTT publishing, and the Home Assistant integration.

Support and testing vary by adapter. Check the [compatibility guide](https://localsky.io/docs/controllers) before choosing hardware.

Local operation depends on the connections you choose. LAN sensors and controllers can work without vendor clouds; online forecasts, radar, and cloud controllers need internet access. If required decision data becomes unavailable, automatic watering can be paused. [Offline behavior →](https://localsky.io/docs/standalone)

## Install with Docker

```sh
docker run -d \
  --name localsky \
  --restart unless-stopped \
  -p 8090:8090 \
  -v localsky-data:/data \
  ghcr.io/silenthooligan/localsky:latest
```

Open **http://localhost:8090** and complete setup. Your configuration and history live in the persistent volume. For a Tempest hub, which only broadcasts, follow the [networking instructions](https://localsky.io/docs/getting-started#networking-for-local-devices).

Review zone bindings, application rates, and run limits before enabling automatic watering.

## Build on LocalSky

The [developer guide](https://localsky.io/docs/developers) covers authentication, live data, forecast windows, and error handling. Download an OpenAPI definition, start with a working client, or give an AI tool a documented set of read operations.

Optional AI explanations describe a watering decision in a sentence. LocalSky's own rules and soil model make the decision.

## Help and contribute

[Documentation](https://localsky.io/docs/) · [Troubleshooting](https://localsky.io/docs/troubleshooting) · [Report an issue](https://github.com/silenthooligan/localsky/issues) · [Contributing](.github/CONTRIBUTING.md) · [Release notes](CHANGELOG.md)

Open source under [Apache 2.0](LICENSE).
