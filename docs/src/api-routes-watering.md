# Watering routes

What the zones do and why, starting and stopping them, and what was done.

Every address starts with `/api/v1`. [All routes](api-routes.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /irrigation/accuracy`](#get-irrigationaccuracy) | How often the decision was right about rain | Signed in |
| [`POST /irrigation/action`](#post-irrigationaction) | Run and stop zones, pause, decide by hand | Signed in or at home |
| [`GET /irrigation/anomalies`](#get-irrigationanomalies) | What AI finds unusual | Signed in |
| [`GET /irrigation/decisions`](#get-irrigationdecisions) | Each change of the decision, and why | Signed in |
| [`GET /irrigation/explanation`](#get-irrigationexplanation) | The decision, explained by AI | Signed in |
| [`GET /irrigation/export`](#get-irrigationexport) | The history as a file | Signed in |
| [`GET /irrigation/history`](#get-irrigationhistory) | What ran and what was decided | Signed in |
| [`POST /irrigation/notification-stop`](#post-irrigationnotification-stop) | Stop the run a notification is about | Signed in or at home |
| [`GET /irrigation/quick-run`](#get-irrigationquick-run) | The Quick Run now, or whether one can start | Signed in |
| [`POST /irrigation/quick-run`](#post-irrigationquick-run) | Run some zones one after another | Signed in or at home |
| [`POST /irrigation/quick-run/stop`](#post-irrigationquick-runstop) | Stop the Quick Run | Signed in or at home |
| [`GET /irrigation/shadow/diff`](#get-irrigationshadowdiff) | Shadow mode, which is gone (old) | Signed in |
| [`GET /irrigation/shadow/snapshot`](#get-irrigationshadowsnapshot) | Shadow mode, which is gone (old) | Signed in |
| [`POST /irrigation/simulate`](#post-irrigationsimulate) | What the decision would be with other weather | Signed in |
| [`GET /irrigation/snapshot`](#get-irrigationsnapshot) | The zones and the decision for the next run | Signed in |
| [`GET /irrigation/soil-invite`](#get-irrigationsoil-invite) | Whether to offer watering by soil moisture | Signed in |
| [`POST /irrigation/soil-invite/dismiss`](#post-irrigationsoil-invitedismiss) | Hide the offer to water by soil moisture | Signed in or at home |
| [`GET /irrigation/stream`](#get-irrigationstream) | The state of the watering, again with every change | Signed in |
| [`GET /irrigation/tuning`](#get-irrigationtuning) | Settings that could suit a zone better | Signed in |
| [`POST /irrigation/tuning/dismiss`](#post-irrigationtuningdismiss) | Hide a suggestion | Signed in or at home |
| [`POST /irrigation/tuning/undismiss`](#post-irrigationtuningundismiss) | Show the suggestions for a setting again | Signed in or at home |

## `GET /irrigation/accuracy`

How often the decision was right about rain.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `before` | integer | no | `/history` only: leave out the rows from this second on. |
| `days` | integer | no | How many days back. From 1 to 365. `30` when left out. |

| Status | What it says |
| --- | --- |
| `200` | One row for each day, and the count. [`AccuracyResult`](#accuracyresult). |

## `POST /irrigation/action`

Run and stop zones, pause, decide by hand. Sends the command to the controller and answers when the controller took it. Whether the valve did it is in the state after `confirm_within_s`. A refusal has a `code` to test for and often a `hint` for a person. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`WateringAction`](#wateringaction). What to do.

| Status | What it says |
| --- | --- |
| `200` | It was done. [`WateringDone`](#wateringdone). |
| `400` | There is no such zone, limit, switch or mode, or the value is out of its range. |
| `422` | The zone has had its watering time for today, or the request cannot be read. |
| `424` | The controller refused LocalSky's sign-in. This is not about your token. |
| `429` | The controller's service allows no more requests for now. |
| `501` | This controller cannot do that. |
| `502` | The controller did not answer or refused. |
| `503` | There is no controller, watering is on hold, or the server runs without a database. |

## `GET /irrigation/anomalies`

What AI finds unusual. Needs AI explanations, which are off unless you set them up.

| Status | What it says |
| --- | --- |
| `200` | The list, or why there is none. [`Advice_Array_of_Anomaly`](#advice_array_of_anomaly). |

## `GET /irrigation/decisions`

Each change of the decision, and why.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `before` | integer | no | `/history` only: leave out the rows from this second on. |
| `days` | integer | no | How many days back. From 1 to 365. `30` when left out. |

| Status | What it says |
| --- | --- |
| `200` | The changes. [`DecisionWindow`](#decisionwindow). |

## `GET /irrigation/explanation`

The decision, explained by AI. Needs AI explanations, which are off unless you set them up.

| Status | What it says |
| --- | --- |
| `200` | The text, or why there is none. [`Advice_string`](#advice_string). |

## `GET /irrigation/export`

The history as a file. A table of the runs, or with `format=json` runs and decisions.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `days` | integer | no | How many days back. From 1 to 3650. `365` when left out. |
| `format` | string | no | `csv` or `json`. `csv` when left out. |

| Status | What it says |
| --- | --- |
| `200` | The file. [`HistoryExport`](#historyexport) or `text/csv`. |

## `GET /irrigation/history`

What ran and what was decided. With `days=0` the answer has everything that is kept.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `before` | integer | no | `/history` only: leave out the rows from this second on. |
| `days` | integer | no | How many days back. From 0 to 36500. `30` when left out. |

| Status | What it says |
| --- | --- |
| `200` | The runs and the mornings. [`HistoryWindow`](#historywindow). |

## `POST /irrigation/notification-stop`

Stop the run a notification is about. Stops only that run, so that an old notification cannot stop a later one. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`NotifiedRun`](#notifiedrun). The run.

| Status | What it says |
| --- | --- |
| `200` | The stop was sent. [`NotificationStopped`](#notificationstopped). |
| `409` | The run is over. |
| `422` | The request cannot be read. |
| `502` | The controller did not confirm the stop. |
| `503` | There is no controller. |

## `GET /irrigation/quick-run`

The Quick Run now, or whether one can start.

| Status | What it says |
| --- | --- |
| `200` | The zones to choose from and the last run. [`QuickRunView`](#quickrunview). |
| `503` | The history cannot be read. |

## `POST /irrigation/quick-run`

Run some zones one after another. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`QuickRunRequest`](#quickrunrequest). The zones, at most 6 hours together.

| Status | What it says |
| --- | --- |
| `200` | The run that started, or the one with this `request_id`. [`QuickRunStatus`](#quickrunstatus). |
| `409` | Something waters already, the controller does not answer, or the `request_id` belongs to another run. |
| `422` | A zone or its time cannot be used, or the request cannot be read. |
| `503` | There is no controller, or the history cannot be saved. |

## `POST /irrigation/quick-run/stop`

Stop the Quick Run. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`QuickRunStop`](#quickrunstop). Which one.

| Status | What it says |
| --- | --- |
| `200` | The run, stopping. [`QuickRunStatus`](#quickrunstatus). |
| `409` | No Quick Run is active. |
| `422` | The request cannot be read. |
| `503` | There is no controller, or the history cannot be saved. |

## `GET /irrigation/shadow/diff`

Shadow mode, which is gone. Kept for old clients.

| Status | What it says |
| --- | --- |
| `200` | Always the same. [`Shadow`](#shadow). |

## `GET /irrigation/shadow/snapshot`

Shadow mode, which is gone. Kept for old clients.

| Status | What it says |
| --- | --- |
| `200` | Always the same. [`Shadow`](#shadow). |

## `POST /irrigation/simulate`

What the decision would be with other weather. Asks the same rules with your numbers. Nothing is saved and nothing waters.

**Send** [`SimRequest`](#simrequest). The numbers to change.

| Status | What it says |
| --- | --- |
| `200` | Both decisions. [`SimResult`](#simresult). |
| `422` | The request cannot be read. |

## `GET /irrigation/snapshot`

The zones and the decision for the next run. The weather this rests on is in it too, as the watering saw it.

| Status | What it says |
| --- | --- |
| `200` | The state of the watering. [`IrrigationSnapshot`](#irrigationsnapshot). |

## `GET /irrigation/soil-invite`

Whether to offer watering by soil moisture. For the app's own message about it.

| Status | What it says |
| --- | --- |
| `200` | The offer. [`SoilInvite`](#soilinvite). |

## `POST /irrigation/soil-invite/dismiss`

Hide the offer to water by soil moisture. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`SoilInviteDismissal`](#soilinvitedismissal). For how long.

| Status | What it says |
| --- | --- |
| `200` | Where the offer stands now. [`SoilInviteState`](#soilinvitestate). |
| `422` | There is no such `kind`. |

## `GET /irrigation/stream`

The state of the watering, again with every change. One event at once, then one with every change. A comment line keeps a quiet connection open.

| Status | What it says |
| --- | --- |
| `200` | Watering events. A stream of events. |

| Event | Its data |
| --- | --- |
| `snapshot` | [`IrrigationSnapshot`](#irrigationsnapshot) |

## `GET /irrigation/tuning`

Settings that could suit a zone better.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `days` | integer | no | How many days to look at, 7 to 30. `14` when left out. |

| Status | What it says |
| --- | --- |
| `200` | At most one suggestion for each zone. [`TuningReport`](#tuningreport). |
| `503` | The server runs without a database. |

## `POST /irrigation/tuning/dismiss`

Hide a suggestion. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`TuningDismissal`](#tuningdismissal). Which one, and for how long.

| Status | What it says |
| --- | --- |
| `200` | It is hidden. [`TuningDismissed`](#tuningdismissed). |
| `422` | Something is missing, or there is no such `kind`. |

## `POST /irrigation/tuning/undismiss`

Show the suggestions for a setting again. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`TuningReminder`](#tuningreminder). The zone and the setting.

| Status | What it says |
| --- | --- |
| `200` | They can come again. [`TuningReminded`](#tuningreminded). |
| `422` | Something is missing. |

## Fields

The types the routes above take and answer with.

### `AccuracyResult`

The decision of each morning beside the rain that fell.

| Field | Type | What it is |
| --- | --- | --- |
| `days` | list of [`ScoreboardDay`](#scoreboardday) |  |
| `scored` | integer | On how many days it can be judged. |
| `matched` | integer | On how many of them it was right. |

### `ScoreboardDay`

One day.

| Field | Type | What it is |
| --- | --- | --- |
| `date` | string | The date. |
| `verdict` | string | What was decided. |
| `reason` | string | Why, as a sentence. |
| `reason_code` | string | The stable name of the rule that decided. |
| `predicted_in` | number or null | The rain that was expected. |
| `observed_in` | number or null | The rain that fell. |
| `assessment` | string | What can be said about it, as a sentence. |
| `correct` | boolean or null | Whether it was right; null when that cannot be said. |
| `assessment_text` | [`Text`](#text) | `assessment` with its values in it, for the reader's units. Not always there. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |

### `Text`

A sentence with its values.

String.

### `WateringAction`

What to do, named by `kind`.

When `kind` is `run`: Run one zone.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The `slug` of the zone. |
| `seconds` | integer | How long; more than 7200 counts as 7200. |

When `kind` is `stop`: Stop one zone now.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The `slug` of the zone. |

When `kind` is `stop_all`: Stop every zone.

When `kind` is `set_threshold`: Change a limit of the skip rules.

| Field | Type | What it is |
| --- | --- | --- |
| `key` | string | `max_wind_mph`, `min_temp_f` or `rain_skip_in`. |
| `value` | number | 0 to 50 for the wind, 20 to 70 for the temperature, 0 to 10 for the rain. |

When `kind` is `toggle`: Switch the pause or the dry run.

| Field | Type | What it is |
| --- | --- | --- |
| `key` | string | `irrigation_pause` or `irrigation_dry_run`. |
| `on` | boolean |  |

When `kind` is `set_pause_until`: Pause the watering until this time; 0 ends the pause.

| Field | Type | What it is |
| --- | --- | --- |
| `epoch` | integer | Unix seconds. |

When `kind` is `clear_pause_until`: End the pause.

When `kind` is `set_override_tomorrow`: Decide tomorrow by hand.

| Field | Type | What it is |
| --- | --- | --- |
| `mode` | string | `run`, `skip`, or `none` to let the rules decide. |

When `kind` is `set_global_override`: Decide every day by hand, until this is changed.

| Field | Type | What it is |
| --- | --- | --- |
| `mode` | string | `run`, `skip`, or `auto` to let the rules decide. |

When `kind` is `set_zone_override`: Decide every day for one zone, which goes before the setting for all zones.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The `slug` of the zone. |
| `mode` | string | `run`, `skip`, or `auto` to clear it, so that the setting for all zones counts again. |

### `WateringDone`

The watering actions answer with what was done; only the fields that fit the action are there.

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean | Always true; a failure has another status. |
| `cleared` | boolean or null | The pause is over. Not always there. |
| `confirm_within_s` | integer or null | How soon the controller is asked whether it did it. Not always there. |
| `confirmed` | list of string or null | The controllers that confirmed the stop. Not always there. |
| `dispatched` | string or null | The controller that took the command, as `controller:` and its id. Not always there. |
| `failed` | list of string or null | The controllers that did not; LocalSky goes on trying. Not always there. |
| `fired` | string or null | The Home Assistant service that was called instead, on an installation without a controller. Not always there. |
| `key` | string or null | The limit or switch that was changed. Not always there. |
| `mode` | string or null | Not always there. |
| `note` | string or null | What else to know about a stop: that the controller stopped every zone, or that it could not be saved for a restart. Not always there. |
| `on` | boolean or null | Not always there. |
| `pause_until_epoch` | integer or null | Not always there. |
| `scope` | string or null | `device` when the controller can only stop everything at once, else `zone`. Not always there. |
| `seconds` | integer or null | How long the zone will run; less than was asked when the limit of the day is near. Not always there. |
| `source` | string or null | Where a setting was saved: `config` or `native`. Not always there. |
| `stopped` | string or null | The zone that was stopped, or `all`. Not always there. |
| `value` | number or null | Not always there. |
| `zone` | string or null | Not always there. |

### `Advice_Array_of_Anomaly`

What AI found, or that it was not asked.

| Field | Type | What it is |
| --- | --- | --- |
| `status` | string | `offline` when the AI service did not answer, `disabled` when AI explanations are off. One of `ok`, `offline`, `disabled`. |
| `data` | list of [`Anomaly`](#anomaly) or null | What it found, with `ok`. Not always there. |
| `diagnostic` | [`FailureRecord`](api-routes-server.md#failurerecord) or null | Why the AI service did not answer. Not always there. |
| `error` | string or null | The same as `status` when that is not `ok`. Not always there. |

### `Anomaly`

Something AI noticed.

| Field | Type | What it is |
| --- | --- | --- |
| `severity` | string | How much it matters. One of `info`, `warn`, `alert`. |
| `type` | string | What kind of thing it is. |
| `description` | string | What it is, as a sentence. |

### `DecisionWindow`

Each change of the decision, newest first.

| Field | Type | What it is |
| --- | --- | --- |
| `from_epoch` | integer | From here on. |
| `to_epoch` | integer | Up to here, not included. |
| `decisions` | list of [`DecisionRecord`](#decisionrecord) |  |

### `DecisionRecord`

The decision changed to this.

| Field | Type | What it is |
| --- | --- | --- |
| `epoch` | integer | When it changed. |
| `verdict` | string | What it became. |
| `reason` | string | Why, as a sentence. |
| `trace` | [`DecisionTrace`](#decisiontrace) or null | How it came about, where that was kept. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |

### `DecisionTrace`

How a watering decision came about.

| Field | Type | What it is |
| --- | --- | --- |
| `verdict` | string | What was decided: `run`, `skip`, or `run_extended` for longer runs in a heat wave. |
| `reason` | string | The decision as a sentence. |
| `degraded` | boolean | The station gave no fresh reading, so the forecast stood in or nothing did. |
| `reason_code` | string | The `id` of the rule that decided; `run` when none stopped the watering. |
| `rules` | list of [`RuleEval`](#ruleeval) | Every rule, in the order it is asked. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |

### `RuleEval`

One rule and what came of it.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The stable name of the rule, such as `rain_now`. |
| `label` | string | The name people read. |
| `category` | string | What the rule is about. |
| `detail` | string | The readings the rule saw and its limit, as text. |
| `outcome` | string | Whether the rule decided, let the watering pass, did not apply, or was not asked any more. One of `fired`, `passed`, `skipped`, `not_reached`. |
| `over_line` | boolean | The limit of this rule was reached, and an earlier, stronger rule decided. |
| `verdict` | string or null | What the rule decides when it fires. |
| `margin_label` | string or null | How far the reading was from the limit, as text. |
| `value` | number or null | The reading, in the unit of `unit_kind`. |
| `threshold` | number or null | The limit, in the same unit. |
| `unit_kind` | string or null | What `value` and `threshold` measure and in which unit, such as `rain_in`. |
| `overridden_by` | string or null | What set this rule aside after it fired; null when nothing did. |
| `overridden_detail` | string or null | Why it was set aside. |
| `detail_text` | [`Text`](#text) | `detail` with its values in it, for the reader's units. Not always there. |
| `margin_text` | [`Text`](#text) | `margin_label` with its values in it, for the reader's units. Not always there. |
| `overridden_text` | [`Text`](#text) | `overridden_detail` with its values in it, for the reader's units. Not always there. |

### `Advice_string`

What AI said, or that it said nothing.

| Field | Type | What it is |
| --- | --- | --- |
| `status` | string | `offline` when the AI service did not answer, `disabled` when AI explanations are off. One of `ok`, `offline`, `disabled`. |
| `data` | string or null | The text, with `ok`. Not always there. |
| `diagnostic` | [`FailureRecord`](api-routes-server.md#failurerecord) or null | Why the AI service did not answer. Not always there. |
| `error` | string or null | The same as `status` when that is not `ok`. Not always there. |

### `HistoryExport`

Runs and decisions together.

| Field | Type | What it is |
| --- | --- | --- |
| `from_epoch` | integer |  |
| `to_epoch` | integer |  |
| `runs` | list of [`RunRecord`](#runrecord) |  |
| `decisions` | list of [`DecisionRecord`](#decisionrecord) |  |

### `RunRecord`

A run of one zone.

| Field | Type | What it is |
| --- | --- | --- |
| `session_id` | string or null | Runs with the same id belong together; null for runs from before there was one. |
| `zone` | string | The slug of the zone. |
| `start_epoch` | integer | When it started. |
| `duration_s` | integer | How long it ran; 0 while it runs. |
| `skip_reason` | string or null | Why nothing ran; null for a run. |
| `source` | string | What started it, such as `smart_morning` or `manual`; `controller_history` for a run LocalSky did not see and read later from the controller. |
| `status` | string | What became of it, such as `completed` or `aborted`. |
| `controller_id` | string or null | The controller, where that is known. |
| `applied_mm` | number or null | How much water it gave, worked out from the time. |
| `volume_gal` | number or null | How much a flow meter measured. |
| `note` | string or null | More about it, such as why it ended early. |
| `cycle_index` | integer or null | Which part of a run in parts this is, from 0. |
| `cycle_count` | integer or null | How many parts there are. |
| `skip_reason_text` | [`Text`](#text) | `skip_reason` with its values in it, for the reader's units. Not always there. |

### `HistoryWindow`

What ran and what was decided, newest runs first.

| Field | Type | What it is |
| --- | --- | --- |
| `from_epoch` | integer | From here on. |
| `to_epoch` | integer | Up to here, not included. |
| `runs` | list of [`RunRecord`](#runrecord) | Every run, and every row that says why nothing ran. |
| `daily` | list of [`DailyDecision`](#dailydecision) | What was planned each morning. |

### `DailyDecision`

A morning.

| Field | Type | What it is |
| --- | --- | --- |
| `date_local` | string | The date. |
| `epoch` | integer | When it was decided. |
| `kind` | string | Whether it was planned as usual, is from an older version, was missed, or is a decision without a plan. One of `scheduled`, `scheduled_legacy`, `missed_window`, `recorded_decision`. |
| `zones` | list of [`DailyZone`](#dailyzone) |  |
| `note` | string or null | Set when the watering of that morning did not run through: it went on after a restart, or it ended early, with the reason. Not always there. |

### `DailyZone`

What was planned for a zone that morning.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The slug of the zone. |
| `name` | string | Its name then. |
| `planned_seconds` | integer |  |
| `reason_code` | string | The stable name of the reason. |
| `reason` | string | The reason as a sentence. |
| `water_need` | string | How much water it needed, as a sentence. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |
| `water_need_text` | [`Text`](#text) | `water_need` with its values in it, for the reader's units. Not always there. |

### `NotifiedRun`

The watering a notification told of.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The slug of the zone. |
| `run_id` | string | The name of the run, from the notification. |

### `NotificationStopped`

The stop was sent.

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `scope` | string | `device` when the controller can only stop everything at once, else `zone`. |
| `message` | string |  |

### `QuickRunView`

Whether a Quick Run can start, and the last one.

| Field | Type | What it is |
| --- | --- | --- |
| `available` | boolean | One can start. |
| `reason` | string or null | Why not, as a sentence. |
| `zones` | list of [`QuickRunZone`](#quickrunzone) | The zones to choose from. |
| `run` | [`QuickRunStatus`](#quickrunstatus) or null | The run now or the last one; null when there was none. |

### `QuickRunStatus`

A Quick Run.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string |  |
| `request_id` | string |  |
| `phase` | [`QuickRunPhase`](#quickrunphase) |  |
| `zones` | list of [`QuickRunChoice`](#quickrunchoice) |  |
| `names` | list of string | The names of the zones, in the same order. |
| `completed` | integer | How many zones are done. |
| `current` | integer or null | Which zone runs, from 0; null when none does. |
| `current_ends_epoch` | integer or null | When that zone ends. |
| `started_epoch` | integer |  |
| `message` | string | What happens, as a sentence. |
| `stop_unconfirmed` | boolean | The controller did not confirm the stop. |

### `QuickRunPhase`

How far it is. `interrupted` means that LocalSky was restarted.

String. One of `starting`, `running`, `finishing`, `stopping`, `finished`, `stopped`, `failed`, `interrupted`.

### `QuickRunChoice`

A zone and how long it runs.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The slug of the zone. |
| `seconds` | integer |  |

### `QuickRunZone`

A zone to choose.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The slug of the zone. |
| `name` | string |  |
| `max_seconds` | integer | How long it may run. |

### `QuickRunRequest`

The zones to run, one after another.

| Field | Type | What it is |
| --- | --- | --- |
| `request_id` | string | A name of your own for this request. Sending the same one again starts nothing new. |
| `zones` | list of [`QuickRunChoice`](#quickrunchoice) |  |

### `QuickRunStop`

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The `id` of the run. |

### `Shadow`

Shadow mode is gone.

| Field | Type | What it is |
| --- | --- | --- |
| `shadow` | string | Always `disabled`. |

### `SimRequest`

The numbers to change. What is left out stays as it is now.

| Field | Type | What it is |
| --- | --- | --- |
| `forecast_in` | number or null | Can be left out. |
| `humidity_now_pct` | number or null | Can be left out. |
| `rain_3day_weighted_in` | number or null | Can be left out. |
| `rain_intensity_now_in_hr` | number or null | Can be left out. |
| `rain_next_4h_in` | number or null | Can be left out. |
| `rain_today_in` | number or null | Can be left out. |
| `rain_tomorrow_prob_pct` | integer or null | Can be left out. |
| `temp_max_3day_f` | number or null | Can be left out. |
| `temp_now_f` | number or null | Can be left out. |
| `test_script` | string or null | A script of your own to try, before it is saved. Can be left out. |
| `wind_max_today_mph` | number or null | Can be left out. |
| `wind_now_mph` | number or null | Can be left out. |

### `SimResult`

The decision now and the decision with the changed numbers.

| Field | Type | What it is |
| --- | --- | --- |
| `baseline` | [`DecisionTrace`](#decisiontrace) |  |
| `hypothetical` | [`DecisionTrace`](#decisiontrace) |  |

### `IrrigationSnapshot`

Everything about the watering at one moment: the zones, the decision for the next run and what it rests on.

| Field | Type | What it is |
| --- | --- | --- |
| `flow` | [`FlowReadout`](#flowreadout) | The water that flows now and flowed today. |
| `last_refresh_epoch` | integer | When all of this was last put together; 0 when it was not. |
| `ha_reachable` | boolean | Home Assistant answered; always true without it. Kept for old clients. |
| `refresh_failed` | boolean | The last attempt failed, so everything here is from `last_refresh_epoch`. |
| `restart_required` | boolean | Nothing waters until a saved change is in use. |
| `restart_reasons` | list of string | The saved changes that wait for a restart, as sentences. |
| `timezone` | string | The time zone of the days here. |
| `tempest_last_seen_epoch` | integer | When the station last sent something; 0 when it never has. |
| `station_serial` | string | The serial number of the weather station; empty without one. |
| `forecast_last_seen_epoch` | integer | When the forecast was last read; 0 when it was not. |
| `next_run_epoch` | integer | When the next watering starts; 0 when none is planned. |
| `next_run_state` | [`NextRunState`](#nextrunstate) | What `next_run_epoch` means. |
| `next_run_day_offset` | integer or null | In how many days that is. |
| `restriction_allowed_days` | list of integer or null | The days watering is allowed, 0 for Sunday; null without a rule about days. |
| `next_run_total_minutes` | number | How long the next watering takes, all zones together. |
| `master_enable` | boolean | The controller is switched on. |
| `iu_enabled` | boolean | Always false. Kept for old clients. |
| `iu_suspended` | boolean | Always false. Kept for old clients. |
| `water_level_pct` | number or null | The seasonal adjustment of the controller; 100 changes nothing. |
| `water_level_capable` | boolean | The controller has such an adjustment. |
| `flow_meter` | boolean | The controller can have a flow meter. |
| `flow_connected` | boolean | A flow meter is connected and answers. |
| `flow_gpm` | number or null | The water that flows now. `flow` says the same and from where. |
| `zones` | list of [`Zone`](#zone) | The zones, in the order of the configuration. |
| `skip_check` | [`SkipCheck`](#skipcheck) | The decision for the yard, with every number it used. |
| `forecast` | [`WateringWeather`](#wateringweather) | The weather as the watering sees it. |
| `today_window` | [`PlannedWindow`](#plannedwindow) or null | When today's watering runs; null when none is planned. |
| `seven_day_verdicts` | list of [`DayVerdict`](#dayverdict) | Today and the six days after it: water or skip. |
| `soil_forecasts` | list of [`SoilForecast`](#soilforecast) | How the soil moisture will develop, zone by zone. |
| `water_budgets` | list of [`WaterBudget`](#waterbudget) | How much water each zone still needs this week. |
| `pause_until_epoch` | integer | Rain delay: nothing waters until then; 0 when there is none. |
| `override_tomorrow` | string | What somebody decided for tomorrow. One of `none`, `skip`, `run`. |
| `override_helpers_present` | boolean | The same as `controls_persisted`. Kept for old clients. |
| `ha_adoption` | list of [`HaAdoptedHelper`](#haadoptedhelper) | Helpers in Home Assistant whose values LocalSky took over. |
| `controls_persisted` | boolean | Pause and overrides can be saved. |
| `ha_adoption_awaiting_config` | boolean | Always false. Kept for old clients. |
| `global_override` | string | What somebody decided for every day. One of `auto`, `skip`, `run`. |
| `decision_trace` | [`DecisionTrace`](#decisiontrace) or null | How the decision came about, rule by rule; null before the first. |
| `zone_verdicts` | list of [`ZoneVerdict`](#zoneverdict) | The decision for each zone. |
| `soil_probe_faults` | list of [`SoilProbeFault`](api-routes-server.md#soilprobefault) | Soil probes that give no valid reading for a day or more. |
| `units` | [`Units`](#units) | The units the household chose for the screen. |
| `field_sources` | object from name to string | Which source each reading of the weather comes from. |
| `current_weather` | object from name to [`CurrentWeatherSample`](#currentweathersample) or null | The readings the decision uses, each with its age and why it was chosen. |
| `force_overrode_guard` | string or null | The rule that would have stopped the watering that somebody forced; null when none. |
| `answering_controllers` | list of string | The ids of the controllers that answer. One in neither list was not asked, or cannot say how it is. Absent when none do. Not always there. |
| `changes_waiting` | list of string | The saved changes that LocalSky puts to use by itself, and what they wait for. Absent when none. Not always there. |
| `engine_scheduling_model` | string | How zones plan that do not say so themselves. One of `weekly`, `soil`. Not always there. |
| `force_overrode_guard_text` | [`Text`](#text) | `force_overrode_guard` with its values in it, for the reader's units. Not always there. |
| `silent_controllers` | list of [`SilentController`](#silentcontroller) | The controllers that do not answer. Absent when all do. Not always there. |
| `water_plan` | list of [`WaterPlanDay`](#waterplanday) | What the coming days would water if the forecast is right. Absent without a plan. Not always there. |

### `CurrentWeatherSample`

A reading and what speaks for it.

| Field | Type | What it is |
| --- | --- | --- |
| `value` | number |  |
| `source_id` | string | The source it comes from. |
| `observed_epoch` | integer | When it was measured or, for a model, valid. |
| `max_age_s` | integer | How old it may be. |
| `measured` | boolean | Measured, not from a model. |
| `selection_reason` | string | Why this source was chosen, as text. |

### `FlowReadout`

The water that flows, and which meter says so.

| Field | Type | What it is |
| --- | --- | --- |
| `rate_gpm` | number or null |  |
| `rate_source_id` | string or null | The meter or source that measures it. |
| `total_gal_today` | number or null |  |
| `total_source_id` | string or null | The one that counts the day. |

### `WateringWeather`

The weather as the watering sees it.

| Field | Type | What it is |
| --- | --- | --- |
| `rain_today_tempest_in` | number | Rain since midnight, from the station. |
| `rain_today_om_in` | number or null | The rain of today as the forecast has it. |
| `station_source_label` | string | The station, by name. |
| `forecast_source_label` | string | The source of the forecast, by name. |
| `rain_intensity_in_hr` | number or null | How hard it rains. |
| `rain_type` | string | What falls. One of `none`, `rain`, `hail`, `unknown`. |
| `rain_is_live` | boolean | The two before this come from a source that reports what falls now. |
| `rain_nature` | [`RainNature`](#rainnature) | How that source knows. |
| `rain_tomorrow_in` | number or null | The rain expected tomorrow. |
| `rain_3day_in` | number or null | The rain expected in the 3 days after today. |
| `eto_today_mm` | number or null | The water a reference lawn loses today (ET0). |
| `eto_tomorrow_mm` | number | The same for tomorrow. |
| `eto_3day_avg_mm` | number | The average of 3 days. |
| `temp_max_today_f` | number or null | The highest temperature of today. |
| `temp_min_today_f` | number or null | The lowest temperature of today. |
| `wind_max_today_mph` | number or null | The strongest wind of today. |
| `wind_gust_today_mph` | number | The strongest gust of today. |
| `humidity_mean_today_pct` | number or null | The average humidity of today. |
| `rain_3day_weighted_in` | number or null | The rain of the next 3 days, each day times its chance. |
| `rain_7day_weighted_in` | number or null | The rain of the next 7 days, each day times its chance. |
| `rain_next_4h_in` | number or null | The rain expected in the next 4 hours. |
| `rain_tomorrow_prob_pct` | integer or null | The highest chance of rain tomorrow. |
| `temp_min_24h_f` | number or null | The lowest temperature of the next 24 hours. |
| `temp_max_3day_f` | number or null | The highest temperature of today and the next 2 days. |
| `humidity_now_pct` | number or null | Relative humidity. |
| `heat_index_now_f` | number or null | What the heat feels like. |
| `heat_index_max_3day_f` | number or null | The highest it will feel like in the next 3 days. |
| `heat_multiplier` | number | Always 1. |
| `days_since_significant_rain` | integer | Days since at least 0.05 in of rain fell. |
| `eto_spent_today_mm` | number | The part of `eto_today_mm` that is already lost. |
| `vpd_now_kpa` | number | How strongly the air dries plants now. |
| `vpd_max_today_kpa` | number | The most it will today. |
| `soil_temp_6cm_now_f` | number | The model's soil temperature 6 cm deep. |
| `soil_moisture_3_9_now_vwc` | number | The model's soil moisture 3 to 9 cm deep, as a share of the volume. |
| `soil_moisture_3_9_in48h_vwc` | number | The same in 48 hours. |

### `RainNature`

Whether rain was measured by a gauge or by radar, or comes from a model.

String. One of `measured`, `radar_qpe`, `model`.

### `HaAdoptedHelper`

A helper of Home Assistant and what became of its value.

| Field | Type | What it is |
| --- | --- | --- |
| `entity` | string | The entity id. |
| `outcome` | string | `adopted` when LocalSky has the value now, or why it does not. |
| `target` | string | The setting that has the value now. |
| `adopted_value` | string or null | The value that was taken over, as text. |
| `previous_value` | string or null | What LocalSky had before. |
| `epoch` | integer | When it happened. |
| `observed_value` | string or null | What the helper held, where that is something else. Not always there. |

### `NextRunState`

Why the time of the next run is what it is.

| Value | What it means |
| --- | --- |
| `no_water_planned` | No zone needs water in the days of the forecast. |
| `at` | A time is set. |
| `no_legal_day` | The watering rules allow no day. |
| `no_sunrise` | The sun does not rise in these days. |
| `no_location` | There is no location, so no sunrise to plan by. |

### `DayVerdict`

One day: water or skip.

| Field | Type | What it is |
| --- | --- | --- |
| `day_offset` | integer | 0 is today. |
| `time_epoch` | integer | Midnight of that day. |
| `weather_code` | integer | The kind of weather as a WMO code. |
| `temp_max_f` | number or null | The highest temperature; null when the forecast has none. |
| `temp_min_f` | number or null | The lowest temperature. |
| `precip_in` | number or null | The rain expected. |
| `rain_evidence_incomplete` | boolean | The forecast does not say enough about the rain. |
| `precip_probability_max` | integer or null | The highest chance of rain. |
| `verdict` | string | What would be decided. One of `skip`, `run`, `run_extended`. |
| `reason` | string | Why, as a sentence; empty for a plain run. |
| `reason_code` | string | The stable name of the rule that decides. |
| `mixed_hold` | boolean | Only the zones with a weekly plan skip; those that follow the soil water. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |

### `SilentController`

A controller that did not answer the last refresh.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The controller's id in the configuration. |
| `since_epoch` | integer | The first time it did not answer. |

### `SkipCheck`

The decision for the yard and every number it used. The zones' soil readings stand beside the other fields, two for each zone: `{zone}_soil` and its limit.

| Field | Type | What it is |
| --- | --- | --- |
| `temp_now_f` | number | Air temperature. |
| `wind_now_mph` | number |  |
| `rain_today_in` | number | Rain since midnight. |
| `rain_today_forecast_in` | number or null | The rain of today as the forecast has it. |
| `rain_intensity_now_in_hr` | number or null |  |
| `humidity_now_pct` | number |  |
| `forecast_in` | number or null | The rain expected tomorrow. |
| `rain_tomorrow_prob_pct` | integer or null | The highest chance of rain tomorrow. |
| `rain_3day_weighted_in` | number or null | The rain of the next 3 days, each day times its chance. |
| `rain_7day_weighted_in` | number or null | The rain of the next 7 days, each day times its chance. |
| `rain_next_4h_in` | number or null | The rain expected in the next 4 hours. |
| `rain_observed_recent_in` | number | The rain that fell today and in the days before (`rain_observed_window_days`). |
| `wind_max_today_mph` | number | The strongest wind expected today. |
| `wind_window_max_mph` | number or null | The strongest wind expected while the watering runs. |
| `run_window` | [`WindowKind`](#windowkind) | Whether today's watering is planned before or after sunrise. |
| `window_min_temp_f` | number or null | The lowest temperature expected while it runs. |
| `temp_min_24h_f` | number | The lowest temperature of the next 24 hours. |
| `temp_min_24h_valid` | boolean | False when that is not known. |
| `temp_max_3day_f` | number | The highest temperature of today and the next 2 days. |
| `days_since_significant_rain` | integer | Days since at least 0.05 in of rain fell. |
| `heat_index_now_f` | number | What the heat feels like. |
| `heat_index_max_3day_f` | number | The highest it will feel like in the next 3 days. |
| `max_wind_mph` | number | The setting: skip above this wind. |
| `min_temp_f` | number | The setting: skip below this temperature. |
| `rain_skip_in` | number | The setting: skip from this much rain. |
| `already_wet_in` | number | The setting: from this much rain the yard counts as wet. |
| `rain_next_4h_skip_in` | number | The setting: skip when this much rain comes within 4 hours. |
| `rain_3day_skip_in` | number | Skip when this much rain comes within 3 days, each day times its chance. |
| `wind_forecast_slack_mph` | number | The setting: how far above the limit the forecast wind may be. |
| `rain_observed_window_days` | integer | The setting: how many days back rain counts. |
| `soil_probe_configured` | object from name to boolean | Which zones have a soil probe. |
| `soil_probe_holds` | object from name to string | Zones whose probe looks wrong, and what holds them. |
| `planning_forecast_unavailable` | list of string | Zones that wait because the rain of the next 24 hours is not known. |
| `soil_temp_yard_min_f` | number or null | The coldest soil of all probes. |
| `soil_temp_yard_max_f` | number or null | The warmest soil of all probes. |
| `frost_skip_soil_f` | number | The setting: skip below this soil temperature. |
| `is_paused` | boolean | The watering is paused. |
| `is_dry_run` | boolean | LocalSky only logs what it would water. |
| `script_hold` | [`ScriptHold`](#scripthold) or null | The first script of your own that holds the watering back. |
| `will_skip` | boolean | The next watering will not run. |
| `verdict` | string | What was decided. One of `skip`, `run`, `run_extended`. |
| `reason` | string | Why, as a sentence. |
| `reason_code` | string | The stable name of the rule that decided; `run` when none did. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |

### `WindowKind`

Which part of the morning.

| Value | What it means |
| --- | --- |
| `pre_dawn` | It ends 15 minutes before sunrise. |
| `post_sunrise` | After sunrise, because the hours before it are too cold. |

### `ScriptHold`

A script of your own that holds the watering back.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string |  |
| `name` | string |  |
| `reason` | string | Why, as the script says it. |

### `SoilForecast`

How the soil moisture of a zone will develop, in percent.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string | The slug of the zone. |
| `zone_name` | string | Its name. |
| `current_pct` | number or null | The reading of the probe. |
| `target_min_pct` | number | Below this it is too dry. |
| `target_max_pct` | number | Above this it is too wet. |
| `predicted_pct` | list of number | One value for each day, today first. |
| `min_predicted_pct` | number | The lowest of them. |
| `max_predicted_pct` | number | The highest of them. |
| `days_below_target` | integer | How many days are too dry. |
| `days_above_max` | integer | How many days are too wet. |
| `status` | string | The same in one word. One of `dry`, `ok`, `wet`, `no_data`. |

### `PlannedWindow`

When the watering of a day runs.

| Field | Type | What it is |
| --- | --- | --- |
| `day` | string | The date. |
| `start` | integer | When it starts, in Unix seconds. |
| `finish` | integer | When it ends, in Unix seconds. |
| `kind` | [`WindowKind`](#windowkind) |  |
| `min_temp_f` | number or null | The lowest temperature expected in that time. |

### `Units`

Household display-unit system.

String. One of `imperial`, `metric`.

### `WaterBudget`

The water of one zone over a week.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string |  |
| `zone_name` | string |  |
| `mode_active` | boolean | Always true. Kept for old clients. |
| `weekly_budget_in` | number | How much water it should get in a week. |
| `sessions_per_week` | integer | In how many runs. |
| `expected_rain_mm` | number or null | The rain of the next 7 days that counts. |
| `needed_mm` | number | What is still missing this week. |
| `mm_per_session` | number | How much one run should give. |
| `seconds_per_session` | integer | How long such a run is. |
| `session_capped` | boolean | It is longer than a run may be. |
| `last_run_epoch` | integer | When the zone last ran; 0 when it has not lately. |
| `today_seconds` | integer | How long it should run today. |
| `today_reason` | string | Why, as a sentence. |
| `observed_rain_mm` | number | The rain of the last 7 days. |
| `observed_rain_source` | string | Where that comes from. One of `gauge`, `radar`, `model_archive`, `none`. |
| `observed_rain_credited_mm` | number | The part of it that counts. |
| `rain_credit_cap_mm` | number | No day counts for more rain than this. |
| `rain_cap_inferred` | boolean | LocalSky worked that limit out from the soil. |
| `applied_mm` | number | The water given in the last 7 days. |
| `forecast_credit_mm` | number | The rain expected before the next run that counts. |
| `forecast_credit_source` | string | Whether there is such rain, or it is not known. One of `bias_forecast`, `unavailable`, `none`. |
| `bias_multiplier` | number | What the forecast rain was multiplied with. See `/forecast/bias`. |
| `bias_sample_count` | integer | How many days that rests on. |
| `remaining_sessions` | integer | How many runs are still to come this week. |
| `target_inferred` | boolean | LocalSky worked the target out; nobody set it. |
| `scheduling_model` | string | How the zone plans. One of `weekly`, `soil`. |
| `soil_depletion_mm` | number or null | Water missing in the soil; null while it is not known well enough. |
| `soil_taw_mm` | number or null | The water the soil can hold for the plants. |
| `soil_raw_mm` | number or null | From this much missing the zone waters. |
| `soil_due` | boolean | That much is missing now. |
| `soil_planned_seconds` | integer | How long a run that follows the soil would be. |
| `soil_deferred_reason` | string or null | Why it does not run although it is due. |
| `dormant` | boolean | The soil is too cold for the plants to grow. |
| `soil_deferred_kind` | [`SoilDeferKind`](#soildeferkind) or null | The same reason as a name. |
| `soil_ceiling_binding` | boolean | The weekly target made the run shorter. |
| `soil_deferred_reason_text` | [`Text`](#text) | `soil_deferred_reason` with its values in it, for the reader's units. Not always there. |
| `soil_depletion_range_mm` | (number, number) or null | The least and the most it can be until then. Not always there. |
| `soil_evidence_days` | integer | On how many days the calculation knows something. Absent when it is 0. Not always there. |
| `soil_fallback_days` | integer | On how many days it had to assume the usual loss. Absent when it is 0. Not always there. |
| `soil_hold_is_forecast_rain` | boolean | Without the expected rain the zone would water. Absent when it is false. Not always there. |
| `today_reason_text` | [`Text`](#text) | `today_reason` with its values in it, for the reader's units. Not always there. |

### `SoilDeferKind`

Why a zone that is due does not run.

| Value | What it means |
| --- | --- |
| `forecast_rain` | Rain is expected to do it. |
| `forecast_unavailable` | The rain of the next 24 hours is not known. |
| `window` | The morning is too short for it. |
| `dormant` | The soil is too cold for the plants to grow. |

### `WaterPlanDay`

A day of the plan. It is calculated from the forecast and nothing in it has happened.

| Field | Type | What it is |
| --- | --- | --- |
| `date_local` | string | The date. |
| `day_offset` | integer | 0 is today. |
| `time_epoch` | integer | Midnight of that day. |
| `start_epoch` | integer or null | When the watering would start; null without one. |
| `finish_epoch` | integer or null | When it would end. |
| `forecast_rain_mm` | number or null | The rain of the forecast. |
| `expected_rain_mm` | number or null | The part of it that counts. |
| `rain_probability_pct` | integer or null | The chance of rain. |
| `evidence_complete` | boolean | The forecast has everything the plan needs. |
| `zones` | list of [`WaterPlanZone`](#waterplanzone) | What each zone would do. |

### `WaterPlanZone`

A zone on that day.

| Field | Type | What it is |
| --- | --- | --- |
| `zone` | string | The slug of the zone. |
| `name` | string | Its name. |
| `planned_seconds` | integer | How long it would run; 0 for not at all. |
| `reason` | string | Why, as a sentence. |
| `reason_code` | string | The stable name of that reason. |
| `water_need` | string | How much water it needs, as a sentence. |
| `depletion_mm` | number or null | Water missing in the soil. |
| `depletion_range_mm` | (number, number) or null | The least and the most it can be, where that is not known exactly. |
| `trigger_mm` | number or null | From this much missing the zone waters. |
| `capacity_mm` | number or null | The most the soil can lack. |
| `demand_mm` | number | What the plants use that day. |
| `demand_source` | string | Where that number comes from. |
| `model` | string | How the zone plans: `weekly` or `soil`. |
| `session_capped` | boolean | It would run longer if it were allowed to. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |
| `water_need_text` | [`Text`](#text) | `water_need` with its values in it, for the reader's units. Not always there. |

### `ZoneVerdict`

The decision for one zone.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string |  |
| `zone_name` | string |  |
| `verdict` | string | What was decided. One of `skip`, `run`, `run_extended`. |
| `reason` | string | Why, as a sentence. |
| `source` | string | What decided: the whole yard (`global`), the soil or a rule for the zone. |
| `multiplier` | number | How much longer (above 1) or shorter your own rules make the run. |
| `reason_code` | string | The stable name of the rule that decided. |
| `value` | number or null | The soil moisture the decision saw, in percent. |
| `threshold` | number or null | The limit it was held against. |
| `reason_text` | [`Text`](#text) | `reason` with its values in it, for the reader's units. Not always there. |

### `Zone`

One zone.

| Field | Type | What it is |
| --- | --- | --- |
| `name` | string | The name people read. |
| `slug` | string | The name in the configuration and in addresses. It never changes. |
| `override_mode` | string | What somebody decided for this zone. One of `auto`, `skip`, `run`. |
| `hex` | string | Always empty. Kept for old clients. |
| `running` | boolean | The controller says the zone runs. Read `running_known` first. |
| `running_known` | boolean | The controller can say whether it runs. |
| `running_observed_epoch` | integer or null | When the controller said so. |
| `ledger_running` | boolean | LocalSky switched the zone on and has not switched it off. |
| `controller_id` | string or null | The controller of the zone. |
| `throughput_mm_hr` | number or null | How much water the sprinklers give. |
| `today_run_minutes` | number or null | Always null for now. |
| `bucket_mm` | number or null | Water missing in the soil. |
| `planned_run_seconds` | integer | How long the zone runs next time. |
| `last_run_epoch` | integer | When it last ran; 0 when it has not lately. |
| `math` | [`ZoneMath`](#zonemath) or null | The numbers behind that duration. |
| `photo_url` | string or null | The picture of the zone. |
| `verdict` | [`ZoneVerdict`](#zoneverdict) or null | The decision for this zone. |
| `soil_temp_f` | number or null | Soil temperature from the zone's probe. |
| `soil_ec` | number or null | How salty the soil is, in uS/cm, from the zone's probe. |
| `soil_battery_pct` | number or null | The battery of the probe. |
| `soil_suspect` | string or null | Why the reading of the probe looks wrong; null when it does not. |
| `smart_suppressed` | [`SmartSuppression`](#smartsuppression) or null | The schedules that water this zone in place of LocalSky's own plan. |
| `valve_unread` | [`ValveUnread`](#valveunread) or null | Set when `running_known` is false and will stay so: the controller does not say what this zone's valve does. Not always there. |

### `ZoneMath`

The numbers behind the duration of a run.

| Field | Type | What it is |
| --- | --- | --- |
| `bucket_mm` | number or null | Water missing in the soil. |
| `kc` | number | How much water the plants need compared with a reference lawn. |
| `throughput_mm_hr` | number | How much water the sprinklers give. |
| `heat_mult` | number | Always 1. |
| `capture_eff` | number | The share of the water that reaches the roots, 0 to 1. |
| `raw_seconds` | integer | An older way to calculate it, for comparison. |
| `max_duration_seconds` | integer | The longest run that is allowed. |
| `scheduled_seconds` | integer | How long it will run. |
| `cap_binding` | boolean | It would run longer if it were allowed to. |

### `SmartSuppression`

Schedules of your own that stand in for LocalSky's plan.

| Field | Type | What it is |
| --- | --- | --- |
| `weekdays` | list of integer | On these days, 0 for Sunday. |
| `schedules` | list of string | Their names. |
| `active_today` | boolean | One of them does so today. |

### `ValveUnread`

Why nobody can say whether a zone's valve is open or closed.

| Value | What it means |
| --- | --- |
| `not_reported` | The controller does not report the zone's state. |
| `unreadable_topic` | The zone has a state topic, and it said nothing LocalSky can read, not even when the zone watered. |

### `SoilInvite`

Whether to offer watering by soil moisture, and what to say about it.

| Field | Type | What it is |
| --- | --- | --- |
| `eligible` | boolean | False when there is nothing to offer; then the other fields are absent. |
| `deficit_zones` | integer or null | Those that lack water now. Not always there. |
| `differs_today` | integer or null | Those where the two plans differ today. Not always there. |
| `shadow_zones` | integer or null | Zones the soil plan could already water. Not always there. |
| `state` | string or null | `open`, `snoozed` or `dismissed`. Not always there. |
| `until_epoch` | integer or null | When a snoozed offer comes back. Not always there. |

### `SoilInviteDismissal`

How long to hide the offer.

| Field | Type | What it is |
| --- | --- | --- |
| `kind` | string | `snooze` for 30 days, or for good. One of `snooze`, `permanent`. |

### `SoilInviteState`

Where the offer stands now.

| Field | Type | What it is |
| --- | --- | --- |
| `state` | string |  |
| `until_epoch` | integer or null |  |

### `TuningReport`

What the last weeks say about the settings of each zone.

| Field | Type | What it is |
| --- | --- | --- |
| `generated_epoch` | integer | When it was made. |
| `window_days` | integer | How many days it looks at. |
| `zones` | list of [`ZoneTuning`](#zonetuning) |  |
| `scorecard` | [`TuningScorecard`](#tuningscorecard) |  |

### `TuningScorecard`

How often it rained after a day was skipped for rain.

| Field | Type | What it is |
| --- | --- | --- |
| `window_days` | integer | How many days it looks at. |
| `scored_days` | integer or null | The skipped days that can be judged; null while they are too few. |
| `confirmed_days` | integer or null | On how many of them it rained. |
| `min_scored_days` | integer | How many days it takes. |
| `line` | string | The same as a sentence. |
| `reactive_days` | integer or null | Days that were skipped for rain that had already fallen. |
| `reactive_line` | string | The same as a sentence. |

### `ZoneTuning`

One zone.

| Field | Type | What it is |
| --- | --- | --- |
| `slug` | string |  |
| `display_name` | string |  |
| `status` | string | Whether there is something to change. One of `recommendation`, `ok`, `insufficient_data`. |
| `lines` | list of string | What was seen, as sentences. |
| `recommendation` | [`TuningRecommendation`](#tuningrecommendation) or null | The one change that would help most; null when there is none. |
| `dismissed` | boolean | Somebody dismissed a suggestion for this zone. |
| `dismissed_fields` | list of string | The settings it was about. |
| `lines_text` | list of [`Text`](#text) | `lines` with their values in them, one entry for each line, for the reader's units. Not always there. |

### `TuningRecommendation`

A change of one setting.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | Names this suggestion with this value. |
| `field` | string | The setting of the zone. |
| `current_value` | any value | Its value now; null when it is not set. |
| `suggested_value` | any value | The value that would suit better; null to clear it. |
| `companion_fields` | list of [`TuningCompanionField`](#tuningcompanionfield) | Settings that change with it. |
| `headline` | string | The suggestion as a sentence. |
| `evidence` | list of string | What it rests on, as sentences. |
| `confidence` | string | How sure it is. One of `low`, `medium`, `high`. |
| `evidence_text` | list of [`Text`](#text) | `evidence` with their values in them, one entry for each line, for the reader's units. Not always there. |
| `headline_text` | [`Text`](#text) | `headline` with its values in it, for the reader's units. Not always there. |

### `TuningCompanionField`

| Field | Type | What it is |
| --- | --- | --- |
| `field` | string |  |
| `value` | any value |  |

### `TuningDismissal`

Which suggestion to hide.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string |  |
| `field` | string | The setting the suggestion is about. |
| `kind` | string | `snooze` hides this suggestion for 30 days, `permanent` every suggestion for this setting. One of `snooze`, `permanent`. |
| `recommendation_id` | string or null | The `id` of the suggestion; needed for `snooze`. Can be left out. |

### `TuningDismissed`

| Field | Type | What it is |
| --- | --- | --- |
| `dismissed` | boolean |  |
| `kind` | string |  |
| `until_epoch` | integer or null | When a snoozed suggestion comes back; null when it does not. |

### `TuningReminder`

Allow suggestions for this setting again.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string |  |
| `field` | string |  |

### `TuningReminded`

| Field | Type | What it is |
| --- | --- | --- |
| `removed` | integer | How many dismissals were taken back. |
