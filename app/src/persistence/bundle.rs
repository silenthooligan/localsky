//! Writing a backup: the room it needs, what goes into the one file, and the
//! checks before it counts.
//!
//! Three things write one: the download (`api/backup.rs`), the backups LocalSky
//! makes by itself (`scheduler/backup.rs`), and the copy of the history from
//! before an update (`update_copy.rs`).

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode};

use crate::diagnostics::{from_error, from_sqlite};
use crate::failure::Failure;
use crate::text::file_size;

/// The names inside a backup file, which a restore looks for.
pub const SETTINGS: &str = "localsky.toml";
pub const LEDGER: &str = "localsky.ledger.toml";
pub const HISTORY: &str = "irrigation.db";

/// What stays free on a disk that a backup is written to: LocalSky, and
/// whatever else uses that disk, goes on writing.
pub(super) const MARGIN: u64 = 100_000_000;

const BUNDLE: &str = "backup bundle creation";

/// Why a backup was not made. As text, the sentence Settings shows.
#[derive(Debug)]
pub enum NotMade {
    NoRoom {
        folder: PathBuf,
        needed: u64,
        free: u64,
    },
    /// The database could not be opened at the start.
    NoHistory,
    /// LocalSky could not start with this settings file either.
    NoSettings,
    /// The copy, or the finished file, did not pass its check.
    Damaged,
    TooSlow,
    Failed(Box<Failure>),
}

impl NotMade {
    pub fn io(error: &io::Error) -> Self {
        Self::Failed(Box::new(from_error(error, BUNDLE)))
    }

    pub fn sqlite(error: &rusqlite::Error) -> Self {
        Self::Failed(Box::new(from_sqlite(error, BUNDLE)))
    }

    /// The cause, for the log.
    pub fn failure(&self) -> Option<&Failure> {
        match self {
            Self::Failed(failure) => Some(failure),
            _ => None,
        }
    }
}

impl From<Box<Failure>> for NotMade {
    fn from(failure: Box<Failure>) -> Self {
        Self::Failed(failure)
    }
}

const DAMAGED: &str =
    "The copy did not pass its check. The history file or the disk may be damaged.";

impl fmt::Display for NotMade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRoom {
                folder,
                needed,
                free,
            } => write!(
                f,
                "There is not enough room on the disk: {} must be free in {}, and it has {}.",
                file_size(*needed),
                folder.display(),
                file_size(*free)
            ),
            Self::NoHistory => f.write_str("The history file could not be opened."),
            Self::NoSettings => {
                f.write_str("The settings file has a mistake in it or could not be read.")
            }
            Self::Damaged => f.write_str(DAMAGED),
            Self::TooSlow => f.write_str("Copying the history took too long."),
            Self::Failed(failure) => f.write_str(in_words(failure)),
        }
    }
}

/// What went wrong with a file, for somebody who does not read error codes.
fn in_words(failure: &Failure) -> &'static str {
    // The low byte is the kind of error, the rest says more about it.
    let sqlite = failure.sqlite_code.map(|code| code & 0xff);
    match (sqlite, failure.io_kind.as_deref()) {
        (Some(11 | 26), _) => DAMAGED,
        (Some(13), _) | (_, Some("StorageFull" | "QuotaExceeded")) => "The disk is full.",
        (Some(8), _) | (_, Some("ReadOnlyFilesystem")) => {
            "The disk can only be read, not written to."
        }
        (_, Some("PermissionDenied")) => "LocalSky is not allowed to write to the folder.",
        (_, Some("NotFound" | "NotADirectory")) => "The folder is not there.",
        _ => "The file could not be written. The log of LocalSky has the cause.",
    }
}

/// Asks how many bytes a folder's disk has left. A test puts its own answer in.
pub type FreeSpace = fn(&Path) -> Option<u64>;

/// What is left for LocalSky on the disk of a folder, or None where the system
/// does not say.
pub fn free_space(folder: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let disk = rustix::fs::statvfs(folder).ok()?;
        // Some network folders report a disk of no size at all.
        (disk.f_blocks > 0).then(|| disk.f_bavail.saturating_mul(disk.f_frsize))
    }
    #[cfg(not(unix))]
    {
        let _ = folder;
        None
    }
}

/// Whether so many bytes fit into the folder with the margin left over. Where
/// the system does not say, the attempt shows it, and a failed one leaves
/// nothing behind.
pub fn room(folder: &Path, bytes: u64, free_space: FreeSpace) -> Result<(), NotMade> {
    let needed = bytes.saturating_add(MARGIN);
    match free_space(folder) {
        Some(free) if free < needed => Err(NotMade::NoRoom {
            folder: folder.to_path_buf(),
            needed,
            free,
        }),
        _ => Ok(()),
    }
}

/// The bytes a copy of the database can take: the file, and what its log still
/// holds.
pub fn database_size(database: &Path) -> u64 {
    [database.to_path_buf(), beside(database, "-wal")]
        .iter()
        .filter_map(|file| std::fs::metadata(file).ok())
        .map(|file| file.len())
        .sum()
}

/// A new file that no other user of this computer can open: a backup has every
/// password in it.
pub(super) fn private_file(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// The folder of the backups, closed to other users when it is made here. One
/// that is there keeps the rights that somebody gave it.
pub fn private_folder(path: &Path) -> io::Result<()> {
    let mut folder = std::fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(path)
}

/// The path with something after it: SQLite names its files like that.
fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(ending);
    name.into()
}

/// A file that goes when this does, together with what SQLite keeps beside a
/// database: on a full disk a journal stays. A file that got another name in
/// the meantime is not touched.
pub struct Removed(pub PathBuf);

impl Drop for Removed {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

pub(super) fn remove(path: &Path) {
    for ending in ["", "-journal", "-wal", "-shm"] {
        let _ = std::fs::remove_file(beside(path, ending));
    }
}

/// Whether every page, index and value of a copied database is sound.
pub fn sound(copy: &Connection) -> Result<bool, NotMade> {
    let said = copy.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0));
    match said {
        Ok(said) => {
            let sound = said == "ok";
            if !sound {
                tracing::warn!(found = said, "a copy of the history did not pass its check");
            }
            Ok(sound)
        }
        Err(error) => match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Ok(false),
            Some(ErrorCode::OperationInterrupted) => Err(NotMade::TooSlow),
            _ => Err(NotMade::sqlite(&error)),
        },
    }
}

/// A text file that need not be there: before the setup there are no settings.
pub fn read_if_there(file: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// What goes into a backup file.
#[derive(Default)]
pub struct Contents<'a> {
    pub settings: Option<&'a str>,
    pub ledger: Option<&'a str>,
    /// A copy of the database that nobody writes to.
    pub history: Option<&'a Path>,
}

/// Write the one file a person downloads, keeps and restores from. The settings
/// are in it with their passwords: on a new computer there is nothing to put a
/// hidden one back from.
pub fn write(to: &Path, contents: &Contents<'_>) -> Result<(), Box<Failure>> {
    pack(to, contents).map_err(|error| Box::new(from_error(&error, BUNDLE)))
}

fn pack(to: &Path, contents: &Contents<'_>) -> io::Result<()> {
    let now = chrono::Utc::now().timestamp();
    let manifest = serde_json::to_vec_pretty(&serde_json::json!({
        "service": "localsky",
        "version": env!("CARGO_PKG_VERSION"),
        "created_at_epoch": now,
        "includes_db": contents.history.is_some(),
        "includes_config": contents.settings.is_some(),
        // For whoever restores it, to say that the file has to be kept safe.
        "config_secrets_redacted": false,
    }))?;
    let gz = flate2::write::GzEncoder::new(private_file(to)?, flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    // From file to file: the history is never in memory as a whole.
    let mut add = |name: &str, size: u64, from: &mut dyn Read| -> io::Result<()> {
        let mut header = tar::Header::new_gnu();
        header.set_size(size);
        header.set_mode(0o600);
        header.set_mtime(now as u64);
        header.set_cksum();
        tar.append_data(&mut header, name, from)
    };
    add(
        "manifest.json",
        manifest.len() as u64,
        &mut manifest.as_slice(),
    )?;
    for (name, text) in [(SETTINGS, contents.settings), (LEDGER, contents.ledger)] {
        if let Some(text) = text {
            add(name, text.len() as u64, &mut text.as_bytes())?;
        }
    }
    if let Some(path) = contents.history {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        add(HISTORY, size, &mut file)?;
    }
    tar.into_inner()?.finish()?;
    Ok(())
}

/// Read a backup file to its last byte: the names in it, or None when it is cut
/// off or damaged. An error is one of the disk or the network, and says nothing
/// about the file.
pub fn read_through(file: &Path) -> io::Result<Option<Vec<String>>> {
    fn names(file: File) -> io::Result<Vec<String>> {
        let gz = flate2::read::GzDecoder::new(io::BufReader::new(file));
        let mut archive = tar::Archive::new(gz);
        let mut names = Vec::new();
        for entry in archive.entries()? {
            let mut entry = entry?;
            names.push(entry.path()?.to_string_lossy().into_owned());
            io::copy(&mut entry, &mut io::sink())?;
        }
        // Behind the last entry comes the sum over the whole file.
        io::copy(&mut archive.into_inner(), &mut io::sink())?;
        Ok(names)
    }
    use io::ErrorKind::{InvalidData, InvalidInput, Other, UnexpectedEof};
    match names(File::open(file)?) {
        Ok(names) => Ok(Some(names)),
        Err(error)
            if error.raw_os_error().is_none()
                && matches!(
                    error.kind(),
                    UnexpectedEof | InvalidData | InvalidInput | Other
                ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

/// Give a finished file its name. Before that its bytes are on the disk, so
/// that a power cut leaves either the whole file or none of that name.
pub fn publish(finished: &Path, name: &Path) -> io::Result<()> {
    File::options().write(true).open(finished)?.sync_all()?;
    std::fs::rename(finished, name)?;
    // Not every file system can do this, and the file is there without it.
    if let Some(folder) = name.parent().and_then(|folder| File::open(folder).ok()) {
        let _ = folder.sync_all();
    }
    Ok(())
}

/// The files of a folder whose name passes.
pub fn files_named(folder: &Path, passes: impl Fn(&str) -> bool) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name().to_str().is_some_and(&passes) {
            files.push(entry.path());
        }
    }
    Ok(files)
}

/// Remove what a backup that was cut off by a crash or a power cut left in the
/// data folder. For a start, before anything can make one.
pub(super) fn remove_leftovers(database: &Path) {
    let Some((folder, name)) = database.parent().zip(database.file_name()) else {
        return;
    };
    let name = name.to_string_lossy();
    let begins = [
        format!("{name}.sched-backup-"),
        format!("{name}.backup-db-"),
        format!("{name}.backup-bundle-"),
    ];
    let leftovers = files_named(folder, |file| begins.iter().any(|b| file.starts_with(b)));
    for file in leftovers.unwrap_or_default() {
        match std::fs::remove_file(&file) {
            Ok(()) => tracing::info!(file = %file.display(), "removed an unfinished backup"),
            Err(error) => tracing::warn!(
                file = %file.display(),
                failure = %from_error(&error, "unfinished backup removal"),
                "an unfinished backup could not be removed"
            ),
        }
    }
}
