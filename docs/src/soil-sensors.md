# Calibrating soil probes

Tell LocalSky which readings of a probe mean dry and which mean wet enough, so that it waters the zone at the right time.

## Set the limits of a zone

1. Open <kbd>Settings</kbd>, **Zones**, press <kbd>Edit</kbd> on the zone and open **Advanced**.
2. Set **Healthy band low %**. Below it, the zone reads "dry" on the Sensors page.
3. Set **Saturation % (skip at/above)**. From this value on, the zone is not watered.
4. Press <kbd>Save zone changes</kbd>.

To find good values, look at the probe the morning after a good rain and again when the lawn starts to look dry. The probe must be connected first: [Connect a soil probe](first-soil-sensor.md).

A probe's percentage is its own scale. Without a calibration, LocalSky shows it and does not forecast an exact percentage.

## What a reading does

- A zone that is wet enough is skipped. The other zones go on.
- A zone that is clearly dry can be watered although some rain is forecast.
- An old, broken or excluded probe does not count.
- When none of a zone's probes is usable, the zone is not watered.
- A zone without a probe waters by the weather and the soil you entered.

## Several probes in one zone

Under **Combine readings**, choose how they count together:

| Choice | Meaning |
|---|---|
| **Median** | The middle value. The usual choice. |
| **Average** | All probes count the same. |
| **Lowest** | The driest probe decides. |

**Stale after (seconds)** says how old a reading may be. The default is 86400, which is a day. A probe that reports every five minutes can use 900, so that a fault shows after three missed reports.

**Exclude from decisions** keeps a probe and its history but does not count it. If every probe is excluded, the zone is not watered. To water by the weather again, remove the probes from the zone.

> [!NOTE]
> For MQTT, each probe needs its own exact topic. A stored ("retained") message does not count as a new reading; LocalSky waits for the next one.

## Temperature, conductivity and battery

These appear only when the probe measures them. The WH51 measures moisture only. Check the battery and the place of the probe when its value stays flat or does not fit the zone.

## Suggestions

After some weeks LocalSky can suggest better settings from the readings. Nothing changes until you apply a suggestion. [Tuning](tuning-report.md).

[Zones](zones.md) · [Weather stations and sensors](sensors.md)

