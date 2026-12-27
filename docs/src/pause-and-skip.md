# Pause, skip, vacation and winter

LocalSky waters by itself. This page shows how to hold it, for a day or for a season, and how to start it again. All controls are on the <kbd>Irrigation</kbd> page.

| You want to | Use |
|---|---|
| Skip tomorrow morning | [Rain delay](#skip-one-day), <kbd>24h</kbd> |
| Pause for a few days, then go on by itself | [Rain delay](#rain-delay) |
| Hold everything until you say so | [Override](#auto-skip-and-force), <kbd>Skip</kbd> |
| Hold one zone | **Override** on the zone's card |
| Water now, once | [Quick Run](first-zone.md) |

## Skip one day

1. In the evening, open <kbd>Irrigation</kbd>.
2. Under **Rain delay**, press <kbd>24h</kbd>.

The panel shows the time left. The next morning is skipped, and the one after it is normal again.

## Rain delay

1. Under **Rain delay**, press <kbd>24h</kbd>, <kbd>48h</kbd> or <kbd>72h</kbd>. For another time, type the hours, from 1 to 720, and press <kbd>Set</kbd>.
2. To end it early, press <kbd>Cancel</kbd>.

It pauses every zone, your own schedules too. Watering resumes by itself when the time is over.

> [!NOTE]
> If the panel says **Paused until you resume**, a pause without an end is on. It can come over from Home Assistant when you [move watering to LocalSky](migrating-from-ha.md). Press <kbd>Resume</kbd> to water again.

## Auto, Skip and Force

**Override** has three buttons. What you choose stays on until you change it.

| Button | What it does |
|---|---|
| <kbd>Auto</kbd> | Normal. LocalSky decides. |
| <kbd>Skip</kbd> | Nothing waters by itself, your own schedules included, until you choose Auto. |
| <kbd>Force</kbd> | The next runs go ahead even when rain, soil or your own rules say no. Safety checks, restrictions and pauses still count. It does not open a valve now. |

The Irrigation page has one for the whole yard. Each card on the **Zones** page has its own. Skip for the whole yard also holds a zone set to Force.

> [!WARNING]
> Do not forget Force. It waters in the rain and can drown plants. Set it back to <kbd>Auto</kbd> after the run you needed.

## Going away

Leave LocalSky on **Auto**. It keeps watering when the yard needs it and skips when it rains, so there is nothing to set. Before you go:

1. Check that no **Rain delay** is running and **Override** is on <kbd>Auto</kbd>.
2. Turn on [notifications](phone.md#turn-on-notifications), so you hear about a controller that stops answering.

If the yard should not be watered while you are away, use a rain delay of up to 720 hours, which is 30 days, or <kbd>Skip</kbd>.

## Shut down for winter

1. Under **Override**, press <kbd>Skip</kbd>. Now nothing starts by itself.
2. Close the water supply to the sprinklers.
3. Empty the pipes the way your installer or the maker of your system says. LocalSky cannot do this for you.

LocalSky can stay on. The weather, the radar and the history go on as before. It also skips by itself on cold mornings, but that protects a single run, not pipes full of water.

## Start again in spring

1. Open the water supply slowly and look for leaks.
2. Run each zone for a minute with <kbd>Quick Run</kbd> and look at every sprinkler.
3. Under **Override**, press <kbd>Auto</kbd>.
4. Look at **TOMORROW** on the Irrigation page. It shows the first plan.
