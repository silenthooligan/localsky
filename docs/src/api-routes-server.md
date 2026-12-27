# Server routes

Which server this is, how it is doing, and what a report of a problem needs.

Every address starts with `/api/v1`. [All routes](api-routes.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /diagnostics`](#get-diagnostics) | Everything a report of a problem needs | Signed in or at home |
| [`GET /diagnostics/summary`](#get-diagnosticssummary) | A short summary for a public issue | Signed in or at home |
| [`GET /health`](#get-health) | How the server is doing | Everybody |
| [`GET /info`](#get-info) | Which server this is and which API it speaks | Everybody |
| [`GET /openapi.json`](#get-openapijson) | This description | Signed in |
| [`GET /updates`](#get-updates) | Whether a newer version is out | Signed in |

## `GET /diagnostics`

Everything a report of a problem needs. Health, version, settings, the last decision and the newest lines of the log. Passwords, keys and tokens are taken out. Your location and the names you gave are not, so read it before you share it. `HEAD` answers 204 when the caller may have it and collects nothing. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | The bundle. [`Diagnostics`](#diagnostics). |

## `GET /diagnostics/summary`

A short summary for a public issue. Versions, counts, yes or no, and LocalSky's own names for things. Nothing you typed and no location. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | The summary. [`Summary`](#summary). |

## `GET /health`

How the server is doing. How long the server has run, and the state of each source and controller. A caller who has not signed in where that is required gets the status and the version, and none of the lists. A status of 200 does not say that the sources are well: read `status`, or ask with `strict=1`. Answers without signing in.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `strict` | integer | no | With 1, the status code is 503 unless `status` is `ok`. |

| Status | What it says |
| --- | --- |
| `200` | The state of the server. [`HealthResponse`](#healthresponse). |
| `503` | Only with `strict=1`: the same answer, and its `status` is not `ok`. [`HealthRefusal`](#healthrefusal). |

## `GET /info`

Which server this is and which API it speaks. Read this first: `service` tells that LocalSky answered, `api_version` what its answers look like, and `auth_required` whether the other addresses need a token. Answers without signing in.

| Status | What it says |
| --- | --- |
| `200` | This server. [`Info`](#info). |

## `GET /openapi.json`

This description. The description of the version that is running, in the OpenAPI 3.1 format.

| Status | What it says |
| --- | --- |
| `200` | The description. [`OpenApi`](#openapi). |

## `GET /updates`

Whether a newer version is out. What the daily check found. LocalSky asks only when the check for updates is on, and this address never asks by itself.

| Status | What it says |
| --- | --- |
| `200` | The result of the last check. [`UpdateStatus`](#updatestatus). |

## Fields

The types the routes above take and answer with.

### `Diagnostics`

| Field | Type | What it is |
| --- | --- | --- |
| `generated_at_epoch` | integer |  |
| `info` | [`Info`](#info) |  |
| `health` | [`HealthResponse`](#healthresponse) |  |
| `config` | any value | The settings without their secrets; when they cannot be read, `load_error` says why and `document` is the file as far as it reads. |
| `extra_ca_certs` | [`ExtraCaCerts`](#extracacerts) or null | Your own certificate authorities; null when none are set. |
| `decision_trace` | [`DecisionTrace`](api-routes-watering.md#decisiontrace) or null | How the last watering decision came about; null before the first. |
| `logs` | list of string | The newest lines of the log, oldest first. |

### `ExtraCaCerts`

| Field | Type | What it is |
| --- | --- | --- |
| `path` | string |  |
| `certificates` | integer | How many certificates the file holds. |
| `failure` | [`Failure`](#failure) or null | Why the file cannot be used; null when it can. |

### `Failure`

What failed, in words that hold no secrets. A field that does not apply is absent.

| Field | Type | What it is |
| --- | --- | --- |
| `code` | [`FailureCode`](#failurecode) | A stable name for this kind of failure. |
| `operation` | string | What LocalSky was doing. |
| `message` | string | What happened. |
| `next_step` | string | What to look at next. |
| `byte_offset` | integer or null | Where in the answer it was found. Not always there. |
| `causes` | list of [`Failure`](#failure) | The failures that led to this one. Not always there. |
| `column` | integer or null | The column in that line. Not always there. |
| `entity_id` | string or null | The Home Assistant entity it is about. Not always there. |
| `error_kind` | string or null | More about the kind of error. Not always there. |
| `field` | string or null | The field it is about. Not always there. |
| `http_status` | integer or null | The status code of the other server. Not always there. |
| `io_kind` | string or null | The kind of file or network error. Not always there. |
| `item_index` | integer or null | Which entry of a list, counted from 0. Not always there. |
| `limit_bytes` | integer or null | How large an answer may be. Not always there. |
| `line` | integer or null | The line of the text it was found in. Not always there. |
| `omitted_causes` | integer | How many more there were. Not always there. |
| `os_code` | integer or null | The error number of the operating system. Not always there. |
| `provider_code` | integer or null | The error number of the weather service. Not always there. |
| `resource_id` | string or null | What was asked for, by its own id. Not always there. |
| `response_format` | string or null | The form the answer should have had. Not always there. |
| `sqlite_code` | integer or null | The error number of the database. Not always there. |
| `timeout_ms` | integer or null | How long LocalSky waited. Not always there. |
| `tls_reason` | string or null | Why a certificate was refused. Not always there. |

### `FailureCode`

The stable names of the kinds of failure.

String. One of `LS_HTTP_401`, `LS_HTTP_403`, `LS_HTTP_404`, `LS_HTTP_429`, `LS_HTTP_REDIRECT`, `LS_HTTP_SERVER`, `LS_HTTP_REJECTED`, `LS_NET_TIMEOUT`, `LS_NET_CONNECT`, `LS_TLS_CERTIFICATE`, `LS_TLS_PROTOCOL`, `LS_NET_REQUEST`, `LS_NET_BODY`, `LS_DATA_DECODE`, `LS_JSON_SYNTAX`, `LS_JSON_SHAPE`, `LS_JSON_TRUNCATED`, `LS_CONFIG_URL`, `LS_CONFIG_SCHEME`, `LS_NET_DNS`, `LS_NET_TARGET_BLOCKED`, `LS_NET_CLIENT_INIT`, `LS_CONFIG_EXTRA_CA`, `LS_DATA_SIZE_LIMIT`, `LS_HA_ENTITY_STATE`, `LS_HA_NO_MAPPINGS`, `LS_HA_FALLBACK_FAILED`, `LS_STREAM_CLOSED`, `LS_STREAM_PROTOCOL`, `LS_MQTT_PROTOCOL`, `LS_UDP_IO`, `LS_UPDATE_MANIFEST`, `LS_PROVIDER_OFFLINE`, `LS_LLM_MODEL_UNAVAILABLE`, `LS_RESTORE_SCHEMA`, `LS_API_REJECTED`, `LS_API_SERVER`, `LS_BROWSER_NETWORK`, `LS_CONFIG_MISSING`, `LS_CONFIG_SCHEMA`, `LS_CONFIG_SECRET_ADDRESS`, `LS_CONFIG_SNAPSHOT_MISSING`, `LS_TOML_PARSE`, `LS_DATA_SERIALIZE`, `LS_DATA_DATE`, `LS_STORAGE_IO`, `LS_SQLITE`, `LS_SQLITE_SHAPE`, `LS_TASK_CANCELLED`, `LS_TASK_PANIC`, `LS_WATERING_HELD`, `LS_CONTROLLER_OFFLINE`, `LS_CONTROLLER_ZONE_MAPPING`, `LS_CONTROLLER_UNSUPPORTED`, `LS_CONFIG_FIELD`, `LS_MQTT_DISCONNECTED`, `LS_MQTT_DEVICE_OFFLINE`, `LS_MQTT_QUEUE`, `LS_MQTT_NO_ACK`, `LS_MQTT_UNCONFIRMED`, `LS_ESPHOME_DISCONNECTED`, `LS_ESPHOME_KEY`, `LS_ESPHOME_KEY_MISSING`, `LS_ESPHOME_NO_ENCRYPTION`, `LS_ESPHOME_PASSWORD`, `LS_ESPHOME_UNCONFIRMED`, `LS_ESPHOME_NO_ANSWER`, `LS_ESPHOME_NO_ENTITY`, `LS_ESPHOME_TOO_MANY`, `LS_RETRY_EXHAUSTED`, `LS_DATA_COMPRESSION`, `LS_BATCH_FAILED`, `LS_BATCH_PARTIAL`, `LS_QUERY_NO_SAMPLE`, `LS_QUERY_REJECTED`, `LS_DATA_FIELD_MISSING`, `LS_SOURCE_DEVICE_MISSING`, `LS_PROVIDER_REJECTED`, `LS_CONFIG_SIGNING_KEY`, `LS_GRIB_MESSAGE`, `LS_GRIB_DECODE`, `LS_GRIB_OUTSIDE_GRID`, `LS_GRIB_GRID`, `LS_SOURCE_DIAGNOSTIC_MISSING`.

### `HealthResponse`

The state of the server. A list with nothing in it is absent.

| Field | Type | What it is |
| --- | --- | --- |
| `status` | string | `ok`, `degraded` when something listed below needs attention, or `wizard` before setup is finished. One of `ok`, `degraded`, `wizard`. |
| `config_present` | boolean | There is a configuration file. |
| `location_configured` | boolean | A place is configured, and not 0, 0. |
| `version` | string | The version of LocalSky that runs. |
| `schema_version` | integer or null | The version of the configuration's form; null while none could be read. |
| `valves_unclosed` | list of [`UnclosedValve`](#unclosedvalve) | Valves past their shutoff deadline that LocalSky could not confirm closed, and controllers (zone `all`) that have not confirmed the stop at startup. |
| `uptime_s` | integer | How long the server has run, in seconds. |
| `subsystems` | [`SubsystemReport`](#subsystemreport) |  |
| `conditions` | list of [`ConditionsProvenance`](#conditionsprovenance) | Which source each of the main readings comes from now. Not always there. |
| `controllers` | list of [`ControllerSummary`](#controllersummary) | Every configured controller. Not always there. |
| `forecast_tracks` | list of [`TrackStatus`](#trackstatus) | The extra forecast models, which are for comparison and never decide about watering. Not always there. |
| `ha` | [`HaIntegration`](#haintegration) or null | What LocalSky reads from Home Assistant and gives to it. Not always there. |
| `soil_probe_faults` | list of [`SoilProbeFault`](#soilprobefault) | Soil probes without a valid reading for a day or more. Not always there. |
| `sources` | list of [`SourceFreshness`](#sourcefreshness) | Every configured source, also those that are off. Not always there. |
| `tasks` | list of [`TaskHealth`](#taskhealth) | LocalSky's background tasks: when each last gave a sign of life and how often it was started again. Not always there. |

### `ConditionsProvenance`

One of the main readings.

| Field | Type | What it is |
| --- | --- | --- |
| `field` | string | The reading, as people read it. |
| `source` | string | The source it comes from now. |

### `ControllerSummary`

A configured controller.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string |  |
| `kind` | string | The kind of controller, as in the configuration. |
| `default` | boolean | Zones that name no controller use this one. |
| `enabled` | boolean |  |

### `TrackStatus`

One extra forecast model.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The name you gave it in the configuration. |
| `model` | string | The model at Open-Meteo. |
| `provider_label` | string | Where the forecast came from, as people read it. |
| `fetched_at` | integer or null | When its forecast was last read; null when it was not. |
| `age_s` | integer or null | How old that forecast is. |
| `tier` | string | Which server gave it: Open-Meteo itself, a mirror of it, or your own. One of `primary`, `mirror`, `self-hosted`, `unavailable`. |
| `degraded` | boolean | The last attempt failed or the forecast is old. |
| `last_error` | string or null | Why the last attempt failed. |
| `diagnostic` | any value | The same failure as a record. Not always there. |

### `HaIntegration`

What LocalSky reads from Home Assistant and gives to it.

| Field | Type | What it is |
| --- | --- | --- |
| `env_configured` | boolean | `HA_URL` is set. |
| `reachable` | boolean | The last request to Home Assistant succeeded. |
| `snapshot_source` | string | Where the state of the watering comes from: `standalone` is LocalSky itself. One of `home_assistant`, `standalone`. |
| `passthrough_sources` | list of (string, integer) | The sources that read Home Assistant, each with the number of readings it maps. |
| `tempest_listener` | [`ListenerStatus`](#listenerstatus) | Whether LocalSky listens for a Tempest station on the home network. |
| `service_call_controllers` | list of string | The ids of the controllers that Home Assistant switches. |
| `mqtt_discovery` | boolean | LocalSky announces its readings to Home Assistant over MQTT. |
| `hacs_last_seen_epoch` | integer | When the Home Assistant integration last asked for something; 0 when it has not since this start. |
| `hacs_streaming` | boolean | The integration listens to a live stream now. |

### `ListenerStatus`

What the listener for a Tempest station does.

When `state` is `not_configured`: No enabled `tempest_udp` source, so nothing is bound.

When `state` is `listening`: Bound and receiving.

| Field | Type | What it is |
| --- | --- | --- |
| `bind_addr` | string | The address and port it uses. |
| `hub_serial` | string or null | The only hub it listens to; null for every hub. |

When `state` is `address_in_use`: The address is already taken by another program on this machine.

| Field | Type | What it is |
| --- | --- | --- |
| `bind_addr` | string | The address and port it uses. |
| `detail` | string | The error of the operating system. |

When `state` is `error`: Bound and then failed, or could not bind for another reason.

| Field | Type | What it is |
| --- | --- | --- |
| `bind_addr` | string | The address and port it uses. |
| `detail` | string | The error of the operating system. |

### `SoilProbeFault`

A soil probe of a zone without a valid reading for a day or more.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string |  |
| `zone_name` | string |  |
| `sensor_id` | string | The probe as the configuration names it. |
| `since_epoch` | integer or null | Its last reading above 0; null when it never had one. |

### `SourceFreshness`

A configured source.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string |  |
| `kind` | string | The kind of source, as in the configuration. |
| `enabled` | boolean |  |
| `last_seen_epoch` | integer or null | When it last gave a reading; null when it has not. |
| `stale_for_s` | integer or null | How long ago `last_seen_epoch` is. |
| `status` | string | `active` gives a reading in use now, `watching` is reachable and quiet, `standby` waits behind a source with a higher priority, `falling_through` lost its reading to another source because its own was too old, `offline` cannot be reached. One of `active`, `watching`, `standby`, `falling_through`, `offline`. |
| `error` | [`FailureRecord`](#failurerecord) or null | Why the last request to this source failed; gone after one that works. Not always there. |
| `note` | string or null | Why LocalSky does not ask this source, when it does not. Not always there. |

### `FailureRecord`

A failure and when it happened.

| Field | Type | What it is |
| --- | --- | --- |
| `at_epoch` | integer | When it happened. |
| `failure` | [`Failure`](#failure) |  |

### `SubsystemReport`

The parts every installation has.

| Field | Type | What it is |
| --- | --- | --- |
| `config_store` | string | `ok`, `missing` before setup, or `error` when it cannot be read. One of `ok`, `missing`, `error`. |
| `persistence` | string | Always `ok`. |

### `TaskHealth`

One of the background tasks.

| Field | Type | What it is |
| --- | --- | --- |
| `name` | string | The stable name, such as `valve_reaper`; a weather source is `source:` and its id. |
| `label` | string | What a person calls it. |
| `status` | string | `ok`; `stale` when the heartbeat is older than `stale_after_s`; `restarting` when the task ended and has not run for two minutes since. One of `ok`, `stale`, `restarting`. |
| `running` | boolean | False while it waits for its next start. |
| `heartbeat_age_s` | integer | Since its last heartbeat, or since its start when there was none yet. |
| `stale_after_s` | integer | The most `heartbeat_age_s` may be. |
| `restarts` | integer | How often it was started again since LocalSky started. |

### `UnclosedValve`

A valve past its shutoff deadline with no confirmed close.

| Field | Type | What it is |
| --- | --- | --- |
| `zone_slug` | string | The zone, or `all` for a controller that has not confirmed a stop. |
| `controller_id` | string |  |
| `deadline_epoch` | integer | When the valve should have closed. |
| `overdue_s` | integer | How long it is past that time. |

### `Info`

Which server this is.

| Field | Type | What it is |
| --- | --- | --- |
| `service` | string | Always `localsky`. |
| `service_version` | string | The version of LocalSky that runs. |
| `build_revision` | string | The revision of the source code it was built from. |
| `api_version` | string | The version of this API, as major.minor.patch. |
| `api_prefix` | string | Always `/api/v1`. |
| `license` | string | Apache-2.0. |
| `repository` | string | The address of the source code. |
| `dry_run` | boolean | LocalSky only logs the watering it would have started (`LOCALSKY_SMART_DRY_RUN=1`). |
| `demo` | boolean | A demo with made-up weather (`LOCALSKY_DEMO=1`). |
| `auth_required` | boolean | Sign-in is required. |
| `uuid` | string or null | The id of this installation, which stays when its address changes. |
| `has_irrigation` | boolean | At least one controller or zone is configured. |
| `nerd_mode_default` | boolean | The setting `features.nerd_mode_default`. |
| `location_configured` | boolean | A place is configured, and not 0, 0. |
| `started_ms` | integer | When this server last started, in Unix milliseconds. |
| `default_style` | [`UiStyle`](#uistyle) or null | The setting `ui.default_style`; null when nobody has chosen, and then the app asks. |

### `UiStyle`

The styles the app can have.

String. One of `field`, `slate`, `classic`.

### `Error`

Every refused or failed request answers with this. Some routes add fields of their own.

| Field | Type | What it is |
| --- | --- | --- |
| `diagnostic` | [`FailureRecord`](#failurerecord) | Where and why it failed, as far as the server can tell. |
| `request` | [`FailedRequest`](#failedrequest) | The request as the log names it. |
| `code` | string or null | A stable name to test for, where the route has one. Not always there. |
| `detail` | string or null | More about it, as a sentence, where `error` is a short name. Not always there. |
| `error` | string or null | What went wrong, as a sentence or a short name. Not always there. |

### `FailedRequest`

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The same as the header `X-LocalSky-Request-Id`. |
| `method` | string |  |
| `route` | string | The address as a pattern, without the values in it. |

### `Summary`

The answer: the lines, and the same lines as the text the issue gets.

| Field | Type | What it is |
| --- | --- | --- |
| `lines` | list of [`Line`](#line) |  |
| `text` | string | All lines as one text, ready to paste. |

### `Line`

One line of the summary.

| Field | Type | What it is |
| --- | --- | --- |
| `label` | string | What it is about. |
| `value` | string | What it says. |

### `HealthRefusal`

The state of a server that is not well, as `strict=1` gets it.

| Field | Type | What it is |
| --- | --- | --- |
| `status` | string | `ok`, `degraded` when something listed below needs attention, or `wizard` before setup is finished. One of `ok`, `degraded`, `wizard`. |
| `config_present` | boolean | There is a configuration file. |
| `location_configured` | boolean | A place is configured, and not 0, 0. |
| `version` | string | The version of LocalSky that runs. |
| `schema_version` | integer or null | The version of the configuration's form; null while none could be read. |
| `valves_unclosed` | list of [`UnclosedValve`](#unclosedvalve) | Valves past their shutoff deadline that LocalSky could not confirm closed, and controllers (zone `all`) that have not confirmed the stop at startup. |
| `uptime_s` | integer | How long the server has run, in seconds. |
| `subsystems` | [`SubsystemReport`](#subsystemreport) |  |
| `diagnostic` | [`FailureRecord`](#failurerecord) | The refusal itself; what is wrong is in the other fields. |
| `request` | [`FailedRequest`](#failedrequest) | The request as the log names it. |
| `conditions` | list of [`ConditionsProvenance`](#conditionsprovenance) | Which source each of the main readings comes from now. Not always there. |
| `controllers` | list of [`ControllerSummary`](#controllersummary) | Every configured controller. Not always there. |
| `forecast_tracks` | list of [`TrackStatus`](#trackstatus) | The extra forecast models, which are for comparison and never decide about watering. Not always there. |
| `ha` | [`HaIntegration`](#haintegration) or null | What LocalSky reads from Home Assistant and gives to it. Not always there. |
| `soil_probe_faults` | list of [`SoilProbeFault`](#soilprobefault) | Soil probes without a valid reading for a day or more. Not always there. |
| `sources` | list of [`SourceFreshness`](#sourcefreshness) | Every configured source, also those that are off. Not always there. |
| `tasks` | list of [`TaskHealth`](#taskhealth) | LocalSky's background tasks: when each last gave a sign of life and how often it was started again. Not always there. |

### `OpenApi`

An OpenAPI document.

| Field | Type | What it is |
| --- | --- | --- |
| `openapi` | string |  |
| `info` | any value |  |
| `paths` | any value |  |
| `components` | any value |  |

### `UpdateStatus`

What the check for a newer version found.

| Field | Type | What it is |
| --- | --- | --- |
| `current` | string | The version that runs. |
| `latest` | string or null | The newest version; null when no check has worked yet. |
| `update_available` | boolean | `latest` is newer than `current`. |
| `release_url` | string or null | Where the newest version is described. |
| `checked_at_epoch` | integer or null | When a check last worked. |
| `check_enabled` | boolean | The daily check is on. |
| `attempted_at_epoch` | integer or null | When a check was last tried. |
| `diagnostic` | [`FailureRecord`](#failurerecord) or null | Why the last check failed. Not always there. |
