use super::{IssueRef, Relations};

/// What goals are built from: one open issue, its place among others, and whether it needs me.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackedIssue {
    /// Which issue this is.
    pub issue: IssueRef,
    /// What the tracker says about its place among others.
    pub relations: Relations,
    /// Whether it needs me, which pulls it out of its goal onto a row of its own.
    pub attention: Attention,
}

/// Whether an issue needs me now or can wait inside its goal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    /// It ranks above Low, so it gets a row of its own and ranks by its own urgency.
    NeedsMe,
    /// It ranks Low, so it stays under its goal.
    CanWait,
}
