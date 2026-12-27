# Why watering is held

When LocalSky does not water, it gives a reason. This page says what each reason means and what you can do.

<figure><a href="img/decisions.png"><img src="img/decisions.png" alt="The Watering decisions page with each zone, its state and the reason"></a><figcaption>Watering decisions: one line per zone, with its reason. System checks & calculations at the end lists every check.</figcaption></figure>

1. Open <kbd>Irrigation</kbd> and choose **Watering decisions**.
2. Find the zone and read the line under its name.
3. For more, open **System checks & calculations** at the end of the page.

## What the reasons mean

| Reason | What it means | What you can do |
|---|---|---|
| Soil has enough water | The zone does not need water yet. | Nothing. If it looks dry, check soil, plants and sprinkler rate under [Zones](zones.md). |
| Water balance calls for no run | The rain and the last runs cover the need. | Nothing. |
| Recent rain | It rained enough. | If it did not rain at your home, choose [a nearer source](sources.md). |
| Rain forecasted | Rain is on its way and the zone can wait. | Change **Rain skip threshold** if you want to wait less often. |
| Wind or cold | Water would blow away or freeze. | Change the limits only if they do not fit your sprinklers. |
| Outside allowed watering days | One of your [restrictions](restrictions.md) forbids it. | Check the days, the hours and **Address parity**. |
| Weather or sensor data unavailable | A forecast or a probe is missing. LocalSky does not guess. | Look for a source that is offline under Settings, **Devices**. |
| Paused | A rain delay, a pause or **Skip** is on. | [End it](pause-and-skip.md). |
| Saved settings | A saved change is not in use yet. | A notice at the top of the page says what it waits for. If it has <kbd>Restart now</kbd>, press it. Otherwise LocalSky goes on by itself. |
| A fixed schedule covers today | A schedule set to **Override** replaces the plan on that day. | Change it under [Schedules](schedules.md). |

The limits are under Settings, **Skip rules**.

What you see there is true now. For a morning in the past, open <kbd>History</kbd>, **Daily log**.

## A probe and the forecast disagree

If a zone's own probe says it is too dry, the zone can water although rain is only forecast. A probe that is missing or looks wrong holds its zone. It does not borrow the reading of a neighbor.

## Force does not help

**Force** gets past rain, soil and your own conditions. It does not get past cold, wind, restrictions, a pause, a missing forecast or saved settings that are not in use yet. [Auto, Skip and Force](pause-and-skip.md#auto-skip-and-force)

> [!TIP]
> Before you change a limit, check the reading it was compared with, and how old that reading is. A wrong source is more often the cause than a wrong limit.

[The rule list](skip-rules.md) · [Watering did not run](did-not-run.md)
