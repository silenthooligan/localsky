# Colors and statuses

Every status in LocalSky has a word and a color. The word is what counts; the color helps you find it.

## The colors

| Color | Meaning |
|---|---|
| <span class="ls-dot ls-dot--blue"></span>Blue | Watering, or planned to water |
| <span class="ls-dot ls-dot--green"></span>Green | Done: watering is confirmed. On a device: it works |
| <span class="ls-dot ls-dot--amber"></span>Amber | Held: skipped because of rain, wind, cold, wet soil or a rule |
| <span class="ls-dot ls-dot--gray"></span>Gray | Paused, off, nothing planned, or not known yet |
| <span class="ls-dot ls-dot--red"></span>Red | A fault, or a button that stops water |

## The week strip

The badges under each day of the **7-Day Verdict**, and the words the **Week** page uses for the same day.

| Badge | On the Week page | Meaning |
|---|---|---|
| **RUN** | Watering | The weather lets the zones water. Each zone still waters only if it needs it. |
| **EXTEND** | Watering, extended for heat | It waters, and a heat wave is on the way. |
| **RAIN** | Skipped, recent rain; Skipped, rain expected; Skipped, soil already wet | Rain or wet soil does the job. |
| **WIND** | Skipped, too windy | The wind would blow the water away. |
| **FREEZE** | Skipped, freeze risk | It is too cold to water. |
| **RULES** | Blocked by watering rules | Your [restrictions](restrictions.md) do not allow this day. |
| **PAUSE** | Paused | A rain delay or a pause is on, or LocalSky waits for a restart. |
| **SOIL** | Watering | Rain is expected, and the zones already counted it. They water what is still missing. |
| **PARTIAL** | | Some zones water and some wait. |
| **NO DATA** | Skipped, required data unavailable | A forecast or a reading is missing, so LocalSky does not guess. |
| **SKIP** | Skipped | Held for another reason. The Week page says which. |

## The Today and Tomorrow card

| Words | Meaning |
|---|---|
| **Watering now** | A zone is running. |
| **Watered today** | The morning's watering is done and confirmed. |
| **Scheduled** | It waters later today. |
| **Holding** | Nothing waters today, for the reason shown. |
| **Skipped** | This morning was skipped, for the reason shown. |
| **Watering not confirmed** | It was planned, but there is no record that the water ran. Look at the [History](history.md). |
| **Morning missed** | LocalSky was not running, or could not start, in the watering window. |
| **Watering expected** | Tomorrow's plan has at least one zone. |
| **Watering possible** | The weather allows it. Each zone decides in the morning. |
| **Not watering** | Nothing is planned for tomorrow. |
| **Awaiting forecast**, **Awaiting plan**, **Awaiting data** | Something is still missing for a plan. |
| **Checking valves** | LocalSky waits for the controller to say what its valves do. |
| **Status unavailable** | The connection to the system that reports the zones is down. |

## Zone cards

| Word | Meaning |
|---|---|
| **RUNNING** | Water is on. |
| **RUNNING, UNCONFIRMED** | LocalSky turned it on, but the controller cannot confirm it. |
| **SCHEDULED** | It has minutes in the next run. |
| **SKIPPING** | The weather or a rule holds it. The card says which. |
| **SKIPPED** | It does not need water today, or a schedule covers it. |
| **IDLE** | Nothing is planned. |
| **WATER**, **WATER +**, **SKIP** | What today's check says for this zone. The plus sign means extended for heat. |
| **SOIL**, **WEEKLY** | This zone plans in another way than the rest of the yard. [The two models](irrigation-engine.md) |
| **Suggestion** | LocalSky has a [tuning suggestion](tuning-report.md) for it. |

## The strip at the top while water runs

It says **Watering now** or **Quick Run in progress**, with <kbd>Stop</kbd>. If it says **Stop wasn’t confirmed. Try again.**, press it again and look at the sprinklers.

## Colors in the charts

Each chart has a key beside it. Blue is watering, teal is rain, ochre is temperature, green is soil moisture, and violet is pressure or the water plants use.

- Bars in the hourly forecast show how **likely** rain is, not how much.
- In the **Rain outlook** on Irrigation, the bar is teal up to the line where LocalSky skips, and amber beyond it. **Threshold met** says that the line is reached.
- In the **Rain & today's ET budget** bar, teal fills toward what the plants use today, and green starts when rain has covered it.

Radar and the UV index have their own scales. An empty place in a chart means no reading. It does not mean zero.
