# All routes

These pages list every route of the server and every field of its answers. They are built from the description the server gives of itself at `/api/v1/openapi.json`, which you can also [download](openapi-full.json) for a client generator. How to make a token and what a value means is in the [API reference](api.md).

Every address starts with `/api/v1`. "Who may ask" is one of these:

| Who may ask | What that means |
| --- | --- |
| Everybody | Answers without a token. |
| Signed in | Needs a token or a session when sign-in is on. |
| Signed in or at home | The same, and with sign-in off only this machine, the home network and trusted networks get an answer without a token. |
| Always signed in | Needs a token or a session, also at home and with sign-in off. |

A refusal is an [`Error`](api-routes-server.md#error) with the status of the route.

## Server routes

Which server this is, how it is doing, and what a report of a problem needs. [Details](api-routes-server.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /diagnostics`](api-routes-server.md#get-diagnostics) | Everything a report of a problem needs | Signed in or at home |
| [`GET /diagnostics/summary`](api-routes-server.md#get-diagnosticssummary) | A short summary for a public issue | Signed in or at home |
| [`GET /health`](api-routes-server.md#get-health) | How the server is doing | Everybody |
| [`GET /info`](api-routes-server.md#get-info) | Which server this is and which API it speaks | Everybody |
| [`GET /openapi.json`](api-routes-server.md#get-openapijson) | This description | Signed in |
| [`GET /updates`](api-routes-server.md#get-updates) | Whether a newer version is out | Signed in |

## Weather routes

The weather now, the forecast, what was recorded, and the layers of the map. [Details](api-routes-weather.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /forecast/archive`](api-routes-weather.md#get-forecastarchive) | The forecasts as they were given | Signed in |
| [`GET /forecast/bias`](api-routes-weather.md#get-forecastbias) | How right the forecast rain has been | Signed in |
| [`GET /forecast/snapshot`](api-routes-weather.md#get-forecastsnapshot) | The forecast in use | Signed in |
| [`GET /forecast/stream`](api-routes-weather.md#get-forecaststream) | The forecast in use, again with every change | Signed in |
| [`GET /forecast/tracks`](api-routes-weather.md#get-forecasttracks) | The extra forecast models | Signed in |
| [`GET /forecast/window`](api-routes-weather.md#get-forecastwindow) | Some hours of a forecast, with their sums | Signed in |
| [`GET /live/stream`](api-routes-weather.md#get-livestream) | Weather, watering and forecast on one connection | Signed in |
| [`GET /radar/frames/{provider}`](api-routes-weather.md#get-radarframesprovider) | The radar pictures of a source | Signed in or at home |
| [`GET /radar/precip`](api-routes-weather.md#get-radarprecip) | The rain of the next two hours over a map | Signed in |
| [`GET /radar/tiles`](api-routes-weather.md#get-radartiles) | Whether this server keeps radar pictures | Signed in or at home |
| [`GET /radar/tiles/{provider}/{tile}`](api-routes-weather.md#get-radartilesprovidertile) | One tile of a radar picture | Signed in or at home |
| [`GET /radar/tropical`](api-routes-weather.md#get-radartropical) | The tropical storms of the world | Signed in |
| [`GET /radar/windgrid`](api-routes-weather.md#get-radarwindgrid) | The wind over a map | Signed in |
| [`GET /snapshot`](api-routes-weather.md#get-snapshot) | The weather now | Signed in |
| [`GET /sources/openmeteo/models`](api-routes-weather.md#get-sourcesopenmeteomodels) | The forecast models to choose from | Signed in |
| [`GET /stream`](api-routes-weather.md#get-stream) | The weather now, again with every change | Signed in |
| [`GET /weather/history`](api-routes-weather.md#get-weatherhistory) | The recorded weather of the last hours | Signed in |
| [`GET /weather/readings`](api-routes-weather.md#get-weatherreadings) | What one source last sent | Signed in |

## Watering routes

What the zones do and why, starting and stopping them, and what was done. [Details](api-routes-watering.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /irrigation/accuracy`](api-routes-watering.md#get-irrigationaccuracy) | How often the decision was right about rain | Signed in |
| [`POST /irrigation/action`](api-routes-watering.md#post-irrigationaction) | Run and stop zones, pause, decide by hand | Signed in or at home |
| [`GET /irrigation/anomalies`](api-routes-watering.md#get-irrigationanomalies) | What AI finds unusual | Signed in |
| [`GET /irrigation/decisions`](api-routes-watering.md#get-irrigationdecisions) | Each change of the decision, and why | Signed in |
| [`GET /irrigation/explanation`](api-routes-watering.md#get-irrigationexplanation) | The decision, explained by AI | Signed in |
| [`GET /irrigation/export`](api-routes-watering.md#get-irrigationexport) | The history as a file | Signed in |
| [`GET /irrigation/history`](api-routes-watering.md#get-irrigationhistory) | What ran and what was decided | Signed in |
| [`POST /irrigation/notification-stop`](api-routes-watering.md#post-irrigationnotification-stop) | Stop the run a notification is about | Signed in or at home |
| [`GET /irrigation/quick-run`](api-routes-watering.md#get-irrigationquick-run) | The Quick Run now, or whether one can start | Signed in |
| [`POST /irrigation/quick-run`](api-routes-watering.md#post-irrigationquick-run) | Run some zones one after another | Signed in or at home |
| [`POST /irrigation/quick-run/stop`](api-routes-watering.md#post-irrigationquick-runstop) | Stop the Quick Run | Signed in or at home |
| [`GET /irrigation/shadow/diff`](api-routes-watering.md#get-irrigationshadowdiff) | Shadow mode, which is gone (old) | Signed in |
| [`GET /irrigation/shadow/snapshot`](api-routes-watering.md#get-irrigationshadowsnapshot) | Shadow mode, which is gone (old) | Signed in |
| [`POST /irrigation/simulate`](api-routes-watering.md#post-irrigationsimulate) | What the decision would be with other weather | Signed in |
| [`GET /irrigation/snapshot`](api-routes-watering.md#get-irrigationsnapshot) | The zones and the decision for the next run | Signed in |
| [`GET /irrigation/soil-invite`](api-routes-watering.md#get-irrigationsoil-invite) | Whether to offer watering by soil moisture | Signed in |
| [`POST /irrigation/soil-invite/dismiss`](api-routes-watering.md#post-irrigationsoil-invitedismiss) | Hide the offer to water by soil moisture | Signed in or at home |
| [`GET /irrigation/stream`](api-routes-watering.md#get-irrigationstream) | The state of the watering, again with every change | Signed in |
| [`GET /irrigation/tuning`](api-routes-watering.md#get-irrigationtuning) | Settings that could suit a zone better | Signed in |
| [`POST /irrigation/tuning/dismiss`](api-routes-watering.md#post-irrigationtuningdismiss) | Hide a suggestion | Signed in or at home |
| [`POST /irrigation/tuning/undismiss`](api-routes-watering.md#post-irrigationtuningundismiss) | Show the suggestions for a setting again | Signed in or at home |

## Zone routes

The settings of one zone. All the settings of a zone are part of the configuration. [Details](api-routes-zones.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`POST /config/zones/apply`](api-routes-zones.md#post-configzonesapply) | Take over a suggestion for a zone | Signed in or at home |
| [`POST /zones/photo`](api-routes-zones.md#post-zonesphoto) | Keep a picture for a zone | Signed in or at home |

## Device routes

What is connected, and the addresses devices send their readings to. [Details](api-routes-devices.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /devices`](api-routes-devices.md#get-devices) | Everything that is connected | Signed in |
| [`GET /devices/discover`](api-routes-devices.md#get-devicesdiscover) | Look for gateways on the home network | Signed in |
| [`POST /ingest/ecowitt`](api-routes-devices.md#post-ingestecowitt) | Readings from an Ecowitt gateway | Everybody |
| [`POST /ingest/webhook/{id}`](api-routes-devices.md#post-ingestwebhookid) | Readings from a device of your own | Everybody |
| [`GET /sensors/discovered`](api-routes-devices.md#get-sensorsdiscovered) | Every sensor that has sent something | Signed in |
| [`GET /sensors/inventory`](api-routes-devices.md#get-sensorsinventory) | The soil probes and flow meters | Signed in |
| [`GET /sensors/manifest`](api-routes-devices.md#get-sensorsmanifest) | The entities for Home Assistant | Signed in |
| [`GET /sensors/soil`](api-routes-devices.md#get-sensorssoil) | The soil probes to choose from | Signed in |
| [`POST /sensors/soil/remove`](api-routes-devices.md#post-sensorssoilremove) | Remove a soil probe | Signed in or at home |

## Settings routes

The configuration, the location and the notifications. [Details](api-routes-settings.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`GET /config`](api-routes-settings.md#get-config) | The configuration | Signed in |
| [`PUT /config`](api-routes-settings.md#put-config) | Save the whole configuration | Signed in or at home |
| [`GET /config/field_sources`](api-routes-settings.md#get-configfield_sources) | Which source gives which reading | Signed in |
| [`POST /config/preview`](api-routes-settings.md#post-configpreview) | Check a configuration without saving it | Signed in or at home |
| [`POST /config/put_back`](api-routes-settings.md#post-configput_back) | Put back a source, zone or soil probe that was removed | Signed in or at home |
| [`GET /config/raw`](api-routes-settings.md#get-configraw) | The configuration as text | Signed in or at home |
| [`PUT /config/raw`](api-routes-settings.md#put-configraw) | Save the configuration as text | Signed in or at home |
| [`POST /config/rollback`](api-routes-settings.md#post-configrollback) | Go back to a configuration from before | Signed in or at home |
| [`GET /config/schema`](api-routes-settings.md#get-configschema) | The fields of the configuration | Signed in |
| [`GET /config/snapshots`](api-routes-settings.md#get-configsnapshots) | The configurations from before | Signed in |
| [`GET /config/source_catalog`](api-routes-settings.md#get-configsource_catalog) | The weather services to choose from | Signed in |
| [`GET /config/validate`](api-routes-settings.md#get-configvalidate) | What is wrong with the saved configuration | Signed in |
| [`GET /location`](api-routes-settings.md#get-location) | Where the map starts | Signed in |
| [`GET /location/elevation`](api-routes-settings.md#get-locationelevation) | How high a place is | Signed in |
| [`GET /location/timezone`](api-routes-settings.md#get-locationtimezone) | The time zone of a place | Signed in |
| [`POST /notifications/test`](api-routes-settings.md#post-notificationstest) | Send a message by ntfy or Slack | Signed in or at home |
| [`POST /push/preferences`](api-routes-settings.md#post-pushpreferences) | Change what a browser wants to hear of | Signed in or at home |
| [`POST /push/preferences/read`](api-routes-settings.md#post-pushpreferencesread) | What a browser wants to hear of | Signed in or at home |
| [`GET /push/status`](api-routes-settings.md#get-pushstatus) | Whether browsers can get notifications | Signed in |
| [`POST /push/subscribe`](api-routes-settings.md#post-pushsubscribe) | Send notifications to a browser | Signed in or at home |
| [`POST /push/test`](api-routes-settings.md#post-pushtest) | Send a notification to one browser | Signed in or at home |
| [`POST /push/unsubscribe`](api-routes-settings.md#post-pushunsubscribe) | Send no more notifications to a browser | Signed in or at home |
| [`GET /push/vapid-key`](api-routes-settings.md#get-pushvapid-key) | The key a browser needs to subscribe | Signed in |

## Setup and backup routes

First setup, accounts and tokens, restart and backup. [Details](api-routes-setup.md)

| Route | What it is for | Who may ask |
| --- | --- | --- |
| [`POST /auth/login`](api-routes-setup.md#post-authlogin) | Sign in | Everybody |
| [`POST /auth/logout`](api-routes-setup.md#post-authlogout) | Sign out | Signed in |
| [`GET /auth/session`](api-routes-setup.md#get-authsession) | Who is signed in | Signed in |
| [`POST /auth/setup`](api-routes-setup.md#post-authsetup) | Make the first account | Everybody |
| [`GET /auth/status`](api-routes-setup.md#get-authstatus) | Whether sign-in is required | Everybody |
| [`GET /auth/tokens`](api-routes-setup.md#get-authtokens) | The API tokens | Signed in |
| [`POST /auth/tokens`](api-routes-setup.md#post-authtokens) | Make an API token | Always signed in |
| [`DELETE /auth/tokens/{id}`](api-routes-setup.md#delete-authtokensid) | Delete an API token | Always signed in |
| [`GET /backup`](api-routes-setup.md#get-backup) | Download a backup | Signed in or at home |
| [`GET /backup/last`](api-routes-setup.md#get-backuplast) | Download the last of those backups | Signed in or at home |
| [`POST /backup/restore`](api-routes-setup.md#post-backuprestore) | Restore a backup | Signed in or at home |
| [`GET /backup/snapshots`](api-routes-setup.md#get-backupsnapshots) | The configurations from before | Signed in or at home |
| [`GET /backup/status`](api-routes-setup.md#get-backupstatus) | The backups LocalSky makes by itself | Signed in or at home |
| [`POST /system/restart`](api-routes-setup.md#post-systemrestart) | Restart LocalSky | Signed in or at home |
| [`POST /wizard/apply`](api-routes-setup.md#post-wizardapply) | Finish setup | Signed in or at home |
| [`GET /wizard/discover`](api-routes-setup.md#get-wizarddiscover) | Look for devices on the home network | Signed in |
| [`GET /wizard/draft`](api-routes-setup.md#get-wizarddraft) | What setup has so far | Signed in |
| [`PUT /wizard/draft`](api-routes-setup.md#put-wizarddraft) | Save what setup has so far | Signed in or at home |
| [`DELETE /wizard/draft`](api-routes-setup.md#delete-wizarddraft) | Start setup again | Signed in or at home |
| [`GET /wizard/geocode`](api-routes-setup.md#get-wizardgeocode) | Look up an address | Signed in |
| [`POST /wizard/probe_soil`](api-routes-setup.md#post-wizardprobe_soil) | The soil probes of an Ecowitt gateway | Signed in |
| [`POST /wizard/scan_zones`](api-routes-setup.md#post-wizardscan_zones) | The zones a sprinkler controller has | Signed in |
| [`POST /wizard/seed_current`](api-routes-setup.md#post-wizardseed_current) | Start setup with the saved configuration | Signed in or at home |
| [`GET /wizard/state`](api-routes-setup.md#get-wizardstate) | Whether setup is finished or started | Signed in |
| [`POST /wizard/test_controller`](api-routes-setup.md#post-wizardtest_controller) | Ask a sprinkler controller whether it answers | Signed in |
| [`POST /wizard/test_llm`](api-routes-setup.md#post-wizardtest_llm) | Ask the AI service whether it answers | Signed in |
| [`POST /wizard/test_source`](api-routes-setup.md#post-wizardtest_source) | Check the settings of a source (old) | Signed in |
