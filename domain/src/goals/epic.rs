use serde::{Deserialize, Serialize};

use super::IssueRef;

/// An epic `hub.toml` lists as a goal, with what became of the tickets directly under it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Epic {
    /// Which issue this is, as `hub.toml` names it.
    pub issue: IssueRef,
    /// Its title.
    pub title: String,
    /// What became of the epic itself.
    pub status: TicketStatus,
    /// How many of its tickets have each status.
    pub tickets: TicketCounts,
}

/// What a tracker says has become of an issue.
///
/// Each tracker's client reads its own close reason into this, so no rule or screen does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TicketStatus {
    /// Still to do.
    Open,
    /// Closed because it was done.
    Landed,
    /// Closed without being done, such as a duplicate.
    ClosedWithoutLanding,
}

/// How many tickets have each [`TicketStatus`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketCounts {
    /// Still to do.
    pub open: usize,
    /// Closed because they were done.
    pub landed: usize,
    /// Closed without being done.
    pub closed_without_landing: usize,
}

impl FromIterator<TicketStatus> for TicketCounts {
    fn from_iter<T: IntoIterator<Item = TicketStatus>>(statuses: T) -> Self {
        statuses
            .into_iter()
            .fold(Self::default(), |counts, status| match status {
                TicketStatus::Open => Self {
                    open: counts.open + 1,
                    ..counts
                },
                TicketStatus::Landed => Self {
                    landed: counts.landed + 1,
                    ..counts
                },
                TicketStatus::ClosedWithoutLanding => Self {
                    closed_without_landing: counts.closed_without_landing + 1,
                    ..counts
                },
            })
    }
}

/// What a tracker answered when asked for an epic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EpicLookup {
    /// The epic, whole.
    Found(Epic),
    /// The tracker says it has no such issue, or none it lets hub see.
    NoSuchIssue,
}
