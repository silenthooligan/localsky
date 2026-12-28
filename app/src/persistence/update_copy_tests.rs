//! The copy from before an update, on real files and through the same door as a
//! start: `HistoryDb::open`.

use super::*;
use crate::persistence::{HistoryDb, MIGRATIONS};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("localsky-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn database(&self) -> PathBuf {
        self.0.join("irrigation.db")
    }

    fn copy(&self, name: &str) -> PathBuf {
        self.0.join("backups").join(name)
    }

    /// The history file as the release with so many migrations left it.
    fn released_with(&self, migrations: usize) {
        for ending in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(self.0.join(format!("irrigation.db{ending}")));
        }
        let conn = Connection::open(self.database()).unwrap();
        crate::persistence::prepare_writer(&conn);
        for m in &MIGRATIONS[..migrations] {
            conn.execute_batch(m.sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations(version, name, applied_at) VALUES (?1, ?2, 1)",
                [m.version, m.name],
            )
            .unwrap();
        }
        conn.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 5000)
             INSERT INTO runs(zone_slug, start_epoch) SELECT 'beds', i FROM n;",
        )
        .unwrap();
    }

    fn start(&self) -> anyhow::Result<HistoryDb> {
        HistoryDb::open(self.database())
    }

    /// With time for the copy of a small file and none for its check.
    fn start_in_a_hurry(&self) -> anyhow::Result<HistoryDb> {
        HistoryDb::open_with(self.database(), |_| None, Duration::ZERO)
    }

    /// The copy that an update long ago left.
    fn an_older_copy(&self) {
        std::fs::create_dir(self.0.join("backups")).unwrap();
        let file = std::fs::File::create(self.copy(&name("M0001"))).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + LIMIT).unwrap();
    }

    /// The files in the folder of the copies.
    fn copies(&self) -> Vec<String> {
        let Ok(folder) = std::fs::read_dir(self.0.join("backups")) else {
            return Vec::new();
        };
        let mut names: Vec<String> = folder
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn missing(&self) -> Option<String> {
        BackupRecord::load(&self.database())
            .before_update_failure
            .map(|problem| problem.reason)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn last_migration(file: &Path) -> String {
    let conn = Connection::open(file).unwrap();
    conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
        r.get(0)
    })
    .unwrap()
}

/// The version a release with so many migrations leaves in the file.
fn version(migrations: usize) -> &'static str {
    MIGRATIONS[migrations - 1].version
}

fn name(version: &str) -> String {
    format!("localsky-before-update-{version}.db")
}

fn not_checked(version: &str) -> String {
    name(&format!("{version}-not-checked"))
}

#[test]
fn an_update_leaves_one_copy_and_the_next_one_takes_its_place() {
    let all = MIGRATIONS.len();
    let dir = Folder::new("one");
    dir.released_with(all - 2);
    let first = dir.copy(&name(version(all - 2)));
    drop(dir.start().unwrap());
    assert_eq!(dir.copies(), [name(version(all - 2))]);
    assert_eq!(last_migration(&dir.database()), version(all));
    assert_eq!(last_migration(&first), version(all - 2));
    let copy = Connection::open(&first).unwrap();
    let text = |sql: &str| copy.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
    assert_eq!(text("SELECT COUNT(*) || '' FROM runs"), "5000");
    assert_eq!(text("PRAGMA integrity_check"), "ok");
    assert_eq!(text("PRAGMA journal_mode"), "delete", "one plain file");
    drop(copy);
    assert_eq!(dir.missing(), None);
    let shown = kept(&dir.database()).unwrap();
    assert_eq!(shown.file, name(version(all - 2)));
    assert_eq!(shown.bytes, std::fs::metadata(&first).unwrap().len());
    assert!(shown.update_finished && shown.checked);

    // A start without an update leaves it alone.
    let before = std::fs::read(&first).unwrap();
    drop(dir.start().unwrap());
    assert_eq!(dir.copies(), [name(version(all - 2))]);
    assert_eq!(std::fs::read(&first).unwrap(), before);

    dir.released_with(all - 1);
    drop(dir.start().unwrap());
    assert_eq!(dir.copies(), [name(version(all - 1))]);
    let second = dir.copy(&name(version(all - 1)));
    assert_eq!(last_migration(&second), version(all - 1));
}

/// A new file, one that is up to date, and one that a newer LocalSky wrote,
/// which is refused.
#[test]
fn a_start_that_changes_nothing_copies_nothing() {
    let dir = Folder::new("none");
    drop(dir.start().unwrap());
    drop(dir.start().unwrap());
    let conn = Connection::open(dir.database()).unwrap();
    conn.execute_batch("INSERT INTO schema_migrations VALUES ('M9999', 'future', 1)")
        .unwrap();
    drop(conn);
    assert!(dir.start().is_err());
    assert_eq!(dir.copies(), Vec::<String>::new());
    assert_eq!(dir.missing(), None);
}

/// Without room, and when the time is up, the update goes through, the older
/// copy stays, nothing half written does, and the reason is there to show.
#[test]
fn an_update_goes_on_without_a_copy_and_says_so() {
    let all = MIGRATIONS.len();
    // Enough for the copy, and not for the update beside it.
    let room_for_one: FreeSpace = |folder| {
        let size = bundle::database_size(&folder.with_file_name("irrigation.db"));
        Some(bundle::MARGIN + size * 3 / 2)
    };
    let cases: [(&str, FreeSpace, Duration, &str); 2] = [
        ("full", room_for_one, LIMIT, "not enough room"),
        ("slow", |_| None, Duration::ZERO, "took too long"),
    ];
    for (case, free_space, limit, reason) in cases {
        let dir = Folder::new(case);
        dir.released_with(all - 2);
        // More pages than one step copies.
        let conn = Connection::open(dir.database()).unwrap();
        conn.execute_batch(
            "INSERT INTO upstream_cache VALUES ('wind', 'a', 1, hex(zeroblob(10000000)))",
        )
        .unwrap();
        drop(conn);
        dir.an_older_copy();

        let db = HistoryDb::open_with(dir.database(), free_space, limit);
        drop(db.expect("the start does not depend on the copy"));
        assert_eq!(last_migration(&dir.database()), version(all), "{case}");
        assert_eq!(dir.copies(), [name("M0001")], "{case}");
        let said = dir.missing().expect("the missing copy is recorded");
        assert!(said.contains(reason), "{case}: {said}");

        // The next update that is copied clears it.
        dir.released_with(all - 1);
        drop(dir.start().unwrap());
        assert_eq!(dir.missing(), None, "{case}");
        assert_eq!(dir.copies(), [name(version(all - 1))], "{case}");
    }
}

/// A whole copy is not thrown away because its check ran out of time. It says
/// so in its name, and only a checked one takes the place of the others.
#[test]
fn a_copy_without_time_for_its_check_stays_beside_the_older_one() {
    let all = MIGRATIONS.len();
    let dir = Folder::new("unchecked");
    dir.released_with(all - 2);
    dir.an_older_copy();
    drop(dir.start_in_a_hurry().unwrap());

    let copy = not_checked(version(all - 2));
    assert_eq!(dir.copies(), [name("M0001"), copy.clone()]);
    assert_eq!(last_migration(&dir.copy(&copy)), version(all - 2));
    assert_eq!(dir.missing(), None, "there is a copy");
    let shown = kept(&dir.database()).unwrap();
    assert_eq!(shown.file, copy);
    assert!(shown.update_finished && !shown.checked);

    dir.released_with(all - 1);
    drop(dir.start().unwrap());
    assert_eq!(dir.copies(), [name(version(all - 1))]);
}

/// The older copy goes only when the update is in the file.
#[test]
fn an_update_that_fails_keeps_both_copies() {
    let last = MIGRATIONS.last().unwrap().version;
    let dir = Folder::new("fails");
    dir.released_with(MIGRATIONS.len());
    dir.an_older_copy();
    // This one is to be applied again, and its table is there.
    let conn = Connection::open(dir.database()).unwrap();
    conn.execute_batch("DELETE FROM schema_migrations WHERE version = 'M0027'")
        .unwrap();

    let waiting = format!("{}.new", name(last));
    for _ in 0..2 {
        assert!(dir.start().is_err());
        assert_eq!(dir.copies(), [name("M0001"), waiting.clone()]);
    }
    // The one to go back to is the new one, not the one that ends in .db.
    let shown = kept(&dir.database()).unwrap();
    assert_eq!(shown.file, waiting);
    assert!(!shown.update_finished && shown.checked);

    // One without a check takes the place of neither, however often.
    let unchecked = format!("{}.new", not_checked(last));
    for _ in 0..2 {
        assert!(dir.start_in_a_hurry().is_err());
        let all = [name("M0001"), unchecked.clone(), waiting.clone()];
        assert_eq!(dir.copies(), all);
        assert_eq!(dir.missing(), None);
    }
    conn.execute_batch("DROP TABLE upstream_cache").unwrap();
    drop(conn);
    drop(dir.start().unwrap());
    assert_eq!(dir.copies(), [name(last)]);
}

/// Half of an update is in the file, and the copy from before it waits: that
/// one is kept, and the half changed file is not copied.
#[test]
fn an_update_that_goes_on_keeps_the_copy_of_its_first_start() {
    let all = MIGRATIONS.len();
    let dir = Folder::new("goes-on");
    dir.released_with(all - 1);
    std::fs::create_dir(dir.0.join("backups")).unwrap();
    let first = name(version(all - 2));
    std::fs::write(dir.copy(&format!("{first}.new")), "from before").unwrap();
    // Cut off while it was written.
    std::fs::write(dir.copy(&format!("{first}.tmp")), "half").unwrap();
    std::fs::write(dir.copy(&format!("{first}.tmp-journal")), "half").unwrap();

    drop(dir.start().unwrap());
    assert_eq!(last_migration(&dir.database()), version(all));
    assert_eq!(dir.copies(), [first.as_str()]);
    assert_eq!(std::fs::read(dir.copy(&first)).unwrap(), b"from before");
}

/// A database from before the migrations were counted has a name too.
#[test]
fn the_oldest_databases_are_copied_as_well() {
    let dir = Folder::new("oldest");
    let conn = Connection::open(dir.database()).unwrap();
    conn.execute_batch(
        "CREATE TABLE runs (id INTEGER PRIMARY KEY AUTOINCREMENT, zone TEXT NOT NULL,
             start_epoch INTEGER NOT NULL, duration_s INTEGER NOT NULL, skip_reason TEXT,
             UNIQUE(zone, start_epoch));
         INSERT INTO runs(zone, start_epoch, duration_s) VALUES ('back_yard', 1700000000, 600);",
    )
    .unwrap();
    drop(conn);
    drop(dir.start().unwrap());
    assert_eq!(dir.copies(), [name("M0000")]);
}

/// What a backup that was cut off left in the data folder goes at a start, and
/// nothing else does.
#[test]
fn a_start_removes_unfinished_backups_from_the_data_folder() {
    let dir = Folder::new("leftovers");
    let stays = [
        "irrigation.db.restore",
        "irrigation.db.pre-restore.1",
        "notes.tmp",
    ];
    let goes = [
        "irrigation.db.sched-backup-1.tmp",
        "irrigation.db.sched-backup-1.tmp.whole",
        "irrigation.db.sched-backup-1.tmp.whole-wal",
        "irrigation.db.backup-db-7-0.tmp",
        "irrigation.db.backup-bundle-7-0.tmp",
    ];
    for file in stays.iter().chain(&goes) {
        std::fs::write(dir.0.join(file), "x").unwrap();
    }
    drop(dir.start().unwrap());
    for file in stays {
        assert!(dir.0.join(file).exists(), "{file} is not a leftover");
    }
    for file in goes {
        assert!(!dir.0.join(file).exists(), "{file} is left");
    }
}

/// The history has the accounts in it: other users of the computer have no
/// business with a copy of it.
#[cfg(unix)]
#[test]
fn only_localsky_can_open_the_copy() {
    use std::os::unix::fs::PermissionsExt;
    let all = MIGRATIONS.len();
    let dir = Folder::new("private");
    dir.released_with(all - 1);
    drop(dir.start().unwrap());
    let rights = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(rights(&dir.0.join("backups")), 0o700);
    assert_eq!(rights(&dir.copy(&name(version(all - 1)))), 0o600);
}
