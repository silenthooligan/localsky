# Changelog

What is new in LocalSky, in short: features, security and fixes. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.2.6] - 2026-12-29

### Changed

- Every form is easier to read and fill in
- Choose the unit a device reports in; no more factors to look up
- Every reading, reason and notification is in the units you chose
- An MQTT controller's zones are set up in its form
- Calmer pages in plain words, also in the guide
- The About page says what LocalSky is for and what this installation runs
- The LocalSky mark is redrawn
- The compose example is now in `examples/`. If you start it from a clone, keep your own copy beside your `data` folder.

### Fixed

- The rain limits on the Irrigation page are the ones LocalSky skips at
- OpenSprinkler takes the password you use in its app

## [1.2.5] - 2026-12-27

### Added

- ESPHome devices work as sprinkler controllers
- Automatic nightly backups
- Rachio runs that LocalSky missed while it was off
- Undo when you remove a source, bridge, zone or soil probe
- Most settings apply without a restart

### Security

- Backups can no longer be opened by other users of the computer
- Your home's location no longer appears in the log
- The published image is signed and lists its packages

### Fixed

- Watering continues after a restart
- More reliable stopping and valve checks
- Smaller fixes to radar, alerts, setup and phone pages

Going back to an older version needs a backup from before this update.

## [1.2.4] - 2026-12-25

### Added

- A shorter setup, with a weather-only path
- Notices when a controller, a source or the connection goes silent
- Faster pages and a much smaller database

### Fixed

- Network scan in Docker
- Smaller fixes to setup, tablets and wide screens

## [1.2.3] - 2026-12-25

### Added

- Radar pictures are kept on your server and shared by all your devices
- Bureau of Meteorology radar for Australia
- Test notifications for your phone or browser
- Undo for deleted rules, restrictions and schedules
- Faster pages and a smaller download

### Security

- Saved passwords and keys go only to the server they were saved for
- Logins inside addresses are hidden in Settings and the log

### Fixed

- Readings nobody reports show as unknown instead of 0
- Smaller fixes to radar, rain gauges, notifications and setup

## [1.2.2] - 2026-12-24

### Added

- Encrypted MQTT (TLS) and your own certificate authority
- Test notifications for ntfy and Slack
- Rain gauges that reset at a set time
- A calmer interface, with simpler Devices, Radar and Notifications settings

### Security

- Diagnostics no longer include logins or keys
- A saved ntfy token is used only with its own server

### Fixed

- Radar shows over the map again and stays visible after zooming
- Smaller fixes to setup, schedules and phone pages

## [1.2.1] - 2026-12-24

Not published. Everything in it is in 1.2.2.

## [1.2.0] - 2026-12-24

Not published. Everything in it is in 1.2.2.

## [1.1.3] - 2026-11-20

### Security

- Updated bundled libraries, including zlib (CVE-2026-85091)

### Fixed

- Removed soil probes stay removed
- Smaller fixes to setup

## [1.1.2] - 2026-11-10

### Fixed

- Devices shows every reading and keeps switched-off controllers
- Smaller fixes to MQTT, OpenWeather and the source forms

## [1.1.1] - 2026-11-09

### Security

- Updated the bundled SQLite (CVE-2026-119375)

### Fixed

- Clearer soil probe names
- Smaller fixes to MQTT and Sensors

## [1.1.0] - 2026-11-08

### Added

- Several soil probes per zone
- Set your location from the browser or on a map
- Better address search

### Security

- Updated network and encryption libraries

### Fixed

- Readings from several soil probes no longer mix

## [1.0.2] - 2026-10-10

### Fixed

- Day, night and cloud conditions match your location
- Sunrise schedules in every time zone and season
- Old or missing readings no longer pass as current

## [1.0.1] - 2026-10-05

### Added

- Notification settings per device, with quiet hours
- Optional rain, wind, temperature and lightning alerts
- Optional daily watering outlook

### Fixed

- Smaller fixes to notifications

## [1.0.0] - 2026-10-04

The first stable release.

### Added

- Quick Run for one, several or all zones
- Watering progress and Stop on every page
- New themes
- Clearer watering decisions, history and settings search

### Fixed

- Smaller fixes to Home Assistant OS, radar and history

## [0.9.3] - 2026-09-22

### Added

- The radar map follows your theme
- A reorganized guide

### Security

- Stricter checks before an image is published

### Fixed

- Smaller fixes to the demo and simulated controllers

## [0.9.2] - 2026-09-21

### Fixed

- Readings from Home Assistant recover after server errors
- Clearer error messages
- More reliable MQTT status

## [0.9.1] - 2026-09-21

### Added

- Extra forecast models and a forecast archive
- Forecast windows for Home Assistant automations

### Security

- Updated the encryption library (RUSTSEC-2026-0285)

### Fixed

- Safer shutoff on OpenSprinkler
- More accurate watering decisions and history

## [0.9.0] - 2026-09-13

### Added

- Today's result and tomorrow's plan at a glance
- Separate run and daily logs
- Safer backup and restore

### Fixed

- Missing readings stay unknown instead of 0
- Schedules and forecasts follow your local time
- More reliable starting and stopping

API 2.1: update the Home Assistant integration with this release.

## [0.8.1] - 2026-09-04

### Fixed

- The zone editor opens where you clicked
- A clearer notice about watering targets

## [0.8.0] - 2026-09-04

### Added

- Soil-based scheduling: each zone waters by its own soil
- The real soil deficit for every zone

### Fixed

- Metric units throughout
- Corrected soil and plant values
- Sandy yards no longer skip a week after one storm

## [0.7.22] - 2026-09-01

### Added

- Weekly target and sessions per week in the zone editor

### Changed

- LocalSky decides without Home Assistant helpers. Your values carry over, and nothing in Home Assistant is deleted.
- Run times on Home Assistant installations follow the weekly water budget

### Fixed

- Rain delay, vacation pause and soil deficit
- Zones that do not water say why

## [0.7.21] - 2026-08-29

### Added

- Pick a controller's zone from a list
- Connect all scanned zones in one step

### Fixed

- Zones that are not connected to a controller say so
- Safer zone editing

## [0.7.20] - 2026-08-29

### Fixed

- Zones on Rachio start reliably
- Clearer controller errors

API: failed watering actions return more specific status codes.

## [0.7.19] - 2026-08-29

### Added

- The menu shows how many zones have a tuning suggestion

### Fixed

- Notices, scan results and unsaved changes stay in view

## [0.7.18] - 2026-08-28

### Added

- Rachio finds your device by itself

### Changed

- Stopping one zone on Rachio, B-hyve or Rain Bird stops the whole device, and the app says so

### Fixed

- Zone scans and live runs on Rachio

## [0.7.17] - 2026-08-24

### Added

- Snooze or dismiss tuning suggestions
- A rain source for yards without a gauge

### Security

- Every release is scanned for known vulnerabilities

### Fixed

- Watering no longer exceeds the weekly target, so most runs get shorter
- Session spacing and rain records

## [0.7.16] - 2026-08-24

### Added

- A run limit for each zone
- A question before a zone is deleted
- Clearer tuning suggestions

## [0.7.15] - 2026-08-23

### Added

- A tuning report for each zone
- A scorecard for skipped watering
- Zone changes apply without a restart

## [0.7.14] - 2026-08-13

### Changed

- Forecast rain without a probability counts in full

### Fixed

- Values that were never measured show as unknown
- No weather from another city when no location is set

## [0.7.13] - 2026-08-12

### Fixed

- Weather services chosen in setup are saved
- Settings pages say why they could not load

## [0.7.12] - 2026-08-12

### Added

- A precipitation probability sensor

### Fixed

- Settings say why a save was refused

## [0.7.11] - 2026-08-11

### Added

- Hourly forecasts in Home Assistant, with integration 0.7.11

## [0.7.10] - 2026-08-08

### Added

- A sensor for the distance of the last lightning strike
- The guide opens from your own installation

### Fixed

- Lightning count and average distance. Check automations that use them.

## [0.7.9] - 2026-08-08

### Added

- Sign-in through your own reverse proxy
- A settings page for the watering engine

### Changed

- Zones water during each other's soak pauses by default. Turn this off if you water from a well.

### Fixed

- False restart notices

## [0.7.8] - 2026-08-08

### Added

- Zones can water during each other's soak pauses

### Fixed

- Corrected evapotranspiration values
- Days and schedules follow your time zone

## [0.7.7] - 2026-07-19

### Added

- Scheduled backups

### Security

- Stricter access to settings, backups and API tokens
- Limits on what a device can send

### Fixed

- Safer valve shutoff
- Weather sources recover by themselves

## [0.7.6] - 2026-07-05

### Fixed

- One missed reading no longer marks an Ecowitt gateway offline

## [0.7.5] - 2026-07-05

### Added

- Restart from inside the app

### Fixed

- Smaller fixes to soil probes and sources

## [0.7.4] - 2026-07-04

### Added

- Manage soil probes on Devices and Sensors

### Fixed

- Saving from the Home Assistant sidebar
- Faster Sensors and Devices pages

## [0.7.3] - 2026-07-04

### Added

- Remove soil probes, also from an Ecowitt gateway

### Fixed

- Navigation in the Home Assistant sidebar

## [0.7.2] - 2026-07-03

### Added

- Backup forecast providers, on by default
- Forecasts survive a restart
- Weather cards that fit your climate
- Your own Open-Meteo server

### Security

- Safer requests to your own servers

## [0.7.1] - 2026-07-02

### Security

- Passwords and keys are hidden in more places
- Safer restore and outbound requests

### Fixed

- Safer valve shutoff
- Home Assistant sensors on weather-only installations
- Better accessibility and faster pages

## [0.7.0] - 2026-07-01

The app, the integration and the Home Assistant app now share one version number.

### Added

- A backup order for every reading
- Your choice of units
- Weather without any hardware
- NOAA radar rain and Synoptic stations

### Fixed

- Rain that fell today counts for the next watering
- One faulty soil probe no longer decides the watering

## [0.5.0-beta.1] - 2026-06-22

### Added

- DIY and ESP32 controllers over HTTP or MQTT
- Skip and Force stay until you clear them
- A wind gust forecast sensor

### Fixed

- The installed app updates reliably

## [0.4.0-beta.3] - 2026-06-14

### Security

- Security fixes. Updating is recommended, above all if LocalSky can be reached from outside your network.

Behind a reverse proxy, set `trusted_proxies`.

## [0.4.0-beta.2] - 2026-06-14

### Added

- A Sensors page and guided sensor setup
- Flow metering
- Forms for every data source
- The guide inside the app

### Security

- Saved keys and tokens are no longer returned by the settings API

### Fixed

- Setup finishes on a new installation

## [0.4.0-beta.1] - 2026-06-13

### Added

- A choice of radar sources
- Weather alerts, storm tracks, wind and lightning on the map
- A choice of forecast model

## [0.3.0-beta.2] - 2026-06-11

### Added

- Works under a subpath behind a reverse proxy

### Fixed

- Zones and push notifications on new installations

## [0.3.0-beta.1] - 2026-06-11

### Added

- A searchable run log
- Watering rules you can edit
- Warnings for faulty soil probes
- A setting for how long history is kept

### Fixed

- Rain totals and duplicate runs

## [0.2.0-beta.1] - 2026-06-10

The first public release: weather and smart irrigation on your own hardware, without a cloud account or a subscription.

### Added

- Weather from your own station, with a forecast
- Watering by soil, grass and weather, with a reason for every decision
- Optional Home Assistant integration
- Sign-in, backups and a full guide

## [0.1.0]

The first LocalSky build.
