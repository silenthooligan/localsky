//! The copy of the history file from before an update changed it.
//!
//! An update can change how the file is laid out, and an earlier LocalSky then
//! refuses it (`runner::run`). So before the first change of a start the file is
//! copied whole into the folder `backups` beside it, under the name of the last
//! migration it had. Whoever has to go back puts that copy in the place of the
//! file.
//!
//! One copy is kept. The new one is complete and checked before the update
//! begins, and takes the place of the one before it when the update has gone
//! through. An update that stopped half way goes on at the next start, where the
//! file is already changed: then the copy of the first start stays the one.
//!
//! Nothing here keeps LocalSky from starting. Without room, or when copying
//! takes too long, the update goes on without a copy, and the log and Settings
//! say so. When only the check takes too long, the complete copy stays under a
//! name that says so. Nobody knows whether it is sound, so it removes no other
//! copy: those stay until one that was checked takes their place.
//!
//! The kept answers of outside services stay in this copy, unlike in a backup
//! (`copy_for_backup`): it does not leave the disk that the file itself is on,
//! and a start should not wait for more than it has to.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::backup::{Backup, StepResult};
use rusqlite::Connection;

use crate::model::backup::{BackupProblem, BeforeUpdate};

use super::backup_record::BackupRecord;
use super::bundle::{self, FreeSpace, NotMade, Removed};

/// How long a start waits for the copy and its check.
pub(super) const LIMIT: Duration = Duration::from_secs(60);
/// Pages copied between two looks at the clock.
const STEP: i32 = 2_000;

/// The name of a copy: this, the migration, whether there was no time to check
/// it, and one of the endings.
const BEGINS: &str = "localsky-before-update-";
const NOT_CHECKED: &str = "-not-checked";
const KEPT: &str = ".db";
/// Complete, and the update it was made for has not gone through.
const WAITING: &str = ".db.new";
const UNFINISHED: &str = ".db.tmp";

/// The folder is always beside the history file. Another one that is set for
/// the backups can be on the network, and a start must not wait for that.
fn folder(database: &Path) -> PathBuf {
    database.with_file_name("backups")
}

/// The migration in the name of a copy with this ending.
fn migration<'a>(copy: &'a Path, ending: &str) -> Option<&'a str> {
    let name = copy.file_name()?.to_str()?;
    let from = name.strip_prefix(BEGINS)?.strip_suffix(ending)?;
    Some(from.strip_suffix(NOT_CHECKED).unwrap_or(from))
}

fn is_checked(copy: &Path) -> bool {
    let name = copy.file_name().unwrap_or_default();
    !name.to_string_lossy().contains(NOT_CHECKED)
}

fn copies(folder: &Path, ending: &str) -> Vec<PathBuf> {
    bundle::files_named(folder, |name| migration(Path::new(name), ending).is_some())
        .unwrap_or_default()
}

/// The copy to go back to, for Settings: the one from before an update that has
/// not gone through, or else from before the last one that did.
pub fn kept(database: &Path) -> Option<BeforeUpdate> {
    let folder = folder(database);
    let described = |copy: PathBuf| {
        let file = std::fs::metadata(&copy).ok()?;
        let made: chrono::DateTime<chrono::Utc> = file.modified().ok()?.into();
        Some(BeforeUpdate {
            file: copy.file_name()?.to_str()?.to_string(),
            made_epoch: made.timestamp(),
            bytes: file.len(),
            update_finished: migration(&copy, WAITING).is_none(),
            checked: is_checked(&copy),
        })
    };
    let newest = |ending| {
        let copies = copies(&folder, ending).into_iter().filter_map(described);
        copies.max_by_key(|copy| copy.made_epoch)
    };
    newest(WAITING).or_else(|| newest(KEPT))
}

/// A complete copy that waits for its update, or nothing to wait for.
pub(super) struct UpdateCopy(Option<PathBuf>);

/// Copy the file if the update is about to change it.
pub(super) fn take(
    conn: &Connection,
    database: &Path,
    free_space: FreeSpace,
    limit: Duration,
) -> UpdateCopy {
    let folder = folder(database);
    // Cut off in an earlier start.
    for unfinished in copies(&folder, UNFINISHED) {
        bundle::remove(&unfinished);
    }
    // An error here is one the update meets too, and it says so.
    let Ok(Some(from)) = super::runner::updates_from(conn) else {
        return UpdateCopy(None);
    };
    // From an earlier start with this update. A later migration than the file
    // has is from a file that somebody replaced since.
    let waiting = copies(&folder, WAITING)
        .into_iter()
        .filter_map(|copy| {
            Some((
                migration(&copy, WAITING)?.to_string(),
                !is_checked(&copy),
                copy,
            ))
        })
        .filter(|(earlier, _, _)| *earlier <= from)
        .min();
    let begun = matches!(&waiting, Some((earlier, _, _)) if *earlier < from);
    let waiting = waiting.map(|(_, _, copy)| copy);
    if begun {
        return UpdateCopy(waiting);
    }

    let started = Instant::now();
    let made = copy(conn, database, &folder, &from, free_space, limit);
    let mut record = BackupRecord::load(database);
    record.before_update_failure = None;
    let copy = match made {
        Ok(copy) => {
            let seconds = started.elapsed().as_secs_f32();
            if is_checked(&copy) {
                tracing::info!(
                    copy = %copy.display(),
                    seconds,
                    "copied the history file before the update changes it"
                );
            } else {
                tracing::warn!(
                    copy = %copy.display(),
                    seconds,
                    "copied the history file before the update changes it; there was no time \
                     to check the copy"
                );
            }
            Some(copy)
        }
        Err(why) => {
            tracing::warn!(
                %why,
                failure = why.failure().map(tracing::field::display),
                "the history file was not copied before the update; the update goes on"
            );
            // One from an earlier try of this update is better than none.
            if waiting.is_none() {
                record.before_update_failure = Some(BackupProblem {
                    at_epoch: chrono::Utc::now().timestamp(),
                    reason: why.to_string(),
                });
            }
            waiting
        }
    };
    record.save(database);
    UpdateCopy(copy)
}

impl UpdateCopy {
    /// The update is in the file, so this copy is the one to keep.
    pub(super) fn went_through(self) {
        let Some(copy) = self.0.and_then(|waiting| finished(&waiting)) else {
            return;
        };
        let folder = copy.parent().unwrap_or(Path::new("."));
        for other in [copies(folder, KEPT), copies(folder, WAITING)].concat() {
            if other == copy {
                continue;
            }
            if is_checked(&copy) {
                bundle::remove(&other);
            } else if migration(&other, WAITING).is_some() {
                finished(&other);
            }
        }
    }
}

/// The update that this copy waited for has gone through.
fn finished(waiting: &Path) -> Option<PathBuf> {
    let copy = waiting.with_extension("");
    match std::fs::rename(waiting, &copy) {
        Ok(()) => Some(copy),
        Err(error) => {
            tracing::warn!(
                copy = %waiting.display(),
                failure = %crate::diagnostics::from_error(&error, "update copy rename"),
                "the copy from before the update keeps its unfinished name"
            );
            None
        }
    }
}

fn copy(
    conn: &Connection,
    database: &Path,
    folder: &Path,
    from: &str,
    free_space: FreeSpace,
    limit: Duration,
) -> Result<PathBuf, NotMade> {
    let until = Instant::now() + limit;
    let sqlite = |error: rusqlite::Error| NotMade::sqlite(&error);
    let io = |error: std::io::Error| NotMade::io(&error);
    bundle::private_folder(folder).map_err(io)?;
    // Once for the copy, and once for the update: it can write a large table
    // anew, and it must not fail for want of the room that the copy took.
    let size = bundle::database_size(database);
    bundle::room(folder, size.saturating_mul(2), free_space)?;

    let unfinished = Removed(folder.join(format!("{BEGINS}{from}{UNFINISHED}")));
    bundle::private_file(&unfinished.0).map_err(io)?;
    let mut copy = Connection::open(&unfinished.0).map_err(sqlite)?;
    {
        // Nothing else has the file open at a start, so no write from elsewhere
        // makes these steps begin again.
        let backup = Backup::new(conn, &mut copy).map_err(sqlite)?;
        loop {
            match backup.step(STEP).map_err(sqlite)? {
                StepResult::Done => break,
                StepResult::More => {}
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
            if Instant::now() >= until {
                return Err(NotMade::TooSlow);
            }
        }
    }
    // The pages say that a log belongs to the file. Without one it is a single
    // file, which is all a person has to put back.
    copy.pragma_update_and_check(None, "journal_mode", "DELETE", |_| Ok(()))
        .map_err(sqlite)?;
    copy.progress_handler(1_000, Some(move || Instant::now() >= until))
        .map_err(sqlite)?;
    let mark = match bundle::sound(&copy) {
        Ok(true) => "",
        Ok(false) => return Err(NotMade::Damaged),
        // The copy is whole; only its check ran out of time.
        Err(NotMade::TooSlow) => NOT_CHECKED,
        Err(why) => return Err(why),
    };
    drop(copy);
    let waiting = folder.join(format!("{BEGINS}{from}{mark}{WAITING}"));
    if mark == NOT_CHECKED && waiting.exists() {
        // From an earlier try of this update, and not known to be worse.
        return Err(NotMade::TooSlow);
    }
    bundle::publish(&unfinished.0, &waiting).map_err(io)?;
    Ok(waiting)
}

#[cfg(test)]
#[path = "update_copy_tests.rs"]
mod tests;
