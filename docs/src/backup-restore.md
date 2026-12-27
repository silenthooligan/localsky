# Backup and restore

A backup is one file with your settings and your history. LocalSky makes one every night by itself and keeps the newest three. You need to switch nothing on. Now and then, and before an update, download one too and keep it on another computer.

## See that it works

Open <kbd>Settings</kbd>, **Advanced**. Under **Backup and restore** you see:

| Name | What it says |
|---|---|
| **Last backup** | When the newest one was made, and its size, with a <kbd>Download</kbd> button. A dash means that the folder could not be read, and why |
| **Last problem** | Why the last try gave no backup. It is there only while there is a problem |
| **Folder** | Where the backups are |
| **Before the last update** | When the copy from before an update was made, and its file ([more](#go-back-after-an-update)) |

The times are those of your household, wherever you are. A new installation makes its first backup about ten minutes after LocalSky starts. If LocalSky was off at the time you chose, it makes that night's backup after the next start.

There you also choose the time, how many to keep, and whether LocalSky makes backups at all.

## What is in a backup

- Your settings, with every password and key in them
- Your history: watering, sensor readings and decisions
- Your LocalSky account, its tokens, and the devices that get phone alerts

What is **not** in it:

- Photos of your zones. If they matter to you, copy the folder `/data/site/photos/` yourself.
- The key for phone alerts. On another server LocalSky makes a new one, and each phone needs <kbd>Connect this device</kbd> once more under Settings, **Notifications**.
- The identity that Home Assistant knows this LocalSky by. On another server you pair it again.
- Radar pictures and other answers from outside services. LocalSky fetches them again.
- Passwords you did not type into LocalSky but gave its container as a variable, such as `${MQTT_PASSWORD}` in the settings file. Keep your Compose file and its `.env` file too.

> [!WARNING]
> The file contains your passwords and keys in readable form. Store it like a password, and never attach it to a public report.

## Where the backups are

They are in the folder `backups` inside LocalSky's data folder: `/data/backups` in the container. That is the same disk LocalSky runs on. If the disk breaks, the backups are gone with it, so keep one somewhere else:

- **Download one.** Under Settings, **Advanced**, <kbd>Download</kbd> beside **Last backup** gets the newest of the automatic ones, and <kbd>Download backup</kbd> makes one of this moment. Move the file to another computer.
- **Or let LocalSky write to another disk.** Mount a folder from there into the container and name it in `LOCALSKY_BACKUP_DIR` ([below](#with-variables-in-place-of-settings)). Give each LocalSky a folder of its own. Only the user LocalSky runs as, and an administrator, can open the files.

On Home Assistant OS the data folder belongs to the app and you cannot open it. Use <kbd>Download</kbd> beside **Last backup** there, or Home Assistant's own backups, which include LocalSky.

### When there is not enough room

Before it begins, LocalSky checks that the backup fits and leaves 100 MB free on the disk. In the data folder it needs twice the size of the file `irrigation.db` for a moment. If there is not enough room, it makes no backup, keeps the ones it has, says so in Settings, and tries again the next night.

An older backup goes only after a new one is complete and was read back. A backup that a power failure cut off is removed at the next start.

## Restore a backup

1. Open <kbd>Settings</kbd>, **Advanced**.
2. Under **Backup and restore**, press <kbd>Restore from bundle…</kbd> and pick the file.
3. Confirm with <kbd>Restore</kbd>.
4. Restart LocalSky.

LocalSky checks the file before it changes anything. Until the restart no new watering starts. A zone that is already running finishes, so stop it if you need to. After the restart, check your zones, your devices and the history.

To restore the last backup LocalSky made by itself, press <kbd>Download</kbd> beside **Last backup** first. An older one you copy out of its folder. The name has the date and time, in UTC:

```bash
docker exec localsky ls /data/backups
docker cp localsky:/data/backups/localsky-auto-backup-20261226-060000.tar.gz .
```

LocalSky takes files of up to 200 MB.

## I broke my config and the UI still loads

You do not need a backup for this. LocalSky keeps the settings as they were before each of the last 20 saves.

1. Open <kbd>Settings</kbd>, **Advanced**, and find **Earlier versions**.
2. Pick the time before the mistake and press <kbd>Go back</kbd>.

The present settings are kept in the list, so you can return to them. This does not touch the history.

## Go back after an update

An update can change how the history file is built, and an earlier LocalSky then refuses it. So before such an update LocalSky copies the file into `/data/backups`, on the same disk, and keeps that copy until the next update of that kind. The name is like `localsky-before-update-M0028.db`, where the number is the last change the file had.

The better way back is a full backup from before the update. Without one:

1. Find the copy to use. Settings, **Advanced** names it at **Before the last update**. If you cannot open Settings, look in the folder: take the newest file that ends in `.db.new`, which LocalSky leaves there when an update did not finish. If there is none, take the newest one that ends in `.db`.
2. Stop LocalSky.
3. Move `irrigation.db`, `irrigation.db-wal` and `irrigation.db-shm` from the data folder to another folder.
4. Copy the file from step 1 into the data folder and name it `irrigation.db`.
5. Start the earlier version.

What was recorded after the update is not in the copy. Your settings stay as they are. If the earlier version does not take them, put back an earlier version of them ([below](#settings-or-database-will-not-load)).

A start waits a minute at most for the copy and its check. If only the check was not done by then, the copy has `not-checked` in its name and Settings says so. It is complete, but nobody has made sure that it is sound, so the older copy stays beside it.

LocalSky updates without a copy when there is no room for it, or when copying takes longer than a minute, and says so in Settings. It needs twice the size of `irrigation.db` and 100 MB more: for the copy, and for the update itself.

## With variables in place of settings

The choice under Settings, **Advanced** is enough for most people. These variables in LocalSky's Docker settings win over it:

| Variable | What it does |
|---|---|
| `LOCALSKY_AUTO_BACKUP_HOURS` | A backup every so many hours, at no fixed time. `0` means none. It keeps the newest 7 unless the next variable says otherwise |
| `LOCALSKY_BACKUP_KEEP` | How many to keep |
| `LOCALSKY_BACKUP_DIR` | The folder. It has no place in Settings |

```yaml
environment:
  LOCALSKY_BACKUP_DIR: /backups
volumes:
  - /mnt/other-disk/localsky:/backups
```

When a variable decides, Settings shows its value and its name. To choose in Settings again, remove the variable and recreate the container.

- **Set the number before you remove it.** With `LOCALSKY_AUTO_BACKUP_HOURS` the newest 7 are kept, without it 3, and the next backup removes the ones over that number. While the variable is there, Settings has no field for it, so set `keep` under [`[persistence.backup]`](configuration.md#persistencebackup) in the settings file.
- **An old `.env` file can keep backups off.** Earlier examples had the line `LOCALSKY_AUTO_BACKUP_HOURS=0`, which means none. It counts only if your Compose file passes it to the container. Then remove that line.

## Move to another computer

1. Stop LocalSky on the old computer.
2. Copy its whole data folder to the new one. That keeps the photos and the pairing with Home Assistant. If you keep a push key outside this folder, copy it too.
3. Start LocalSky on the new computer and check zones, devices and history.
4. Do not start the old one again. Two LocalSkys on the same valves water twice.

With only a backup file you can restore on the new computer too. Then copy the photos yourself and pair Home Assistant again.

Never copy the data folder while LocalSky runs. The copy can miss the newest records.

## A restore was interrupted

If the power fails during a restore, LocalSky may refuse to start and say in its log that a restore is incomplete. It does so on purpose: half-restored settings could open the wrong valve. Restarting again does not help.

1. Stop LocalSky and copy the whole data folder. Do not delete anything in it.
2. Choose one complete set to go back to: a good backup, or the files with `.pre-restore.` in their name, which are your settings and history from before the restore. Do not mix the two.
3. Put back the settings, their ledger and the database together.
4. Move the marker and the files ending in `.restore` to another folder.
5. Start LocalSky. Check the log, the zones and the history before you let it water.

What each file is: [Files in the data folder](configuration.md#files-in-the-data-folder)

## Settings or database will not load

Copy the whole data folder and the error first. If only the settings are damaged, put back an earlier version from the folder `snapshots` together with its ledger. If the database is damaged, restore a good backup. The newest are in the folder `backups`. A new, empty database loses your history and your account, so it is the last resort.

## With commands

Backup endpoints need an [API token](authentication.md#create-a-token-for-an-integration) when sign-in is on.

```bash
# Download a backup
curl -f -OJ -H "Authorization: Bearer lsk_yourtoken" \
  http://localhost:8090/api/v1/backup

# Restore one, then restart
curl -f -X POST -H "Authorization: Bearer lsk_yourtoken" \
  -F bundle=@localsky-backup.tar.gz \
  http://localhost:8090/api/v1/backup/restore
docker restart localsky
```

What a restore does step by step: [Backup and restore in the API](api-admin.md#backup-and-restore)

What the backups LocalSky makes by itself are doing: [`GET /api/v1/backup/status`](api-admin.md#get-apiv1backupstatus)

### Test your restore

A backup is only proven once it was restored. This test runs in a separate container without a network, so it cannot reach your valves. Use the version you would restore into.

```bash
restore_test_dir=$(mktemp -d /tmp/localsky-restore-test.XXXXXX)
docker run -d --name localsky-test --network none \
  -v "$restore_test_dir:/data" \
  -e LOCALSKY_SMART_DRY_RUN=1 \
  -e LLM_ADVISOR_DISABLED=1 \
  ghcr.io/silenthooligan/localsky:VERSION_YOU_ARE_TESTING

# Wait until it answers, then restore from inside:
docker exec localsky-test curl -f http://127.0.0.1:8090/api/v1/health
docker cp localsky-backup-....tar.gz localsky-test:/tmp/restore-bundle.tar.gz
docker exec localsky-test curl -f -X POST \
  -F bundle=@/tmp/restore-bundle.tar.gz \
  http://127.0.0.1:8090/api/v1/backup/restore
docker restart localsky-test
docker logs localsky-test
docker exec localsky-test curl -f http://127.0.0.1:8090/api/v1/health
```

The log says whether the restore worked. Devices are offline in this test, which is expected. Remove it with `docker rm -f localsky-test`.
