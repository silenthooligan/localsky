# Settings routes

The configuration, the location and the notifications.

Every address starts with `/api/v1`. [All routes](api-routes.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /config`](#get-config) | The configuration | Signed in |
| [`PUT /config`](#put-config) | Save the whole configuration | Signed in or at home |
| [`GET /config/field_sources`](#get-configfield_sources) | Which source gives which reading | Signed in |
| [`POST /config/preview`](#post-configpreview) | Check a configuration without saving it | Signed in or at home |
| [`POST /config/put_back`](#post-configput_back) | Put back a source, zone or soil probe that was removed | Signed in or at home |
| [`GET /config/raw`](#get-configraw) | The configuration as text | Signed in or at home |
| [`PUT /config/raw`](#put-configraw) | Save the configuration as text | Signed in or at home |
| [`POST /config/rollback`](#post-configrollback) | Go back to a configuration from before | Signed in or at home |
| [`GET /config/schema`](#get-configschema) | The fields of the configuration | Signed in |
| [`GET /config/snapshots`](#get-configsnapshots) | The configurations from before | Signed in |
| [`GET /config/source_catalog`](#get-configsource_catalog) | The weather services to choose from | Signed in |
| [`GET /config/validate`](#get-configvalidate) | What is wrong with the saved configuration | Signed in |
| [`GET /location`](#get-location) | Where the map starts | Signed in |
| [`GET /location/elevation`](#get-locationelevation) | How high a place is | Signed in |
| [`GET /location/timezone`](#get-locationtimezone) | The time zone of a place | Signed in |
| [`POST /notifications/test`](#post-notificationstest) | Send a message by ntfy or Slack | Signed in or at home |
| [`POST /push/preferences`](#post-pushpreferences) | Change what a browser wants to hear of | Signed in or at home |
| [`POST /push/preferences/read`](#post-pushpreferencesread) | What a browser wants to hear of | Signed in or at home |
| [`GET /push/status`](#get-pushstatus) | Whether browsers can get notifications | Signed in |
| [`POST /push/subscribe`](#post-pushsubscribe) | Send notifications to a browser | Signed in or at home |
| [`POST /push/test`](#post-pushtest) | Send a notification to one browser | Signed in or at home |
| [`POST /push/unsubscribe`](#post-pushunsubscribe) | Send no more notifications to a browser | Signed in or at home |
| [`GET /push/vapid-key`](#get-pushvapid-key) | The key a browser needs to subscribe | Signed in |

## `GET /config`

The configuration. Passwords and keys are replaced by a mark. Send the mark back and the saved value stays.

| Status | What it says |
| --- | --- |
| `200` | The configuration, or its first values before setup. [`Configuration`](#configuration). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |

## `PUT /config`

Save the whole configuration. Most of it works at once; the answer says what needs a restart. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `X-LocalSky-Config-Revision` | string | no | A header with the revision this was made from. Without it nothing is compared. |
| `allow_zone_key_change` | string | no | With 1, save also when a zone seems to have been renamed. |

**Send** [`Configuration`](#configuration). The configuration, whole. What is left out goes back to its first value.

| Status | What it says |
| --- | --- |
| `200` | It is saved. [`ConfigSaved`](#configsaved). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `400` | The mark of a secret stands where there is no saved secret. |
| `409` | Somebody else has saved since that revision, and nothing was changed. The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `422` | The configuration is not valid; `detail` says why. |

## `GET /config/field_sources`

Which source gives which reading.

| Status | What it says |
| --- | --- |
| `200` | The choices and what is chosen. [`FieldSources`](#fieldsources). |

## `POST /config/preview`

Check a configuration without saving it. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`ConfigPreview`](#configpreview). The configuration to check.

| Status | What it says |
| --- | --- |
| `200` | Whether it could be saved. [`ConfigPreviewed`](#configpreviewed). |
| `422` | The request cannot be read. |

## `POST /config/put_back`

Put back a source, zone or soil probe that was removed. Most of it works at once; the answer says what needs a restart. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`PutBack`](#putback). What to put back.

| Status | What it says |
| --- | --- |
| `200` | It is back. [`ConfigSaved`](#configsaved). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `404` | No kept configuration has it. |
| `422` | The configuration would not be valid with it, or the request cannot be read. |

## `GET /config/raw`

The configuration as text. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `reveal` | string | no | With 1, passwords and keys are in the text. |

| Status | What it says |
| --- | --- |
| `200` | The file in TOML, empty before setup. `text/plain`. The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |

## `PUT /config/raw`

Save the configuration as text. Most of it works at once; the answer says what needs a restart. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `X-LocalSky-Config-Revision` | string | no | A header with the revision this was made from. Without it nothing is compared. |
| `allow_zone_key_change` | string | no | With 1, save also when a zone seems to have been renamed. |

**Send** `text/plain`. The file in TOML, whole.

| Status | What it says |
| --- | --- |
| `200` | It is saved. [`ConfigTextSaved`](#configtextsaved). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `400` | The mark of a secret stands where there is no saved secret. |
| `409` | Somebody else has saved since that revision, and nothing was changed. The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `422` | The text cannot be read or is not valid; `detail` says why. |

## `POST /config/rollback`

Go back to a configuration from before. Most of it works at once; the answer says what needs a restart. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `X-LocalSky-Config-Revision` | string | no | A header with the revision this was made from. Without it nothing is compared. |
| `to` | integer | no | The `ts` of a kept configuration, when the body does not have it. |

**Send** [`Rollback`](#rollback). Which one. You can leave it out.

| Status | What it says |
| --- | --- |
| `200` | It is in use again. [`RolledBack`](#rolledback). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `400` | Neither the body nor the query says which one. |
| `404` | There is no such configuration. |
| `409` | Somebody else has saved since that revision, and nothing was changed. The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `422` | The kept configuration is not valid any more, or the request cannot be read. |

## `GET /config/schema`

The fields of the configuration.

| Status | What it says |
| --- | --- |
| `200` | A JSON Schema. [`ConfigSchema`](#configschema). |

## `GET /config/snapshots`

The configurations from before.

| Status | What it says |
| --- | --- |
| `200` | The kept ones. [`KeptConfigs`](#keptconfigs). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |

## `GET /config/source_catalog`

The weather services to choose from.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `lat` | number | no | Ask about this place, together with `lon`. |
| `lon` | number | no | Its longitude. |

| Status | What it says |
| --- | --- |
| `200` | The services, with what suits the place. [`WeatherServices`](#weatherservices). |

## `GET /config/validate`

What is wrong with the saved configuration.

| Status | What it says |
| --- | --- |
| `200` | Errors and warnings. [`ConfigCheck`](#configcheck). |

## `GET /location`

Where the map starts.

| Status | What it says |
| --- | --- |
| `200` | The place. [`MapCenter`](#mapcenter). |

## `GET /location/elevation`

How high a place is. Asks Open-Meteo.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `lat` | number | yes | Latitude in degrees. |
| `lon` | number | yes | Longitude in degrees. |

| Status | What it says |
| --- | --- |
| `200` | The height. [`ElevationAt`](#elevationat). |
| `502` | Open-Meteo did not answer. |

## `GET /location/timezone`

The time zone of a place.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `lat` | number | yes | Latitude in degrees. |
| `lon` | number | yes | Longitude in degrees. |

| Status | What it says |
| --- | --- |
| `200` | The time zone. [`TimezoneAt`](#timezoneat). |

## `POST /notifications/test`

Send a message by ntfy or Slack. To try settings before they are saved. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`NotificationTest`](#notificationtest). The service and its settings.

| Status | What it says |
| --- | --- |
| `200` | The service took the message. [`NotificationTested`](#notificationtested). |
| `400` | The settings are not complete. |
| `422` | The request cannot be read. |
| `429` | Another test is under way. |
| `502` | The service did not take it; `detail` says why. |

## `POST /push/preferences`

Change what a browser wants to hear of. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`PushDeviceChoices`](#pushdevicechoices). The browser and its choices.

| Status | What it says |
| --- | --- |
| `200` | The choices now. [`PushChoices`](#pushchoices). |
| `404` | The browser is not subscribed. |
| `422` | The times are not valid, or the request cannot be read. |
| `503` | The server runs without a database. |

## `POST /push/preferences/read`

What a browser wants to hear of. A POST, because the address of the browser is a secret and belongs in the body. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`PushDevice`](#pushdevice). The browser.

| Status | What it says |
| --- | --- |
| `200` | Its choices. [`PushChoices`](#pushchoices). |
| `404` | The browser is not subscribed. |
| `422` | The request cannot be read. |
| `503` | The server runs without a database. |

## `GET /push/status`

Whether browsers can get notifications.

| Status | What it says |
| --- | --- |
| `200` | The state. [`PushReady`](#pushready). |

## `POST /push/subscribe`

Send notifications to a browser. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`PushDevice`](#pushdevice). The browser.

| Status | What it says |
| --- | --- |
| `200` | It gets them now. [`Done`](api-routes-setup.md#done). |
| `422` | The request cannot be read. |
| `503` | The server runs without a database. |

## `POST /push/test`

Send a notification to one browser. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`PushDevice`](#pushdevice). The browser.

| Status | What it says |
| --- | --- |
| `200` | The push service took it. [`Done`](api-routes-setup.md#done). |
| `404` | The browser is not subscribed. |
| `422` | The request cannot be read. |
| `429` | The last test was a moment ago. |
| `502` | The push service did not take it; `detail` says why. |
| `503` | The server has no key or no database. |

## `POST /push/unsubscribe`

Send no more notifications to a browser. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`PushAddress`](#pushaddress). The browser.

| Status | What it says |
| --- | --- |
| `200` | It gets no more. [`PushRemoved`](#pushremoved). |
| `422` | The request cannot be read. |
| `503` | The server runs without a database. |

## `GET /push/vapid-key`

The key a browser needs to subscribe.

| Status | What it says |
| --- | --- |
| `200` | The public key. [`PushKey`](#pushkey). |
| `503` | The server has no key. |

## Fields

The types the routes above take and answer with.

### `Configuration`

The configuration, whose fields are in the guide and, for a program, at `/config/schema`.

Object.

### `ConfigSaved`

The configuration was saved.

| Field | Type | What it is |
| --- | --- | --- |
| `saved` | [`ConfigVersion`](#configversion) or null | What was saved; null when it was there already. |
| `validation` | [`ConfigReport`](#configreport) |  |
| `restart_required` | boolean | Some of it works only after a restart. |
| `restart_reasons` | list of string | What that is, as sentences. |
| `config` | [`Configuration`](#configuration) or null | The configuration as it was stored, when the save named a revision. Not always there. |

### `ConfigVersion`

A saved configuration.

| Field | Type | What it is |
| --- | --- | --- |
| `version` | integer | Its name for a rollback. |
| `applied_at_epoch` | integer |  |
| `schema_version` | integer |  |
| `note` | string or null |  |

### `ConfigReport`

What is wrong with the configuration, and what may be.

| Field | Type | What it is |
| --- | --- | --- |
| `errors` | list of [`ConfigIssue`](#configissue) |  |
| `warnings` | list of [`ConfigIssue`](#configissue) |  |

### `ConfigIssue`

One thing.

| Field | Type | What it is |
| --- | --- | --- |
| `severity` | [`ConfigSeverity`](#configseverity) |  |
| `code` | string | The stable name of the problem. |
| `detail` | string | What it is, as a sentence. |

### `ConfigSeverity`

An error stops the configuration from being saved, a warning does not.

String. One of `Error`, `Warning`.

### `FieldSources`

Which source gives which reading, and what could.

| Field | Type | What it is |
| --- | --- | --- |
| `user_fields` | list of (string, string) | The readings one can choose a source for, as pairs of name and label. |
| `sources` | list of [`FieldSourceCandidate`](#fieldsourcecandidate) | The sources there are. |
| `overrides` | object from name to string | One source chosen for a reading. |
| `field_source_chains` | object from name to list of string | The order of sources chosen for a reading. |
| `forecast_candidates` | list of [`ForecastCandidate`](#forecastcandidate) | The sources that can give the forecast. |
| `forecast_provider` | string or null | The one that was chosen; null to let LocalSky choose. |
| `region_label` | string | The part of the world the location is in. |

### `ForecastCandidate`

A source that can give the forecast.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The id of the source. |
| `label` | string | The name people read. |
| `kind` | string | The kind of source. |

### `FieldSourceCandidate`

A source and the readings it can give.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | string | The id of the source. |
| `label` | string | The name people read. |
| `live_current` | boolean | It is a station at home, not a service. |
| `tier` | string | How it gets its readings: a device at home, a service that reports what is, or one that only forecasts. |
| `kind` | string | The kind of source. |
| `fields` | list of string | The readings it can give. |
| `region_priority` | integer | How well this kind suits the location; higher is better. |
| `nature` | string | Whether it measures or calculates. |
| `field_natures` | list of (string, string) | The same for each reading, as pairs. |

### `ConfigPreview`

| Field | Type | What it is |
| --- | --- | --- |
| `candidate` | object | The configuration to check, whole. |

### `ConfigPreviewed`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean | It can be saved. |
| `errors` | list of string | What is wrong with it, as sentences. |

### `PutBack`

What to put back.

| Field | Type | What it is |
| --- | --- | --- |
| `kind` | [`Removable`](#removable) |  |
| `id` | string | The id of the source or probe, or the slug of the zone. |

### `Removable`

What can be put back: a source, a zone or a soil probe.

| Value | What it means |
| --- | --- |
| `source` |  |
| `zone` |  |
| `probe` | A soil probe, by its address. |

### `ConfigTextSaved`

The configuration was saved from its text.

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `validation` | [`ConfigReport`](#configreport) |  |
| `restart_required` | boolean | Some of it works only after a restart. |
| `restart_reasons` | list of string | What that is, as sentences. |

### `Rollback`

| Field | Type | What it is |
| --- | --- | --- |
| `ts` | integer | The `ts` of a kept configuration. |

### `RolledBack`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `restored_ts` | integer |  |
| `config` | [`Configuration`](#configuration) | The configuration that is in use now, without its secrets. |
| `restart_required` | boolean | Some of it works only after a restart. |
| `restart_reasons` | list of string | What that is, as sentences. |

### `ConfigSchema`

The JSON Schema of the configuration.

Object.

### `KeptConfigs`

| Field | Type | What it is |
| --- | --- | --- |
| `snapshots` | list of [`KeptConfig`](#keptconfig) | Newest first. |

### `KeptConfig`

A configuration that was in use before.

| Field | Type | What it is |
| --- | --- | --- |
| `ts` | integer | Its name for a rollback. |
| `applied_at_epoch` | integer | When it was saved. |
| `schema_version` | integer |  |
| `note` | string or null |  |

### `WeatherServices`

The weather services LocalSky knows.

| Field | Type | What it is |
| --- | --- | --- |
| `lat` | number | The place the recommendation is for. |
| `lon` | number | Its longitude. |
| `cloud_sources` | list of [`WeatherService`](#weatherservice) | The services, the most honest first. |

### `WeatherService`

A weather service.

| Field | Type | What it is |
| --- | --- | --- |
| `kind` | string | The kind for the configuration. |
| `data_nature` | [`CloudDataNature`](#clouddatanature) | What its readings are. |
| `rain_nature` | [`CloudDataNature`](#clouddatanature) | What its reading of the rain is. |
| `real_time` | string | How up to date it is, as a sentence. |
| `localization` | string | How close to your place its readings are, as a sentence. |
| `watering_risk` | string | What can go wrong when its rain decides about watering, as a sentence. |
| `key_tier` | [`KeyTier`](#keytier) | Whether it needs a key. |
| `emits_current_rain` | boolean | It says whether it rains now. |
| `pop_is_synthetic` | boolean | Its chance of rain is worked out by LocalSky. |
| `honesty_rank` | integer | The order by how much of it is measured; higher is better. |
| `irrigation_rank` | integer | The order by how well its rain suits decisions; higher is better. |
| `upgrade_reason` | string or null | Why one could want it although another does the job. |
| `live_current_fields` | list of string | The readings it gives for now. |
| `field_natures` | list of (string, [`CloudDataNature`](#clouddatanature)) | What each of them is, as pairs. |
| `recommended_here` | boolean | Setup would choose it for this place. |
| `region_priority` | integer | How well it suits this place; higher is better. |
| `region_appropriate` | boolean | It works in this place. |
| `upgrade_available` | boolean | `upgrade_reason` says something. |
| `already_configured` | boolean | It is in the configuration and on. |
| `configured_present` | boolean | It is in the configuration. |
| `status` | string | What it does now, as in `/health`. One of `active`, `watching`, `standby`, `falling_through`, `offline`. |
| `localization_text` | [`Text`](api-routes-watering.md#text) | `localization` with its distances as values, for a page that shows them in the reader's units. Not always there. |

### `CloudDataNature`

What a reading is: measured by stations or by radar, or calculated.

String. One of `observation`, `radar_qpe`, `nowcast`, `forecast`.

### `KeyTier`

What the service asks for: nothing, a free key or money.

String. One of `no_key`, `free_key`, `paid`.

### `ConfigCheck`

| Field | Type | What it is |
| --- | --- | --- |
| `validation` | [`ConfigReport`](#configreport) |  |
| `note` | string or null | Only before setup: that there is no configuration yet. Not always there. |

### `MapCenter`

Where the map starts.

| Field | Type | What it is |
| --- | --- | --- |
| `lat` | number |  |
| `lon` | number |  |
| `zoom` | integer | How close. |
| `located` | boolean | This is the configured place. When false it is only a view of the world. |

### `ElevationAt`

| Field | Type | What it is |
| --- | --- | --- |
| `elevation_m` | number | Height above the sea in meters. |

### `TimezoneAt`

| Field | Type | What it is |
| --- | --- | --- |
| `timezone` | string or null | The IANA name, such as `Europe/Paris`; null in a place without one. |

### `NotificationTest`

A message to try the settings with.

| Field | Type | What it is |
| --- | --- | --- |
| `channel` | [`NotificationService`](#notificationservice) | Where to send it. |
| `ntfy` | [`NtfyConfig`](#ntfyconfig) or null | The settings to try for ntfy; the saved ones when left out. Can be left out. |
| `slack` | [`SlackConfig`](#slackconfig) or null | The settings to try for Slack; the saved ones when left out. Can be left out. |

### `NotificationService`

Where the message goes.

String. One of `ntfy`, `slack`.

### `NtfyConfig`

| Field | Type | What it is |
| --- | --- | --- |
| `base_url` | string |  |
| `topic` | string |  |
| `auth_token` | string or null | Can be left out. |

### `SlackConfig`

| Field | Type | What it is |
| --- | --- | --- |
| `webhook_url` | string |  |

### `NotificationTested`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `channel` | string | `ntfy` or `slack`. |

### `PushDeviceChoices`

A browser and what it wants to hear of.

| Field | Type | What it is |
| --- | --- | --- |
| `endpoint` | string | The address the browser gave. |
| `keys` | [`PushKeys`](#pushkeys) |  |
| `preferences` | [`PushPreferencesRequest`](#pushpreferencesrequest) |  |

### `PushKeys`

The keys of that browser.

| Field | Type | What it is |
| --- | --- | --- |
| `p256dh` | string | Its public key. |
| `auth` | string | Its secret. |

### `PushPreferencesRequest`

What a device wants to hear of.

| Field | Type | What it is |
| --- | --- | --- |
| `daily_outlook` | [`DailyOutlookRequest`](#dailyoutlookrequest) | A message with the outlook every day. Can be left out. |
| `enabled` | boolean | It wants notifications. `true` when left out. |
| `events` | list of [`EventKind`](#eventkind) | About these things. `["watering_started", "watering_finished", "watering_problem", "urgent_equipment", "soil_sensor", "weather_source", "configuration"]` when left out. |
| `quiet_hours` | [`QuietHoursRequest`](#quiethoursrequest) | When it wants to be left alone. Can be left out. |

### `DailyOutlookRequest`

A message with the outlook, every day.

| Field | Type | What it is |
| --- | --- | --- |
| `enabled` | boolean | It is on. `false` when left out. |
| `time` | string | When it comes, as `HH:MM`. `09:00` when left out. |

### `EventKind`

What a notification is about.

String. One of `watering_started`, `watering_finished`, `watering_problem`, `urgent_equipment`, `soil_sensor`, `weather_source`, `rain`, `wind`, `freeze`, `heat`, `lightning`, `tuning`, `configuration`.

### `QuietHoursRequest`

A time without notifications.

| Field | Type | What it is |
| --- | --- | --- |
| `allow_urgent` | boolean | Urgent ones come anyway. `true` when left out. |
| `enabled` | boolean | `true` when left out. |
| `end` | string | When it ends, as `HH:MM`. `07:00` when left out. |
| `start` | string | When it starts, as `HH:MM`. `22:00` when left out. |

### `PushChoices`

| Field | Type | What it is |
| --- | --- | --- |
| `preferences` | [`PushPreferences`](#pushpreferences) |  |

### `PushPreferences`

What a device wants to hear of.

| Field | Type | What it is |
| --- | --- | --- |
| `enabled` | boolean | It wants notifications. |
| `events` | list of [`EventKind`](#eventkind) | About these things. |
| `quiet_hours` | [`QuietHours`](#quiethours) | When it wants to be left alone. |
| `daily_outlook` | [`DailyOutlook`](#dailyoutlook) | A message with the outlook every day. |

### `DailyOutlook`

A message with the outlook, every day.

| Field | Type | What it is |
| --- | --- | --- |
| `enabled` | boolean | It is on. |
| `time` | string | When it comes, as `HH:MM`. |

### `QuietHours`

A time without notifications.

| Field | Type | What it is |
| --- | --- | --- |
| `enabled` | boolean |  |
| `start` | string | When it starts, as `HH:MM`. |
| `end` | string | When it ends, as `HH:MM`. |
| `allow_urgent` | boolean | Urgent ones come anyway. |

### `PushDevice`

A browser that can get notifications, as its `PushSubscription` says.

| Field | Type | What it is |
| --- | --- | --- |
| `endpoint` | string | The address the browser gave. |
| `keys` | [`PushKeys`](#pushkeys) |  |

### `PushReady`

| Field | Type | What it is |
| --- | --- | --- |
| `ready` | boolean | This server can send to browsers. |
| `enabled` | boolean | The setting is on. |
| `timezone` | string | The time zone of the quiet hours. |

### `PushAddress`

A browser that shall get no more notifications.

| Field | Type | What it is |
| --- | --- | --- |
| `endpoint` | string | The address the browser gave. |

### `PushRemoved`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `removed` | integer | How many devices had this address. |

### `PushKey`

| Field | Type | What it is |
| --- | --- | --- |
| `public_key` | string | For `applicationServerKey` when a browser subscribes. |
