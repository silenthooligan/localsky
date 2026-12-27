# How LocalSky decides

LocalSky waters a zone when the soil has dried out, no rain is about to do the job, and nothing speaks against it. It decides again every morning.

## A morning in five steps

1. **Read the weather.** Take the best reading for each value, and note where it comes from and how old it is.
2. **Work out what each zone needs.** Plants and sun take water out of the soil. Rain and earlier watering put it back.
3. **Look ahead.** Is rain coming, and can the zone wait for it?
4. **Check the rules.** Pauses, restrictions, wind, cold, missing data, the zone's own limits.
5. **Plan the run.** Turn the water into minutes, split long runs, and finish before sunrise.

To see the result, open <kbd>Irrigation</kbd> and choose **Watering decisions**. Each reason is explained under [Why watering is held](skip-breakdown.md).

> [!NOTE]
> The decision comes from fixed rules and simple arithmetic. The same weather and the same settings always give the same answer.

## The soil model

Think of the soil around the roots as a tank. Plants empty it, rain and sprinklers fill it. When it is down to a certain mark, the zone is due. LocalSky then fills it up again.

- The **soil type** and the **depth of the roots** set how big the tank is. Sand holds little, clay holds much.
- The **plant** sets how fast it empties and how dry it may get.
- **More rain than fits** runs off or drains away. That is why a storm does not buy the same number of days everywhere.

LocalSky works this out from the weather and the runs of the last 14 days. It is an estimate, not a measurement. At first it knows little and shows a range instead of one number. A [soil probe](first-soil-sensor.md) adds a real reading.

New installations use this model.

## The weekly model

The other way: a fixed amount of water per week, split over a number of mornings, with the rain counted. You choose under Settings, **Watering method**, or for one zone in its editor. [The weekly water budget](water-budget.md)

## Rain that fell, and rain that may come

LocalSky keeps the two apart. Rain that fell is in the tank. Rain that is only forecast is a reason to wait, more so when it is likely and close. If the zone cannot wait that long, it gets a smaller run to bridge the gap. A forecast that does not come true adds no water.

## When it waters

Normal watering ends 15 minutes before sunrise. LocalSky counts back from there: minutes, pauses, and the time to switch zones. On a cold morning the run can move to a warmer time of the day.

If LocalSky restarts in the middle of a morning, it closes every valve and then goes on with the plan it had saved. First it asks everything again: a rain delay, your restrictions, the weather. No zone gets more than the plan gave it, or more than its longest run allows now. A morning you stopped stays stopped. When LocalSky cannot tell how long an interrupted run took, that run counts as done. More than two hours after the planned end nothing more runs that day, and **History** says what was left out and why.

Some things limit how much fits: the zone's **Max run time**, your restrictions, and the time before sunrise. The plan says so when a zone gets less than it needs. A higher target does not help then.

## Cycle and soak

Some sprinklers put water down faster than the soil can take it. LocalSky then waters in short passes with pauses between them, so the water sinks in. The pauses count toward the time a morning takes, not toward the minutes of water.

While one zone soaks, another can water. Turn this off under Settings, **Watering method**, **Interleave cycles across zones**, if you have a well that needs the pause.

## The method behind it

The water that plants and soil lose to the air is called evapotranspiration, ET0 for short. LocalSky works it out with the FAO-56 Penman-Monteith formula of the United Nations' food organization, or a simpler one when readings are missing. A crop coefficient fits it to your plants and the season. The rules, limits and defaults are LocalSky's own.

[FAO: reference ET](https://www.fao.org/4/x0490e/x0490e06.htm) · [FAO: soil water balance](https://www.fao.org/4/x0490e/x0490e0e.htm) · [Zone water needs and minutes](zone-math.md)
