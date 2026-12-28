// Replacing a file so that a crash leaves the old one or the new one, never a
// part of it. The settings, the ledger and the restore all write this way.

use std::path::Path;

/// Atomic + durable file replace: tmp write, fsync, rename, dir fsync.
pub(crate) fn write_atomic_durable(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp_path = {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        path.with_file_name(format!("{name}.tmp"))
    };
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(bytes)?;
        // Flush file content to stable storage BEFORE the rename makes
        // it visible; otherwise a crash can leave a zero-length file
        // under the final name.
        f.sync_all()?;
    }
    // POSIX rename is atomic; this is the commit point.
    std::fs::rename(&tmp_path, path)?;
    // fsync the directory so the rename itself is durable. Best-effort:
    // opening a directory for fsync is fine on Linux but not portable
    // everywhere (e.g. Windows), and the content fsync above already
    // covers the worst case (stale-but-valid old file).
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}
