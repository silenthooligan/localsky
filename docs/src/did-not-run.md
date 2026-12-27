# Watering did not run

Find the line that matches what you see. In most cases LocalSky held the water on purpose, and it says why.

Start here: open <kbd>Irrigation</kbd> and read the large card, then open **Watering decisions** on it. Each zone has its own reason there.

## It says SKIP, SKIPPING or Not watering

LocalSky chose not to water. The reason is beside the word.

| Reason | What to check |
|---|---|
| Rain, or soil has enough water | Nothing, if it did rain. If your yard is dry, compare the rain on the Weather page with your yard. [Choosing sources](sources.md) |
| Rain forecasted | The amount and the chance under **Week**. You set how much rain is enough under Settings, **Skip rules**. |
| Wind or cold | Your limits are under Settings, **Skip rules**. |
| Outside allowed watering days | Settings, **Restrictions**: the days, the hours and **Address parity**. |
| Weather or sensor data unavailable | Settings, **Devices**: is a source offline? A [soil probe](first-soil-sensor.md) that stopped reporting holds its own zone. |
| A fixed schedule covers today | Settings, **Schedules**: a schedule set to **Override** replaces the plan on its days. |

More on each reason: [Why watering is held](skip-breakdown.md)

## It says Paused, or every zone is skipped

A pause is still on. On the Irrigation page:

1. Look at **Rain delay**. If it shows the time left, press <kbd>Cancel</kbd>. If it says **Paused until you resume**, press <kbd>Resume</kbd>.
2. Look at **Override**. If <kbd>Skip</kbd> is chosen, press <kbd>Auto</kbd>.
3. Is there a notice **Restart required to apply.**? Press <kbd>Restart now</kbd>.

One zone only: its card on the **Zones** page has its own **Override**.

## It says nothing ran, or No watering recorded

LocalSky was probably not running, or it could not start.

1. Open <kbd>History</kbd> and choose **Daily log**. Is there a line for that morning?
2. **Morning missed** on the Irrigation page means the time to water passed without a start. Was the computer off, or restarting?
3. Did you change something? After a new location or time zone LocalSky holds all watering until it restarts. The notice **Restart required to apply.** has the button <kbd>Restart now</kbd>. A changed controller or zone is in use as soon as nothing waters.

## It says it watered, but the yard is dry

Try the zone with <kbd>Quick Run</kbd> and look. [Water your first zone](first-zone.md#if-something-is-off) lists what can be wrong. If the water comes but it is too little, check the sprinkler type, the soil and the **Max run time** under [Zones](zones.md).

## A zone is missing

- **Not on the Zones page.** It was never added, or it was deleted. Settings, **Zones**, <kbd>+ Add zone</kbd>.
- **There, with the badge Unbound or No controller.** It has no station. Choose <kbd>Edit</kbd> and set the **Controller station**.
- **There, but it never has minutes.** Its controller may be switched off under Settings, **Devices**.

## The sprinkler controller has not answered

A notice on every page says since when. Its zones cannot water until it answers.

1. Is the controller on, and on your network?
2. Open <kbd>Your devices</kbd> in the notice and look at the controller's row.
3. Did the router give it a new address? Choose <kbd>Edit</kbd> and correct it.
4. A cloud controller also needs the internet and the maker's service.

## Still no answer

[Troubleshooting](troubleshooting.md) has the rarer cases and says how to report a problem.
