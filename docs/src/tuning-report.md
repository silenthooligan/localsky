# Tuning

LocalSky compares what it planned with what happened, and suggests better settings for a zone. Nothing changes until you apply a suggestion.

## Use a suggestion

1. Open <kbd>Zones</kbd>, choose the zone and find **Suggestions**.
2. Read **Why this suggestion** and check it against your yard.
3. Press <kbd>Apply</kbd>, <kbd>Snooze 30 days</kbd>, or <kbd>Do not suggest this again</kbd>.

A notice says that the change is applied. <kbd>Undo</kbd> takes a dismissed suggestion back.

## What a suggestion means

| Finding | What to check |
|---|---|
| Runs repeatedly reach a limit | Application rate, demand, permitted watering window, and delivery capacity. |
| Configured soil storage looks implausible | Actual soil texture and any root-depth override. |
| Probe drying differs from the model | Calibration, probe placement, root depth, and soil assumptions. |
| Estimated application rate differs from configuration | Verify with a catch-cup test or appropriate flow measurement. |

A probe samples one location. Its response can support a diagnosis, but an inferred rate is not a substitute for measuring sprinkler distribution.

## The watering method matters

For a weekly plan, available sessions and the weekly target affect allocation. Under the soil model, a refill responds to depletion; changing weekly session count does not solve a capped refill. An explicit weekly delivery ceiling or a restriction can impose another limit.

Do not change the soil type or reduce a plant's stated need merely to make a capacity warning disappear. A system that cannot deliver enough within its permitted window may need different hardware, scheduling, or planting.

## Afterwards

Look at the next runs and at the lawn. If the zone gets worse, set the old value again under Settings, **Zones**.

[Zone settings](zones.md) · [Watering logic](irrigation-engine.md) · [History](history.md)
