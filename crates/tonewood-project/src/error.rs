use std::fmt;
use std::io;

#[derive(Debug)]
pub enum ProjectError {
    /// A file operation failed: what was being done, and why it failed.
    Io(String, io::Error),
    /// Not a `.songproj` bundle, or an unsafe one.
    NotABundle(String),
    /// Written by a newer Tonewood; nothing was changed.
    NewerFormat(u32),
    /// `project.json` cannot be read; nothing was changed.
    Corrupt(String),
    /// Another process has the song open.
    Locked,
    /// The edit was refused and nothing changed.
    Invalid(String),
    /// Saving is failing, so no further edits are taken until
    /// [`Project::retry`](crate::Project::retry) succeeds.
    SaveFailed(String),
    /// An undo or redo step did not fit the song. The song is unchanged and
    /// the history has been dropped.
    HistoryLost,
    /// The disk did not answer in time; the save is still pending.
    Timeout,
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(what, e) => write!(f, "cannot {what}: {e}"),
            Self::NotABundle(why) => write!(f, "not a song bundle: {why}"),
            Self::NewerFormat(v) => write!(
                f,
                "this song was saved by a newer Tonewood (format {v}, this one reads {}); \
                 it was not changed",
                crate::FORMAT_VERSION
            ),
            Self::Corrupt(why) => write!(f, "project.json is damaged: {why}"),
            Self::Locked => write!(f, "the song is already open"),
            Self::Invalid(why) => write!(f, "{why}"),
            Self::SaveFailed(why) => write!(f, "the song is not being saved: {why}"),
            Self::HistoryLost => write!(
                f,
                "the undo history does not match the song, so it starts afresh; \
                 the song is unchanged"
            ),
            Self::Timeout => write!(f, "the disk has not finished saving yet"),
        }
    }
}

impl std::error::Error for ProjectError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(_, e) => Some(e),
            _ => None,
        }
    }
}

pub(crate) trait Context<T> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T, ProjectError>;
}

impl<T> Context<T> for io::Result<T> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T, ProjectError> {
        self.map_err(|e| ProjectError::Io(what(), e))
    }
}
