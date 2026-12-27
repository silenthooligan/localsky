# Zones

A zone is one part of your yard that one valve waters. LocalSky plans the water for each zone from its plants, its soil and its sprinklers.

<figure><a href="img/zones.png"><img src="img/zones.png" alt="The Zones page with a card for each zone and its status"></a><figcaption>Every zone at a glance. Choose one for its details and controls.</figcaption></figure>

## Add or change a zone

1. Open <kbd>Settings</kbd>, **Zones**. Press <kbd>+ Add zone</kbd>, or <kbd>Edit</kbd> on a zone's row.
2. Fill in the name, the plants, the soil and the area.
3. Choose the **Controller** and the **Controller station**.
4. Press <kbd>Add zone</kbd> or <kbd>Save zone changes</kbd>.
5. Press <kbd>Test run</kbd> on the row while you can see the sprinklers. It waters for 30 seconds.

The right part of the yard gets wet, and the zone has no badge **Unbound** or **No controller**. An unbound zone cannot water; changing its name does not help.

| Field | What to enter |
|---|---|
| **Name** | A name you recognize, such as Back yard shrubs. |
| **Grass species** | The closest match for what grows there. [The species table](grass-species.md). |
| **Soil texture** | The soil you really have. [The soil table](soil-textures.md) helps you tell. |
| **Area** | A rough figure is fine. It is used to check a flow meter. |
| **Controller** | The device that opens the valve. |
| **Controller station** | The zone on that controller. Some controllers show a list, others need the number or ID. |

If a save fails, the window stays open with what you typed.

## Water a zone now

1. Press <kbd>Quick Run</kbd> on the Irrigation page.
2. Tick one zone or several, or press <kbd>Select all</kbd>.
3. Choose the **Minutes per zone** and check the total.
4. Press <kbd>Start Quick Run</kbd>.

The zones run one after the other. You can close the app. <kbd>View Quick Run</kbd> shows the progress and <kbd>Stop Quick Run</kbd> cancels the zones that still wait.

> [!NOTE]
> Quick Run waters in spite of rain delays and weather. Your longest run time and your daily watering limits still count. If LocalSky restarts or the controller fails, the zones that still wait are canceled.

## Look at one zone

Open <kbd>Zones</kbd> and choose a zone. You see today's plan and the reason for it, the last run, the soil, and the water of the last 30 days. <kbd>Run now</kbd> and <kbd>Edit zone</kbd> are here too.

<figure><a href="img/zone-detail.png"><img src="img/zone-detail.png" alt="The page of one zone with its plan for today, its soil and its last runs"></a><figcaption>One zone: what is planned, why, and what it got.</figcaption></figure>

[How the minutes are worked out](zone-math.md) explains the figures. [Tuning](tuning-report.md) explains the suggestions.

## Watering settings

The defaults work for most zones. Change these when you have measured something.

| Field | What it does |
|---|---|
| **Watering method** | **Soil** waters when the soil has dried enough. **Weekly** waters toward a weekly target. **Same as Settings** follows Settings, **Watering method**. |
| **Weekly target** and **Sessions per week** | For the weekly model: how much water a week, and on how many mornings. [The weekly water budget](water-budget.md). |
| **Weekly delivery ceiling** | For the soil model, optional: the most sprinkler water in any 7 days. |
| **Sprinkler type** (under **Advanced**) | Sets the usual rate for rotors, spray, drip and so on. |
| **Measured precip rate** (under **Advanced**) | The rate from a test with cups on the lawn. Better than the usual rate. |
| **Max run time** (under **Advanced**) | The longest single run. Long runs are still split so that the water soaks in. |

> [!TIP]
> If a zone keeps reaching its longest run time, check the sprinkler rate, the plants and the soil before you raise the limit.

## Soil probe

A soil probe is optional. Under **Advanced**, **Soil probes**, choose the probe that sits in this zone and save. Without a probe the zone waters by the weather and the soil you entered.

> [!WARNING]
> When a zone has a probe and none of its probes gives a usable reading, the zone is not watered until a reading comes back or you remove the probe from the zone.

[Connect a probe](first-soil-sensor.md) and [set its limits](soil-sensors.md).

## Names and history

You can change the **Name** at any time. The internal ID is made once and stays, because the history, the probes and Home Assistant use it.

## Delete a zone

1. Open <kbd>Settings</kbd>, **Zones** and choose the zone.
2. Press <kbd>Delete</kbd>.

The zone goes at once. The notice that follows has <kbd>Undo</kbd>, which puts it back with all its settings. Its history is kept either way.

A zone that a [schedule](schedules.md) waters cannot be deleted; LocalSky names the schedule. Delete the schedule or give it another zone first.

## Photos

Under **Advanced**, **Photo (optional)**, drop a JPG, PNG, GIF or WebP file of up to 10 MB, or paste a link. Uploaded photos are not in the backup. Copy them yourself when you move LocalSky.

[Controllers](controllers.md) · [How LocalSky decides](irrigation-engine.md)
