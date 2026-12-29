# The rule list

Every morning, and whenever the weather changes, LocalSky goes through its {{LOCALSKY_SKIP_RULES}} built-in rules from top to bottom. The first one that applies decides. If none applies, the zone may water.

<figure><a href="img/rule-lab.png"><img src="img/rule-lab.png" alt="Rule Lab with the current decision and the checks in order"></a><figcaption>Rule Lab, Decisions: the checks in order. The highlighted one decided.</figcaption></figure>

To see how the rules came out, open <kbd>Rule Lab</kbd> and choose **Decisions**. To change a limit, open <kbd>Settings</kbd>, **Skip rules**.

## The rules in order

### Your own choices, and what LocalSky must know

These are always on.

| Rule | It holds watering when |
|---|---|
| Saved settings | A saved change is not in use yet. Nothing waters until then. |
| Manual override | **Override** is on Skip. |
| Rain delay and pause | A rain delay is running, or a pause is on. |
| Watering restrictions | A [restriction](restrictions.md) forbids this day or hour. |
| Weather data | Neither a station nor a forecast can say what the weather is. |
| Soil probe readings | A zone's own [soil probe](first-soil-sensor.md) gives no usable reading. |
| Complete rain forecast | The rain forecast for the next 24 hours is incomplete. |

### Rain, cold and wind

| Rule | It holds watering when | Limit at first | In Skip rules |
|---|---|---|---|
| Raining now | It rains harder than the limit | 0.01 in (0.25 mm) an hour | **Rain-now intensity** |
| Too cold now | It is colder than the limit | 38°F (3.3°C) | **Min temperature** |
| Overnight freeze | It will be colder within 24 hours | 38°F (3.3°C) | **Min temperature** |
| Soil frost | The soil is colder than the limit | 35°F (1.7°C) | **Soil frost threshold** |
| Too windy now | The wind is stronger than the limit | 10 mph (16 km/h) | **Max wind** |
| Wind during the run | The forecast wind passes the limit plus some slack | 5 mph (8 km/h) more | **Wind forecast slack** |
| Rain earlier today | It has rained this much today | 0.05 in (1.3 mm) | **Already-wet threshold** |
| Rain later today | This much rain is still expected today | 0.05 in (1.3 mm) | **Already-wet threshold** |
| Recent rain | Today's and yesterday's measured rain together reach the limit | 0.25 in (6.4 mm) | **Rain skip threshold** |
| Soil already wet | The zone's probe reads as wet as its limit | Set per zone | In the zone |
| Rain within 4 hours | This much rain is expected soon | 0.10 in (2.5 mm) | **Rain in next 4 h** |
| Rain tomorrow | Tomorrow's rain times its chance reaches the limit | 0.25 in (6.4 mm) | **Rain skip threshold** |
| Heavy rain in 3 days | Three days of rain, by chance, reach a multiple of the limit | 1.5 times | **Rain skips** |

### Two rules that add water

| Rule | What it does |
|---|---|
| Soil too dry | A zone that its own probe measures as too dry waters even if rain is only forecast. Rain that already fell, cold, wind and restrictions still hold it. |
| Heat advisory | Marks the run as extended when it is 95°F (35°C) or hotter, at least 60% humid, dry for 2 days and no real rain is coming. |

## Good to know

**Zones on the soil model** already count the rain that is on its way. For them, the rules for rain within 4 hours, tomorrow and three days do not hold watering, and the heat advisory adds nothing.

**Measured and forecast rain are kept apart.** Only a gauge, an official observation or radar can say that it is raining or has rained.

**Missing is not zero.** If a rain amount is unknown, LocalSky holds instead of assuming a dry day.

**A probe that looks wrong.** If a probe is offline or far from its neighbors, LocalSky does not trust it. A zone whose only probe is missing or not trusted waits.

**Force** gets past rain, soil and your own conditions. It does not get past the first table, or past cold and wind. [Auto, Skip and Force](pause-and-skip.md#auto-skip-and-force)

**Wind and sprinklers.** Fine sprays and MP rotators drift early: 6 mph (10 km/h) is a good limit. Rotors stand 12 to 15 mph (19 to 24 km/h).

## Turn a rule off

1. Open <kbd>Rule Lab</kbd>, **Rules**.
2. Switch off the rule under **Weather and soil**.
3. Read what it means and press <kbd>Turn off rule</kbd>.

The same switch turns it on again. A rule that is off stays in the list of checks, marked as off. Rules under **Always on** have no switch.

## Add your own rule

1. Open <kbd>Rule Lab</kbd>, **Rules**, and press <kbd>+ New rule</kbd>.
2. Under **When**, enter one or more conditions. The line below them says whether they are true at this moment.
3. Under **Then**, choose what happens: **Skip the watering**, **Water longer or shorter**, or **Only mark the day as extended**. Choose the zones, or none for the whole yard.
4. Press <kbd>Save rule</kbd>.

Your own rules come after the built-in ones. They can hold a run or change its length between half and one and a half times. They can never start one or get past a safety rule. The first of your rules that skips decides, and the arrows change the order.

[Why watering is held](skip-breakdown.md) · [How LocalSky decides](irrigation-engine.md) · [In the configuration file](configuration.md#rules-and-limits)
