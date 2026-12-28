// The settings on the disk: the store that reads and writes the file one writer
// at a time, a restore that is finished at the next start, and the draft the
// first setup keeps. What the settings are, and the rules they are read,
// migrated and checked by, is in `crate::config`.

pub mod restore;
pub mod store;
pub mod wizard;

pub use store::FileConfigStore;
