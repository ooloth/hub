use serde::{Deserialize, Serialize};

use super::IssueRef;

/// What an issue can sit under in its tracker.
///
/// It is not an [`IssueRef`] because a tracker can group issues under something that is not an
/// issue, such as a GitHub milestone, which a later kind of parent can name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Parent {
    /// An issue whose sub-issue this is.
    Issue(IssueRef),
}

/// What the tracker says about an issue's place among others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relations {
    /// What the issue sits under, if anything.
    pub parent: Option<Parent>,
    /// How many of its sub-issues are open, wherever they are, as the tracker counts them.
    pub open_sub_issues: u32,
    /// How many open issues block it, wherever they are, as the tracker counts them.
    pub open_blockers: u32,
    /// Its sub-issues in the order the tracker shows them, open and closed. It can stop short of
    /// the full list, so a sub-issue missing from it is not a sign of anything.
    pub sub_issue_order: Vec<IssueRef>,
}
