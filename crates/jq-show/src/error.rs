//! Why a show edit or a show file operation failed (the UI words it).

use serde::Serialize;

use crate::file::ShowFileError;
use crate::model::VERSION;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShowError {
    CueNotFound,
    LinkNeedsTwo,
    LinkNotGroups,
    LinkSameType,
    NothingSelected,
    /// The cues to group are not of one list (the main list or a group's).
    GroupMainOnly,
    GroupNotScenes,
    /// A trigger's own cue, or one in it, stays there and is no instance of another, nor does anything come in from
    /// elsewhere.
    OwnCueStays,
    /// Groups would nest deeper than [`crate::MAX_GROUP_DEPTH`].
    GroupNotNested,
    /// Reading or writing `path` failed with the system's `error`.
    FileIo {
        path: String,
        error: String,
    },
    FileInvalid {
        path: String,
        error: String,
    },
    /// The file is something else (its `format` field says `found`).
    FileWrongFormat {
        path: String,
        found: String,
    },
    /// Written by a newer program: format version `found`, this one reads up to `current`.
    FileTooNew {
        path: String,
        found: u32,
        current: u32,
    },
    /// Not saved: the show file is in an older format, and the copy to keep of it, `path`, could not be made. The file
    /// is as it was.
    OriginalNotKept {
        path: String,
        error: String,
    },
    /// Not saved: the show file `path` was written by another program or computer since it was opened or saved.
    FileChangedElsewhere {
        path: String,
    },
    InvalidName {
        name: String,
    },
    Exists {
        path: String,
    },
}

impl From<ShowFileError> for ShowError {
    fn from(e: ShowFileError) -> Self {
        let shown = |path: &std::path::Path| path.display().to_string();
        match e {
            ShowFileError::Io { path, source } => {
                Self::FileIo { path: shown(&path), error: source.to_string() }
            }
            ShowFileError::Parse { path, source } => {
                Self::FileInvalid { path: shown(&path), error: source.to_string() }
            }
            ShowFileError::WrongFormat { path, found } => Self::FileWrongFormat { path: shown(&path), found },
            ShowFileError::TooNew { path, found } => {
                Self::FileTooNew { path: shown(&path), found, current: VERSION }
            }
            ShowFileError::OriginalNotKept { path, source } => {
                Self::OriginalNotKept { path: shown(&path), error: source.to_string() }
            }
            ShowFileError::ChangedElsewhere(path) => Self::FileChangedElsewhere { path: shown(&path) },
            ShowFileError::InvalidName(name) => Self::InvalidName { name },
            ShowFileError::Exists(path) => Self::Exists { path: shown(&path) },
        }
    }
}
