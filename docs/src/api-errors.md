# Errors and diagnostics

Keep the HTTP status, response body, and **X-LocalSky-Request-Id** when an API request fails. API 2.4.0 also adds request context in `request: {id, method, route}`.

A status describes the request outcome. The diagnostic code and evidence narrow down the failed operation.

## Interpret the response

| Result | What to do |
|---|---|
| 401 from LocalSky | Check the LocalSky token or session |
| 403 | Check access policy and browser origin |
| 400 or 422 | Correct the request or configuration using the returned details |
| 429 | Respect throttling and any supplied retry guidance |
| 5xx | Preserve the diagnostic and check the named component |
| Network timeout | Determine whether the operation was accepted before retrying a write |

Controller authentication failures can use 424 with `controller_auth_failed`. This distinguishes a downstream credential problem from LocalSky rejecting its own API token.

A 200 response can still contain null readings or an incomplete forecast window. Validate the data as well as the status.

## Diagnostic records

Where available, `diagnostic` contains `at_epoch` and `failure`. A failure includes:

- stable `code`
- `operation`, `message`, and `next_step`
- evidence such as HTTP status, response format, entity ID, OS/SQLite code, field, or timeout
- nested `causes` for separate failed attempts

Absent evidence is omitted. Cause lists are bounded; `omitted_causes` reports truncation.

The diagnostic deliberately excludes credentials and raw upstream response bodies. An upstream HTTP 500 does not reveal a server exception unless that server supplies usable evidence elsewhere.

## Source failures

Authenticated health responses can include `sources[].error`. A successful poll clears the current source error, but does not refresh an old measurement's observation time.

For a Home Assistant source, a bulk `/api/states` HTTP 500 triggers bounded individual reads of mapped entities. Recovery can restore readings while the bulk endpoint continues failing. Check the HA or proxy log at the same timestamp to identify the underlying exception.

## Health and support bundle

- **GET /api/v1/health:** liveness, with full detail for privileged callers.
- **GET /api/v1/health?strict=1:** 503 when health is not OK.
- **GET /api/v1/diagnostics:** privileged diagnostic bundle. `HEAD` answers `204` when the caller may read it, and collects nothing.
- **GET /api/v1/diagnostics/summary:** privileged settings summary for a public issue, as `{ lines: [{ label, value }], text }`. Values are versions, yes or no, counts and LocalSky's own identifiers; nothing typed by the owner and no coordinates. Labels can change between versions.
- **GET /metrics:** operational Prometheus metrics. Anybody may read them; [the background tasks by name](#scrape-with-a-token) need a token where sign-in is required.

Review a support bundle before sharing it. Configuration secrets are scrubbed, but location, names, and operational history can still be personal.

### Background tasks

LocalSky does its work in background tasks: one watches the valves, one records readings, one fetches the forecast. A task that fails starts again by itself, after a wait that grows from 2 seconds to 5 minutes. A task that passes on readings or alerts never waits longer than 10 seconds. Full health detail lists them under `tasks[]`:

| Field | Meaning |
|---|---|
| `name` | The task, such as `valve_reaper` or `sensor_recorder`. A weather source is `source:` and its id. |
| `label` | The task in plain words, as the Settings overview names it. |
| `status` | `ok`; `stale` when it has given no sign of life for longer than `stale_after_s`; `restarting` when it failed and has not run for two minutes since. |
| `running` | `false` while it waits to start again. |
| `heartbeat_age_s` | Seconds since its last sign of life. |
| `stale_after_s` | The limit for this task. A task that works once a day has a longer one. |
| `restarts` | How often it was started again since LocalSky started. |

A task that is `stale` or `restarting` makes the overall status `degraded`. A weather source does so only through its own entry in `sources[]`, which also says how long it has been quiet. While a task has trouble, <kbd>Settings</kbd> names it under **Background jobs**, beside the list of sections on a wide screen, and says what to do.

`valve_reaper` closes a valve that is still open past its time. When it is `stale`, LocalSky also sends an **Urgent equipment alert**.

`/metrics` has the same for each task: `localsky_task_heartbeat_age_seconds{task="..."}` and `localsky_task_restarts_total{task="..."}`.

### Scrape with a token

Where sign-in is required, `/metrics` names the tasks only to a caller who is signed in, sends an API token or comes from a trusted network. Without one of these it has `localsky_tasks{status="ok"}`, the same for `restarting` and `stale`, and one `localsky_task_restarts_total` for all tasks together. Every other metric is the same for both.

[Create a token](authentication.md#create-a-token-for-an-integration) for Prometheus and give it to the job:

```yaml
scrape_configs:
  - job_name: localsky
    authorization:
      credentials: lsk_your_token
    static_configs:
      - targets: ["YOUR_SERVER:8090"]
```

[Error code catalog](source-errors.md) · [Fields of an error](api-routes-server.md#error) · [Troubleshooting](troubleshooting.md) · [API reference](api.md)
