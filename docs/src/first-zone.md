# Water your first zone

This page takes you from a finished setup to water coming out of one zone. It takes a few minutes. Do it while you can see the sprinklers.

## Before you start

Open <kbd>Settings</kbd>, **Zones**. Your zone is in the list, without the badge **No station** or **No controller**. With one of those badges no water can come: choose <kbd>Edit</kbd> and set the **Controller** and the **Controller station**.

## Turn on the water

1. Open <kbd>Irrigation</kbd> and press <kbd>Quick Run</kbd>.
2. Tick one zone.
3. Under **Minutes per zone**, choose **1 min**.
4. Press <kbd>Start Quick Run</kbd> and look at your yard.

Water comes out of the zone you chose. A strip on every page says **Quick Run in progress** and how long is left.

> [!TIP]
> <kbd>Test run</kbd> on a zone's row under Settings, **Zones** does the same for 30 seconds. It is handy when you set up many zones.

## Stop it

Press <kbd>Stop Quick Run</kbd> in the strip. It also cancels zones that were still waiting. Without it, the zone stops by itself when its minutes are over.

> [!WARNING]
> If the water does not stop, turn it off at the controller or at the main valve. Then see [A valve may still be open](troubleshooting.md#a-valve-may-still-be-open).

## If something is off

| What you see | What to do |
|---|---|
| Another zone waters | The zone has the wrong station. Settings, **Zones**, <kbd>Edit</kbd>, **Controller station**. |
| No water, and the app shows an error | LocalSky cannot reach the controller. Look at its row under Settings, **Devices**. |
| No water, and the app says it is running | The controller took the order. Check the main valve, the wiring, and that the controller is not switched off. |
| **Quick Run is unavailable** | The window says why. <kbd>Controller settings</kbd> takes you to the controller. |

Repeat this for each zone. Then switch off the schedule on the controller itself and in any other app, so that only LocalSky waters.

## What happens tomorrow morning

Look at **TOMORROW** on the Irrigation page:

- **Watering expected** gives the number of zones, the minutes and the start time.
- **Not watering** gives the reason, for example that the soil has enough water.

You do not need to do anything. LocalSky decides in the morning and finishes 15 minutes before sunrise. Afterwards **Today** and [History](history.md) show what was watered.

In the first days LocalSky knows little about your soil, so its plan is a careful estimate. Zones that stay dry or run too long can be corrected under [Zones](zones.md).

Next: [LocalSky on your phone](phone.md)
