# Soil probes

A soil probe measures how wet the soil of one zone is. LocalSky then skips the zone while the soil is wet enough. Probes are optional.

## 1. Connect it

| The probe is on | Add under Settings, Devices |
|---|---|
| An Ecowitt gateway | The gateway. Add the probe to the gateway first. |
| Home Assistant | Home Assistant as a source. [Use its sensors](home-assistant.md#use-home-assistant-weather-sensors). |
| MQTT | An MQTT source with **Soil moisture** for the exact topic |
| HTTP | A webhook or REST source with **Soil moisture** |

For MQTT and HTTP, also set **Bind to zone** in the source.

## 2. Wait for a reading

Open <kbd>Sensors</kbd>. The probe is in the list with a percentage and the time of its reading. Go on only when the reading is new.

## Binding a probe to a zone

1. Open <kbd>Settings</kbd>, **Zones**, and press <kbd>Edit</kbd> on the zone.
2. Open **Advanced** and find **Soil probes**.
3. Press <kbd>Add soil probe</kbd> and choose the probe.
4. Press <kbd>Save zone changes</kbd>.

The zone's page now shows **Moisture**. You can also choose the zone on the probe's card on the Sensors page; that takes the probe away from the zone it had.

> [!WARNING]
> A zone with a probe is not watered while none of its probes gives a usable reading. If the probe breaks, remove it from the zone, and the zone waters by the weather again.

## 3. Set the limits

Put the probe at the depth of the roots, in a spot that gets the usual amount of water. Then set the limits in the zone. [Soil probe limits](soil-sensors.md) shows how.

## Common problems

| Problem | Check |
|---|---|
| The probe is not in the list | Is its source added? Is **Bind to zone** set for MQTT or HTTP? |
| The percentage never changes | The battery, the place in the ground, the gateway |
| No temperature or conductivity | Some probes, such as the WH51, do not measure them |
| The wrong zone reacts | Which zone the probe is chosen in, and where it really is |

[Soil probe limits](soil-sensors.md) · [Weather stations and sensors](sensors.md)
