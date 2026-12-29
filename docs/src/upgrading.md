# Updating

Save a backup, update LocalSky, then update the Home Assistant integration if you use it. Read the [release notes](https://github.com/silenthooligan/localsky/releases) for the version you are installing.

## Before updating

1. Open <kbd>Settings</kbd>, **Advanced**, **Backup and restore**, and press <kbd>Download backup</kbd>.
2. Keep the file on another computer.

LocalSky also makes a backup every night, and one copy of the history right before an update changes it. Both are on the same disk as LocalSky.

Zone photos and the Web Push private key are not in the backup. Copy them yourself if you need them.

Record your current image tag and deployment settings. For predictable upgrades, pin a released image such as `ghcr.io/silenthooligan/localsky:{{LOCALSKY_VERSION}}`.

## Docker Compose

Change the image tag in your Compose file, preserving the existing volume, network, ports, and environment. Then:

```bash
docker compose pull
docker compose up -d
docker compose logs --tail=100 localsky
```

For a container created with `docker run`, recreate it with your original options and the new image. Reuse the same persistent data mount. Do not replace a host-network installation with a bridge-network example if it receives local broadcasts.

## Home Assistant OS

Take an HA backup, update the **LocalSky app**, and inspect its log. Open LocalSky and verify the server version. Update the optional **companion integration** afterward, under Settings, **Updates**.

The app hosts the server. The companion integration connects HA to that server; updating one does not update the other.

## Verify the update

Open <kbd>About</kbd> in the menu. It shows the new version. Then look at:

- Settings, **Devices**: every device is on and has a new report.
- Settings, **Zones**: no zone says **No station**.
- <kbd>Irrigation</kbd>: today and tomorrow are there.
- Home Assistant, if you use it: the LocalSky entities have values.

Programs can read the version at `GET /api/v1/info`.

## Config and database migrations

LocalSky migrates supported older data at startup. Config schema version and migration records are maintained separately in `localsky.toml` and `localsky.ledger.toml`; keep the pair together. SQLite migrations apply in order.

A migration failure is a reason to preserve the files and investigate the logged version and error. Do not delete the migration ledger or edit schema numbers to bypass it.

## Roll back

Use the previous image **with the backup made before the upgrade**. Database migrations are not reversed by changing an image tag, and newer configuration may not load in an older server. Without such a backup, use [the copy LocalSky made before the update](backup-restore.md#go-back-after-an-update).

Stop watering, stop the service, preserve the current data, and restore a complete compatible set. The [recovery guide](backup-restore.md) covers validation and pending-restore markers.

For a settings mistake, config snapshots may be enough. They restore configuration only; they do not roll back the image or database.

## Update notifications

Automatic installation is not built into LocalSky. Server-side release checks are optional:

```toml
[updates]
check_enabled = true
```

This checks the public version manifest about daily. The request includes the running version in its User-Agent. The switch **Check for new releases** under Settings, **Advanced** is separate: it belongs to one browser.

[Backup and restore](backup-restore.md) · [Troubleshooting](troubleshooting.md)
