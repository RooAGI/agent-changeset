use std::io;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{context}: {source}")]
    Io { context: String, source: io::Error },
    #[error("git {command} failed: {message}")]
    Git { command: String, message: String },
    #[error("git could not be started ({0}); install git 2.38 or newer, or set the git path")]
    GitMissing(String),
    #[error("git {0} is too old; version 2.38 or newer is needed")]
    GitTooOld(String),
    #[error("{0:?} is not a valid changeset id: use 1 to 64 letters, digits, '-', '_' or '.', starting with a letter or digit")]
    InvalidId(String),
    #[error("changeset {0:?} already exists")]
    Exists(String),
    #[error("changeset {0:?} does not exist")]
    NotFound(String),
    #[error("{path:?} cannot be used: {reason}")]
    InvalidPath { path: String, reason: &'static str },
    /// The project cannot be isolated; work in it one task at a time instead.
    #[error("this project cannot be isolated: {0}")]
    Unsupported(String),
    /// A folder of the `link` option holds project files, or is not a folder.
    #[error("{path:?} cannot be linked: {reason}")]
    CannotLink { path: String, reason: &'static str },
    #[error("the project is over a limit: {0}")]
    LimitExceeded(String),
    #[error("files kept changing while they were being read; try again when the folder is quiet")]
    Busy,
    /// Files in the task folder changed while a merge was being written to it.
    #[error("the task folder changed during the merge ({0:?}); stop the task's processes and merge again")]
    TaskFolderChanged(Vec<String>),
    #[error("conflicts are not resolved yet: {0:?}")]
    Unresolved(Vec<String>),
    #[error("this merge is out of date; merge again")]
    StaleMerge,
    #[error("nothing to undo: {0}")]
    CannotUndo(&'static str),
    #[error("unlanded changesets exist: {0:?}")]
    UnlandedWork(Vec<String>),
    #[error("the store at {path:?} is not usable: {reason}")]
    Store { path: PathBuf, reason: String },
    #[error("the options are not valid: {0}")]
    InvalidOptions(String),
    /// The history knows that the file changed, but not its contents any more.
    #[error("the versions of {0:?} are not kept: they are too old, or left out of snapshots")]
    ContentsNotKept(String),
    #[doc(hidden)]
    #[error("stopped by a test")]
    Stopped,
}

impl Error {
    /// A stable name for the kind of error, for other languages and logs.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Io { .. } => "io",
            Error::Git { .. } => "git",
            Error::GitMissing(_) => "git_missing",
            Error::GitTooOld(_) => "git_too_old",
            Error::InvalidId(_) => "invalid_id",
            Error::Exists(_) => "exists",
            Error::NotFound(_) => "not_found",
            Error::InvalidPath { .. } => "invalid_path",
            Error::Unsupported(_) => "unsupported",
            Error::CannotLink { .. } => "cannot_link",
            Error::LimitExceeded(_) => "limit_exceeded",
            Error::Busy => "busy",
            Error::TaskFolderChanged(_) => "task_folder_changed",
            Error::Unresolved(_) => "unresolved",
            Error::StaleMerge => "stale_merge",
            Error::CannotUndo(_) => "cannot_undo",
            Error::UnlandedWork(_) => "unlanded_work",
            Error::Store { .. } => "store",
            Error::InvalidOptions(_) => "invalid_options",
            Error::ContentsNotKept(_) => "contents_not_kept",
            Error::Stopped => "stopped",
        }
    }
}

pub(crate) trait Context<T> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T>;
}

impl<T> Context<T> for io::Result<T> {
    fn context(self, what: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|source| Error::Io { context: what(), source })
    }
}
