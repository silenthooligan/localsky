# Calibrating soil probes

Tell LocalSky which readings of a probe mean dry and which mean wet enough, so that it waters the zone at the right time.

## Set the limits of a zone

1. Open <kbd>Settings</kbd>, **Zones**, press <kbd>Edit</kbd> on the zone and find **Soil probes**.
2. Set **Dry below (%)**. Under it, the zone reads "dry" on the Sensors page.
3. Set **Wet enough at (%)**. From this value up, the zone is not watered.
4. Press <kbd>Save zone changes</kbd>.

To find good values, look at the probe the morning after a good rain and again when the lawn starts to look dry. The probe must be connected first: [Connect a soil probe](first-soil-sensor.md).

A probe's percentage is its own scale. Without a calibration, LocalSky shows it and does not forecast an exact percentage.

## What a reading does

- A zone that is wet enough is skipped. The other zones go on.
- A zone that is clearly dry can be watered although some rain is forecast.
- An old or broken reading does not count, nor does a probe you switched off.
- When none of a zone's probes is usable, the zone is not watered.
- A zone without a probe waters by the weather and the soil you entered.

## Several probes in one zone

Under **Several probes count as**, choose how they count together:

| Choice | Meaning |
|---|---|
| **The one in the middle** | The usual choice. One odd reading does not mislead it. |
| **Their average** | All probes count the same. |
| **The driest one** | The driest probe decides. |

**A reading counts for** says how old a reading may be. It is a day unless you change it. A probe that reports every five minutes can use 15 minutes, so that a fault shows after three missed reports.

Switch off **Counts for this zone** to keep a probe and its history without counting it. If no probe counts, the zone is not watered. To water by the weather again, remove the probes from the zone.

> [!NOTE]
> For MQTT, each probe needs its own exact topic. A stored ("retained") message does not count as a new reading; LocalSky waits for the next one.

## Temperature, conductivity and battery

These appear only when the probe measures them. The WH51 measures moisture only. Check the battery and the place of the probe when its value stays flat or does not fit the zone.

## Suggestions

After some weeks LocalSky can suggest better settings from the readings. Nothing changes until you apply a suggestion. [Tuning](tuning-report.md).

[Zones](zones.md) · [Weather stations and sensors](sensors.md)

