use super::IssueRef;

/// Where every open issue goes: into a goal, onto a row of its own, or into no goal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Goals {
    /// Each goal, in the order its epic arrived.
    pub goals: Vec<Goal>,
    /// Each issue that needs me and sits under a goal, pulled out of it with its open sub-issues.
    pub pulled_out: Vec<PulledOut>,
    /// Each issue under no goal: first those no other issue holds, in the order they arrived, then
    /// those no epic reaches, such as issues in a loop of parents.
    pub no_goal: Vec<IssueRef>,
}

/// An open issue whose open sub-issues hub can see, and that no other issue hub sees holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Goal {
    /// The issue at the top of the goal.
    pub epic: IssueRef,
    /// How many open steps hub can see in the goal, those pulled onto rows of their own included.
    /// A parent whose open sub-issues all sit where hub doesn't read adds none.
    pub steps_left: u32,
    /// The epic's open sub-issues that stay under it, in the tracker's order.
    pub sub_issues: Vec<Part>,
}

/// One open issue under a goal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// An issue with no open sub-issues: a piece of work itself.
    Step {
        /// Which issue this is.
        issue: IssueRef,
        /// Whether nothing open blocks it, any parent between it and its epic, or any open issue
        /// above its epic but the top one, when hub can't see its epic's parent.
        ready: bool,
    },
    /// An issue with open sub-issues. Its work is theirs, so it is never ready itself. Its open
    /// sub-issues can all sit where hub doesn't read, and then it holds none.
    Parent {
        /// Which issue this is.
        issue: IssueRef,
        /// Its open sub-issues that stay under it, in the tracker's order.
        sub_issues: Vec<Self>,
    },
}

impl Part {
    /// Which issue this part is.
    #[must_use]
    pub const fn issue(&self) -> &IssueRef {
        match self {
            Self::Step { issue, .. } | Self::Parent { issue, .. } => issue,
        }
    }
}

/// An issue that needs me, pulled out of its goal with its open sub-issues onto a row of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PulledOut {
    /// The issue and what stays under it.
    pub part: Part,
    /// The epic of the goal it was pulled out of.
    pub goal: IssueRef,
}
