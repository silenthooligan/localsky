# Device setup

**Settings → Devices** is where you add weather sources, sensor gateways, and irrigation controllers. It has three views:

- **Your devices**: your own weather sources and controllers. Each row shows its state and the age of its last report, with its on/off switch, **Edit**, and what else you can do with it.
- **Weather services**: every online service LocalSky can use, grouped into **Set up**, **Free in your region**, **Needs a key**, and **Other regions**. [Extra forecast models](forecast.md#extra-forecast-models) are at the end.
- **Reading priority**: which source provides each reading, and which provides the forecast. [Reading sources](sources.md).

The Sensors page shows discovered channels and their latest readings.

## Add a device

1. On **Your devices**, choose **Add a device**, then **Weather source**, **Controller**, or **Scan the network**.
2. Enter its address or provider credentials.
3. Use the available connection test or discovery action.
4. Save, then check its status and latest readings.
5. Follow a restart prompt if the saved change needs one.

Discovery depends on the adapter and network. A device on another subnet may need a manually entered address.

## Weather sources

A weather source may supply current observations, forecasts, or both. Add your station or provider first, then set the [reading source order](sources.md) and [main forecast](forecast.md).

A connected source can be on standby because another source is preferred. That is different from a failed connection.

A rain gauge that starts its daily total over at a set time, such as 09:00, needs that time on its **Rain today** mapping. [Gauges that reset at a set time](sources.md#a-gauge-that-resets-at-a-set-time).

## Controllers

A controller connects LocalSky to valves. Supported scanners can import controller zones or offer bindings for existing LocalSky zones.

Check the controller station for every zone. Display names can differ; LocalSky needs the correct underlying station or entity ID.

A controller that is switched off keeps its row and its on/off switch, and the zone editor marks it "(off)". Zones bound to it do not water until it is switched on. The change takes effect after a restart.

[Controller guide](controllers.md)

## Soil sensors

Add the gateway or input source, confirm readings on Sensors, then bind a probe to its zone. Configure calibration and targets in the zone settings.

A gateway's connection status does not prove that every attached probe is reporting.

[Connect your first probe](first-soil-sensor.md)

## Diagnose a connection

Open the device's **Technical details** for the failed operation, error code, and available evidence. Keep the timestamp when comparing LocalSky logs with a provider or controller log.

[Error codes](source-errors.md) · [Disable or remove a device](removing-devices.md)
