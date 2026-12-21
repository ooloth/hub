use super::IssueRef;

/// Every open issue, each in the goal its parents lead to or in none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Goals {
    /// Each goal, as its epic with the open issues under it, in the order its epic arrived.
    pub goals: Vec<OpenIssue>,
    /// Each issue under no goal: first those no other issue holds, in the order they arrived, then
    /// those no epic reaches, such as issues in a loop of parents.
    pub no_goal: Vec<IssueRef>,
}

/// An open issue and the open issues under it that hub lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenIssue {
    /// Which issue this is.
    pub issue: IssueRef,
    /// Whether anything open stops work on it.
    pub readiness: Readiness,
    /// Its open children that hub lists, in the tracker's order.
    pub children: Vec<Self>,
    /// How many of its open children, as its tracker counts them, hub doesn't list, such as those
    /// in repositories hub doesn't read.
    pub unread_children: u32,
}

/// Whether anything open stops work on an issue.
///
/// An issue is blocked by its own open blockers, or by those of an issue above it in its goal. A
/// goal's epic is blocked by its own blockers, and by those above it but the top issue, only when
/// hub can't see its parent, because only then is it not the top of its tracker's tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    /// Nothing open stops it.
    Ready,
    /// An open blocker stops it or an issue above it.
    Blocked,
}

impl OpenIssue {
    /// Whether it has open children, listed or not, so its work is theirs.
    #[must_use]
    pub const fn has_open_children(&self) -> bool {
        !self.children.is_empty() || self.unread_children > 0
    }

    /// Whether it is work itself that can start now: no open children, and nothing stops it.
    #[must_use]
    pub fn can_start(&self) -> bool {
        !self.has_open_children() && self.readiness == Readiness::Ready
    }

    /// How many open issues under it hub lists that have no open children, at any depth. An issue
    /// whose open children all sit where hub doesn't read counts none.
    #[must_use]
    pub fn steps_left(&self) -> u32 {
        self.children
            .iter()
            .map(|child| {
                if child.has_open_children() {
                    child.steps_left()
                } else {
                    1
                }
            })
            .sum()
    }
}
