// What the backups LocalSky makes by itself are doing: the answer of
// GET /api/v1/backup/status, which the Backup part of Settings shows.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
pub struct BackupStatus {
    /// Whether LocalSky makes backups by itself.
    pub enabled: bool,
    /// The hour of the nightly backup, 0 to 23, in the household's time.
    pub hour: u32,
    /// The household's time zone by its IANA name; null when it is not known
    /// and the server's clock counts.
    pub timezone: Option<String>,
    /// Only where the environment asks for a backup every so many hours: then
    /// `hour` means nothing.
    pub every_hours: Option<f64>,
    /// How many are kept.
    pub keep: u32,
    /// The environment variables that decide in place of the settings.
    pub set_by: Vec<String>,
    /// The folder they are written to, as the server names it.
    pub folder: String,
    /// Why the folder could not be read just now. Then `last` is null, and
    /// nobody knows whether there is one.
    pub folder_problem: Option<String>,
    /// The newest complete one that is there; null without one.
    pub last: Option<BackupFile>,
    /// When one was last tried; null before the first try.
    pub tried_epoch: Option<i64>,
    /// Why the last attempt gave none; null when it gave one.
    pub failure: Option<BackupProblem>,
    /// The copy of the history from before the last update that changed it.
    pub before_update: Option<BeforeUpdate>,
    /// Why there is no such copy of the last update.
    pub before_update_failure: Option<BackupProblem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
pub struct BackupFile {
    pub file: String,
    pub made_epoch: i64,
    pub bytes: u64,
}

/// The copy of the history from before an update.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
pub struct BeforeUpdate {
    /// Its name has the number of the last change the history had.
    pub file: String,
    pub made_epoch: i64,
    pub bytes: u64,
    /// False while the update it was made for has not gone through.
    pub update_finished: bool,
    /// False when the start had no time left to check it.
    pub checked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "test-support", derive(schemars::JsonSchema))]
pub struct BackupProblem {
    pub at_epoch: i64,
    /// A sentence for the person who reads Settings. The log has the cause.
    pub reason: String,
}
