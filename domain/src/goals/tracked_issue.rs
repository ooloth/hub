use super::{IssueRef, Relations};

/// What goals are built from: one open issue and its place among others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackedIssue {
    /// Which issue this is.
    pub issue: IssueRef,
    /// What the tracker says about its place among others.
    pub relations: Relations,
}
