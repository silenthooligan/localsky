# Choose reading sources

Open **Settings → Devices → Reading priority** to choose where temperature, wind, rain, and other readings come from.

A source can be useful for one field and unsuitable for another. For example, a nearby measured wind observation and a modeled wind estimate are different kinds of evidence.

## Set the order

Each reading has an ordered source chain. Use the automatic order or move sources into a custom order. **Reset to automatic** restores the default selection.

LocalSky evaluates available, fresh readings and reports the selected source. Backups can take over when a preferred source stops supplying usable data. If no suitable source remains, the value is unavailable.

Check the source's capability label and timestamp, not only its brand name. Forecast, modeled, radar-derived, and measured data are identified separately.

## Understand status

| Status | Meaning |
|---|---|
| Selected / reporting | Supplying the current reading |
| Standby | Available but another source is preferred |
| Stale or unreachable | No longer supplying usable current evidence |
| Disabled | Turned off in configuration |

A successful network poll does not necessarily mean a sensor has a fresh observation. HA passthrough preserves the entity's original report time.

Default rank is an advanced setting used by arbitration. Prefer the visible per-reading chain for routine changes.

## Choose the main forecast

The forecast picker controls the selected daily and hourly forecast. That forecast also supplies irrigation planning evidence. A preferred provider can fall back to another usable provider.

Extra forecast models serve separate comparisons and queries. They do not replace the main forecast or station observations. [Forecast sources](forecast.md).

## Rain needs the right meaning

Match the sensor's measurement interval to its mapping. A preceding-minute rainfall amount is not a daily total. HA WeatherFlow users should select **Rain last minute (accumulate today)** for that sensor.

Forecast rain remains expected rain. It is not added to the observed rainfall history.

### A gauge that resets at a set time

LocalSky counts rain by calendar day, from midnight to midnight. Some gauges start their daily total over at another time, such as 09:00, the convention in Australia. Tell LocalSky the time and it rebuilds the calendar-day total from the gauge:

1. Open **Settings → Devices**. Under **Your devices**, the source's row says when its total resets, for example "Rain total resets at midnight". The line is there for MQTT, HTTP webhook, REST poll, and Home Assistant sources that have a mapping for **Rain today**.
2. Choose **Change** beside it. The source opens at **Daily rain total**; set **Resets at** to **Another time**.
3. Enter the **Reset time** on this installation's clock, for example `09:00`, and save.

The time applies at once, without a restart. LocalSky works out today's rain again from the readings it has stored since the day before yesterday, and does the same after a restart. Days already recorded keep their totals, and if today's total was too high before the change, the recorded total for today stays at that figure.

If a gauge's total goes down in the middle of the day and no reset time explains it, LocalSky keeps the higher total, and the source's row shows the time of the fall with a button that fills in that time, rounded down to the quarter hour. If that quarter hour is the time already set, the button offers the minute of the fall. Nothing changes until you save.

Good to know:

- Report often. LocalSky can only place rain on the right side of midnight, or of the reset, to within one report. After a gap, the rain counts on the day the gauge comes back. If the gauge was silent all of yesterday and comes back before today's reset, its total is not counted, because LocalSky cannot tell which day that rain fell on. With an evening reset, most of that total can be today's rain. If the gauge comes back within 10 minutes after today's reset, after more than a day of silence, its first total counts only once it rises further. In these cases LocalSky counts too little rain, so a watering may run that could have been skipped.
- Set the time to the minute the gauge really resets by LocalSky's clock. If the gauge resets at 08:55, enter `08:55`, also when the button filled in `08:45`. A gauge that resets up to 10 minutes later than the set time is counted right. A gauge that resets before it can have the rain of those minutes counted twice after a dry day, and a watering may be skipped that was needed. In rare cases the day's total of such a gauge also differs by a tip or two after LocalSky restarts.
- A gauge that does not follow daylight saving needs its reset time changed twice a year, and the notice on its row is the sign. Until you correct it, a reset time that is wrong by more than 10 minutes can count rain twice: at the first rise after the set time, LocalSky can add the gauge's whole running total again, yesterday's rain included.
- If the gauge shows exactly the same total before and after its reset, LocalSky counts it as no new rain.
- A reset time does not turn rain per minute into a daily total. LocalSky keeps such a value from adding up, and the total stops at the wettest minute.

## Soil readings

Soil probes bind to individual zones. Configure them in the zone editor rather than a global weather chain. [Soil probes](soil-sensors.md).

[Provider capabilities](provider-matrix.md) · [Device setup](devices.md) · [Configuration keys](configuration.md#per-field-source-selection)
