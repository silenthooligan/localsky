# Irrigation and history

Use snapshots for current state and projections. Use history for recorded outcomes. All routes below are under `/api/v1/irrigation`. Their parameters and fields are under [Watering routes](api-routes-watering.md); this page says how to read them.

## Current state

**GET /snapshot** returns the [irrigation snapshot](api-routes-watering.md#irrigationsnapshot). **GET /stream** sends the same shape as snapshot events.

Start with `zones` for the state of each zone, `zone_verdicts` and `decision_trace` for what was decided and why, `water_budgets` for the soil model, and `water_plan` for the days ahead. `restart_required` means that a saved change holds all watering until it is in use. `restart_reasons` names every saved change that waits for a restart, also one that holds no watering. `changes_waiting` is there while LocalSky puts a changed controller or zone to use by itself, and says what it waits for. `refresh_failed` with a `last_refresh_epoch` of 0 means that no refresh has ever completed.

A zone's `running` value must be read with `running_known`. `ledger_running` records LocalSky's outstanding run tracking; it is not a substitute for controller confirmation. `valve_unread` says why `running_known` is false and will stay so: `not_reported` when the controller does not report the zone, `unreadable_topic` when the zone watered and nothing LocalSky can read came in on its MQTT state topic. It is absent otherwise, also while the state is only not known yet. Nullable flow and soil fields remain unknown when unavailable.

## One-time Quick Run

**GET /quick-run** returns availability, configured zones with `max_seconds`,
and the latest run's status. **POST /quick-run** starts a sequential manual run:

```json
{"request_id":"unique-client-request-id","zones":[{"zone":"front_yard","seconds":300},{"zone":"back_yard","seconds":600}]}
```

Reuse the request ID only to retry the same request after a lost response.
An existing ID returns its saved run, including after restart; a different
selection with that ID is rejected. Every zone is validated before starting.
Requests allow 1 to 128 distinct configured zones, up to six hours total, subject
to per-zone limits and controller duration precision. A running session rejects
other run commands. Weather skips and rain delays do not block this explicit
manual action; daily watering caps and restart requirements still apply.

**POST /quick-run/stop** with `{"id":"run-session-id"}` cancels remaining zones
and asks the server to stop the current zone. Poll status until `stopped` or
`failed`; accepting the stop request does not prove the controller stopped.
Controllers with device-wide stop support stop their whole device.
When `stop_unconfirmed` is true, another stop request retries **all-controller
Stop** and only clears the flag once every controller acknowledges it.

Phases are `starting`, `running`, `finishing`, `stopping`, `finished`, `stopped`,
`failed`, and `interrupted`. The first four are active. Restarted queues are
`interrupted` and never resume automatically. Status and requested durations
describe commands, not measured water. Existing controller observations supply
History. Both POST routes require the same authorization and Origin checks as
`/action`; the public demo denies them.

## Future plan

`water_plan` is omitted when no plan rows are available. Treat that as an unavailable projection, not a promise of no watering.

The fields of a day and of its zones are under [`WaterPlanDay`](api-routes-watering.md#waterplanday).

`next_run_state` can be `at`, `no_water_planned`, `no_legal_day`, `no_sunrise`, or `no_location`. Check the state before interpreting `next_run_epoch`. A zero epoch is not a scheduled run.

These are projections. They do not prove that a valve was commanded or that water was delivered.

## Runs and daily outcomes

**GET /history?days=30**

Returns `from_epoch`, `to_epoch`, `runs`, and `daily`. The default range is 30 days. `days=0` requests all retained records; positive ranges are bounded to 36,500 days. With `before`, a UTC epoch second, records from that second on are left out and `to_epoch` is no later than it.

The fields of a run are under [`RunRecord`](api-routes-watering.md#runrecord).

`source` says where a record came from. `controller_history` is a run LocalSky did not see and read afterwards from the controller's own record; `note` names the controller and why.

Use session IDs to group related records. For applied-water totals, use the union of valve-open intervals per zone; overlapping command and observer records can otherwise count the same water twice. Dry-run rows are not delivered water.

`daily` has [one entry for each morning](api-routes-watering.md#dailydecision) with the planned seconds and the reason for each zone. An entry has a `note` when that morning's watering did not run through: it went on after a restart, or it was ended early, with the reason.

Daily planning evidence and actual run records have different meanings. A generic historical decision does not prove that a scheduled valve dispatch was skipped.

**GET /decisions?days=30** returns verdict transitions. Its range clamps to 1 to 365 days. A transition is not the daily watering journal.

## Export and review

| Endpoint | Result |
|---|---|
| `GET /export?days=365&format=csv` | Downloadable run/skip export; JSON also supported. `days` is 1 to 3650, 365 when left out |
| `GET /accuracy?days=30` | Completed-day forecast/observed comparison |
| `GET /tuning?days=14` | Zone tuning suggestions and evidence |
| `GET /explanation` | Optional AI explanation of the decision |
| `GET /anomalies` | Optional advisory checks |

Export ranges clamp to 1 to 3,650 days. Accuracy uses 1 to 365 days and does not score incomplete current days. Tuning uses 7 to 30 days.

History-dependent routes require persistent storage. An unavailable or failed history read must not be treated as an empty successful report.

## Send a command

**POST /action** accepts JSON selected by `kind`.

The kinds and the fields of each are under [`WateringAction`](api-routes-watering.md#wateringaction). An `epoch` of 0 in `set_pause_until` ends the pause.

Use the LocalSky zone slug, not a guessed controller name. For example:

```json
{"kind": "stop", "zone": "front_lawn"}
```

Explicit run durations have a defensive ceiling of 7,200 seconds and remain subject to the applicable dispatch policy. A Force choice does not bypass every protection. See [rules and thresholds](skip-rules.md).

Threshold writes accept `max_wind_mph` (0 to 50), `min_temp_f` (20 to 70), and `rain_skip_in` (0 to 10). Controls are stored in LocalSky; retired HA helpers are not the control store.

Successful dispatch responses include `ok`, the dispatch target, and, where available, `confirm_within_s`. Check subsequent reported state. If a request times out, inspect state before retrying a run.

## Notification Stop

`POST /notification-stop` accepts the `zone` and `run_id` included in a watering
notification. Normal authentication and Origin checks apply; the run ID is not
an access token. The server rejects expired or replaced runs with `409` and does
not change current watering. A valid Stop also cancels the remaining queue.

A `200` response with `ok: true` means the controller accepted Stop. `scope`
reports `zone` or `device`; controllers without individual zone stops stop the
whole device. `502` means Stop was not confirmed and can be retried from the app.

## Command failures

| Code | Meaning |
|---|---|
| `zone_unknown` | Zone binding cannot be resolved |
| `controller_auth_failed` | Controller credential rejected; distinct from LocalSky API authentication |
| `controller_rate_limited` | Controller or vendor throttled the request |
| `controller_unsupported` | Operation unsupported |
| `controller_unreachable` | Controller connection or upstream operation failed |

Preserve the response status, code, diagnostic, and request ID. Additional policy failures can prevent a run. Do not translate every refusal into a retry.

**POST /simulate** evaluates a what-if scenario without dispatch. Tuning dismissals use **POST /tuning/dismiss** and **POST /tuning/undismiss**. The retired shadow routes report disabled; `run_sequence_now` is no longer an accepted action.

[Error handling](api-errors.md) · [Live streams](api-streams.md) · [History guide](history.md)
