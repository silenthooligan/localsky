// The backups LocalSky makes by itself: one a night, on unless somebody turned
// it off, and the newest few are kept.
//
// [persistence.backup] in the settings says whether, in which hour and how many
// are kept, and a change counts at once. The environment wins where it says
// something:
//
//   LOCALSKY_AUTO_BACKUP_HOURS  a backup every so many hours; 0 for none
//   LOCALSKY_BACKUP_KEEP        how many are kept
//   LOCALSKY_BACKUP_DIR         the folder (without it: backups, beside the
//                               history file)
//
// A backup is the file that GET /api/v1/backup hands out, and a restore takes
// either. It holds the settings with their passwords, so the folder has to be
// as private as the data folder.
//
// Nothing half done counts. A backup is written under an unfinished name and
// gets its own only when the copied history passed SQLite's check and the
// finished file reads back to its end. Only then does an older one go. One that
// fails leaves the older ones where they are and its reason in the record that
// Settings shows, and the next is tried a night later.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};
use std::time::Duration;

use arc_swap::ArcSwap;
use rusqlite::{Connection, OpenFlags};
use tokio::sync::Mutex;

use crate::config::schema::{BackupConfig, PersistenceConfig};
use crate::config_files::FileConfigStore;
use crate::diagnostics::from_error;
use crate::model::backup::{BackupFile, BackupProblem, BackupStatus};
use crate::persistence::backup_record::BackupRecord;
use crate::persistence::bundle::{self, Contents, FreeSpace, NotMade, Removed};
use crate::persistence::{copy_for_backup, update_copy};
use crate::tasks::Tasks;

const HOURS: &str = "LOCALSKY_AUTO_BACKUP_HOURS";
const KEEP: &str = "LOCALSKY_BACKUP_KEEP";
const FOLDER: &str = "LOCALSKY_BACKUP_DIR";
/// How many are kept where the environment gives the hours and no number, as
/// before there were settings for it.
const KEEP_WITH_HOURS: u32 = 7;

/// The first look at whether one is due. A start has enough to do, and a clock
/// that was wrong has been set by then.
const FIRST_AFTER: Duration = Duration::from_secs(600);
const ROUND: Duration = Duration::from_secs(60);
/// A long history on a small computer takes minutes to copy and pack.
const STALE_AFTER: Duration = Duration::from_secs(2 * 3600);
/// How long a page waits for the folder, which can be on a network drive that
/// is away.
const FOLDER_ANSWERS_IN: Duration = Duration::from_secs(2);
const NO_ANSWER: &str = "The folder does not answer. Its disk may be away.";

const UNFINISHED: &str = ".tmp";
/// In the record while a backup is made, so it is what a power cut leaves.
const CUT_OFF: &str = "LocalSky stopped before the backup was complete.";

/// A file made here, with its moment in UTC. The name a download gets is
/// another one: what a person puts into the folder is never removed.
const NAME: &str = "localsky-auto-backup-%Y%m%d-%H%M%S.tar.gz";

/// When the automatic backup of this name was made; None for any other file.
fn made_at(name: &str) -> Option<i64> {
    if let Ok(made) = chrono::NaiveDateTime::parse_from_str(name, NAME) {
        return Some(made.and_utc().timestamp());
    }
    // Until 1.2.4 the name held the seconds.
    let seconds = name.strip_prefix("localsky-backup-")?;
    seconds.strip_suffix(".tar.gz")?.parse().ok()
}

/// The automatic backups of a folder, the newest first.
fn backups_in(folder: &Path) -> io::Result<Vec<(i64, PathBuf)>> {
    let files = bundle::files_named(folder, |name| made_at(name).is_some())?;
    let mut backups: Vec<_> = files
        .into_iter()
        .filter_map(|file| Some((made_at(file.file_name()?.to_str()?)?, file)))
        .collect();
    backups.sort_by(|a, b| b.cmp(a));
    Ok(backups)
}

/// Whether a file with the name of a backup is a whole one. Those of today got
/// their name for that. Until 1.2.4 a backup had its name from its first byte,
/// also one that a full disk or a restart cut off.
fn is_whole(file: &Path) -> io::Result<bool> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    Ok(name.starts_with("localsky-auto-backup-") || bundle::read_through(file)?.is_some())
}

/// What the environment says, None where it says nothing.
#[derive(Debug, Default, PartialEq)]
struct Environment {
    /// 0 or less for no backups.
    hours: Option<f64>,
    keep: Option<u32>,
    folder: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum When {
    Never,
    Nightly { hour: u32 },
    Every { hours: f64 },
}

impl Environment {
    fn read(var: impl Fn(&str) -> Option<String>) -> Self {
        let text = |name: &str| {
            let text = var(name)?.trim().to_string();
            (!text.is_empty()).then_some(text)
        };
        let unreadable = |name: &str| {
            tracing::warn!(name, "this variable is not a number; the settings decide");
        };
        let hours = text(HOURS).and_then(|text| {
            let hours = text.parse().ok().filter(|hours: &f64| hours.is_finite());
            hours.or_else(|| {
                unreadable(HOURS);
                None
            })
        });
        let keep = text(KEEP).and_then(|text| {
            let keep = text.parse().ok().filter(|keep: &u32| *keep > 0);
            keep.or_else(|| {
                unreadable(KEEP);
                None
            })
        });
        Self {
            hours,
            keep,
            folder: text(FOLDER).map(PathBuf::from),
        }
    }

    /// When a backup is made, and how many are kept.
    fn over(&self, settings: &BackupConfig) -> (When, u32) {
        let when = match self.hours {
            Some(hours) if hours > 0.0 => When::Every { hours },
            Some(_) => When::Never,
            None if settings.enabled => When::Nightly {
                hour: settings.hour,
            },
            None => When::Never,
        };
        let keep = match when {
            When::Every { .. } => KEEP_WITH_HOURS,
            _ => settings.keep,
        };
        (when, self.keep.unwrap_or(keep))
    }

    /// The variables that decide in place of a setting.
    fn set_by(&self) -> Vec<String> {
        let hours = self.hours.is_some().then_some(HOURS);
        let keep = self.keep.is_some().then_some(KEEP);
        hours.into_iter().chain(keep).map(String::from).collect()
    }
}

/// Whether it is time for one, `last` being when the last was made or tried.
/// `offset_at` is the household's distance from UTC at a moment, in seconds.
fn is_due(when: When, last: Option<i64>, now: i64, offset_at: impl Fn(i64) -> Option<i32>) -> bool {
    let Some(last) = last else {
        return when != When::Never;
    };
    match when {
        When::Never => false,
        When::Every { hours } => now - last >= (hours * 3600.0).max(60.0) as i64,
        When::Nightly { hour } => {
            // A night begins with the hour of the backup and lasts until the
            // next. Whoever was switched off in that hour makes it up later.
            let night = |epoch: i64| {
                let local = epoch + i64::from(offset_at(epoch).unwrap_or(0));
                (local - i64::from(hour) * 3600).div_euclid(86_400)
            };
            night(now) > night(last)
        }
    }
}

/// The automatic backups of this LocalSky.
#[derive(Clone)]
pub struct Backups(Arc<Shared>);

struct Shared {
    cfg_store: Arc<FileConfigStore>,
    /// None when the database did not open at the start.
    history: Option<Arc<Mutex<Connection>>>,
    database: PathBuf,
    settings: Arc<ArcSwap<PersistenceConfig>>,
    environment: Environment,
    folder: PathBuf,
    /// The public demo makes none: nothing in it is anybody's.
    demo: bool,
    free_space: FreeSpace,
    known: std::sync::Mutex<Known>,
}

struct Known {
    record: BackupRecord,
    /// As the folder was last read.
    newest: Option<BackupFile>,
}

impl Backups {
    /// `settings` is the live handle that a save of the settings writes to.
    pub fn new(
        cfg_store: Arc<FileConfigStore>,
        history: Option<Arc<Mutex<Connection>>>,
        database: PathBuf,
        settings: Arc<ArcSwap<PersistenceConfig>>,
        demo: bool,
    ) -> Self {
        let environment = Environment::read(|name| std::env::var(name).ok());
        Self(Arc::new(Shared {
            folder: environment
                .folder
                .clone()
                .unwrap_or_else(|| database.with_file_name("backups")),
            known: std::sync::Mutex::new(Known {
                record: BackupRecord::load(&database),
                newest: None,
            }),
            cfg_store,
            history,
            database,
            settings,
            environment,
            demo,
            free_space: bundle::free_space,
        }))
    }

    /// Make one whenever it is due, for as long as LocalSky runs.
    pub fn spawn(&self, tasks: &Tasks) {
        tasks.supervise(
            "backup",
            STALE_AFTER,
            self.clone(),
            |beat, own| async move {
                own.on_a_thread(Self::look_at_the_folder).await;
                tokio::time::sleep(FIRST_AFTER).await;
                loop {
                    beat.mark();
                    own.on_a_thread(|own| own.make_if_due(chrono::Utc::now().timestamp()))
                        .await;
                    tokio::time::sleep(ROUND).await;
                }
            },
        );
    }

    async fn on_a_thread(&self, work: impl FnOnce(&Self) + Send + 'static) {
        let own = self.clone();
        if let Err(error) = tokio::task::spawn_blocking(move || work(&own)).await {
            tracing::error!(
                failure = %from_error(&error, "automatic backup"),
                "the automatic backup stopped half way"
            );
            self.known().record = BackupRecord::load(&self.0.database);
        }
    }

    fn known(&self) -> MutexGuard<'_, Known> {
        self.0.known.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn plan(&self) -> (When, u32) {
        let (when, keep) = self.0.environment.over(&self.0.settings.load().backup);
        (if self.0.demo { When::Never } else { when }, keep)
    }

    /// Remove what a crash cut off, and find the newest whole backup. A folder
    /// that cannot be read now is read again when somebody asks.
    fn look_at_the_folder(&self) {
        let folder = &self.0.folder;
        let unfinished = bundle::files_named(folder, |name| {
            name.strip_suffix(UNFINISHED)
                .is_some_and(|name| made_at(name).is_some())
        });
        for file in unfinished.unwrap_or_default() {
            remove(&file, "an unfinished backup");
        }
        let _ = self.newest();
    }

    /// The newest whole backup that is in the folder now, or why the folder
    /// could not be read.
    fn newest(&self) -> Result<Option<BackupFile>, String> {
        let folder = &self.0.folder;
        let (before, gave_one) = {
            let known = self.known();
            let record = &known.record;
            let gave_one = record.attempted_epoch.is_some() && record.failure.is_none();
            (known.newest.clone(), gave_one)
        };
        if let Some(newest) = &before {
            match std::fs::metadata(folder.join(&newest.file)) {
                Ok(_) => return Ok(before),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(not_read(&error)),
            }
        }
        let backups = match backups_in(folder) {
            Ok(backups) => backups,
            // The first backup makes the folder.
            Err(error) if error.kind() == io::ErrorKind::NotFound && !gave_one => Vec::new(),
            Err(error) => return Err(not_read(&error)),
        };
        let found = backups
            .into_iter()
            .find(|(_, file)| is_whole(file).unwrap_or(false))
            .and_then(|(made, file)| described(made, &file));
        let mut known = self.known();
        // One that was made in the meantime is newer.
        if known.newest == before {
            known.newest = found;
        }
        Ok(known.newest.clone())
    }

    fn open_newest(&self) -> Result<Option<(File, BackupFile)>, String> {
        let Some(newest) = self.newest()? else {
            return Ok(None);
        };
        let file = File::open(self.0.folder.join(&newest.file)).map_err(|e| not_read(&e))?;
        Ok(Some((file, newest)))
    }

    /// Ask the folder something, and give up when it does not answer.
    async fn ask<T: Send + 'static>(
        &self,
        what: impl FnOnce(&Self) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let own = self.clone();
        let answer = tokio::task::spawn_blocking(move || what(&own));
        match tokio::time::timeout(FOLDER_ANSWERS_IN, answer).await {
            Ok(Ok(answer)) => answer,
            _ => Err(NO_ANSWER.to_string()),
        }
    }

    /// The last automatic backup, to hand out: the open file and what is known
    /// of it. None without one, and an error says why the folder could not be
    /// read.
    pub async fn last(&self) -> Result<Option<(File, BackupFile)>, String> {
        self.ask(Self::open_newest).await
    }

    fn make_if_due(&self, now: i64) {
        // Before the setup is done there is nothing to keep.
        if !self.0.cfg_store.is_initialized() {
            return;
        }
        let last = {
            let known = self.known();
            let made = known.newest.as_ref().map(|newest| newest.made_epoch);
            // One from the future was made while the clock was wrong.
            [known.record.attempted_epoch, made]
                .into_iter()
                .flatten()
                .filter(|at| *at <= now)
                .max()
        };
        let (when, keep) = self.plan();
        if is_due(when, last, now, crate::timeutil::DEPLOYMENT_OPS.offset_at) {
            self.make(now, keep);
        }
    }

    fn make(&self, now: i64, keep: u32) {
        let problem = |reason: String| {
            Some(BackupProblem {
                at_epoch: now,
                reason,
            })
        };
        let mut record = self.known().record.clone();
        record.attempted_epoch = Some(now);
        self.known().record = record.clone();
        record.failure = problem(CUT_OFF.to_string());
        record.save(&self.0.database);

        let made = self.write(now);
        record.failure = match &made {
            Ok(file) => {
                tracing::info!(file = %file.display(), "backup made");
                None
            }
            Err(why) => {
                tracing::warn!(
                    %why,
                    failure = why.failure().map(tracing::field::display),
                    "no backup was made; the older ones stay"
                );
                problem(why.to_string())
            }
        };
        record.save(&self.0.database);
        self.known().record = record;
        if let Ok(file) = made {
            self.known().newest = described(now, &file);
            self.remove_old(&file, keep);
        }
    }

    /// One backup, complete and checked, in the folder.
    fn write(&self, now: i64) -> Result<PathBuf, NotMade> {
        let own = &*self.0;
        let io = |error: io::Error| NotMade::io(&error);
        let sqlite = |error: rusqlite::Error| NotMade::sqlite(&error);

        let history = own.history.as_ref().ok_or(NotMade::NoHistory)?;
        // With a mistake in it the settings file starts no LocalSky, here or on
        // a new computer. The cause stays out of the log: it quotes the file.
        let settings = std::fs::read_to_string(own.cfg_store.path())
            .ok()
            .filter(|text| crate::config::loader::load_from_text(text).is_ok())
            .ok_or(NotMade::NoSettings)?;
        let ledger = bundle::read_if_there(own.cfg_store.ledger_path()).map_err(io)?;

        bundle::private_folder(&own.folder).map_err(io)?;
        // `copy_for_backup` has two copies of the history at one time, and a
        // packed one is never larger than the history.
        let size = bundle::database_size(&own.database);
        let beside = own.database.parent().unwrap_or(Path::new("."));
        bundle::room(beside, size.saturating_mul(2), own.free_space)?;
        bundle::room(&own.folder, size, own.free_space)?;

        let copy = format!("{}.sched-backup-{now}.tmp", own.database.display());
        let copy = Removed(copy.into());
        copy_for_backup(history, &copy.0.to_string_lossy())?;
        // Over a connection that only reads, SQLite would leave the CHECK rules
        // of the tables out of its check.
        let checked = Connection::open_with_flags(&copy.0, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(sqlite)
            .and_then(|copy| bundle::sound(&copy))?;
        if !checked {
            return Err(NotMade::Damaged);
        }

        let made = chrono::DateTime::from_timestamp(now, 0).unwrap_or_default();
        let name = made.format(NAME).to_string();
        let unfinished = Removed(own.folder.join(format!("{name}{UNFINISHED}")));
        let contents = Contents {
            settings: Some(&settings),
            ledger: ledger.as_deref(),
            history: Some(&copy.0),
        };
        bundle::write(&unfinished.0, &contents)?;
        let inside = bundle::read_through(&unfinished.0).map_err(io)?;
        let inside = inside.unwrap_or_default();
        let holds = |part: &str| inside.iter().any(|name| name == part);
        if !holds(bundle::SETTINGS) || !holds(bundle::HISTORY) {
            return Err(NotMade::Damaged);
        }
        let file = own.folder.join(name);
        bundle::publish(&unfinished.0, &file).map_err(io)?;
        Ok(file)
    }

    /// Keep the one just made and the newest whole ones before it.
    fn remove_old(&self, just_made: &Path, keep: u32) {
        let mut kept = 1;
        for (_, file) in backups_in(&self.0.folder).unwrap_or_default() {
            if file == just_made {
                continue;
            }
            match is_whole(&file) {
                Ok(true) if kept < keep => kept += 1,
                Ok(true) => remove(&file, "an old backup"),
                Ok(false) => remove(&file, "a backup that was cut off"),
                Err(error) => tracing::warn!(
                    file = %file.display(),
                    failure = %from_error(&error, "backup read"),
                    "an old backup could not be read; it stays"
                ),
            }
        }
    }

    /// What Settings shows.
    pub async fn status(&self) -> BackupStatus {
        let (when, keep) = self.plan();
        let (last, folder_problem) = match self.ask(Self::newest).await {
            Ok(last) => (last, None),
            Err(why) => (None, Some(why)),
        };
        let record = self.known().record.clone();
        BackupStatus {
            enabled: when != When::Never,
            hour: self.0.settings.load().backup.hour,
            timezone: crate::timeutil::timezone_name(),
            every_hours: match when {
                When::Every { hours } => Some(hours),
                _ => None,
            },
            keep,
            set_by: self.0.environment.set_by(),
            folder: self.0.folder.display().to_string(),
            folder_problem,
            last,
            tried_epoch: record.attempted_epoch,
            failure: record.failure,
            before_update: update_copy::kept(&self.0.database),
            before_update_failure: record.before_update_failure,
        }
    }
}

/// Why the folder could not be read, as the sentence Settings shows.
fn not_read(error: &io::Error) -> String {
    let failure = from_error(error, "backup folder read");
    tracing::warn!(%failure, "the folder of the backups could not be read");
    match error.kind() {
        io::ErrorKind::NotFound => "The folder is not there.",
        io::ErrorKind::PermissionDenied => "LocalSky is not allowed to read the folder.",
        _ => "The folder could not be read. The log of LocalSky has the cause.",
    }
    .to_string()
}

fn described(made_epoch: i64, file: &Path) -> Option<BackupFile> {
    Some(BackupFile {
        file: file.file_name()?.to_str()?.to_string(),
        made_epoch,
        bytes: std::fs::metadata(file).ok()?.len(),
    })
}

fn remove(file: &Path, what: &str) {
    match std::fs::remove_file(file) {
        Ok(()) => tracing::info!(file = %file.display(), "removed {what}"),
        Err(error) => tracing::warn!(
            file = %file.display(),
            failure = %from_error(&error, "backup removal"),
            "could not remove {what}"
        ),
    }
}

#[cfg(test)]
#[path = "backup_tests.rs"]
mod tests;
