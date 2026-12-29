# Restrictions

Many water districts and HOAs allow watering only on some days or at some hours. Enter those rules here, and every run keeps to them. LocalSky does not know the rules for your address. Look them up at your water utility.

<figure><a href="img/restrictions.png"><img src="img/restrictions.png" alt="The Restrictions page in Settings with one rule in the list, the house number and the common rules"></a><figcaption>Settings, Restrictions. Start from a common rule, then edit it until it matches yours.</figcaption></figure>

## Add a rule

1. Open <kbd>Settings</kbd>, **Restrictions**.
2. Under **Common rules**, choose the one closest to your rule:
    - **No midday watering**: any day, but not from 10:00 to 16:00.
    - **Two days a week**: Wednesday and Saturday, not from 10:00 to 16:00.
    - **Odd/even address days**: odd house numbers on Wednesday and Saturday, even ones on Thursday and Sunday.
3. In the list, press <kbd>Edit</kbd> on the new rule and correct the days and the hours. Press <kbd>Save restriction changes</kbd>.
4. If the rule depends on your house number, set **House number** to **Odd** or **Even**.

Days the rule forbids now show **Rules** in the [week](verdict-strip.md), and "Blocked by watering rules" on the Week page.

> [!WARNING]
> While **House number** is **Does not matter**, a rule with different days for odd and even house numbers does not limit the days. The page warns you.

None of them fits? Press <kbd>+ Add restriction</kbd> and fill in the form.

## What you can set

Leave a field empty and it does not limit anything.

| Field | What it does |
|---|---|
| **Name** | The name you see when the rule stops a run. |
| **Switched on** | Off keeps the rule in the list without using it. |
| **When in the year** | **All year**, **Summer time**, **Winter time** or **Between two dates**. |
| **Allowed days** | For every house number, for odd ones and for even ones. |
| **By the date** | For districts that go by the date, not the weekday. |
| **Nobody waters on the 31st** | The 31st and the 1st are both odd, so many districts leave the 31st out. |
| **Days per week at most** | At most this many days with a run, Sunday to Saturday. |
| **Hours without watering** | No watering between these hours. |
| **Longest run per zone (minutes)** | Shortens a run. It never stops one. |
| **Sprinklers it leaves out** | Often drip. |
| **Zones** | The zones the rule is for. With none chosen, the whole yard. |

## Good to know

**Several rules.** All rules that are on count together. If one forbids the day, nothing waters. Of several limits on the minutes, the shortest counts, also against the zone's own limit.

**Rules and weather.** A rule can only stop or shorten watering. Rain, wind and cold are checked as well. [Force](pause-and-skip.md#auto-skip-and-force) does not get past a rule.

**Your own schedules** keep to the rules too.

## The rarer cases

**Seasons outside the US.** Summer and winter follow US daylight saving time: from the second Sunday of March to the first Sunday of November, and the rest of the year. Elsewhere, use **Between two dates**. It can run over the new year, for example from November 15 to February 28.

**Which row of days.** Use the rows for odd and even house numbers when the days depend on them. Use **Every house number** when everybody has the same days. If both kinds are filled in, only days that are in both are allowed. A row without a day sets no limit.

**By the date.** **Odd house numbers on odd dates, even on even** needs your house number. **Everyone on odd dates** and **Everyone on even dates** do not.

**Days per week.** Every day with a run counts, also a zone you started by hand. When the number is reached, the morning is skipped until Sunday.

**Hours.** From 10 to 16 means no watering from 10:00 up to 16:00. The hours can run over midnight: from 22 to 6 forbids the night.

**Sprinklers it leaves out.** Such a zone is free of the days and hours of that rule, not of its minutes, and not of cold, wind or a pause. The type comes from **Sprinkler type** in the [zone](zones.md#watering-settings).

**Changing and deleting.** <kbd>Edit</kbd> and <kbd>Delete</kbd> are on each rule. Adding a common rule a second time replaces the first one.

[Why watering is held](skip-breakdown.md) · [Schedules](schedules.md) · [In the configuration file](configuration.md#watering-restrictions)
