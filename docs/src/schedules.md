# Schedules

LocalSky plans watering by itself. Add a fixed schedule only when a zone must run at a certain time, for example new grass that needs water every morning.

## Add a schedule

1. Open <kbd>Settings</kbd>, **Schedules**, and press <kbd>+ Add schedule</kbd>.
2. Enter an **ID**, such as `back_yard_5am`, and a **Display name**.
3. Choose the **Zone**, the **Weekdays**, the start time and the **Duration (minutes)**.
4. Choose the **Mode**: see the table below.
5. Press <kbd>Add schedule</kbd>.

The schedule is in the list with **Enabled**. After its first morning, the run or the reason it was skipped is in [History](history.md).

| Mode | What happens on the days of the schedule |
|---|---|
| **Override (default)** | Only the schedule waters this zone. LocalSky's own plan for the zone is off that day. |
| **Floor** | The schedule runs, and LocalSky adds what is missing. |

With the weekly model, a schedule in **Floor** that runs often can leave no day for LocalSky to add water, because each run also starts the pause between sessions.

## Weather checks

Freeze, wind, rain and missing weather data normally stop a schedule. So do your pause, your [restrictions](restrictions.md) and a soil probe without a usable reading. A restriction can also make a run shorter.

When you change a controller or a zone while something waters, a schedule that comes due waits for that change. It starts up to three minutes late. After that it is skipped for the day, and [History](history.md) says what the change waited for.

> [!WARNING]
> **Water even in freezing or windy weather** switches the weather checks off for this schedule. Watering in a freeze can damage plants and burst pipes. The list then marks the schedule **Ignores weather**. Your pause, your restrictions and the soil probe still count.

## Stop a schedule

Press <kbd>Edit</kbd>, switch off **Fire this schedule** and save, or press <kbd>Delete</kbd>. From then on LocalSky plans the zone by itself again.

## Good to know

- Times are in the time zone of your yard. See [Location](location.md).
- Switch off the schedule on the controller itself, or the zone is watered twice.
- Where the sun does not rise or set for weeks, LocalSky has no sunrise to plan for. Use a fixed schedule in that time.

[Watering did not run](did-not-run.md) · [The rule list](skip-rules.md)
