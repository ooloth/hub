use serde::{Deserialize, Serialize};

use crate::pr::RepoSlug;

/// Which issue this is, on whichever tracker holds it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IssueRef {
    /// A GitHub issue: its repository and number.
    GitHub {
        /// The repository the issue is in.
        repo: RepoSlug,
        /// The issue's number in that repository.
        number: u64,
    },
}

impl std::fmt::Display for IssueRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::GitHub { repo, number } => write!(f, "{repo}#{number}"),
        }
    }
}
