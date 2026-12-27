# Controllers

The controller is the box that opens your valves. LocalSky tells it when to open and close them.

## Connect your controller

1. Open <kbd>Settings</kbd>, **Devices**, and press <kbd>Add a device</kbd>, **Controller**.
2. Choose the kind and enter its address or login.
3. Save. LocalSky connects to it at once.
4. Open <kbd>Settings</kbd>, **Zones**, and choose the **Controller station** of every zone.
5. Press <kbd>Test run</kbd> on a zone while you can see the sprinklers.

Water comes for 30 seconds from the right heads. Then switch off the schedule on the controller itself, so that only LocalSky waters.

## Choose a connection

| Controller path | Connection | Zone discovery |
|---|---|---|
| OpenSprinkler / OSPi | Direct LAN HTTP | Supported |
| ESPHome device | ESPHome's own API on your network | Supported |
| Supported DIY HTTP board | Local HTTP contract | Supported by the example contract |
| MQTT valves | Your broker | Configure mappings |
| Home Assistant service calls | HA REST API | Configure entity mappings |
| Rachio | Vendor cloud API | Supported |
| Hydrawise | Vendor cloud API | Configure relay IDs |
| B-hyve | Vendor cloud API | Configure station IDs |
| Rain Bird | Vendor cloud API | Configure station IDs |
| DryRun | Simulation | Sample zones |

These are implemented adapters, not a claim that every hardware or firmware variant has been tested. Check the connection and a supervised zone before using unattended schedules.

## Bind the right zone

Where the table says Supported, choose the zone from the controller's own list. Otherwise enter the station number, relay ID or Home Assistant entity. Do not go by a similar name; test it. With several controllers, choose the right one in each zone.

## OpenSprinkler

Use the controller's reachable LAN address and configured password. The Settings editor handles the password hash used by the API. Firmware and network access must support the endpoints LocalSky uses.

LocalSky reads controller status and starts/stops stations through the local API. Its schedule lives in LocalSky. Disable overlapping programs on the controller when LocalSky owns watering.

Controller state and queued programs matter when confirming a stop; check the reported state after a supervised test.

## Home Assistant valves

Add a controller of the kind **Home Assistant** when only Home Assistant can reach the valves. Configure the HA connection, start/stop services, and zone entity mapping.

The called service must accept the configured payload and enforce an appropriate device-side timer. HA must remain available for this controller path.

[Move watering from HA](migrating-from-ha.md)

## ESPHome device

A board that runs ESPHome connects directly, without MQTT and without Home Assistant. Enter its address and its encryption key, scan its zones, and choose a switch or a valve for each zone.

[From the ESPHome configuration to the first watered zone](diy-controllers.md#an-esphome-device)

## MQTT and DIY HTTP

The [DIY guide](diy-controllers.md) includes supported HTTP and MQTT examples.

MQTT command delivery alone does not confirm valve state. Provide supported feedback where possible, and implement a hardware or firmware shutoff timer.

## Cloud controllers

Cloud adapters depend on internet access and the vendor API. Credentials, polling limits, and state latency differ.

### Rachio

LocalSky sees a Rachio run while it happens, also one you start in the Rachio app. For a run it could not see, it asks Rachio afterwards:

- **When:** a minute after LocalSky is running again or Rachio answers again, when that took more than a few minutes. If Rachio does not answer the question, LocalSky asks again later, never more than 12 times in 24 hours.
- **How far back:** to the last moment LocalSky was watching, at most seven days. The first time you connect a Rachio, nothing older is read.
- **What it does with them:** the runs appear in [History](history.md) as recorded by Rachio, with the time the zone really ran, and count as water given when LocalSky plans the next morning.

Reading them never opens or closes a valve. A run LocalSky already has is not added again. A run that was still going when LocalSky came back is counted from that moment on, not from its start. A run is left out when Rachio's list does not say clearly which zone it was or when it began and ended, for example when two zones have the same name in the Rachio app.

Rachio's list knows a zone only by its name. After you rename a zone in the Rachio app, its earlier runs are left out. If another zone has got that name since, the earlier runs are put on that zone.

### Stopping one zone

Rachio, B-hyve, and Rain Bird can stop the entire device when asked to stop one zone. Read the stop confirmation before using this action on a controller with other active watering.

A successful command response can precede observed state. LocalSky reports confirmation timing where the adapter supports it. After a timeout, check state before issuing another run.

[Adapter configuration examples](controller-reference.md)

## Try it without a controller

DryRun is a pretend controller. It lets you try LocalSky without water. It says nothing about your wiring or valves, so [water your first zone](first-zone.md) for real afterwards.

[Zone setup](zones.md) · [Troubleshooting](troubleshooting.md) · [Control API](api-irrigation.md)
