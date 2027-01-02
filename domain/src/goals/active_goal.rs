use serde::{Deserialize, Serialize};

use super::{Epic, GoalListProblem, IssueRef, ListedGoal};
use crate::jira::JiraIssueKey;

/// The goals a refresh found, in the list's order, or why the list of them can't be read.
pub type GoalsFound = Result<Vec<ActiveGoal>, GoalListProblem>;

/// One goal `hub.toml` lists, with its tickets or why it has none to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ActiveGoal {
    /// Its epic, as its tracker gave it.
    Read(Epic),
    /// Its tracker finds no such issue, or none hub's token can see.
    NotFound(IssueRef),
    /// Its tracker didn't answer for it, or answered in a way hub couldn't use.
    ReadFailed {
        /// The issue that was asked about.
        issue: IssueRef,
        /// Why, redacted of every credential as a failed source's reason is.
        reason: String,
    },
    /// It is a Jira issue, which hub can't read as a goal yet.
    JiraUnsupported(JiraIssueKey),
    /// Its entry names no issue. This is what [`ListedGoal::Unrecognized`] held.
    Unrecognized(String),
}

impl ActiveGoal {
    /// The entry in `hub.toml` this is the result for.
    #[must_use]
    pub fn listed(&self) -> ListedGoal {
        match self {
            Self::Read(epic) => ListedGoal::GitHub(epic.issue.clone()),
            Self::NotFound(issue) | Self::ReadFailed { issue, .. } => {
                ListedGoal::GitHub(issue.clone())
            }
            Self::JiraUnsupported(key) => ListedGoal::Jira(key.clone()),
            Self::Unrecognized(written) => ListedGoal::Unrecognized(written.clone()),
        }
    }
}
