# Advanced settings

Settings, **Advanced** has the backup, more detail for those who want it, and the settings file. Most households only need the backup.

## Nerd mode

**Nerd mode** shows soil estimates, the watering math and every rule check. It belongs to this browser and changes nothing about the watering.

## Kiosk mode

**Kiosk mode** hides the watering and editing controls in this browser, for a tablet on the wall. It is not a lock. To keep people out, use a [login](authentication.md).

## Backup and restore

LocalSky makes a backup every night. Here you see when the last one was made, choose the time and how many to keep, and download or restore one. [Backup guide](backup-restore.md)

## Raw configuration

The TOML editor exposes settings beyond the standard forms. Saves validate the configuration and retain snapshots. A change can affect watering or require a restart; read the resulting message before leaving the page. A secret left as `***redacted***` keeps its saved value. If you change the address it is sent to, enter the secret again in the same change; LocalSky refuses the save otherwise ([Saved secrets](configuration.md#saved-secrets)).

Use the [configuration reference](configuration.md) for fields and [backup guide](backup-restore.md) before recovery work.

## Source and API diagnostics

Source status is in Settings, **Devices**.

Use `/api/v1/info` to identify the server, health for component status, and diagnostics for a report. [Error codes](source-errors.md) and [API errors](api-errors.md) explain the detail to preserve.

## Release checks

**Check for new releases** asks once a day whether there is a new version, for this browser. It does not install anything.

[Update LocalSky](upgrading.md)
