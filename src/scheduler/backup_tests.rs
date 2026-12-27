//! The automatic backups on real files: when one is due, what is in it, and
//! that one that fails costs none of the older ones.

use super::*;
use crate::config::schema::Config;

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("localsky-auto-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let home = Self(dir);
        let mut cfg = Config::default();
        cfg.deployment.location.lat = 28.5;
        cfg.deployment.location.lon = -81.4;
        home.settings_file(&toml::to_string(&cfg).unwrap());
        home
    }

    fn settings_file(&self, text: &str) {
        std::fs::write(self.0.join("localsky.toml"), text).unwrap();
    }

    fn database(&self) -> PathBuf {
        self.0.join("irrigation.db")
    }

    fn folder(&self) -> PathBuf {
        self.0.join("backups")
    }

    /// As at a start, with a history of one run.
    fn backups(&self) -> Backups {
        let mut conn = Connection::open(self.database()).unwrap();
        crate::persistence::prepare_writer(&conn);
        crate::persistence::run_migrations(&mut conn).unwrap();
        conn.execute_batch(
            "INSERT OR REPLACE INTO upstream_cache VALUES ('wind', 'a viewed area', 1, 'answer');
             INSERT OR REPLACE INTO runs(zone_slug, start_epoch) VALUES ('fixture_yard', 123);",
        )
        .unwrap();
        self.with(Some(conn), PersistenceConfig::default(), |_| None, |_| None)
    }

    fn with(
        &self,
        history: Option<Connection>,
        settings: PersistenceConfig,
        var: impl Fn(&str) -> Option<String>,
        free_space: FreeSpace,
    ) -> Backups {
        Backups(Arc::new(Shared {
            cfg_store: Arc::new(FileConfigStore::new(self.0.join("localsky.toml"))),
            history: history.map(|conn| Arc::new(Mutex::new(conn))),
            database: self.database(),
            settings: Arc::new(ArcSwap::from_pointee(settings)),
            environment: Environment::read(var),
            folder: self.folder(),
            demo: false,
            free_space,
            known: std::sync::Mutex::new(Known {
                record: BackupRecord::load(&self.database()),
                newest: None,
            }),
        }))
    }

    /// The files in the folder of the backups, by name.
    fn files(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.folder())
            .into_iter()
            .flatten()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// What a copy leaves beside the history file when nothing cleans up.
    fn left_behind(&self) -> Vec<PathBuf> {
        bundle::files_named(&self.0, |name| {
            name.contains("backup-") && name.contains(".tmp")
        })
        .unwrap()
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        std::fs::create_dir_all(self.folder()).unwrap();
        std::fs::write(self.folder().join(name), bytes).unwrap();
    }

    fn recorded(&self) -> Option<String> {
        let record = BackupRecord::load(&self.database());
        record.failure.map(|problem| problem.reason)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 2025-12-26 01:00:00 in UTC, which is what the tests' offset leaves it at.
const ONE_AT_NIGHT: i64 = 1_766_710_800;
const DAY: i64 = 86_400;

fn name(epoch: i64) -> String {
    let made = chrono::DateTime::from_timestamp(epoch, 0).unwrap();
    made.format(NAME).to_string()
}

fn environment(hours: Option<&str>, keep: Option<&str>) -> Environment {
    Environment::read(|name| {
        let value = match name {
            HOURS => hours,
            KEEP => keep,
            _ => None,
        };
        value.map(str::to_string)
    })
}

#[test]
fn a_new_installation_and_an_older_settings_file_get_a_backup_every_night() {
    for settings in ["", "[persistence]\nretention_days = 30\n"] {
        let cfg: Config = toml::from_str(settings).unwrap();
        let plan = environment(None, None).over(&cfg.persistence.backup);
        assert_eq!(plan, (When::Nightly { hour: 1 }, 3), "{settings:?}");
    }
}

#[test]
fn the_environment_decides_where_it_says_something() {
    let on = BackupConfig {
        enabled: true,
        hour: 4,
        keep: 5,
    };
    let off = BackupConfig {
        enabled: false,
        ..on.clone()
    };
    let every = |hours| When::Every { hours };
    let nightly = When::Nightly { hour: 4 };
    for (hours, keep, settings, plan, set_by) in [
        // As before there were settings for it.
        (Some("24"), None, &off, (every(24.0), 7), &[HOURS][..]),
        (Some("6"), Some("2"), &on, (every(6.0), 2), &[HOURS, KEEP]),
        (Some("0"), None, &on, (When::Never, 5), &[HOURS]),
        (Some("-1"), None, &on, (When::Never, 5), &[HOURS]),
        // It says how many and leaves the rest to the settings.
        (None, Some("9"), &on, (nightly, 9), &[KEEP]),
        (None, Some("9"), &off, (When::Never, 9), &[KEEP]),
        // Empty, or not a number: as if it were not there.
        (Some(""), Some(" "), &on, (nightly, 5), &[]),
        (Some("daily"), Some("0"), &on, (nightly, 5), &[]),
        (Some("NaN"), Some("-3"), &off, (When::Never, 5), &[]),
    ] {
        let environment = environment(hours, keep);
        assert_eq!(environment.over(settings), plan, "{hours:?} {keep:?}");
        assert_eq!(environment.set_by(), set_by, "{hours:?} {keep:?}");
    }
}

#[test]
fn the_hour_is_the_household_s_and_a_missed_night_is_made_up() {
    use chrono::{Offset, TimeZone};
    let offset_at = |epoch| {
        let utc = chrono::Utc.timestamp_opt(epoch, 0).single()?;
        let local = utc.with_timezone(&chrono_tz::America::New_York);
        Some(local.offset().fix().local_minus_utc())
    };
    let at = |text: &str| {
        let local = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        let zone = chrono_tz::America::New_York;
        // Of an hour that comes twice, the second.
        zone.from_local_datetime(&local)
            .latest()
            .unwrap()
            .timestamp()
    };
    let nightly = When::Nightly { hour: 1 };
    let due = |when, last: &str, now: &str| is_due(when, Some(at(last)), at(now), offset_at);

    assert!(is_due(nightly, None, at("2026-07-01 15:00"), offset_at));
    assert!(!is_due(
        When::Never,
        None,
        at("2026-07-01 15:00"),
        offset_at
    ));
    // Until one at night the day before goes on.
    assert!(!due(nightly, "2026-07-01 15:00", "2026-07-02 00:59"));
    assert!(due(nightly, "2026-07-01 15:00", "2026-07-02 01:00"));
    assert!(!due(nightly, "2026-07-02 01:00", "2026-07-03 00:59"));
    // Switched off at one: it is made up as soon as LocalSky runs.
    assert!(due(nightly, "2026-07-02 01:00", "2026-07-03 08:30"));
    // The hour that comes twice and the one that is not there.
    let first_one = at("2026-11-01 01:00") - 3600;
    assert!(!is_due(
        nightly,
        Some(first_one),
        at("2026-11-01 01:00"),
        offset_at
    ));
    let two = When::Nightly { hour: 2 };
    assert!(due(two, "2026-03-07 02:00", "2026-03-08 03:00"));

    let six = When::Every { hours: 6.0 };
    assert!(!due(six, "2026-07-01 15:00", "2026-07-01 20:59"));
    assert!(due(six, "2026-07-01 15:00", "2026-07-01 21:00"));
    let too_often = When::Every { hours: 0.0001 };
    assert!(!is_due(too_often, Some(100), 159, offset_at));
    assert!(is_due(too_often, Some(100), 160, offset_at));
}

#[test]
fn a_backup_holds_the_settings_the_ledger_and_the_history() {
    let home = Home::new("contents");
    let backups = home.backups();
    let ledger = home.0.join("localsky.ledger.toml");
    std::fs::write(ledger, "# the ledger\n").unwrap();
    backups.make_if_due(ONE_AT_NIGHT);

    assert_eq!(
        home.files(),
        ["localsky-auto-backup-20251226-010000.tar.gz"]
    );
    assert_eq!(home.recorded(), None);
    assert_eq!(home.left_behind(), Vec::<PathBuf>::new());

    let file = std::fs::File::open(home.folder().join(name(ONE_AT_NIGHT))).unwrap();
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
    let unpacked = home.0.join("unpacked");
    archive.unpack(&unpacked).unwrap();
    let text = |name: &str| std::fs::read(unpacked.join(name)).unwrap();
    let settings = std::fs::read(home.0.join("localsky.toml")).unwrap();
    assert_eq!(text("localsky.toml"), settings, "with every password");
    assert_eq!(text("localsky.ledger.toml"), b"# the ledger\n");
    let history = text("irrigation.db");
    let holds = |what: &[u8]| history.windows(what.len()).any(|part| part == what);
    assert!(holds(b"fixture_yard"), "the history is in it");
    assert!(!holds(b"a viewed area"), "a kept outside answer is not");
    let restorable = crate::persistence::restore_probe::probe_localsky_db(
        &unpacked.join("irrigation.db").to_string_lossy(),
    );
    assert!(restorable.is_ok(), "a restore takes it");

    // The night is done.
    backups.make_if_due(ONE_AT_NIGHT + 60);
    assert_eq!(home.files().len(), 1);
}

#[test]
fn a_copy_that_fails_its_check_is_no_backup_and_costs_none() {
    let home = Home::new("damaged");
    let backups = home.backups();
    backups.make(ONE_AT_NIGHT, 1);
    // A value no table allows is what the check finds without a damaged disk.
    {
        let conn = backups.0.history.as_ref().unwrap().blocking_lock();
        conn.execute_batch(
            "CREATE TABLE checked(value INTEGER CHECK (value > 0));
             PRAGMA ignore_check_constraints = ON;
             INSERT INTO checked VALUES (-1);
             PRAGMA ignore_check_constraints = OFF;",
        )
        .unwrap();
    }
    backups.make(ONE_AT_NIGHT + DAY, 1);

    assert_eq!(home.files(), [name(ONE_AT_NIGHT)], "the older one stays");
    assert_eq!(home.recorded(), Some(NotMade::Damaged.to_string()));
    assert_eq!(home.left_behind(), Vec::<PathBuf>::new());
}

#[test]
fn without_room_no_backup_begins_and_settings_say_why() {
    let home = Home::new("room");
    home.backups().make(ONE_AT_NIGHT, 3);
    let conn = Connection::open(home.database()).unwrap();
    let full = home.with(
        Some(conn),
        PersistenceConfig::default(),
        |_| None,
        |_| Some(50_000_000),
    );
    full.look_at_the_folder();
    // Nothing is written, so a file in the way of the copy is not touched.
    let next = ONE_AT_NIGHT + DAY;
    let in_the_way = home
        .0
        .join(format!("irrigation.db.sched-backup-{next}.tmp"));
    std::fs::write(&in_the_way, "here before").unwrap();
    full.make_if_due(next);

    assert_eq!(home.files(), [name(ONE_AT_NIGHT)]);
    assert_eq!(std::fs::read(&in_the_way).unwrap(), b"here before");
    let reason = home.recorded().unwrap();
    assert!(reason.starts_with("There is not enough room"), "{reason}");
    assert!(reason.contains("50 MB"), "{reason}");

    // It is tried again the next night, not each minute and not at each start.
    let again = home.backups();
    again.look_at_the_folder();
    again.make_if_due(next + 60);
    assert_eq!(home.files().len(), 1);
    again.make_if_due(next + DAY);
    assert_eq!(home.files().len(), 2);
    assert_eq!(home.recorded(), None, "one that works clears the reason");
}

#[test]
fn an_unfinished_backup_is_removed_at_the_next_start() {
    let home = Home::new("leftover");
    let unfinished = format!("{}.tmp", name(ONE_AT_NIGHT));
    home.put(&unfinished, b"cut off");
    home.put("notes.tar.gz.tmp", b"somebody's own");
    home.backups().look_at_the_folder();
    assert_eq!(home.files(), ["notes.tar.gz.tmp"]);
}

#[test]
fn only_whole_backups_count_and_a_person_s_own_files_stay() {
    let home = Home::new("old");
    let backups = home.backups();
    backups.make(ONE_AT_NIGHT, 1);
    let whole = std::fs::read(home.folder().join(name(ONE_AT_NIGHT))).unwrap();
    std::fs::remove_file(home.folder().join(name(ONE_AT_NIGHT))).unwrap();
    // As a release before 1.2.5 named them: three whole ones, and one that a
    // full disk cut off.
    let before = |days: i64| format!("localsky-backup-{}.tar.gz", ONE_AT_NIGHT - days * DAY);
    for days in 1..=3 {
        home.put(&before(days), &whole);
    }
    home.put(&before(0), &whole[..whole.len() / 2]);
    let download = "localsky-backup-1.2.4-20251201-120000.tar.gz";
    home.put(download, &whole);

    backups.look_at_the_folder();
    let newest = backups.known().newest.clone().unwrap();
    assert_eq!(newest.file, before(1), "the cut off one is no backup");

    backups.make(ONE_AT_NIGHT + DAY, 3);
    let mut expected = vec![
        name(ONE_AT_NIGHT + DAY),
        before(1),
        before(2),
        download.to_string(),
    ];
    expected.sort();
    assert_eq!(home.files(), expected);
}

#[test]
fn a_backup_that_could_not_be_restored_is_not_made() {
    let home = Home::new("nothing");
    // The database did not open at the start.
    let without = home.with(None, PersistenceConfig::default(), |_| None, |_| None);
    without.make(ONE_AT_NIGHT, 3);
    assert_eq!(home.recorded(), Some(NotMade::NoHistory.to_string()));

    let backups = home.backups();
    home.settings_file("this is no settings file");
    backups.make(ONE_AT_NIGHT, 3);
    assert_eq!(home.recorded(), Some(NotMade::NoSettings.to_string()));
    assert_eq!(home.files(), [""; 0]);

    // Before the setup there is no settings file, and nothing went wrong.
    let home = Home::new("setup");
    let backups = home.backups();
    std::fs::remove_file(home.0.join("localsky.toml")).unwrap();
    backups.make_if_due(ONE_AT_NIGHT);
    assert_eq!((home.files().len(), home.recorded()), (0, None));
}

#[test]
fn a_backup_that_takes_localsky_down_is_recorded_and_not_tried_at_every_start() {
    let home = Home::new("cut-off");
    // As the disk is left by a power cut in the middle of `make`.
    BackupRecord {
        attempted_epoch: Some(ONE_AT_NIGHT),
        failure: Some(BackupProblem {
            at_epoch: ONE_AT_NIGHT,
            reason: CUT_OFF.to_string(),
        }),
        before_update_failure: None,
    }
    .save(&home.database());
    let backups = home.backups();
    backups.look_at_the_folder();
    backups.make_if_due(ONE_AT_NIGHT + 600);
    assert_eq!(home.files(), [""; 0]);
    assert_eq!(home.recorded(), Some(CUT_OFF.to_string()));
}

#[tokio::test]
async fn settings_show_the_last_backup_and_what_the_environment_decides() {
    let home = Home::new("status");
    let settings = PersistenceConfig {
        backup: BackupConfig {
            enabled: true,
            hour: 4,
            keep: 5,
        },
        ..Default::default()
    };
    drop(home.backups());
    let conn = Connection::open(home.database()).unwrap();
    let keep_two = |name: &str| (name == KEEP).then(|| "2".to_string());
    let backups = home.with(Some(conn), settings, keep_two, |_| None);
    let before = backups.status().await;
    assert_eq!(before.last, None);
    assert_eq!((before.enabled, before.hour, before.keep), (true, 4, 2));
    assert_eq!(before.set_by, [KEEP]);
    assert_eq!(before.folder, home.folder().display().to_string());

    let own = backups.clone();
    tokio::task::spawn_blocking(move || own.make(ONE_AT_NIGHT, 2))
        .await
        .unwrap();
    let after = backups.status().await;
    let last = after.last.unwrap();
    assert_eq!(last.file, name(ONE_AT_NIGHT));
    assert_eq!(last.made_epoch, ONE_AT_NIGHT);
    let file = home.folder().join(&last.file);
    assert_eq!(last.bytes, std::fs::metadata(&file).unwrap().len());
    assert_eq!(after.failure, None);

    // An older one is the last when the newest is taken away by hand, and
    // without any nothing says that there is one.
    home.put(&name(ONE_AT_NIGHT - DAY), b"an older one");
    std::fs::remove_file(file).unwrap();
    let last = backups.status().await.last.unwrap();
    assert_eq!(last.file, name(ONE_AT_NIGHT - DAY));
    std::fs::remove_file(home.folder().join(&last.file)).unwrap();
    let none = backups.status().await;
    assert_eq!((none.last, none.folder_problem), (None, None));
    assert_eq!(none.tried_epoch, Some(ONE_AT_NIGHT));

    // The switch in Settings counts at once.
    let mut off = PersistenceConfig::default();
    off.backup.enabled = false;
    backups.0.settings.store(Arc::new(off));
    assert!(!backups.status().await.enabled);
}

#[tokio::test]
async fn a_folder_that_cannot_be_read_is_not_one_without_backups() {
    let home = Home::new("away");
    let backups = home.backups();
    // Before the first backup nobody has made the folder yet.
    let new = backups.status().await;
    assert_eq!((new.last, new.folder_problem), (None, None));
    assert_eq!(new.tried_epoch, None);
    assert!(backups.last().await.unwrap().is_none());

    let own = backups.clone();
    tokio::task::spawn_blocking(move || own.make(ONE_AT_NIGHT, 3))
        .await
        .unwrap();
    // The network drive is away at a start, and comes back.
    let away = home.0.join("away");
    std::fs::rename(home.folder(), &away).unwrap();
    let started = home.backups();
    started.look_at_the_folder();
    let status = started.status().await;
    assert_eq!(status.last, None);
    let why = status.folder_problem.unwrap();
    assert_eq!(why, "The folder is not there.");
    assert_eq!(started.last().await.unwrap_err(), why);

    std::fs::rename(&away, home.folder()).unwrap();
    let status = started.status().await;
    assert_eq!(status.folder_problem, None);
    assert_eq!(status.last.unwrap().file, name(ONE_AT_NIGHT));
}

/// It has every password in it, also on a network drive that others can reach.
#[cfg(unix)]
#[test]
fn only_localsky_can_open_a_backup() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new("private");
    home.backups().make(ONE_AT_NIGHT, 3);
    let rights = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(rights(&home.folder()), 0o700);
    assert_eq!(rights(&home.folder().join(name(ONE_AT_NIGHT))), 0o600);
}
