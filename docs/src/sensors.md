# Weather stations and sensors

LocalSky can read a weather station on your network, sensors in Home Assistant, online weather services, and your own MQTT or HTTP devices.

## Add a station

1. Open <kbd>Settings</kbd>, **Devices**, and press <kbd>Add a device</kbd>, **Weather source**.
2. Choose the kind and fill in what the window asks for.
3. Save. LocalSky connects to it at once.
4. Open <kbd>Sensors</kbd>.

After a few minutes the readings are there with a new time. **Where each reading comes from** names the source of each one.

## Which kind to choose

| Your data | Connection |
|---|---|
| Tempest hub on the local network | Tempest hub |
| Supported Ecowitt gateway | Ecowitt gateway, or Ecowitt custom upload |
| WeatherFlow or other sensors already in Home Assistant | Home Assistant |
| Other supported station/provider | Its entry in the source picker |
| Custom broker messages | MQTT subscription and field mapping |
| Device pushing JSON | HTTP webhook mapping |
| Device exposing an HTTP API | Supported REST field mapping |

The source catalog lists the available adapters. A listed adapter does not guarantee every model or firmware variant works.

## Tempest

Place the receiver where the hub's UDP 50222 broadcasts can reach it. Broadcasts may not cross Docker bridges or VLANs.

If HA's WeatherFlow integration already receives the local feed, LocalSky can consume its entities instead. Disable or remove LocalSky's **Tempest hub** source, add **Home Assistant** as a source, and choose the readings.

For WeatherFlow's preceding-minute precipitation sensor, choose **Rain last minute**. It is not a daily total.

[HA weather setup](home-assistant.md#use-home-assistant-weather-sensors)

## MQTT

Press <kbd>+ Add a topic</kbd> for each topic and choose what it measures under **Reading**. Under **The device reports it in**, choose the unit the device sends, such as °C or mm. If its unit is not in the list, choose **Another unit** and enter the factor and the offset.

Pick **Soil moisture** for a probe and choose its zone; it needs the exact topic. **Humidity** is the humidity of the air.

Readings that no live source reports come from the forecast. On the **Sensors** page, **Where each reading comes from** names the source of each one.

## Ecowitt

Add a supported gateway by its reachable LAN address. Native polling can discover available channels. Custom upload is a separate push path configured on the gateway.

Sensor capabilities vary. A WH51 supplies moisture and battery information; it does not provide soil temperature or conductivity. Only reported fields should appear as readings.

## Soil probes

Connect the source first, wait for a reading, then choose the probe in its zone. For MQTT and HTTP, set the zone beside the reading as well.

Set the dry and wet limits for the place where the probe really is. With several probes in a zone, choose how they count together. For each probe you can say how old a reading may be, and switch it off. A connected gateway alone does not prove that a probe reports.

[First soil probe](first-soil-sensor.md) · [Calibration](soil-sensors.md)

## Flow meters

Flow reporting requires a supported controller and connected meter. Capability, connection, and a live flow reading are separate states. Open a controller's **Flow meter** action under Devices to see them.

A missing flow reading stays unknown. Watering duration is not metered volume, and a controller's water-level percentage is not a flow measurement.

## Without station hardware

A new installation can obtain weather and forecasts from Open-Meteo. Other regional or global sources can be added. Modeled values remain modeled; adding a provider does not make its data an on-site measurement.

Choose the [source order](sources.md) and review [provider capabilities](provider-matrix.md). Online providers need network access.

## Confirm the result

Check the value, unit, source, and original timestamp. A successful poll can return stale data. If a reading is wrong or absent, open its source's Technical details before changing watering thresholds.

[Device setup](devices.md) · [Custom ingest API](api-devices.md#data-ingest)
