# Setup and backup routes

First setup, accounts and tokens, restart and backup.

Every address starts with `/api/v1`. [All routes](api-routes.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`POST /auth/login`](#post-authlogin) | Sign in | Everybody |
| [`POST /auth/logout`](#post-authlogout) | Sign out | Signed in |
| [`GET /auth/session`](#get-authsession) | Who is signed in | Signed in |
| [`POST /auth/setup`](#post-authsetup) | Make the first account | Everybody |
| [`GET /auth/status`](#get-authstatus) | Whether sign-in is required | Everybody |
| [`GET /auth/tokens`](#get-authtokens) | The API tokens | Signed in |
| [`POST /auth/tokens`](#post-authtokens) | Make an API token | Always signed in |
| [`DELETE /auth/tokens/{id}`](#delete-authtokensid) | Delete an API token | Always signed in |
| [`GET /backup`](#get-backup) | Download a backup | Signed in or at home |
| [`GET /backup/last`](#get-backuplast) | Download the last of those backups | Signed in or at home |
| [`POST /backup/restore`](#post-backuprestore) | Restore a backup | Signed in or at home |
| [`GET /backup/snapshots`](#get-backupsnapshots) | The configurations from before | Signed in or at home |
| [`GET /backup/status`](#get-backupstatus) | The backups LocalSky makes by itself | Signed in or at home |
| [`POST /system/restart`](#post-systemrestart) | Restart LocalSky | Signed in or at home |
| [`POST /wizard/apply`](#post-wizardapply) | Finish setup | Signed in or at home |
| [`GET /wizard/discover`](#get-wizarddiscover) | Look for devices on the home network | Signed in |
| [`GET /wizard/draft`](#get-wizarddraft) | What setup has so far | Signed in |
| [`PUT /wizard/draft`](#put-wizarddraft) | Save what setup has so far | Signed in or at home |
| [`DELETE /wizard/draft`](#delete-wizarddraft) | Start setup again | Signed in or at home |
| [`GET /wizard/geocode`](#get-wizardgeocode) | Look up an address | Signed in |
| [`POST /wizard/probe_soil`](#post-wizardprobe_soil) | The soil probes of an Ecowitt gateway | Signed in |
| [`POST /wizard/scan_zones`](#post-wizardscan_zones) | The zones a sprinkler controller has | Signed in |
| [`POST /wizard/seed_current`](#post-wizardseed_current) | Start setup with the saved configuration | Signed in or at home |
| [`GET /wizard/state`](#get-wizardstate) | Whether setup is finished or started | Signed in |
| [`POST /wizard/test_controller`](#post-wizardtest_controller) | Ask a sprinkler controller whether it answers | Signed in |
| [`POST /wizard/test_llm`](#post-wizardtest_llm) | Ask the AI service whether it answers | Signed in |
| [`POST /wizard/test_source`](#post-wizardtest_source) | Check the settings of a source (old) | Signed in |

## `POST /auth/login`

Sign in. The answer sets the session cookie. A program uses a token and needs no session. Answers without signing in.

**Send** [`Credentials`](#credentials). The name and password.

| Status | What it says |
| --- | --- |
| `200` | You are signed in. [`Done`](#done). |
| `400` | The request cannot be read. |
| `401` | The name or password is wrong. |
| `429` | Too many attempts; wait a minute. |

## `POST /auth/logout`

Sign out.

| Status | What it says |
| --- | --- |
| `200` | The session is over. [`Done`](#done). |

## `GET /auth/session`

Who is signed in.

| Status | What it says |
| --- | --- |
| `200` | The user, or why none is needed. [`Session`](#session). |

## `POST /auth/setup`

Make the first account. Also turns sign-in on. There can be one account. Answers without signing in.

**Send** [`Credentials`](#credentials). The name and password.

| Status | What it says |
| --- | --- |
| `201` | The account is there. Sign in with it next. [`AccountMade`](#accountmade). |
| `400` | The request cannot be read. |
| `409` | There is an account already. |
| `422` | The name or password cannot be used. |
| `429` | Too many attempts; wait a minute. |

## `GET /auth/status`

Whether sign-in is required. Answers without signing in.

| Status | What it says |
| --- | --- |
| `200` | The state. [`SignInStatus`](#signinstatus). |

## `GET /auth/tokens`

The API tokens.

| Status | What it says |
| --- | --- |
| `200` | Their names and when they were used. [`Tokens`](#tokens). |

## `POST /auth/tokens`

Make an API token. Needs a session or a token, also at home and with sign-in turned off.

**Send** [`NewToken`](#newtoken). Its name.

| Status | What it says |
| --- | --- |
| `201` | The token, shown this once. [`TokenMade`](#tokenmade). |
| `400` | The request cannot be read. |
| `422` | The name cannot be used. |

## `DELETE /auth/tokens/{id}`

Delete an API token. Needs a session or a token, also at home and with sign-in turned off.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `id` | string | yes | The `id` of the token. |

| Status | What it says |
| --- | --- |
| `204` | It does not work any more. No content. |
| `404` | There is no such token. |

## `GET /backup`

Download a backup. The configuration with its passwords and keys, and the database. Keep it safe. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | The backup. `application/gzip`. |

## `GET /backup/last`

Download the last of those backups. The file as it is in its folder. It holds the passwords and keys too. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | The backup. `application/gzip`. |
| `404` | There is none yet. |
| `503` | The folder cannot be read; `error` says why. |

## `POST /backup/restore`

Restore a backup. Everything in the file is checked first. A database comes into use with the next start. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `X-LocalSky-Config-Revision` | string | no | A header with the revision this was made from. Without it nothing is compared. |

**Send** `multipart/form-data`. A form with the backup in the field `bundle`. In its place `config` takes a settings file and `db` a database.

| Status | What it says |
| --- | --- |
| `200` | It is accepted. [`Restored`](#restored). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `400` | The file is missing or is not a backup. |
| `409` | Somebody else has saved since that revision, and nothing was changed. The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `422` | Something in it cannot be used; `error` says what. |

## `GET /backup/snapshots`

The configurations from before. The same as `/config/snapshots`. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | The kept ones. [`KeptConfigs`](api-routes-settings.md#keptconfigs). |

## `GET /backup/status`

The backups LocalSky makes by itself. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | When, how many, the last one, and why there is none. [`BackupStatus`](#backupstatus). |

## `POST /system/restart`

Restart LocalSky. Takes about a second. `started_ms` of `/info` changes when it is over. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`Restart`](#restart). Whether to wait for the watering. You can leave it out.

| Status | What it says |
| --- | --- |
| `202` | It restarts now. [`Restarting`](#restarting). |
| `409` | A zone runs; `zones` says which. |
| `422` | The request cannot be read. |

## `POST /wizard/apply`

Finish setup. The draft becomes the configuration. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `X-LocalSky-Config-Revision` | string | no | A header with the revision this was made from. Without it nothing is compared. |

| Status | What it says |
| --- | --- |
| `200` | The configuration is saved. [`SetupApplied`](#setupapplied). The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `404` | There is no draft. |
| `409` | Somebody else has saved since that revision, and nothing was changed. The header `X-LocalSky-Config-Revision` is the revision the configuration has now. |
| `422` | The draft is not a valid configuration; `detail` says why. |

## `GET /wizard/discover`

Look for devices on the home network. Takes some seconds.

| Status | What it says |
| --- | --- |
| `200` | What was found. [`FoundDevices`](#founddevices). |
| `403` | The request does not come from the home network, and nobody is signed in. |

## `GET /wizard/draft`

What setup has so far.

| Status | What it says |
| --- | --- |
| `200` | The draft, or an empty one. [`SetupDraft`](#setupdraft). |

## `PUT /wizard/draft`

Save what setup has so far. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

**Send** [`SetupDraftRequest`](#setupdraftrequest). The draft, whole.

| Status | What it says |
| --- | --- |
| `204` | It is saved. No content. |
| `400` | The mark of a secret stands where there is no saved secret. |
| `409` | Somebody else changed the draft; read it again. |
| `422` | The request cannot be read. |

## `DELETE /wizard/draft`

Start setup again. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `204` | The draft is gone. No content. |

## `GET /wizard/geocode`

Look up an address. Asks the address service of the US Census and OpenStreetMap.

| Parameter | Type | Needed | What it is |
| --- | --- | --- | --- |
| `q` | string | yes | An address or the name of a place. |

| Status | What it says |
| --- | --- |
| `200` | The places that fit; empty when none does. List of [`FoundPlace`](#foundplace). |
| `403` | The request does not come from the home network, and nobody is signed in. |
| `429` | Too many searches; wait a minute. |
| `502` | The address service did not answer. |

## `POST /wizard/probe_soil`

The soil probes of an Ecowitt gateway. Saves nothing.

**Send** [`SoilProbeSearch`](#soilprobesearch). The gateway.

| Status | What it says |
| --- | --- |
| `200` | The probes. [`FoundSoilProbes`](#foundsoilprobes). |
| `403` | The request does not come from the home network, and nobody is signed in. |
| `422` | The address is missing or not one at home. |
| `502` | The gateway did not answer. |

## `POST /wizard/scan_zones`

The zones a sprinkler controller has. Saves nothing.

**Send** [`ControllerTest`](#controllertest). The controller.

| Status | What it says |
| --- | --- |
| `200` | The zones. [`FoundStations`](#foundstations). |
| `400` | The mark of a secret stands where there is no saved secret, or the address is not the one it was saved with. |
| `403` | The request does not come from the home network, and nobody is signed in. |
| `422` | This kind of controller cannot be asked, or the request cannot be read. |
| `502` | It did not answer. |

## `POST /wizard/seed_current`

Start setup with the saved configuration. Also with sign-in turned off, only this machine, the home network and trusted networks get an answer without a token.

| Status | What it says |
| --- | --- |
| `200` | The draft has it now. [`Done`](#done). |
| `409` | There is no configuration. |

## `GET /wizard/state`

Whether setup is finished or started.

| Status | What it says |
| --- | --- |
| `200` | The state. [`SetupState`](#setupstate). |

## `POST /wizard/test_controller`

Ask a sprinkler controller whether it answers. Saves nothing.

**Send** [`ControllerTest`](#controllertest). The controller.

| Status | What it says |
| --- | --- |
| `200` | It answered. [`ControllerTested`](#controllertested). |
| `400` | The mark of a secret stands where there is no saved secret, or the address is not the one it was saved with. |
| `403` | The request does not come from the home network, and nobody is signed in. |
| `422` | This kind of controller cannot be asked, or the request cannot be read. |
| `502` | It did not answer. |

## `POST /wizard/test_llm`

Ask the AI service whether it answers. Saves nothing.

**Send** [`AiServiceTest`](#aiservicetest). The AI service.

| Status | What it says |
| --- | --- |
| `200` | What it answered. [`AiServiceTested`](#aiservicetested). |
| `400` | The mark of a secret stands where there is no saved secret, or the address is not the one it was saved with. |
| `403` | The request does not come from the home network, and nobody is signed in. |
| `422` | The request cannot be read. |
| `502` | It cannot be used. |

## `POST /wizard/test_source`

Check the settings of a source. Kept for old clients. Says whether the settings can be read, and asks nobody. Saves nothing. The answer is JSON with `ok`, `id` and `note`, sent as `text/plain`.

**Send** [`SourceTest`](#sourcetest). The source.

| Status | What it says |
| --- | --- |
| `200` | The settings can be read. Whether readings come shows after setup. `text/plain`. |
| `422` | The request cannot be read. |

## Fields

The types the routes above take and answer with.

### `Credentials`

| Field | Type | What it is |
| --- | --- | --- |
| `username` | string |  |
| `password` | string | At least 8 characters for a new account. |

### `Done`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |

### `Session`

Who asks.

| Field | Type | What it is |
| --- | --- | --- |
| `user` | [`SessionUser`](#sessionuser) or null | Null for a caller who needs no account. |
| `auth_disabled` | boolean or null | Allowed because sign-in is off. Not always there. |
| `trusted_network` | boolean or null | Allowed because of the network the request came from. Not always there. |

### `SessionUser`

| Field | Type | What it is |
| --- | --- | --- |
| `id` | integer |  |
| `username` | string |  |
| `role` | string |  |

### `AccountMade`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `user_id` | integer |  |

### `SignInStatus`

| Field | Type | What it is |
| --- | --- | --- |
| `mode` | string | `required`, or `disabled` when sign-in is off. |
| `setup_complete` | boolean | There is an account. |
| `authenticated` | boolean | This caller may use the API. |

### `Tokens`

| Field | Type | What it is |
| --- | --- | --- |
| `tokens` | list of [`ApiToken`](#apitoken) |  |

### `ApiToken`

A token. The token itself cannot be read again.

| Field | Type | What it is |
| --- | --- | --- |
| `id` | integer |  |
| `name` | string |  |
| `created_at` | integer | When it was made, in seconds since 1970. |
| `last_used_at` | integer or null | When it was last used, in seconds since 1970; null when it never was. |

### `NewToken`

| Field | Type | What it is |
| --- | --- | --- |
| `name` | string | A name to know it by. |

### `TokenMade`

| Field | Type | What it is |
| --- | --- | --- |
| `token` | string | The token, which is shown this once. |
| `note` | string |  |

### `Restored`

The backup was accepted.

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `config_applied` | boolean | The configuration is in use. |
| `config_staged` | boolean | The configuration comes into use with the next start. |
| `db_staged` | boolean | The database comes into use with the next start. |
| `restart_required` | boolean |  |
| `restart_reasons` | list of string | Why, as sentences. |
| `bundle_manifest` | [`BackupManifest`](#backupmanifest) or null | What the backup says about itself; null in an old one. |
| `note` | string | What to do next, as a sentence. |

### `BackupManifest`

| Field | Type | What it is |
| --- | --- | --- |
| `service` | string |  |
| `version` | string |  |
| `created_at_epoch` | integer |  |
| `includes_db` | boolean |  |
| `includes_config` | boolean |  |
| `config_secrets_redacted` | boolean |  |

### `BackupStatus`

What the backups LocalSky makes by itself are doing.

| Field | Type | What it is |
| --- | --- | --- |
| `enabled` | boolean | Whether LocalSky makes backups by itself. |
| `hour` | integer | The hour of the nightly backup, 0 to 23, in the household's time. |
| `timezone` | string or null | The household's time zone by its IANA name; null when it is not known and the server's clock counts. |
| `every_hours` | number or null | Only where the environment asks for a backup every so many hours: then `hour` means nothing. |
| `keep` | integer | How many are kept. |
| `set_by` | list of string | The environment variables that decide in place of the settings. |
| `folder` | string | The folder they are written to, as the server names it. |
| `folder_problem` | string or null | Why the folder could not be read just now. |
| `last` | [`BackupFile`](#backupfile) or null | The newest complete one that is there; null without one. |
| `tried_epoch` | integer or null | When one was last tried; null before the first try. |
| `failure` | [`BackupProblem`](#backupproblem) or null | Why the last attempt gave none; null when it gave one. |
| `before_update` | [`BeforeUpdate`](#beforeupdate) or null | The copy of the history from before the last update that changed it. |
| `before_update_failure` | [`BackupProblem`](#backupproblem) or null | Why there is no such copy of the last update. |

### `BeforeUpdate`

The copy of the history from before an update.

| Field | Type | What it is |
| --- | --- | --- |
| `file` | string | Its name has the number of the last change the history had. |
| `made_epoch` | integer | When it was made, in Unix seconds. |
| `bytes` | integer | Its size. |
| `update_finished` | boolean | False while the update it was made for has not gone through. |
| `checked` | boolean | False when the start had no time left to check it. |

### `BackupProblem`

Why there is no file.

| Field | Type | What it is |
| --- | --- | --- |
| `at_epoch` | integer | When it happened, in Unix seconds. |
| `reason` | string | A sentence for the person who reads Settings. |

### `BackupFile`

A file in the folder of the backups.

| Field | Type | What it is |
| --- | --- | --- |
| `file` | string | Its name. |
| `made_epoch` | integer | When it was made, in Unix seconds. |
| `bytes` | integer | Its size. |

### `Restart`

| Field | Type | What it is |
| --- | --- | --- |
| `force` | boolean | Also while a zone runs. Its valve is closed at the start. `false` when left out. |

### `Restarting`

| Field | Type | What it is |
| --- | --- | --- |
| `mode` | string | Always `in_place`. |

### `SetupApplied`

| Field | Type | What it is |
| --- | --- | --- |
| `saved` | [`ConfigVersion`](api-routes-settings.md#configversion) |  |
| `first_setup` | boolean | There was no configuration before. |
| `restart_required` | boolean | Some of it works only after a restart. |
| `restart_reasons` | list of string | What that is, as sentences. |

### `FoundDevices`

What was found on the home network.

| Field | Type | What it is |
| --- | --- | --- |
| `tempest` | [`FoundTempest`](#foundtempest) |  |
| `ecowitt` | list of [`FoundGateway`](api-routes-devices.md#foundgateway) |  |
| `opensprinkler` | list of [`FoundController`](#foundcontroller) |  |
| `searched` | list of string | The networks that were searched; empty when this caller may not search. |
| `hears_broadcasts` | boolean | LocalSky can hear devices that announce themselves. |

### `FoundController`

An OpenSprinkler controller on the home network.

| Field | Type | What it is |
| --- | --- | --- |
| `vendor` | string | Always `opensprinkler`. |
| `ip` | string |  |
| `port` | integer |  |
| `firmware` | string or null | The firmware, where it says so without a password. |
| `password_required` | boolean | It asks for a password. |

### `FoundTempest`

| Field | Type | What it is |
| --- | --- | --- |
| `detected` | boolean | A station was heard lately. |
| `hub_serial` | string or null |  |
| `last_seen_epoch` | integer | When; 0 when never. |

### `SetupDraft`

What setup has so far.

| Field | Type | What it is |
| --- | --- | --- |
| `current_step` | [`WizardStep`](#wizardstep) |  |
| `config` | object | The configuration so far. Its passwords and keys are replaced by a mark. |
| `license_accepted` | boolean | The license was accepted. |
| `telemetry_choice` | boolean or null | Null as long as nobody has decided. |
| `water_supply` | [`WaterSupply`](#watersupply) or null | Where the water comes from; null as long as nobody has said. |
| `last_updated_epoch` | integer | When it was last saved. Send it back unchanged: a draft that was changed meanwhile is refused with 409. |
| `seeded_source_ids` | list of string | The weather services LocalSky put into it. |
| `sources_seeded_at` | (number, number) or null | The place they were chosen for, latitude and longitude. |
| `weather_only` | boolean | Weather only, without watering. |
| `based_on` | string or null | The revision the settings were at when this draft was started over a finished setup. Not always there. |

### `WizardStep`

The steps of setup, in order.

String. One of `welcome`, `location`, `sources`, `controllers`, `zones`, `llm`, `notifications`, `review`.

### `WaterSupply`

Where the water comes from.

String. One of `municipal`, `well`, `unsure`.

### `SetupDraftRequest`

What setup has so far.

| Field | Type | What it is |
| --- | --- | --- |
| `current_step` | [`WizardStep`](#wizardstep) |  |
| `config` | object | The configuration so far. Its passwords and keys are replaced by a mark. |
| `license_accepted` | boolean | The license was accepted. |
| `last_updated_epoch` | integer | When it was last saved. Send it back unchanged: a draft that was changed meanwhile is refused with 409. |
| `based_on` | string or null | The revision the settings were at when this draft was started over a finished setup. Can be left out. |
| `seeded_source_ids` | list of string | The weather services LocalSky put into it. Can be left out. |
| `sources_seeded_at` | (number, number) or null | The place they were chosen for, latitude and longitude. Can be left out. |
| `telemetry_choice` | boolean or null | Null as long as nobody has decided. Can be left out. |
| `water_supply` | [`WaterSupply`](#watersupply) or null | Where the water comes from; null as long as nobody has said. Can be left out. |
| `weather_only` | boolean | Weather only, without watering. `false` when left out. |

### `FoundPlace`

A place that fits.

| Field | Type | What it is |
| --- | --- | --- |
| `display_name` | string | The address. |
| `lat` | string | Latitude, as text. |
| `lon` | string | Longitude, as text. |
| `source` | string | Who knows it. One of `osm`, `census`. |

### `SoilProbeSearch`

| Field | Type | What it is |
| --- | --- | --- |
| `host` | string | The address of the gateway at home. |
| `source_id` | string | The id the source has or will have. `ecowitt_gw` when left out. |

### `FoundSoilProbes`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `channels` | list of [`FoundSoilProbe`](#foundsoilprobe) |  |

### `FoundSoilProbe`

A soil probe of the gateway.

| Field | Type | What it is |
| --- | --- | --- |
| `channel` | string | Its number at the gateway. |
| `id` | string | Its address, for `soil_probes` of a zone. |
| `moisture_pct` | number or null | What it measures now. |
| `battery_pct` | number or null | Its battery. |
| `temp_f` | number or null | Soil temperature. |
| `ec` | number or null | How salty the soil is, in uS/cm. |

### `ControllerTest`

| Field | Type | What it is |
| --- | --- | --- |
| `controller` | object | The controller as it would stand under `controllers` in the configuration. |

### `FoundStations`

| Field | Type | What it is |
| --- | --- | --- |
| `zones` | list of [`FoundStation`](#foundstation) |  |

### `FoundStation`

A zone the controller has.

| Field | Type | What it is |
| --- | --- | --- |
| `station_id` | string | For `controller_station` of a zone. |
| `name` | string |  |

### `SetupState`

| Field | Type | What it is |
| --- | --- | --- |
| `config_present` | boolean |  |
| `draft_present` | boolean |  |

### `ControllerTested`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean |  |
| `reachable` | boolean | It answered. |
| `master_enabled` | boolean or null | It is switched on; null when it does not say. |
| `water_level_pct` | number or null | Its seasonal adjustment; 100 changes nothing. |
| `zone_count` | integer |  |
| `firmware` | string or null |  |
| `discovered_device` | [`FoundRachio`](#foundrachio) or null | Only for Rachio without a `device_id`: the controller of the account. Not always there. |
| `rate_limit_remaining` | string or null | Only for Rachio: how many requests its service still allows today. Not always there. |

### `FoundRachio`

| Field | Type | What it is |
| --- | --- | --- |
| `device_id` | string | For `device_id` in the configuration. |
| `name` | string |  |
| `device_count` | integer | How many controllers the account has; this is the first. |

### `AiServiceTest`

| Field | Type | What it is |
| --- | --- | --- |
| `llm` | object | The AI service as it would stand under `llm` in the configuration. |

### `AiServiceTested`

| Field | Type | What it is |
| --- | --- | --- |
| `ok` | boolean | It answered. |
| `provider` | string |  |
| `model_loaded` | boolean or null |  |
| `provider_version` | string or null |  |
| `detail` | string or null | Why it did not work. |

### `SourceTest`

| Field | Type | What it is |
| --- | --- | --- |
| `source` | object | The source as it would stand under `sources` in the configuration. |
