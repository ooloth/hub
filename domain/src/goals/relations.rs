use serde::{Deserialize, Serialize};

use super::IssueRef;

/// What the tracker says about an issue's place among others.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relations {
    /// The issues it sits under, its parent first and the issue at the top of its tracker's tree
    /// last, as far up as the tracker nests them. Empty when it sits under nothing.
    pub ancestors: Vec<Ancestor>,
    /// How many of its sub-issues are open, wherever they are, as the tracker counts them.
    pub open_sub_issues: u32,
    /// How many open issues block it, wherever they are, as the tracker counts them.
    pub open_blockers: u32,
    /// Its sub-issues in the order the tracker shows them, open and closed. It can stop short of
    /// the full list, so a sub-issue missing from it is not a sign of anything.
    pub sub_issue_order: Vec<IssueRef>,
}

impl Relations {
    /// The issue it sits under directly, if any.
    #[must_use]
    pub fn parent(&self) -> Option<&IssueRef> {
        self.ancestors.first().map(|ancestor| &ancestor.issue)
    }
}

/// An issue that another sits under, at any depth, with what can stop the work under it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ancestor {
    /// Which issue it is.
    pub issue: IssueRef,
    /// Whether it is open.
    pub state: IssueState,
    /// How many open issues block it, wherever they are, as the tracker counts them.
    pub open_blockers: u32,
}

/// Whether an issue is open or closed on its tracker.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum IssueState {
    /// Still to do.
    Open,
    /// Done, or closed without being done.
    Closed,
}
