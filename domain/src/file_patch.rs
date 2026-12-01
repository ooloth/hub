//! How much of one changed file's diff hub could read.
use serde::{Deserialize, Serialize};

/// The diff of one file a pull request changes, as far as hub could read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilePatch {
    /// The file's unified diff.
    Diff(String),
    /// GitHub listed the file's changes and sent no diff for it, as it does for a binary file.
    NoDiff,
    /// The pull request's changed files could not be read, so whether this file has a diff is not
    /// known.
    Unread,
}
