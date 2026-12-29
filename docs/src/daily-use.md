# Today

Two pages answer most questions: **Weather** for the sky, **Irrigation** for the sprinklers. Both are in the menu, and at the bottom of the screen on a phone.

## Weather

<figure><a href="img/weather.png"><img src="img/weather.png" alt="The Weather page with the current temperature, the readings and the forecast"></a><figcaption>The Weather page. Current readings first, then the hours and days ahead.</figcaption></figure>

The page shows what it is like now, the next hours and the coming days. Without a weather station it leaves out what only a station can measure, and a card at the end says what one would add. A station that has not reported yet keeps its cards, and they say that they are waiting.

If a number surprises you, look at where it comes from: a station in your yard measures, a service estimates. You choose under [Choosing sources](sources.md).

## Irrigation

<figure><a href="img/irrigation.png"><img src="img/irrigation.png" alt="The Irrigation page with the strip of the next 7 days, the Today and Tomorrow card and the watering controls"></a><figcaption>The Irrigation page. Start with the large card: today on one side, tomorrow on the other.</figcaption></figure>

The large card has two parts:

- **Today** is what happened this morning: **Watered today**, or the reason it did not. A zone you started by hand does not count here; it is under [History](history.md).
- **TOMORROW** is the plan as it looks now: **Watering expected** with the number of zones, the minutes and the start time, or **Not watering** with the reason. The plan can change with the forecast. LocalSky decides in the morning, on that day's weather.

Below it are the controls to [pause or skip](pause-and-skip.md) and to stop all zones. Above it, <kbd>Quick Run</kbd> gives a zone [some water right now](first-zone.md).

Watering ends 15 minutes before sunrise. LocalSky counts back from there, so the start time moves with the season and with how much water is needed. On a cold morning a run can move to later in the day.

What each word and color means: [Colors and statuses](statuses.md).

## Watering decisions

<figure><a href="img/decisions.png"><img src="img/decisions.png" alt="The Watering decisions page with the recorded morning, the days ahead and each zone's need"></a><figcaption>Watering decisions. Each zone with its state and the reason for it.</figcaption></figure>

Choose **Watering decisions** on the card to see the plan for each zone, the days ahead, and the reason for each hold.

## On a phone

<figure><a href="img/irrigation-phone.png"><img src="img/irrigation-phone.png" alt="The Irrigation page on a phone, with the Today and Tomorrow card and the bar of pages at the bottom"></a><figcaption>The same page on a phone. The bar at the bottom has the pages you need most; the rest are under More.</figcaption></figure>

The phone shows the same card. The strip of the next 7 days is only on a wider screen; the week is under <kbd>More</kbd>, **Week**.

## Where to change things

| To change | Open |
|---|---|
| Weather stations, controllers, which source comes first | Settings, **Devices** |
| Plants, soil, sprinklers, run limits | Settings, **Zones** |
| At what rain, wind or cold to skip | Settings, **Skip rules** |
| How LocalSky plans, and a little more or less water for all | Settings, **Watering method** |
| Days and hours your area allows | Settings, **Restrictions** |
| Fixed days and times | Settings, **Schedules** |
| Alerts | Settings, **Notifications** |
| Login and tokens | Settings, **Account** |

Read what the page says after saving. A few changes need a restart, and LocalSky then asks for it.
