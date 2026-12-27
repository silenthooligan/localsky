# The weekly water budget

The weekly model gives each zone a set amount of water a week, from the rain and the sprinklers together. It is the other choice beside the [soil model](irrigation-engine.md), which waters when the soil has dried enough.

## Use the weekly model

1. For all zones: open <kbd>Settings</kbd>, **Watering method**, and set **Method** to **Weekly**.
2. For one zone: open <kbd>Settings</kbd>, **Zones**, press <kbd>Edit</kbd> and set **Watering method** to **Weekly**.
3. In the zone, set **Weekly target** and **Sessions per week**, and save.

The zone's card then says **WEEKLY**. The starting values are only a start; watch the lawn and adjust them.

## How the amount for a morning is worked out

LocalSky takes the weekly target, subtracts the rain and the watering of the last days, and spreads what is left over the sessions that remain. Rain in the forecast can count too.

A zone gets no water on a morning when

- the target is already reached,
- LocalSky waits for rain that is forecast,
- the last session was too short a time ago, or
- a [fixed schedule](schedules.md) in the mode **Override** covers the day.

The zone's page says which one it is.

**Seasonal adjustment** under Settings, **Watering method** makes every run longer or shorter at once.

## How much rain counts

Shallow soil cannot keep a big storm. **Rain the soil can bank per day** is the most rain one day can count; the rest drains past the roots. LocalSky works it out from the soil and the root depth, and you can enter your own value.

For example, sand with roots 150 mm deep holds 9 mm, about 0.35 inches. A storm of 1.2 inches then counts as 0.35 inches.

## The weekly ceiling of the soil model

A zone on the soil model has **Weekly delivery ceiling** instead of a target. It is optional: the most sprinkler water in any 7 days. The soil still decides when to water.

[How the minutes are worked out](zone-math.md) · [Fixed schedules](schedules.md)
