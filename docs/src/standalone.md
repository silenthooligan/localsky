# Running without Home Assistant

LocalSky runs on your own hardware: the app, the watering plan, the settings and the history. Home Assistant is optional. Whether you need internet depends on the devices and services you choose. There is no LocalSky account and no subscription.

## What needs internet

| Needs internet | Works on your own network |
|---|---|
| Online weather services and their forecast | Tempest hub, supported Ecowitt gateways |
| Radar and map pictures | MQTT and HTTP sensors |
| Rachio, Hydrawise, B-hyve and Rain Bird | OpenSprinkler, MQTT valves, HTTP boards |
| Notifications to your phone | The app, the history and Quick Run |
| The check for new releases, when it is on | Home Assistant on your network |

A device or service can ask for an account of its own. See [sensors](sensors.md) and [controllers](controllers.md).

## When the internet is down

- The app and the history keep working.
- Your own station keeps reporting.
- The last forecast counts for up to six hours. After that LocalSky skips the automatic watering until a source answers. The reason is on the Irrigation page.
- <kbd>Quick Run</kbd> still works with a controller on your own network.

## Set up LocalSky without internet services

1. Install LocalSky on a computer that stays on. [Install with Docker](getting-started.md).
2. Add a weather station and a controller that work on your own network.
3. Set up your zones and [water the first one](first-zone.md).
4. Decide which online services you want, if any.

Automatic watering needs weather data and a forecast. When they are missing, LocalSky can hold the watering and says so. You can still water by hand with <kbd>Quick Run</kbd>.

> [!NOTE]
> Is your station on another network than LocalSky? LocalSky must be able to reach it. Finding devices by itself usually stops at the edge of a network; enter the address by hand.

## Add Home Assistant later

You can [connect Home Assistant](home-assistant.md) at any time. LocalSky keeps planning the watering. Switch off other automatic watering, so that the yard is not watered twice.
