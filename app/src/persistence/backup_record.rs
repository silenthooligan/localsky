//! What became of the last backups, in a small file beside the database, so
//! that a restart forgets neither a failure nor that a backup was tried.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::backup::BackupProblem;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BackupRecord {
    /// When the last automatic backup was begun. Written before it begins: one
    /// that takes LocalSky down with it is not tried again at every start.
    pub attempted_epoch: Option<i64>,
    pub failure: Option<BackupProblem>,
    pub before_update_failure: Option<BackupProblem>,
}

impl BackupRecord {
    fn path(database: &Path) -> PathBuf {
        database.with_file_name("backup-status.json")
    }

    /// As it was last saved. Without a file, or with a damaged one, nothing is
    /// known, and the next backup fills it in.
    pub fn load(database: &Path) -> Self {
        std::fs::read(Self::path(database))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    /// A record that cannot be written costs no backup.
    pub fn save(&self, database: &Path) {
        let saved = serde_json::to_vec_pretty(self)
            .map_err(std::io::Error::from)
            .and_then(|raw| {
                crate::config::durable::write_atomic_durable(&Self::path(database), &raw)
            });
        if let Err(error) = saved {
            tracing::warn!(
                failure = %crate::diagnostics::from_error(&error, "backup record write"),
                "what became of the last backup could not be stored"
            );
        }
    }
}
